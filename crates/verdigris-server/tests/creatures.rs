#[path = "common/arrival.rs"]
mod arrival;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Duration, timeout};

use verdigris_protocol::nbtfile::{Tag, decode_nbt_gzip};
use verdigris_protocol::survival::packet_ids::clientbound::{ENTITY_EVENT, SOUND, SOUND_ENTITY};
use verdigris_protocol::{
    ENTITY_TYPE_REGISTRY, FlatGenerator, GameMode, ItemComponents, ItemStack, SOUND_EVENT_REGISTRY,
    World, damage, decode_compressed_frame, decode_frame, encode_compressed_frame, encode_frame,
    item_id_of_name, read_var_int, static_registry_id, write_item_stack, write_string, write_u16,
    write_var_int,
};
use verdigris_server::{
    ChunkStore, KeepAliveConfig, PlayerRegistry, PlayerStore, flush_dirty, run_with_registry,
};

use arrival::whole_view;

const THRESHOLD: usize = 256;
const PATIENCE: Duration = Duration::from_secs(60);

const RECHARGED: Duration = Duration::from_millis(1500);

const ADD_ENTITY: i32 = 0x01;
const DAMAGE_EVENT: i32 = 0x19;
const ENTITY_POSITION_SYNC: i32 = 0x23;
const LOGIN: i32 = 0x32;
const MOVE_ENTITY_POS: i32 = 0x36;
const MOVE_ENTITY_POS_ROT: i32 = 0x37;
const SET_ENTITY_DATA: i32 = 0x65;
const SET_ENTITY_MOTION: i32 = 0x67;
const SET_EXPERIENCE: i32 = 0x69;
const SYSTEM_CHAT: i32 = 0x7C;
const TAB_LIST: i32 = 0x7D;
const TAKE_ITEM_ENTITY: i32 = 0x7F;
const MOVES: [i32; 3] = [ENTITY_POSITION_SYNC, MOVE_ENTITY_POS, MOVE_ENTITY_POS_ROT];
const FOLLOWED: [i32; 7] = [
    ADD_ENTITY,
    DAMAGE_EVENT,
    ENTITY_POSITION_SYNC,
    MOVE_ENTITY_POS,
    MOVE_ENTITY_POS_ROT,
    SET_ENTITY_DATA,
    SET_ENTITY_MOTION,
];

const CONTAINER_SET_SLOT: i32 = 0x14;
const SWING_ANIMATION: i32 = 0x7B;
const MAIN_HAND_BROKEN: u8 = 47;
const LAST_POINT: i32 = 237;

const ATTACK: i32 = 0x01;
const CHAT_COMMAND: i32 = 0x07;
const INTERACT: i32 = 0x1A;
const MOVE_PLAYER_POS: i32 = 0x1E;
const PLAYER_ACTION: i32 = 0x29;
const PLAYER_LOADED: i32 = 0x2C;
const SET_CARRIED_ITEM: i32 = 0x36;
const STAB: u8 = 8;
const SET_CREATIVE_MODE_SLOT: i32 = 0x39;
const FIRST_HOTBAR_SLOT: u16 = 36;

const ITEM: i32 = 72;
const PIG: i32 = 101;
const LOVE_HEARTS: u8 = 18;
const YOUNG: [u8; 3] = [16, 8, 1];
const SHORN: [u8; 3] = [18, 0, 16];
const CROUCHED: [u8; 3] = [0, 0, 2];
const FALL: i32 = 10;
const DEATH: u8 = 3;
const STEPS: f64 = 4096.0;

static WORLDS: AtomicU64 = AtomicU64::new(0);

type Packet = (i32, Vec<u8>);

struct TestWorld {
    addr: SocketAddr,
    players: Arc<PlayerRegistry>,
    base: PathBuf,
    running: Option<(oneshot::Sender<()>, JoinHandle<std::io::Result<()>>)>,
}

impl TestWorld {
    async fn flat() -> TestWorld {
        TestWorld::ruled(true).await
    }

    async fn ruled(pvp: bool) -> TestWorld {
        let sequence = WORLDS.fetch_add(1, Ordering::Relaxed);
        let name = format!("verdigris-creatures-{}-{sequence}", std::process::id());
        let base = std::env::temp_dir().join(name);
        let store = ChunkStore::new(&base);
        let world = World::new(Box::new(FlatGenerator::new().unwrap()));
        flush_dirty(&world, &store);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let players = PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 4)
            .with_gamemode(GameMode::Survival)
            .with_pvp(pvp)
            .with_player_store(PlayerStore::new(&base));
        let players = Arc::new(players);
        let (stop, stopped) = oneshot::channel();
        let running = tokio::spawn(run_with_registry(
            listener,
            KeepAliveConfig::default(),
            Arc::new(store),
            Arc::clone(&players),
            async move {
                let _ = stopped.await;
            },
        ));
        TestWorld {
            addr,
            players,
            base,
            running: Some((stop, running)),
        }
    }

    async fn close(mut self) {
        self.stop().await;
    }

    async fn stop(&mut self) {
        let (stop, running) = self.running.take().unwrap();
        stop.send(()).unwrap();
        timeout(PATIENCE, running).await.unwrap().unwrap().unwrap();
    }
}

impl Drop for TestWorld {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn packet(id: i32, write: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(id, &mut body);
    write(&mut body);
    body
}

struct Client {
    stream: TcpStream,
    buf: Vec<u8>,
    entity_id: i32,
}

impl Client {
    async fn join(world: &TestWorld, name: &str) -> Client {
        let mut client = Client {
            stream: TcpStream::connect(world.addr).await.unwrap(),
            buf: Vec::new(),
            entity_id: 0,
        };
        let handshake = packet(0x00, |body| {
            write_var_int(777, body);
            write_string("127.0.0.1", body);
            write_u16(25565, body);
            write_var_int(2, body);
        });
        let login = packet(0x00, |body| {
            write_string(name, body);
            body.extend_from_slice(&[0u8; 16]);
        });
        for body in [handshake, login] {
            client.stream.write_all(&encode_frame(&body)).await.unwrap();
        }
        client.skip_uncompressed_frame().await;
        client.until(0x02).await;
        client.send(0x03, |_| {}).await;
        client.until(0x0F).await;
        client
            .send(0x07, |body| {
                write_var_int(1, body);
                for text in ["minecraft", "core", "26.3"] {
                    write_string(text, body);
                }
            })
            .await;
        client.until(0x03).await;
        client.send(0x03, |_| {}).await;
        let login = client.until(LOGIN).await;
        client.entity_id = i32::from_be_bytes(login[..4].try_into().unwrap());
        client.until(TAB_LIST).await;
        whole_view(&mut client.stream, &mut client.buf, THRESHOLD).await;
        client.send(PLAYER_LOADED, |_| {}).await;
        client
    }

    async fn fill(&mut self) {
        let mut chunk = [0u8; 4096];
        let read = timeout(PATIENCE, self.stream.read(&mut chunk))
            .await
            .expect("serveur muet")
            .unwrap();
        assert!(read > 0, "connexion fermee par le serveur");
        self.buf.extend_from_slice(&chunk[..read]);
    }

    async fn skip_uncompressed_frame(&mut self) {
        loop {
            let used = decode_frame(&self.buf).unwrap().map(|(_, used)| used);
            if let Some(used) = used {
                self.buf.drain(..used);
                return;
            }
            self.fill().await;
        }
    }

    async fn next(&mut self) -> Packet {
        loop {
            if let Some((body, used)) = decode_compressed_frame(&self.buf, THRESHOLD).unwrap() {
                self.buf.drain(..used);
                let (id, header) = read_var_int(&body).unwrap().unwrap();
                if id == 0x0B {
                    let pace = 64f32.to_be_bytes();
                    self.send(0x0B, |body| body.extend_from_slice(&pace)).await;
                }
                return (id, body[header..].to_vec());
            }
            self.fill().await;
        }
    }

    async fn until(&mut self, wanted: i32) -> Vec<u8> {
        let search = async {
            loop {
                let (id, body) = self.next().await;
                if id == wanted {
                    return body;
                }
            }
        };
        timeout(PATIENCE, search)
            .await
            .unwrap_or_else(|_| panic!("paquet {wanted:#04x} jamais recu"))
    }

    async fn send(&mut self, id: i32, write: impl FnOnce(&mut Vec<u8>)) {
        let frame = encode_compressed_frame(&packet(id, write), THRESHOLD);
        self.stream.write_all(&frame).await.unwrap();
    }

    async fn play_in(&mut self, mode: &str) {
        let text = format!("gamemode {mode}");
        self.send(CHAT_COMMAND, |body| write_string(&text, body))
            .await;
        self.until(SYSTEM_CHAT).await;
    }

    async fn hold(&mut self, name: &str, components: &ItemComponents) {
        self.play_in("creative").await;
        let item = item_id_of_name(name).unwrap();
        self.send(SET_CREATIVE_MODE_SLOT, |body| {
            write_u16(FIRST_HOTBAR_SLOT, body);
            write_var_int(1, body);
            write_var_int(item, body);
            components.write_delimited(body);
        })
        .await;
    }

    async fn fight_with(&mut self, name: &str) {
        self.hold(name, &ItemComponents::EMPTY).await;
        self.play_in("survival").await;
    }

    async fn attack(&mut self, creature: i32) {
        self.send(ATTACK, |body| write_var_int(creature, body))
            .await;
    }

    async fn stab(&mut self) {
        self.send(PLAYER_ACTION, |body| {
            body.push(STAB);
            body.extend([0; 10]);
        })
        .await;
    }

    async fn watch(&mut self, seen: &mut Vec<Packet>, done: impl Fn(&[Packet]) -> bool) {
        let gather = async {
            while !done(seen) {
                seen.push(self.next().await);
            }
        };
        let finished = timeout(PATIENCE, gather).await.is_ok();
        let ids: Vec<i32> = seen.iter().map(|(id, _)| *id).collect();
        assert!(finished, "{ids:?}");
    }

    async fn linger(&mut self, seen: &mut Vec<Packet>, time: Duration) {
        let gather = async {
            loop {
                seen.push(self.next().await);
            }
        };
        let _: Result<(), _> = timeout(time, gather).await;
    }

    async fn walk_to(&mut self, [x, y, z]: [f64; 3]) {
        self.send(MOVE_PLAYER_POS, |body| {
            for side in [x, y, z] {
                body.extend(side.to_be_bytes());
            }
            body.push(1);
        })
        .await;
    }

    async fn give(&mut self, item: &str) {
        let text = format!("give @s minecraft:{item}");
        self.send(CHAT_COMMAND, |body| write_string(&text, body))
            .await;
        self.until(SYSTEM_CHAT).await;
    }

    async fn select(&mut self, slot: u16) {
        self.send(SET_CARRIED_ITEM, |body| write_u16(slot, body))
            .await;
    }

    async fn click(&mut self, creature: i32, crouched: bool) {
        self.send(INTERACT, |body| {
            write_var_int(creature, body);
            body.extend([0, 0, u8::from(crouched)]);
        })
        .await;
    }

    async fn gather(&mut self, what: &str, done: impl Fn(&[Packet]) -> bool) -> Vec<Packet> {
        let mut found = Vec::new();
        let watch = async {
            while !done(&found) {
                found.push(self.next().await);
            }
        };
        let finished = timeout(PATIENCE, watch).await.is_ok();
        assert!(finished, "{what} : jamais vu");
        found
    }

    async fn follow(&mut self, creature: i32, done: impl Fn(&[Packet]) -> bool) -> Vec<Packet> {
        let mut found = Vec::new();
        let watch = async {
            while !done(&found) {
                let (id, body) = self.next().await;
                if !FOLLOWED.contains(&id) {
                    continue;
                }
                let (entity, used) = read_var_int(&body).unwrap().unwrap();
                if entity == creature {
                    found.push((id, body[used..].to_vec()));
                }
            }
        };
        let finished = timeout(PATIENCE, watch).await.is_ok();
        assert!(finished, "creature {creature} : {found:?}");
        found
    }
}

fn followed(seen: &[Packet], creature: i32) -> Vec<Packet> {
    let kept = seen.iter().filter_map(|(id, body)| {
        let (entity, used) = read_var_int(body).ok()??;
        let kept = FOLLOWED.contains(id) && entity == creature;
        kept.then(|| (*id, body[used..].to_vec()))
    });
    kept.collect()
}

fn stands(found: &[Packet]) -> bool {
    let last = found.iter().rfind(|(id, _)| MOVES.contains(id));
    last.is_some_and(|(_, body)| body.last() == Some(&1))
}

fn has_died(seen: &[Packet], creature: i32) -> bool {
    let mut wanted = creature.to_be_bytes().to_vec();
    wanted.push(DEATH);
    seen.contains(&(ENTITY_EVENT, wanted))
}

fn numbers<const COUNT: usize>(mut body: &[u8]) -> [i32; COUNT] {
    std::array::from_fn(|_| {
        let (value, used) = read_var_int(body).unwrap().unwrap();
        body = &body[used..];
        value
    })
}

fn gathered(seen: &[Packet], player: i32) -> Vec<(i32, i32)> {
    let taken = seen.iter().filter(|(id, _)| *id == TAKE_ITEM_ENTITY);
    let taken = taken.map(|(_, body)| numbers::<3>(body));
    let mut stacks: Vec<(i32, i32)> = taken
        .filter(|[_, collector, _]| *collector == player)
        .filter_map(|[entity, _, amount]| {
            let found = followed(seen, entity);
            let shown = found
                .iter()
                .find(|(id, body)| *id == SET_ENTITY_DATA && body.starts_with(&[8, 7]))?;
            let [count, item] = numbers(&shown.1[2..]);
            assert_eq!(count, amount);
            Some((item, count))
        })
        .collect();
    stacks.sort_unstable();
    stacks
}

fn heaps(seen: &[Packet]) -> Vec<[f64; 3]> {
    let dropped = seen.iter().filter_map(|(id, body)| {
        let (entity, used) = read_var_int(body).ok()??;
        let kind = body.get(used + 16..).map(read_var_int);
        let heap = *id == ADD_ENTITY && matches!(kind, Some(Ok(Some((ITEM, _)))));
        heap.then(|| travelled(&followed(seen, entity)).pop())?
    });
    dropped.collect()
}

fn points(seen: &[Packet]) -> i32 {
    let bar = seen.iter().rfind(|(id, _)| *id == SET_EXPERIENCE);
    bar.map_or(0, |(_, body)| numbers::<2>(&body[4..])[1])
}

fn double(bytes: &[u8]) -> f64 {
    f64::from_be_bytes(bytes[..8].try_into().unwrap())
}

fn place(bytes: &[u8]) -> [f64; 3] {
    std::array::from_fn(|axis| double(&bytes[axis * 8..]))
}

fn travelled(found: &[Packet]) -> Vec<[f64; 3]> {
    let mut path: Vec<[f64; 3]> = Vec::new();
    for (id, body) in found {
        match *id {
            ADD_ENTITY => path.push(place(&body[17..])),
            ENTITY_POSITION_SYNC => {
                let (_, used) = read_var_int(body).unwrap().unwrap();
                path.push(place(&body[used..]));
            }
            MOVE_ENTITY_POS | MOVE_ENTITY_POS_ROT => {
                let (_, used) = read_var_int(body).unwrap().unwrap();
                let last = *path.last().unwrap();
                path.push(std::array::from_fn(|axis| {
                    let at = used + axis * 2;
                    let steps = i16::from_be_bytes([body[at], body[at + 1]]);
                    last[axis] + f64::from(steps) / STEPS
                }));
            }
            _ => {}
        }
    }
    path
}

fn last_health(found: &[Packet]) -> Option<f32> {
    let looks = found.iter().filter(|(id, _)| *id == SET_ENTITY_DATA);
    let mut entries = looks.filter_map(|(_, body)| {
        let entry = body.windows(6).find(|part| part.starts_with(&[9, 3]))?;
        Some(f32::from_be_bytes(entry[2..].try_into().unwrap()))
    });
    entries.next_back()
}

fn shows_health(found: &[Packet], health: f32) -> bool {
    let mut wanted = vec![9, 3];
    wanted.extend(health.to_be_bytes());
    let shown = |(id, body): &Packet| {
        *id == SET_ENTITY_DATA && body.windows(wanted.len()).any(|part| part == wanted)
    };
    found.iter().any(shown)
}

#[tokio::test]
async fn deux_joueurs_voient_la_meme_creature_apparaitre_tomber_et_se_blesser() {
    let world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    let spawn = |name: &str, pos| world.players.spawn_creature(name, pos).unwrap();
    let witness = spawn("minecraft:chicken", [12.5, -60.0, 3.5]);
    for client in [&mut alice, &mut bob] {
        client.follow(witness, |found| !found.is_empty()).await;
    }

    let pig = spawn("minecraft:pig", [8.5, -52.0, 8.5]);
    let landed = |found: &[Packet]| shows_health(found, 5.0);
    let seen = alice.follow(pig, landed).await;
    assert_eq!(bob.follow(pig, landed).await, seen);

    let order: Vec<i32> = seen.iter().map(|(id, _)| *id).collect();
    assert_eq!(order[..2], [ADD_ENTITY, SET_ENTITY_DATA]);
    assert_eq!(read_var_int(&seen[0].1[16..]).unwrap().unwrap().0, PIG);
    assert!(shows_health(&seen[..2], 10.0));
    let blow = order.iter().position(|id| *id == DAMAGE_EVENT).unwrap();
    assert_eq!(read_var_int(&seen[blow].1).unwrap().unwrap().0, FALL);

    let path = travelled(&seen);
    assert_eq!(path[0], [8.5, -52.0, 8.5]);
    assert_eq!(*path.last().unwrap(), [8.5, -60.0, 8.5]);
    assert!(path.len() > 4, "{path:?}");
    assert!(path.windows(2).all(|pair| pair[1][1] <= pair[0][1]));
    world.close().await;
}

#[tokio::test]
async fn deux_creatures_superposees_s_ecartent_sous_les_yeux_des_joueurs() {
    let world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    let spawn = |x: f64| {
        let pos = [x, -50.0, 9.5];
        world.players.spawn_creature("minecraft:cow", pos).unwrap()
    };
    let (left, right) = (spawn(8.4), spawn(8.6));
    let passes = |limit: f64, side: f64| {
        move |found: &[Packet]| {
            let last = travelled(found).last().copied();
            last.is_some_and(|pos| (pos[0] - limit) * side > 0.0)
        }
    };
    let gone = [
        alice.follow(left, passes(8.2, -1.0)).await,
        bob.follow(right, passes(8.8, 1.0)).await,
    ];
    for found in gone {
        assert!(found.iter().any(|(id, _)| *id == SET_ENTITY_MOTION));
        let path = travelled(&found);
        assert!(path.iter().all(|pos| pos[1] > -60.0 && pos[2] == 9.5));
    }
    world.close().await;
}

#[tokio::test]
async fn une_vache_rejoint_le_joueur_qui_tient_du_ble() {
    const NEAR: f64 = 3.0;
    let world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    let stops = [[8.5, -60.0, 8.5], [8.5, -60.0, 1.5]];
    alice.hold("minecraft:wheat", &ItemComponents::EMPTY).await;
    let start = [16.5, -60.0, 8.5];
    let cow = world.players.spawn_creature("minecraft:cow", start);
    let mut seen: Vec<Packet> = Vec::new();
    for stop in stops {
        alice.walk_to(stop).await;
        let before = seen.clone();
        let joined = |found: &[Packet]| {
            let path = travelled(&[&before, found].concat());
            let gap = |pos: &[f64; 3]| (pos[0] - stop[0]).hypot(pos[2] - stop[2]);
            path.last().is_some_and(|pos| gap(pos) < NEAR)
        };
        seen.extend(alice.follow(cow.unwrap(), joined).await);
    }
    let path = travelled(&seen);
    assert_eq!(path[0], start);
    let longest = path
        .windows(2)
        .map(|pair| (pair[1][0] - pair[0][0]).hypot(pair[1][2] - pair[0][2]))
        .fold(0.0, f64::max);
    assert!(longest < 1.0, "{path:?}");
    assert!(path.len() > 20, "{path:?}");
    world.close().await;
}

fn about(id: i32, entity: i32) -> impl Fn(&Packet) -> Option<Vec<u8>> {
    move |(found, body)| {
        let (shown, used) = read_var_int(body).ok().filter(|_| *found == id)??;
        (shown == entity).then(|| body[used..].to_vec())
    }
}

fn slot_shows(slot: u16, stack: ItemStack) -> impl Fn(&Packet) -> bool {
    let mut wanted = slot.to_be_bytes().to_vec();
    write_item_stack(&stack, &mut wanted);
    move |(id, body)| *id == CONTAINER_SET_SLOT && body.ends_with(&wanted)
}

fn plays(packet: i32, name: &str) -> impl Fn(&Packet) -> bool {
    let event = static_registry_id(SOUND_EVENT_REGISTRY, name).unwrap() + 1;
    move |(id, body)| *id == packet && read_var_int(body).unwrap().unwrap().0 == event
}

fn kind_of(body: &[u8]) -> (i32, i32) {
    let (entity, used) = read_var_int(body).unwrap().unwrap();
    let (kind, _) = read_var_int(&body[used + 16..]).unwrap().unwrap();
    (entity, kind)
}

fn young_cow(packets: &[Packet], parents: [i32; 2]) -> Option<i32> {
    let cow = static_registry_id(ENTITY_TYPE_REGISTRY, "minecraft:cow").unwrap();
    let born = packets.iter().filter(|(id, _)| *id == ADD_ENTITY);
    let mut born = born.filter_map(|(_, body)| {
        let (entity, kind) = kind_of(body);
        (kind == cow && !parents.contains(&entity)).then_some(entity)
    });
    let born = born.next()?;
    let looks = packets.iter().filter_map(about(SET_ENTITY_DATA, born));
    looks
        .into_iter()
        .any(|data| data.windows(3).any(|part| part == YOUNG))
        .then_some(born)
}

#[tokio::test]
async fn un_joueur_nourrit_deux_vaches_les_trait_et_tond_un_mouton() {
    let world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    let stand = [8.5, -60.0, 8.5];
    for client in [&mut alice, &mut bob] {
        client.walk_to(stand).await;
    }
    for item in ["wheat 3", "bucket", "shears"] {
        alice.give(item).await;
    }
    let spawn = |name: &str, x: f64, z: f64| {
        let pos = [x, -60.0, z];
        world.players.spawn_creature(name, pos).unwrap()
    };
    let cows = [
        spawn("minecraft:cow", 7.5, 10.5),
        spawn("minecraft:cow", 9.5, 10.5),
    ];
    let sheep = spawn("minecraft:sheep", 8.5, 6.5);
    let distant = spawn("minecraft:sheep", 8.5, 24.5);
    let shown = |found: &[Packet]| {
        let mut every = cows.iter().chain([&sheep, &distant]);
        every.all(|id| found.iter().any(|it| about(ADD_ENTITY, *id)(it).is_some()))
    };
    for client in [&mut alice, &mut bob] {
        client.gather("les quatre animaux", shown).await;
    }
    let item = |name: &str| item_id_of_name(&format!("minecraft:{name}")).unwrap();

    let loved = |entity: i32| {
        let event = [&entity.to_be_bytes()[..], &[LOVE_HEARTS]].concat();
        (ENTITY_EVENT, event)
    };
    bob.play_in("spectator").await;
    bob.give("wheat").await;
    bob.click(cows[0], false).await;
    bob.give("wheat").await;
    alice.click(distant, false).await;
    for (cow, left) in cows.into_iter().zip([2, 1]) {
        alice.click(cow, false).await;
        let paid = slot_shows(36, ItemStack::new(item("wheat"), left));
        let found = alice
            .gather("le blé mangé", |found| found.iter().any(&paid))
            .await;
        assert!(found.contains(&loved(cow)) && !found.contains(&loved(distant)));
        let waved = found.iter().any(|(id, _)| *id == SWING_ANIMATION);
        assert!(waved || left == 1);
    }
    let born = |found: &[Packet]| young_cow(found, cows).is_some();
    alice.gather("le petit", born).await;
    bob.gather("le petit chez le voisin", born).await;

    alice.select(1).await;
    alice.click(cows[0], false).await;
    let filled = slot_shows(37, ItemStack::new(item("milk_bucket"), 1));
    let found = alice
        .gather("le lait", |found| found.iter().any(&filled))
        .await;
    let milked = plays(SOUND, "minecraft:entity.cow.milk");
    assert!(!found.iter().any(&milked));
    assert!(!found.iter().any(|(id, _)| *id == SWING_ANIMATION));
    let waved = |found: &[Packet]| {
        let last = found.last();
        last.is_some_and(|(id, _)| *id == SWING_ANIMATION) && found.iter().any(&milked)
    };
    bob.gather("la traite entendue puis le bras levé", waved)
        .await;

    alice.select(2).await;
    alice.click(sheep, false).await;
    let worn = ItemComponents::EMPTY.with_damage(1);
    let worn = ItemStack::with_components(item("shears"), 1, worn);
    let used = slot_shows(38, worn);
    let bare = |found: &[Packet]| {
        let looks = found.iter().filter_map(about(SET_ENTITY_DATA, sheep));
        looks
            .into_iter()
            .any(|data| data.windows(3).any(|part| part == SHORN))
    };
    let shorn = |found: &[Packet]| bare(found) && found.iter().any(&used);
    let found = alice.gather("la tonte", shorn).await;
    let clipped = plays(SOUND_ENTITY, "minecraft:entity.sheep.shear");
    assert!(found.iter().any(&clipped));
    let broken = |(id, body): &Packet| *id == ENTITY_EVENT && body[4..] == [MAIN_HAND_BROKEN];
    assert!(!found.iter().any(broken));
    let wool = static_registry_id(ENTITY_TYPE_REGISTRY, "minecraft:item").unwrap();
    let fallen = |found: &[Packet]| {
        let mut arrived = found.iter().filter(|(id, _)| *id == ADD_ENTITY);
        arrived.any(|(_, body)| kind_of(body).1 == wool)
    };
    let dropped = |more: &[Packet]| fallen(&found) || fallen(more);
    alice.gather("la laine", dropped).await;
    bob.gather("la tonte chez le voisin", |found| {
        bare(found) && found.iter().any(&clipped)
    })
    .await;

    alice.click(sheep, true).await;
    let lowered = |(id, body): &Packet| {
        *id == SET_ENTITY_DATA && body.windows(3).any(|part| part == CROUCHED)
    };
    bob.gather("Alice accroupie", |found| found.iter().any(lowered))
        .await;

    let woolly = spawn("minecraft:sheep", 6.5, 7.5);
    let spent = ItemComponents::EMPTY.with_damage(LAST_POINT);
    alice.hold("minecraft:shears", &spent).await;
    alice.play_in("survival").await;
    alice.select(0).await;
    alice.click(woolly, false).await;
    for client in [&mut alice, &mut bob] {
        client
            .gather("les cisailles cassées", |found| found.iter().any(broken))
            .await;
    }
    world.close().await;
}

#[tokio::test]
async fn un_joueur_tue_une_vache_a_l_epee_et_ramasse_ce_qu_elle_laisse() {
    const PANICKED: f64 = 0.45;
    let mut world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    let mut spot = [8.5, -60.0, 8.5];
    bob.walk_to([12.5, -60.0, 4.5]).await;
    alice.walk_to(spot).await;
    alice.fight_with("minecraft:diamond_sword").await;
    let mut seen = Vec::new();
    alice.linger(&mut seen, RECHARGED).await;
    let start = [8.5, -60.0, 10.5];
    let cow = world.players.spawn_creature("minecraft:cow", start);
    let cow = cow.unwrap();
    alice
        .watch(&mut seen, |seen| stands(&followed(seen, cow)))
        .await;
    alice.attack(cow).await;

    let wounded = |found: &[Packet]| shows_health(found, 3.0);
    let witnessed = bob.follow(cow, wounded).await;
    drop(bob);
    let hasty = |seen: &[Packet]| {
        let path = travelled(&followed(seen, cow));
        let grounded = |pair: &&[[f64; 3]]| pair.iter().all(|pos| pos[1] == start[1]);
        let steps = path.windows(2).filter(grounded);
        let steps = steps.map(|pair| (pair[1][0] - pair[0][0]).hypot(pair[1][2] - pair[0][2]));
        steps.filter(|step| *step > PANICKED).count()
    };
    alice.watch(&mut seen, |seen| hasty(seen) >= 3).await;
    let found = followed(&seen, cow);
    assert!(wounded(&found));
    for shown in [&witnessed, &found] {
        let blow = shown.iter().find(|(id, _)| *id == DAMAGE_EVENT).unwrap();
        let author = alice.entity_id + 1;
        let [kind, cause, direct, place] = numbers(&blow.1);
        let wanted = [damage::PLAYER_ATTACK, author, author, 0];
        assert_eq!([kind, cause, direct, place], wanted);
        assert!(shown.iter().any(|(id, _)| *id == SET_ENTITY_MOTION));
    }
    let path = travelled(&found);
    let flight = path.iter().position(|pos| pos[1] > start[1]).unwrap();
    assert!(path[flight][2] > path[flight - 1][2] + 0.2, "{path:?}");

    for _ in 0..20 {
        if has_died(&seen, cow) {
            break;
        }
        alice.linger(&mut seen, RECHARGED).await;
        let prey = *travelled(&followed(&seen, cow)).last().unwrap();
        while (prey[0] - spot[0]).hypot(prey[2] - spot[2]) > 1.0 {
            for axis in [0, 2] {
                spot[axis] += (prey[axis] - spot[axis]).clamp(-3.0, 3.0);
            }
            alice.walk_to(spot).await;
        }
        alice.attack(cow).await;
        alice.linger(&mut seen, RECHARGED).await;
    }
    assert!(has_died(&seen, cow));
    let me = alice.entity_id;
    let complete = |seen: &[Packet]| gathered(seen, me).len() == 2 && points(seen) > 0;
    for _ in 0..20 {
        for heap in heaps(&seen) {
            alice.walk_to(heap).await;
            alice.linger(&mut seen, RECHARGED).await;
        }
        if complete(&seen) {
            break;
        }
    }
    let item = |name: &str| item_id_of_name(name).unwrap();
    let mut wanted = [(item("minecraft:leather"), 1), (item("minecraft:beef"), 2)];
    wanted.sort_unstable();
    assert_eq!(gathered(&seen, me), wanted);

    world.stop().await;
    let file = world.base.join("data/minecraft/random_sequences.dat");
    let mut saved = decode_nbt_gzip(&std::fs::read(file).unwrap()).unwrap();
    for name in ["data", "sequences", "minecraft:entities/cow"] {
        let Some(Tag::Compound(inner)) = saved.get(name) else {
            panic!("{name} absent des séquences sauvegardées");
        };
        saved = inner.clone();
    }
}

#[tokio::test]
async fn sans_combat_entre_joueurs_l_epee_balaie_encore_les_betes_voisines() {
    let world = TestWorld::ruled(false).await;
    let mut alice = Client::join(&world, "Alice").await;
    alice.walk_to([8.5, -60.0, 8.5]).await;
    alice.fight_with("minecraft:diamond_sword").await;
    let mut seen = Vec::new();
    alice.linger(&mut seen, RECHARGED).await;
    let spawn = |x: f64| {
        let pos = [x, -60.0, 10.0];
        world.players.spawn_creature("minecraft:cow", pos).unwrap()
    };
    let (struck, brushed) = (spawn(8.5), spawn(9.5));
    let shown = |seen: &[Packet]| !followed(seen, brushed).is_empty();
    alice.watch(&mut seen, shown).await;
    alice.attack(struck).await;
    let hurt = |seen: &[Packet]| {
        let wounds = [(struck, 3.0), (brushed, 9.0)];
        wounds
            .iter()
            .all(|&(cow, health)| shows_health(&followed(seen, cow), health))
    };
    alice.watch(&mut seen, hurt).await;
    world.close().await;
}

#[tokio::test]
async fn un_geste_accepte_vide_la_charge_du_coup_suivant() {
    const FULL: f32 = 10.0;
    let world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    alice.walk_to([8.5, -60.0, 8.5]).await;
    alice.fight_with("minecraft:wheat").await;
    let mut seen = Vec::new();
    let spawn = |x: f64| {
        let pos = [x, -60.0, 10.5];
        world.players.spawn_creature("minecraft:cow", pos).unwrap()
    };
    let (ignored, fed) = (spawn(7.0), spawn(10.0));
    alice.linger(&mut seen, RECHARGED).await;
    alice.attack(ignored).await;
    let hurt = |seen: &[Packet]| shows_health(&followed(seen, ignored), FULL - 1.0);
    alice.watch(&mut seen, hurt).await;
    alice.linger(&mut seen, RECHARGED).await;
    let feed = packet(INTERACT, |body| {
        write_var_int(fed, body);
        body.extend([0; 3]);
    });
    let strike = packet(ATTACK, |body| write_var_int(fed, body));
    let burst = [feed, strike].map(|body| encode_compressed_frame(&body, THRESHOLD));
    alice.stream.write_all(&burst.concat()).await.unwrap();
    let health = |seen: &[Packet]| last_health(&followed(seen, fed));
    let hurt = |seen: &[Packet]| health(seen).is_some_and(|health| health < FULL);
    alice.watch(&mut seen, hurt).await;
    let left = health(&seen).unwrap();
    assert!(left > FULL - 1.0, "{left}");
    world.close().await;
}

#[tokio::test]
async fn la_lance_traverse_deux_betes() {
    let world = TestWorld::ruled(false).await;
    let mut alice = Client::join(&world, "Alice").await;
    alice.walk_to([8.5, -60.0, 8.5]).await;
    alice.fight_with("minecraft:iron_spear").await;
    let mut seen = Vec::new();
    alice.linger(&mut seen, RECHARGED).await;
    let spawn = |name: &str, z: f64| {
        let pos = [8.5, -58.8, z];
        world.players.spawn_creature(name, pos).unwrap()
    };
    let (near, far) = (spawn("minecraft:cow", 11.0), spawn("minecraft:pig", 12.2));
    let shown = |seen: &[Packet]| !followed(seen, far).is_empty();
    alice.watch(&mut seen, shown).await;
    alice.stab().await;
    let hurt = |seen: &[Packet]| {
        let blows = |id| followed(seen, id).iter().any(|(id, _)| *id == DAMAGE_EVENT);
        blows(near) && blows(far)
    };
    alice.watch(&mut seen, hurt).await;
    world.close().await;
}
