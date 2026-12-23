#[path = "common/arrival.rs"]
mod arrival;
mod common;

use std::collections::{BTreeMap, HashSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Duration, timeout};

use verdigris_protocol::combat::packet_ids::clientbound::{HURT_ANIMATION, PLAYER_COMBAT_ENTER};
use verdigris_protocol::level_packets::SECTION_BLOCKS_UPDATE_ID;
use verdigris_protocol::nbtfile::{Tag, decode_nbt_gzip};
use verdigris_protocol::play::packet_ids::clientbound::{
    GAME_EVENT, LEVEL_CHUNK_WITH_LIGHT, REMOVE_ENTITIES, SET_EQUIPMENT, SET_TIME,
};
use verdigris_protocol::survival::packet_ids::clientbound::{
    ENTITY_EVENT, PLAYER_COMBAT_KILL, SET_HEALTH, SOUND, SOUND_ENTITY,
};
use verdigris_protocol::{
    BlockPos, ENTITY_TYPE_REGISTRY, FlatGenerator, GameMode, ItemComponents, ItemStack,
    SOUND_EVENT_REGISTRY, World, component_type_id, damage, decode_compressed_frame, decode_frame,
    default_state_of_name, encode_compressed_frame, encode_frame, item_id_of_name, network_data,
    read_var_int, read_velocity, static_registry_id, with_property, write_item_stack, write_string,
    write_u16, write_var_int,
};
use verdigris_server::{
    ChunkStore, KeepAliveConfig, PlayerRegistry, PlayerStore, Posture, flush_dirty,
    run_with_registry,
};

use arrival::whole_view;
use common::{NEAR, client_information};

#[path = "creatures/archery.rs"]
mod archery;

const THRESHOLD: usize = 256;
const PATIENCE: Duration = Duration::from_secs(60);

const RECHARGED: i64 = 30;
const TICK: Duration = Duration::from_millis(50);

const ADD_ENTITY: i32 = 0x01;
const DAMAGE_EVENT: i32 = 0x19;
const ENTITY_POSITION_SYNC: i32 = 0x23;
const EXPLODE: i32 = 0x24;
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
const CLIENT_TICK_END: i32 = 0x0D;
const CLIENT_INFORMATION: i32 = 0x0E;
const INTERACT: i32 = 0x1A;
const MOVE_PLAYER_POS: i32 = 0x1E;
const PLAYER_ACTION: i32 = 0x29;
const PLAYER_COMMAND: i32 = 0x2A;
const PLAYER_INPUT: i32 = 0x2B;
const PLAYER_LOADED: i32 = 0x2C;
const SET_CARRIED_ITEM: i32 = 0x36;
const STAB: u8 = 8;
const SET_CREATIVE_MODE_SLOT: i32 = 0x39;
const FIRST_HOTBAR_SLOT: u16 = 36;
const CHEST_SLOT: u16 = 6;
const OFFHAND_SLOT: u16 = 45;
const RELEASE: u8 = 6;
const SNEAK: u8 = 0x20;
const START_SPRINTING: u8 = 1;
const STOP_SPRINTING: u8 = 2;
const USE_ITEM_ON: i32 = 0x42;
const USE_ITEM: i32 = 0x43;
const TOP: i32 = 1;

const ITEM: i32 = 72;
const PIG: i32 = 101;
const LOVE_HEARTS: u8 = 18;
const YOUNG: [u8; 3] = [16, 8, 1];
const SHORN: [u8; 3] = [18, 0, 16];
const CROUCHED: [u8; 3] = [0, 0, 2];
const FALL: i32 = 10;
const DEATH: u8 = 3;
const FIERCE: [u8; 3] = [15, 0, 4];
const CLINGING: [u8; 3] = [16, 0, 1];
const SWELLING: [u8; 3] = [16, 1, 1];
const NIGHTLY: &str = "time set 18000";
const TIME_SET: &str = "commands.time.set";
const DIFFICULTY_SET: &str = "commands.difficulty.success";
const MODE_SET: &str = "commands.gamemode.success.self";
const GIVEN: &str = "commands.give.success";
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
        TestWorld::prepared(|_| {}, |players| players.with_pvp(pvp)).await
    }

    async fn prepared(
        build: impl FnOnce(&World),
        rule: impl FnOnce(PlayerRegistry) -> PlayerRegistry,
    ) -> TestWorld {
        let sequence = WORLDS.fetch_add(1, Ordering::Relaxed);
        let name = format!("verdigris-creatures-{}-{sequence}", std::process::id());
        let base = std::env::temp_dir().join(name);
        let store = ChunkStore::new(&base);
        let world = World::new(Box::new(FlatGenerator::new().unwrap()));
        build(&world);
        flush_dirty(&world, &store);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let players = PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 4)
            .with_gamemode(GameMode::Survival)
            .with_player_store(PlayerStore::new(&base));
        let players = Arc::new(rule(players));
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
    players: Arc<PlayerRegistry>,
    buf: Vec<u8>,
    entity_id: i32,
}

impl Client {
    async fn join(world: &TestWorld, name: &str) -> Client {
        let mut client = Client {
            stream: TcpStream::connect(world.addr).await.unwrap(),
            players: Arc::clone(&world.players),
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
        client
            .send(0x00, |body| body.extend(client_information(NEAR, 0, 1)))
            .await;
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
        self.order(&format!("gamemode {mode}"), MODE_SET).await;
    }

    async fn hold(&mut self, name: &str, components: &ItemComponents) {
        self.play_in("creative").await;
        self.wear(FIRST_HOTBAR_SLOT, name, components).await;
    }

    async fn wear(&mut self, slot: u16, name: &str, components: &ItemComponents) {
        let item = item_id_of_name(name).unwrap();
        self.send(SET_CREATIVE_MODE_SLOT, |body| {
            write_u16(slot, body);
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
        self.act(STAB).await;
    }

    async fn act(&mut self, action: u8) {
        self.send(PLAYER_ACTION, |body| {
            body.push(action);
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

    async fn linger(&mut self, seen: &mut Vec<Packet>, ticks: i64) {
        let over = self.players.time_snapshot().0 + ticks;
        while self.players.time_snapshot().0 < over {
            seen.extend(timeout(TICK, self.next()).await);
        }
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

    async fn stop_at(&mut self, spot: [f64; 3]) {
        self.walk_to(spot).await;
        for _ in 0..2 {
            self.send(CLIENT_TICK_END, |_| {}).await;
        }
    }

    async fn sprint(&mut self, action: u8) {
        let me = self.entity_id;
        self.send(PLAYER_COMMAND, |body| {
            write_var_int(me, body);
            body.extend([action, 0]);
        })
        .await;
    }

    fn posture(&self) -> Option<Posture> {
        self.players.with_watchers(|watchers| {
            let me = watchers.iter().find(|one| one.entity_id == self.entity_id);
            me.map(|one| one.posture)
        })
    }

    async fn takes(&mut self, wanted: Posture) {
        let mut seen = Vec::new();
        let change = async {
            while self.posture() != Some(wanted) {
                self.linger(&mut seen, 1).await;
            }
        };
        let changed = timeout(PATIENCE, change).await;
        changed.unwrap_or_else(|_| panic!("{:?} au lieu de {wanted:?}", self.posture()));
    }

    async fn command(&mut self, text: &str) {
        self.send(CHAT_COMMAND, |body| write_string(text, body))
            .await;
    }

    async fn order(&mut self, text: &str, answer: &str) {
        self.command(text).await;
        let search = async { while !mentions(&self.next().await, SYSTEM_CHAT, &[answer]) {} };
        let answered = timeout(PATIENCE, search).await;
        answered.unwrap_or_else(|_| panic!("{text} sans reponse"));
    }

    async fn look_far(&mut self) {
        self.send(CLIENT_INFORMATION, |body| {
            body.extend(client_information(FAR, 0, 1));
        })
        .await;
    }

    async fn observe(&mut self, sight: &mut Sight, done: impl Fn(&Sight) -> bool) {
        let gather = async {
            while !done(sight) {
                sight.note(&self.next().await);
            }
        };
        let finished = timeout(PATIENCE, gather).await.is_ok();
        let (seen, gone) = (sight.monsters.len(), sight.gone.len());
        let lands = sight.lands.len();
        assert!(
            finished,
            "{lands} chunks, {seen} monstres vus, {gone} partis"
        );
    }

    async fn give(&mut self, item: &str) {
        let text = format!("give @s minecraft:{item}");
        self.order(&text, GIVEN).await;
    }

    async fn use_on(&mut self, below: BlockPos) {
        self.send(USE_ITEM_ON, |body| {
            body.push(0);
            body.extend(below.to_long().to_be_bytes());
            write_var_int(TOP, body);
            for side in [0.5_f32, 1.0, 0.5] {
                body.extend(side.to_be_bytes());
            }
            body.extend([0, 0]);
            write_var_int(1, body);
        })
        .await;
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
            ADD_ENTITY => {
                let (_, used) = read_var_int(&body[16..]).unwrap().unwrap();
                path.push(place(&body[16 + used..]));
            }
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

fn mentions(packet: &Packet, id: i32, words: &[&str]) -> bool {
    let text = String::from_utf8_lossy(&packet.1);
    packet.0 == id && words.iter().all(|word| text.contains(word))
}

#[tokio::test]
async fn une_creature_qui_explose_tue_autour_d_elle_et_se_nomme() {
    let world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    bob.play_in("creative").await;
    alice.walk_to([8.5, -60.0, 6.5]).await;
    bob.walk_to([8.5, -60.0, 12.5]).await;
    let spawn = |name: &str, pos| world.players.spawn_creature(name, pos).unwrap();
    let cow = spawn("minecraft:cow", [10.5, -60.0, 8.5]);
    let source = spawn("minecraft:zombie", [8.5, -60.0, 8.5]);
    for client in [&mut alice, &mut bob] {
        client.follow(source, |found| !found.is_empty()).await;
    }
    assert!(world.players.detonate(source, true));

    let words = [
        "death.attack.explosion.player",
        "Alice",
        "entity.minecraft.zombie",
    ];
    let mut felt = Vec::new();
    let named = |packet: &Packet| mentions(packet, PLAYER_COMBAT_KILL, &words);
    let blown = |seen: &[Packet]| seen.iter().any(|(id, _)| *id == EXPLODE);
    let over = |seen: &[Packet]| seen.iter().any(named) && blown(seen);
    alice.watch(&mut felt, over).await;
    let mut seen = Vec::new();
    let told = |packet: &Packet| mentions(packet, SYSTEM_CHAT, &words);
    let over = |seen: &[Packet]| seen.iter().any(told) && blown(seen) && has_died(seen, cow);
    bob.watch(&mut seen, over).await;
    assert!(!has_died(&seen, bob.entity_id));
    assert!(!has_died(&seen, source), "la source part sans mourir");
    world.close().await;
}

fn removes(packet: &Packet, entity: i32) -> bool {
    packet.0 == REMOVE_ENTITIES && numbers::<2>(&packet.1) == [1, entity]
}

fn rank(seen: &[Packet], wanted: impl Fn(&Packet) -> bool) -> usize {
    seen.iter().position(wanted).expect("paquet attendu")
}

#[tokio::test]
async fn une_fleche_vole_frappe_tue_et_une_autre_se_ramasse() {
    const HIT_PLAYER: [u8; 5] = [6, 0, 0, 0, 0];
    const PLANTED: [u8; 4] = [10, 8, 1, 0xFF];
    let world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    alice.stop_at([8.5, -60.0, 12.5]).await;
    bob.stop_at([8.5, -60.0, 4.5]).await;
    for client in [&mut alice, &mut bob] {
        client.give("stone").await;
    }
    let (victim, archer) = (alice.entity_id, bob.entity_id);
    let loose = |shooter: Option<i32>, from, toward, power| {
        let arrow = world.players.loose_arrow(shooter, from, toward, power);
        arrow.unwrap()
    };
    let south = [0.0, 0.0, 1.0];

    let arrow = loose(Some(archer), [8.5, -58.48, 5.5], south, 1.5);
    let mut felt = Vec::new();
    let mut health = 17f32.to_be_bytes().to_vec();
    health.push(20);
    let hurt = |packet: &Packet| packet.0 == SET_HEALTH && packet.1.starts_with(&health);
    let thrown = |packet: &Packet| about(SET_ENTITY_MOTION, victim)(packet).is_some();
    let gone = |packet: &Packet| removes(packet, arrow);
    let over =
        |seen: &[Packet]| seen.iter().any(gone) && seen.iter().any(hurt) && seen.iter().any(thrown);
    alice.watch(&mut felt, over).await;
    let mut seen = Vec::new();
    let over = |seen: &[Packet]| seen.iter().any(gone) && seen.iter().any(thrown);
    bob.watch(&mut seen, over).await;
    let thud = plays(SOUND, "minecraft:entity.arrow.hit");
    for told in [&felt, &seen] {
        let found = followed(told, arrow);
        let (kind, _) = read_var_int(&found[0].1[16..]).unwrap().unwrap();
        assert_eq!(
            Some(kind),
            static_registry_id(ENTITY_TYPE_REGISTRY, "minecraft:arrow")
        );
        let mut owner = Vec::new();
        write_var_int(archer, &mut owner);
        assert!(found[0].1.ends_with(&owner), "son tireur");
        assert_eq!(place(&found[0].1[17..]), [8.5, -58.48, 5.5]);
        let blow = told.iter().find_map(about(DAMAGE_EVENT, victim)).unwrap();
        assert_eq!(numbers(&blow), [0, archer + 1, arrow + 1, 0]);
        let blow = rank(told, |packet| about(DAMAGE_EVENT, victim)(packet).is_some());
        assert!(blow < rank(told, &thud) && rank(told, &thud) < rank(told, gone));
    }
    let ding = |packet: &Packet| *packet == (GAME_EVENT, HIT_PLAYER.to_vec());
    assert!(rank(&seen, ding) < rank(&seen, &thud));
    assert!(!felt.iter().any(ding));
    let pushed = |told: &[Packet]| told.iter().find_map(about(SET_ENTITY_MOTION, victim));
    assert_eq!(pushed(&felt), pushed(&seen));

    let arrow = loose(Some(archer), [6.5, -59.0, 4.5], [0.0, -1.0, 0.0], 0.6);
    let still =
        |packet: &Packet| about(SET_ENTITY_DATA, arrow)(packet).is_some_and(|data| data == PLANTED);
    bob.watch(&mut seen, |seen| seen.iter().any(still)).await;
    bob.stop_at([6.5, -60.0, 4.5]).await;
    let taken =
        |packet: &Packet| packet.0 == TAKE_ITEM_ENTITY && numbers(&packet.1) == [arrow, archer, 1];
    let gone = |packet: &Packet| removes(packet, arrow);
    let over = |seen: &[Packet]| seen.iter().any(taken) && seen.iter().any(gone);
    alice.watch(&mut felt, over).await;
    assert!(felt.iter().any(still));
    let quiver = ItemStack::new(item_id_of_name("minecraft:arrow").unwrap(), 1);
    let stored = slot_shows(FIRST_HOTBAR_SLOT + 1, quiver);
    let over = |seen: &[Packet]| over(seen) && seen.iter().any(&stored);
    bob.watch(&mut seen, over).await;
    bob.give("stone").await;

    loose(Some(archer), [8.5, -59.0, 5.5], south, 20.0);
    let words = ["death.attack.arrow", "Alice", "Bob"];
    let killed = |packet: &Packet| mentions(packet, PLAYER_COMBAT_KILL, &words);
    alice.watch(&mut felt, |seen| seen.iter().any(killed)).await;
    let told = |packet: &Packet| mentions(packet, SYSTEM_CHAT, &words);
    bob.watch(&mut seen, |seen| seen.iter().any(told)).await;

    loose(None, [6.5, -59.0, 1.5], south, 20.0);
    let words = ["death.attack.arrow", "Bob", "entity.minecraft.arrow"];
    let killed = |packet: &Packet| mentions(packet, PLAYER_COMBAT_KILL, &words);
    bob.watch(&mut seen, |seen| seen.iter().any(killed)).await;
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

fn build(world: &World, cells: impl IntoIterator<Item = (i32, i32)>, height: i32) {
    let stone = default_state_of_name("minecraft:stone").unwrap() as u16;
    for (x, z) in cells {
        for y in -60..-60 + height {
            world.place_state(BlockPos { x, y, z }, stone, 0);
        }
    }
}

#[tokio::test]
async fn un_geste_accepte_vide_la_charge_du_coup_suivant() {
    const FULL: f32 = 10.0;
    let pens = |world: &World| {
        let around = [6, 10].map(|x| (x - 1..=x + 1).map(move |side| (x, side)));
        let sides = around.into_iter().flatten();
        let cells = sides.flat_map(|(x, side)| (9..=11).map(move |z| (x, side, z)));
        let walls = cells.filter(|&(x, side, z)| (side, z) != (x, 10));
        build(world, walls.map(|(_, side, z)| (side, z)), 2);
    };
    let world = TestWorld::prepared(pens, |players| players).await;
    let mut alice = Client::join(&world, "Alice").await;
    alice.walk_to([8.5, -60.0, 8.5]).await;
    alice.fight_with("minecraft:wheat").await;
    let mut seen = Vec::new();
    let spawn = |x: f64| {
        let pos = [x, -60.0, 10.5];
        world.players.spawn_creature("minecraft:cow", pos).unwrap()
    };
    let (ignored, fed) = (spawn(6.5), spawn(10.5));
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
    let lane = |world: &World| {
        let line = 10..=13;
        build(world, line.clone().map(|z| (8, z)), 1);
        let sides = [7, 9].into_iter();
        let sides = sides.flat_map(|x| line.clone().map(move |z| (x, z)));
        build(world, sides.chain([(8, 14)]), 3);
    };
    let world = TestWorld::prepared(lane, |players| players.with_pvp(false)).await;
    let mut alice = Client::join(&world, "Alice").await;
    alice.walk_to([8.5, -60.0, 8.5]).await;
    alice.fight_with("minecraft:iron_spear").await;
    let mut seen = Vec::new();
    alice.linger(&mut seen, RECHARGED).await;
    let spawn = |name: &str, z: f64| {
        let pos = [8.5, -59.0, z];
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

const FAR: i8 = 10;
const LAMP_GAP: i32 = 20;
const LAMP_REACH: i32 = 14;
const LAST_LAMP: i32 = 180;
const IN_SIGHT: f64 = 120.0;
const TOO_CLOSE: f64 = 24.0;

fn hang_lamps(world: &World) {
    let glowstone = default_state_of_name("minecraft:glowstone").unwrap() as u16;
    let line = || (-LAST_LAMP..=LAST_LAMP).step_by(LAMP_GAP as usize);
    for (x, z) in line().flat_map(|x| line().map(move |z| (x, z))) {
        world.place_state(BlockPos { x, y: -61, z }, glowstone, 0);
    }
}

fn steps_to_a_lamp([x, _, z]: [f64; 3]) -> i32 {
    let away = |side: f64| (side.floor() as i32).rem_euclid(LAMP_GAP);
    let [x, z] = [away(x), away(z)];
    x.min(LAMP_GAP - x) + z.min(LAMP_GAP - z)
}

fn distance(one: [f64; 3], other: [f64; 3]) -> f64 {
    let squares = one
        .iter()
        .zip(other)
        .map(|(one, other)| (one - other).powi(2));
    squares.sum::<f64>().sqrt()
}

struct Sight {
    pos: [f64; 3],
    kinds: [i32; 4],
    lands: HashSet<(i32, i32)>,
    monsters: BTreeMap<i32, [f64; 3]>,
    gone: HashSet<i32>,
    calm: usize,
}

impl Sight {
    fn from(pos: [f64; 3]) -> Sight {
        Sight {
            pos,
            kinds: [
                "minecraft:zombie",
                "minecraft:spider",
                "minecraft:creeper",
                "minecraft:skeleton",
            ]
            .map(|name| static_registry_id(ENTITY_TYPE_REGISTRY, name).unwrap()),
            lands: HashSet::new(),
            monsters: BTreeMap::new(),
            gone: HashSet::new(),
            calm: 0,
        }
    }

    fn note(&mut self, (id, body): &Packet) {
        match *id {
            LEVEL_CHUNK_WITH_LIGHT => {
                let side = |at: usize| i32::from_be_bytes(body[at..at + 4].try_into().unwrap());
                self.lands.insert((side(0), side(4)));
            }
            ADD_ENTITY => {
                let (entity, used) = read_var_int(body).unwrap().unwrap();
                let (kind, width) = read_var_int(&body[used + 16..]).unwrap().unwrap();
                if self.kinds.contains(&kind) {
                    let pos = place(&body[used + 16 + width..]);
                    self.monsters.entry(entity).or_insert(pos);
                    self.gone.remove(&entity);
                    self.calm = 0;
                }
            }
            REMOVE_ENTITIES => {
                let (count, mut read) = read_var_int(body).unwrap().unwrap();
                for _ in 0..count {
                    let (entity, used) = read_var_int(&body[read..]).unwrap().unwrap();
                    self.gone.insert(entity);
                    read += used;
                }
            }
            SET_TIME if self.monsters.keys().all(|id| self.gone.contains(id)) => self.calm += 1,
            _ => {}
        }
    }

    fn knows_the_land(&self) -> bool {
        let near = |x: i32, z: i32| {
            let middle = [x, z].map(|side| f64::from(side * 16 + 8));
            distance([middle[0], self.pos[1], middle[1]], self.pos) < IN_SIGHT
        };
        let mut around = (-10..=10).flat_map(|x| (-10..=10).map(move |z| (x, z)));
        around.all(|(x, z)| !near(x, z) || self.lands.contains(&(x, z)))
    }

    fn born_near(&self, others: &[[f64; 3]]) -> BTreeMap<i32, [f64; 3]> {
        let born = self.monsters.iter().map(|(id, pos)| (*id, *pos));
        born.filter(|(_, pos)| others.iter().all(|other| distance(*pos, *other) < IN_SIGHT))
            .collect()
    }
}

#[tokio::test]
async fn la_nuit_amene_des_monstres_dans_le_noir_et_la_paix_les_renvoie() {
    const HERE: [f64; 3] = [0.5, -60.0, 0.5];
    const THERE: [f64; 3] = [24.5, -60.0, 0.5];
    const ENOUGH: usize = 40;
    let world = TestWorld::prepared(hang_lamps, PlayerRegistry::with_natural_spawning).await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    let [mut hers, mut his] = [HERE, THERE].map(Sight::from);
    alice.look_far().await;
    bob.look_far().await;
    tokio::join!(
        alice.observe(&mut hers, Sight::knows_the_land),
        bob.observe(&mut his, Sight::knows_the_land),
    );
    for sight in [&hers, &his] {
        assert!(sight.monsters.is_empty(), "{:?}", sight.monsters);
    }

    for x in [8.5, 16.5, 24.5] {
        bob.walk_to([x, THERE[1], THERE[2]]).await;
    }
    bob.command("time set midnight").await;
    let crowded = |sight: &Sight| sight.born_near(&[sight.pos]).len() >= ENOUGH;
    tokio::join!(
        alice.observe(&mut hers, crowded),
        bob.observe(&mut his, crowded),
    );

    alice.command("difficulty peaceful").await;
    let calm = |sight: &Sight| sight.calm >= 3;
    tokio::join!(alice.observe(&mut hers, calm), bob.observe(&mut his, calm),);
    for sight in [&hers, &his] {
        for pos in sight.born_near(&[sight.pos]).into_values() {
            let away = [HERE, THERE].map(|player| distance(pos, player));
            assert!(away.iter().all(|away| *away > TOO_CLOSE), "{pos:?}");
            assert!(steps_to_a_lamp(pos) >= LAMP_REACH, "{pos:?}");
            assert_eq!(pos[1], HERE[1]);
        }
    }
    let shared = hers.born_near(&[HERE, THERE]);
    assert!(!shared.is_empty());
    assert_eq!(shared, his.born_near(&[HERE, THERE]));
    world.close().await;
}

fn gauges(seen: &[Packet]) -> Vec<f32> {
    let shown = seen.iter().filter(|(id, _)| *id == SET_HEALTH);
    shown
        .map(|(_, body)| f32::from_be_bytes(body[..4].try_into().unwrap()))
        .collect()
}

fn tells(seen: &[Packet], id: i32, words: &[&str]) -> bool {
    seen.iter().filter(|(found, _)| *found == id).any(|told| {
        let text = String::from_utf8_lossy(&told.1);
        words.iter().all(|word| text.contains(word))
    })
}

fn dig_a_pool_under_ceilings(world: &World) {
    let named = |name: &str| default_state_of_name(&format!("minecraft:{name}")).unwrap();
    let slab = with_property(named("oak_slab"), "type", "top").unwrap();
    let lay = |x: i32, y: i32, state: i32| {
        for (x, z) in (x - 1..=x + 1).flat_map(|x| (-1..=1).map(move |z| (x, z))) {
            world.place_state(BlockPos { x, y, z }, state as u16, 0);
        }
    };
    lay(4, -59, slab);
    lay(8, -59, named("stone"));
    for y in -63..=-61 {
        lay(12, y, named("water"));
    }
}

#[tokio::test]
async fn les_creatures_savent_un_joueur_accroupi_a_plat_ventre_ou_a_la_nage() {
    let world = TestWorld::prepared(dig_a_pool_under_ceilings, |players| players).await;
    let mut alice = Client::join(&world, "Alice").await;
    alice.walk_to([0.5, -60.0, 0.5]).await;
    for (flags, posture) in [(SNEAK, Posture::Crouching), (0, Posture::Standing)] {
        alice.send(PLAYER_INPUT, |body| body.push(flags)).await;
        alice.takes(posture).await;
    }
    for (x, posture) in [
        (4.5, Posture::Crouching),
        (8.5, Posture::Crawling),
        (0.5, Posture::Standing),
    ] {
        alice.walk_to([x, -60.0, 0.5]).await;
        alice.takes(posture).await;
    }
    alice.walk_to([12.5, -63.0, 0.5]).await;
    for (action, posture) in [
        (START_SPRINTING, Posture::Crawling),
        (STOP_SPRINTING, Posture::Standing),
    ] {
        alice.sprint(action).await;
        alice.takes(posture).await;
    }
    world.close().await;
}

#[tokio::test]
async fn un_zombie_poursuit_le_joueur_en_survie_et_le_tue() {
    let world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    bob.play_in("creative").await;
    alice.order(NIGHTLY, TIME_SET).await;
    alice.walk_to([8.5, -60.0, 2.5]).await;
    bob.walk_to([5.5, -60.0, 8.5]).await;
    let home = [8.5, -60.0, 14.5];
    let zombie = world.players.spawn_creature("minecraft:zombie", home);
    let zombie = zombie.unwrap();

    let mut felt = Vec::new();
    let killed = |seen: &[Packet]| seen.iter().any(|(id, _)| *id == PLAYER_COMBAT_KILL);
    alice.watch(&mut felt, killed).await;
    let mut seen = Vec::new();
    let fallen = |seen: &[Packet]| has_died(seen, alice.entity_id);
    bob.watch(&mut seen, fallen).await;

    let blow = |body: &[u8]| {
        let [victim, kind, author, direct] = numbers(body);
        assert_eq!((kind, author), (damage::MOB_ATTACK, direct));
        (victim, author - 1)
    };
    let blows = |seen: &[Packet]| -> Vec<(i32, i32)> {
        let found = seen.iter().filter(|(id, _)| *id == DAMAGE_EVENT);
        found.map(|(_, body)| blow(body)).collect()
    };
    let struck = blows(&felt);
    assert!(struck.len() >= 7, "{struck:?}");
    assert!(struck.iter().all(|pair| *pair == (alice.entity_id, zombie)));
    assert_eq!(blows(&seen), struck, "le voisin en créatif est épargné");
    assert!(gauges(&seen).iter().all(|health| *health == 20.0));
    let first = gauges(&felt).into_iter().find(|health| *health < 20.0);
    assert_eq!(first, Some(17.0), "trois points en normal");
    let count = |wanted: i32| felt.iter().filter(|(id, _)| *id == wanted).count();
    assert_eq!(count(HURT_ANIMATION), struck.len());
    assert_eq!(count(PLAYER_COMBAT_ENTER), 1);

    let motions = felt
        .iter()
        .filter_map(about(SET_ENTITY_MOTION, alice.entity_id));
    let thrown = motions.map(|body| read_velocity(&body).unwrap().0).next();
    let [x, y, z] = thrown.expect("un recul");
    assert!(y > 0.3 && z < -0.3 && x.abs() < 0.2, "{x} {y} {z}");
    assert!(
        seen.iter()
            .any(plays(SOUND, "minecraft:entity.player.hurt"))
    );
    assert!(
        seen.iter()
            .any(plays(SOUND, "minecraft:entity.player.death"))
    );

    let looks = seen.iter().filter_map(about(SET_ENTITY_DATA, zombie));
    let raised = |data: Vec<u8>| data.windows(3).any(|part| part == FIERCE);
    assert!(looks.into_iter().any(raised), "les bras se lèvent");
    let swings = seen.iter().filter_map(about(SWING_ANIMATION, zombie));
    assert!(swings.count() >= struck.len());
    let path = travelled(&followed(&seen, zombie));
    assert_eq!(path[0], home);
    let last = *path.last().unwrap();
    assert!(distance(last, [8.5, -60.0, 2.5]) < 2.5, "{last:?}");

    let words = [
        "death.attack.mob",
        "Alice",
        "entity.minecraft.zombie",
        "minecraft:zombie",
    ];
    assert!(tells(&felt, PLAYER_COMBAT_KILL, &words));
    let told = |seen: &[Packet]| tells(seen, SYSTEM_CHAT, &words);
    alice.watch(&mut felt, told).await;
    bob.watch(&mut seen, told).await;
    world.close().await;
}

#[tokio::test]
async fn une_araignee_grimpe_le_mur_et_frappe_le_joueur_perche() {
    const PERCH: [f64; 3] = [8.5, -57.0, 2.5];
    let tower = |world: &World| {
        let block = (6..=10).flat_map(|x| (0..=4).map(move |z| (x, z)));
        build(world, block, 3);
        let sides = [3, 13].into_iter();
        let sides = sides.flat_map(|x| (4..=16).map(move |z| (x, z)));
        let ends = (3..=13).map(|x| (x, 16));
        let corners = [4, 5, 11, 12].map(|x| (x, 4));
        build(world, sides.chain(ends).chain(corners), 3);
    };
    let world = TestWorld::prepared(tower, |players| players).await;
    let mut alice = Client::join(&world, "Alice").await;
    alice.order(NIGHTLY, TIME_SET).await;
    alice.play_in("creative").await;
    alice.walk_to([8.5, -57.0, -3.5]).await;
    alice.walk_to(PERCH).await;
    alice.play_in("survival").await;
    let home = [8.5, -60.0, 12.5];
    let spider = world.players.spawn_creature("minecraft:spider", home);
    let spider = spider.unwrap();

    let mut seen = Vec::new();
    let her = alice.entity_id;
    let bitten = |seen: &[Packet]| {
        let felt = seen.iter().filter_map(about(DAMAGE_EVENT, her));
        felt.count() >= 3
    };
    alice.watch(&mut seen, bitten).await;
    let mut blows = seen.iter().filter_map(about(DAMAGE_EVENT, alice.entity_id));
    let me = spider + 1;
    assert!(blows.all(|body| numbers(&body) == [damage::MOB_ATTACK, me, me]));
    let first = gauges(&seen).into_iter().find(|health| *health < 20.0);
    assert_eq!(first, Some(18.0), "deux points en normal");

    let found = followed(&seen, spider);
    let shows = |part: [u8; 3]| {
        let looks = |(id, body): &Packet| {
            *id == SET_ENTITY_DATA && body.windows(3).any(|found| found == part)
        };
        found.iter().any(looks)
    };
    assert!(shows(CLINGING), "elle s'accroche au mur");
    assert!(shows(FIERCE));
    let path = travelled(&found);
    assert_eq!(path[0], home);
    let climbed = path
        .iter()
        .filter(|[_, y, z]| (-59.9..-57.1).contains(y) && *z > 5.0);
    assert!(climbed.count() >= 4, "{path:?}");
    let last = *path.last().unwrap();
    assert!(
        last[1] >= PERCH[1] - 0.1 && distance(last, PERCH) < 3.0,
        "{last:?}"
    );
    world.close().await;
}

fn emptied(seen: &[Packet]) -> Vec<[i32; 3]> {
    let mut found = Vec::new();
    for (_, body) in seen
        .iter()
        .filter(|(id, _)| *id == SECTION_BLOCKS_UPDATE_ID)
    {
        let section = i64::from_be_bytes(body[..8].try_into().unwrap());
        let [x, y, z] = [section >> 42, section << 44 >> 44, section << 22 >> 42];
        let corner = [x, y, z].map(|side| side as i32 * 16);
        let (count, mut at) = read_var_int(&body[8..]).unwrap().unwrap();
        at += 8;
        for _ in 0..count {
            let (change, used) = read_var_int(&body[at..]).unwrap().unwrap();
            at += used;
            if change >> 12 == 0 {
                let inside = [change >> 8, change & 15, change >> 4 & 15];
                found.push(std::array::from_fn(|axis| corner[axis] + inside[axis]));
            }
        }
    }
    found
}

#[tokio::test]
async fn un_creeper_approche_gonfle_et_fait_sauter_le_joueur_et_le_sol() {
    const HOME: [f64; 3] = [8.5, -60.0, 16.5];
    let world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    alice.order(NIGHTLY, TIME_SET).await;
    alice.order("difficulty hard", DIFFICULTY_SET).await;
    alice.play_in("creative").await;
    bob.play_in("creative").await;
    alice.stop_at([8.5, -60.0, 6.5]).await;
    bob.stop_at([2.5, -60.0, 14.5]).await;
    alice.play_in("survival").await;
    let creeper = world.players.spawn_creature("minecraft:creeper", HOME);
    let creeper = creeper.unwrap();

    let words = [
        "death.attack.explosion.player",
        "Alice",
        "entity.minecraft.creeper",
    ];
    let her = alice.entity_id;
    let blown = |seen: &[Packet]| seen.iter().any(|(id, _)| *id == EXPLODE);
    let mut felt = Vec::new();
    let over = |seen: &[Packet]| blown(seen) && tells(seen, PLAYER_COMBAT_KILL, &words);
    alice.watch(&mut felt, over).await;
    let mut seen = Vec::new();
    let over = |seen: &[Packet]| blown(seen) && tells(seen, SYSTEM_CHAT, &words);
    bob.watch(&mut seen, over).await;

    let blast = rank(&seen, |(id, _)| *id == EXPLODE);
    let center = place(&seen[blast].1);
    let primed = rank(&seen, plays(SOUND, "minecraft:entity.creeper.primed"));
    let gone = rank(&seen, |packet| removes(packet, creeper));
    assert!(primed < gone && gone < blast, "{primed} {gone} {blast}");
    assert!(!has_died(&seen, creeper), "il part sans mourir");
    let swells = |(_, body): &Packet| body.windows(3).any(|part| part == SWELLING);
    let looks = followed(&seen, creeper);
    let looks: Vec<&Packet> = looks
        .iter()
        .filter(|(id, _)| *id == SET_ENTITY_DATA)
        .collect();
    assert!(looks.iter().any(|look| swells(look)), "{looks:?}");
    let last = *travelled(&followed(&seen, creeper)).last().unwrap();
    assert!(distance(last, center) < 0.5, "{last:?} {center:?}");
    assert!(HOME[2] - center[2] > 5.0, "il s'est approché : {center:?}");

    let hurt = felt.iter().filter_map(about(DAMAGE_EVENT, her)).next();
    let source = creeper + 1;
    let wanted = [damage::PLAYER_EXPLOSION, source, source];
    assert_eq!(numbers(&hurt.unwrap()), wanted);
    assert!(gauges(&felt).contains(&0.0), "{:?}", gauges(&felt));
    assert!(gauges(&seen).iter().all(|health| *health == 20.0));
    let [x, _, z] = center.map(|side| side.floor() as i32);
    assert!(emptied(&seen).contains(&[x, -61, z]), "le sol est creusé");
    world.close().await;
}

#[tokio::test]
async fn un_squelette_garde_ses_distances_et_tue_le_joueur_a_l_arc() {
    const TARGET: [f64; 3] = [8.5, -60.0, 2.5];
    const HOME: [f64; 3] = [8.5, -60.0, 14.5];
    const TENSE: [u8; 3] = [8, 0, 1];
    const MORE: u8 = 0x80;
    let kind = |name: &str| static_registry_id(ENTITY_TYPE_REGISTRY, name).unwrap();
    let world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    bob.order("difficulty hard", DIFFICULTY_SET).await;
    bob.order(NIGHTLY, TIME_SET).await;
    alice.walk_to(TARGET).await;
    bob.walk_to([5.5, -60.0, 13.5]).await;
    let bare = ItemComponents::EMPTY;
    bob.hold("minecraft:skeleton_spawn_egg", &bare).await;
    let below = [8, -61, 14];
    let [x, y, z] = below;
    bob.use_on(BlockPos { x, y, z }).await;

    let mut felt = Vec::new();
    let killed = |seen: &[Packet]| seen.iter().any(|(id, _)| *id == PLAYER_COMBAT_KILL);
    alice.watch(&mut felt, killed).await;
    let mut seen = Vec::new();
    let fallen = |seen: &[Packet]| has_died(seen, alice.entity_id);
    bob.watch(&mut seen, fallen).await;

    let arrivals = |seen: &[Packet], wanted: i32| -> Vec<(i32, Vec<u8>)> {
        let added = seen.iter().filter(|(id, _)| *id == ADD_ENTITY);
        let kinds = added.map(|(_, body)| (kind_of(body), body.clone()));
        kinds
            .filter(|((_, kind), _)| *kind == wanted)
            .map(|((entity, _), body)| (entity, body))
            .collect()
    };
    let born = arrivals(&seen, kind("minecraft:skeleton"));
    let [(skeleton, _)] = born[..] else {
        panic!("un seul squelette attendu : {born:?}");
    };
    let mut bow = vec![1];
    write_var_int(item_id_of_name("minecraft:bow").unwrap(), &mut bow);
    let mut owner = Vec::new();
    write_var_int(skeleton, &mut owner);
    for told in [&felt, &seen] {
        let mut gear = told.iter().filter_map(about(SET_EQUIPMENT, skeleton));
        assert!(gear.any(|worn| worn[0] & !MORE == 0 && worn[1..].starts_with(&bow)));
        let shows = |[index, kind, bit]: [u8; 3]| {
            let mut looks = told.iter().filter_map(about(SET_ENTITY_DATA, skeleton));
            let lit = |part: &[u8]| part[..2] == [index, kind] && part[2] & bit != 0;
            looks.any(|data| data.windows(3).any(lit))
        };
        assert!(shows(TENSE), "l'arc se tend");
        assert!(shows(FIERCE), "gaucher ou non");
        let arrows = arrivals(told, kind("minecraft:arrow"));
        assert!(arrows.iter().all(|(_, body)| body.ends_with(&owner)));
        let twang = plays(SOUND, "minecraft:entity.skeleton.shoot");
        let twangs = told.iter().filter(|heard| twang(heard)).count();
        assert!(twangs >= 3 && twangs.abs_diff(arrows.len()) <= 1);
        let blows: Vec<[i32; 3]> = told
            .iter()
            .filter_map(about(DAMAGE_EVENT, alice.entity_id))
            .map(|body| numbers(&body))
            .collect();
        assert!(blows.len() >= 3, "{blows:?}");
        for [kind, author, direct] in blows {
            assert_eq!((kind, author), (damage::ARROW, skeleton + 1));
            assert!(arrows.iter().any(|(arrow, _)| arrow + 1 == direct));
        }
    }
    let gauge = gauges(&felt);
    assert!(gauge.iter().any(|health| (0.1..20.0).contains(health)));
    assert!(gauges(&seen).iter().all(|health| *health == 20.0));

    let path = travelled(&followed(&seen, skeleton));
    assert_eq!(path[0], HOME);
    let nearest = path.iter().map(|at| distance(*at, TARGET));
    let nearest = nearest.fold(f64::MAX, f64::min);
    assert!((5.0..12.0).contains(&nearest), "{nearest}");
    let aside = path.iter().map(|[x, _, _]| (x - HOME[0]).abs());
    assert!(aside.fold(0.0, f64::max) > 0.5, "{path:?}");

    let words = [
        "death.attack.arrow",
        "Alice",
        "entity.minecraft.skeleton",
        "minecraft:skeleton",
    ];
    assert!(tells(&felt, PLAYER_COMBAT_KILL, &words));
    let told = |seen: &[Packet]| tells(seen, SYSTEM_CHAT, &words);
    alice.watch(&mut felt, told).await;
    bob.watch(&mut seen, told).await;
    world.close().await;
}

fn spiked() -> ItemComponents {
    let registry = network_data().registry("minecraft:enchantment").unwrap();
    let thorns = registry.entry_id("minecraft:thorns").unwrap();
    let mut levels = Vec::new();
    for part in [1, thorns, 7] {
        write_var_int(part, &mut levels);
    }
    let ty = component_type_id("minecraft:enchantments").unwrap();
    ItemComponents::EMPTY.with(ty, levels).unwrap()
}

#[tokio::test]
async fn le_bouclier_arrete_le_zombie_puis_les_epines_le_piquent() {
    let world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    alice.order(NIGHTLY, TIME_SET).await;
    alice.play_in("creative").await;
    let chest = "minecraft:diamond_chestplate";
    alice.wear(CHEST_SLOT, chest, &spiked()).await;
    let bare = ItemComponents::EMPTY;
    alice.wear(OFFHAND_SLOT, "minecraft:shield", &bare).await;
    alice.play_in("survival").await;
    alice.walk_to([8.5, -60.0, 2.5]).await;
    let raise = |body: &mut Vec<u8>| body.extend([1, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
    alice.send(USE_ITEM, raise).await;
    let home = [8.5, -60.0, 9.5];
    let zombie = world.players.spawn_creature("minecraft:zombie", home);
    let zombie = zombie.unwrap();

    let mut seen = Vec::new();
    let block = plays(SOUND, "minecraft:item.shield.block");
    let stopped = |seen: &[Packet]| seen.iter().any(&block);
    alice.watch(&mut seen, stopped).await;
    assert!(gauges(&seen).iter().all(|health| *health == 20.0));
    let touched = |id: i32| move |packet: &Packet| about(DAMAGE_EVENT, id)(packet).is_some();
    assert!(
        !seen.iter().any(touched(zombie)),
        "rien ne pique au bouclier"
    );

    alice.act(RELEASE).await;
    let wound = |seen: &[Packet]| gauges(seen).into_iter().find(|health| *health < 20.0);
    let worn = |seen: &[Packet]| last_health(&followed(seen, zombie)).unwrap_or(20.0);
    let pricked = |seen: &[Packet]| wound(seen).is_some() && worn(seen) < 20.0;
    alice.watch(&mut seen, pricked).await;
    let left = wound(&seen).unwrap();
    assert!(
        (left - 17.816).abs() < 0.001,
        "plastron de diamant : {left}"
    );
    let mut wounds = seen.iter().filter_map(about(DAMAGE_EVENT, zombie));
    let [kind, author, direct] = numbers(&wounds.next().unwrap());
    let me = alice.entity_id + 1;
    assert_eq!([kind, author, direct], [damage::THORNS, me, me]);
    let health = worn(&seen);
    assert!((15.0..19.1).contains(&health), "piqué : {health}");
    world.close().await;
}
