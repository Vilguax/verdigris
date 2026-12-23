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

use verdigris_protocol::survival::packet_ids::clientbound::{ENTITY_EVENT, SOUND, SOUND_ENTITY};
use verdigris_protocol::{
    ENTITY_TYPE_REGISTRY, FlatGenerator, GameMode, ItemComponents, ItemStack, SOUND_EVENT_REGISTRY,
    World, decode_compressed_frame, decode_frame, encode_compressed_frame, encode_frame,
    item_id_of_name, read_var_int, static_registry_id, write_item_stack, write_string, write_u16,
    write_var_int,
};
use verdigris_server::{
    ChunkStore, KeepAliveConfig, PlayerRegistry, PlayerStore, flush_dirty, run_with_registry,
};

use arrival::whole_view;

const THRESHOLD: usize = 256;
const PATIENCE: Duration = Duration::from_secs(60);

const ADD_ENTITY: i32 = 0x01;
const DAMAGE_EVENT: i32 = 0x19;
const ENTITY_POSITION_SYNC: i32 = 0x23;
const LOGIN: i32 = 0x32;
const MOVE_ENTITY_POS: i32 = 0x36;
const MOVE_ENTITY_POS_ROT: i32 = 0x37;
const SET_ENTITY_DATA: i32 = 0x65;
const SET_ENTITY_MOTION: i32 = 0x67;
const SYSTEM_CHAT: i32 = 0x7C;
const TAB_LIST: i32 = 0x7D;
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

const CHAT_COMMAND: i32 = 0x07;
const INTERACT: i32 = 0x1A;
const MOVE_PLAYER_POS: i32 = 0x1E;
const PLAYER_LOADED: i32 = 0x2C;
const SET_CARRIED_ITEM: i32 = 0x36;
const SET_CREATIVE_MODE_SLOT: i32 = 0x39;
const FIRST_HOTBAR_SLOT: u16 = 36;

const PIG: i32 = 101;
const LOVE_HEARTS: u8 = 18;
const YOUNG: [u8; 3] = [16, 8, 1];
const SHORN: [u8; 3] = [18, 0, 16];
const CROUCHED: [u8; 3] = [0, 0, 2];
const FALL: i32 = 10;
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
}

impl Client {
    async fn join(world: &TestWorld, name: &str) -> Client {
        let mut client = Client {
            stream: TcpStream::connect(world.addr).await.unwrap(),
            buf: Vec::new(),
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
        client.until(LOGIN).await;
        client.until(TAB_LIST).await;
        whole_view(&mut client.stream, &mut client.buf, THRESHOLD).await;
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
        client.send(PLAYER_LOADED, |_| {}).await;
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
