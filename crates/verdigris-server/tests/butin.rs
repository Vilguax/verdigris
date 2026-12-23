#[path = "common/arrival.rs"]
mod arrival;
mod common;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant, sleep, timeout};

use verdigris_protocol::nbtfile::encode_network_nbt;
use verdigris_protocol::play::packet_ids::{clientbound, serverbound};
use verdigris_protocol::static_registries::{
    BLOCK_ENTITY_TYPE_REGISTRY, ENTITY_TYPE_REGISTRY, static_registry_id,
};
use verdigris_protocol::{
    BlockEntity, BlockPos, Component, GameMode, ItemComponents, PendingLoot, World,
    block_entity_type, build_compressed_packet, build_packet, decode_compressed_frame,
    decode_frame, default_state_of_name, item_id_of_name, read_var_int, system_chat_payload,
    write_f32, write_i64, write_string, write_u16, write_var_int,
};
use verdigris_server::{
    ChunkStore, KeepAliveConfig, LoadOutcome, PlayerRegistry, flush_dirty, run_with_registry,
};

use arrival::whole_view;
use common::{NEAR, client_information};

const ORACLE: &str = include_str!("../../../tests-data/oracle-coffres/coffres.json");
const THRESHOLD: usize = 256;
const PATIENCE: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_millis(50);
const CHEST_SLOTS: usize = 27;
const START: i32 = 0;
const ABORT: i32 = 1;
const PICKUP: i32 = 0;
const QUICK_MOVE: i32 = 1;
const OUTSIDE: i16 = -999;
const STALE: i32 = 30_000;

type Contents = Vec<(usize, i32, i32, bool)>;
type Totals = BTreeMap<i32, i32>;

static WORLDS: AtomicU64 = AtomicU64::new(0);

struct Sealed {
    pos: BlockPos,
    block: &'static str,
    table: &'static str,
    case: usize,
}

impl Sealed {
    fn case(&self) -> (i64, Contents) {
        let oracle: Value = serde_json::from_str(ORACLE).unwrap();
        let tables = oracle["tables"].as_array().unwrap();
        let index = tables.iter().position(|name| name == self.table).unwrap();
        let mut cases = oracle["cases"].as_array().unwrap().iter();
        let case = cases
            .by_ref()
            .filter(|case| case[0] == index)
            .nth(self.case)
            .unwrap();
        let slots = case[2].as_array().unwrap().iter().map(|slot| {
            let number = |at: usize| slot[at].as_i64().unwrap();
            let name = format!("minecraft:{}", slot[1].as_str().unwrap());
            (
                number(0) as usize,
                item_id_of_name(&name).unwrap(),
                number(2) as i32,
                !slot[3].is_null(),
            )
        });
        (case[1].as_i64().unwrap(), slots.collect())
    }

    fn entity(&self, state: i32) -> BlockEntity {
        let mut entity = BlockEntity::empty(block_entity_type(state).unwrap());
        let loot = PendingLoot {
            table: format!("minecraft:{}", self.table),
            seed: self.case().0,
        };
        assert!(entity.set_loot(loot));
        entity
    }
}

fn place(world: &World, pos: BlockPos, block: &str, entity: impl FnOnce(i32) -> BlockEntity) {
    let state = default_state_of_name(&format!("minecraft:{block}")).unwrap();
    world.set_state(pos.x, pos.y, pos.z, state as u16);
    let column = world.chunk(pos.x.div_euclid(16), pos.z.div_euclid(16));
    column.lock().unwrap().insert_block_entity(
        pos.x.rem_euclid(16) as u8,
        pos.y,
        pos.z.rem_euclid(16) as u8,
        entity(state),
    );
}

fn at(x: i32, z: i32) -> BlockPos {
    BlockPos { x, y: -60, z }
}

fn dungeon_chest(pos: BlockPos, case: usize) -> Sealed {
    Sealed {
        pos,
        block: "chest",
        table: "chests/simple_dungeon",
        case,
    }
}

struct Server {
    addr: SocketAddr,
    stop: oneshot::Sender<()>,
    handle: JoinHandle<()>,
    store: Arc<ChunkStore>,
    dir: PathBuf,
}

impl Server {
    async fn start(chests: &[Sealed], furnish: impl FnOnce(&World)) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "verdigris-butin-{}-{}",
            std::process::id(),
            WORLDS.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(ChunkStore::new(&dir));
        let world = World::flat().unwrap();
        for chest in chests {
            place(&world, chest.pos, chest.block, |state| chest.entity(state));
        }
        furnish(&world);
        assert!(flush_dirty(&world, &store) > 0);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let served = Arc::clone(&store);
        let players = PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 4)
            .with_gamemode(GameMode::Creative);
        let handle = tokio::spawn(async move {
            let _ = run_with_registry(
                listener,
                KeepAliveConfig::default(),
                served,
                Arc::new(players),
                async move {
                    let _ = stopped.await;
                },
            )
            .await;
        });
        Server {
            addr,
            stop,
            handle,
            store,
            dir,
        }
    }

    async fn stopped_with(self, pos: BlockPos) -> Option<BlockEntity> {
        self.stop.send(()).unwrap();
        self.handle.await.unwrap();
        let LoadOutcome::Loaded(column) = self
            .store
            .load_chunk(pos.x.div_euclid(16), pos.z.div_euclid(16))
        else {
            panic!("chunk illisible");
        };
        let _ = std::fs::remove_dir_all(self.dir);
        let (x, z) = (pos.x.rem_euclid(16) as u8, pos.z.rem_euclid(16) as u8);
        column.block_entity(x, pos.y, z).cloned()
    }
}

struct Client {
    stream: TcpStream,
    buf: Vec<u8>,
    compressed: bool,
    sequence: i32,
    window: i32,
    inventory: Contents,
    ground: BTreeMap<i32, (i32, i32)>,
    home: Option<Vec<u8>>,
}

fn take_var_int(cursor: &mut &[u8]) -> i32 {
    let (value, used) = read_var_int(cursor).unwrap().unwrap();
    *cursor = &cursor[used..];
    value
}

fn take_stack(cursor: &mut &[u8]) -> Option<(i32, i32, bool)> {
    let count = take_var_int(cursor);
    if count == 0 {
        return None;
    }
    let item = take_var_int(cursor);
    let components = ItemComponents::read(cursor).unwrap();
    Some((item, count, !components.is_empty()))
}

fn contents(body: &[u8]) -> (i32, Contents) {
    let mut cursor = body;
    let window = take_var_int(&mut cursor);
    take_var_int(&mut cursor);
    let slots = 0..take_var_int(&mut cursor) as usize;
    let filled = slots.filter_map(|slot| {
        let (item, count, components) = take_stack(&mut cursor)?;
        Some((slot, item, count, components))
    });
    (window, filled.collect())
}

fn chest_part(body: &[u8]) -> Contents {
    let (_, mut slots) = contents(body);
    slots.retain(|slot| slot.0 < CHEST_SLOTS);
    slots
}

fn add(totals: &mut Totals, item: i32, count: i32) {
    *totals.entry(item).or_default() += count;
}

impl Client {
    async fn join(addr: SocketAddr, name: &str) -> Self {
        let mut client = Client {
            stream: TcpStream::connect(addr).await.unwrap(),
            buf: Vec::new(),
            compressed: false,
            sequence: 0,
            window: 0,
            inventory: Vec::new(),
            ground: BTreeMap::new(),
            home: None,
        };
        let mut handshake = Vec::new();
        write_var_int(777, &mut handshake);
        write_string("127.0.0.1", &mut handshake);
        write_u16(25565, &mut handshake);
        write_var_int(2, &mut handshake);
        client.send(0x00, &handshake).await;
        let mut login = Vec::new();
        write_string(name, &mut login);
        login.extend_from_slice(&[0; 16]);
        client.send(0x00, &login).await;
        client.until(0x03).await;
        client.compressed = true;
        client.until(0x02).await;
        client.send(0x03, &[]).await;
        client.send(0x00, &client_information(NEAR, 0, 1)).await;
        client.until(0x0F).await;
        let mut packs = vec![1];
        for text in ["minecraft", "core", "26.3"] {
            write_string(text, &mut packs);
        }
        client.send(0x07, &packs).await;
        client.until(0x03).await;
        client.send(0x03, &[]).await;
        client.until(clientbound::TAB_LIST).await;
        whole_view(&mut client.stream, &mut client.buf, THRESHOLD).await;
        client
    }

    fn frame(&self, id: i32, payload: &[u8]) -> Vec<u8> {
        if self.compressed {
            build_compressed_packet(id, payload, THRESHOLD).unwrap()
        } else {
            build_packet(id, payload).unwrap()
        }
    }

    async fn send(&mut self, id: i32, payload: &[u8]) {
        let frame = self.frame(id, payload);
        self.stream.write_all(&frame).await.unwrap();
    }

    async fn next(&mut self) -> (i32, Vec<u8>) {
        let mut chunk = vec![0; 16 * 1024];
        loop {
            let frame = if self.compressed {
                decode_compressed_frame(&self.buf, THRESHOLD).unwrap()
            } else {
                decode_frame(&self.buf)
                    .unwrap()
                    .map(|(body, used)| (body.to_vec(), used))
            };
            if let Some((body, used)) = frame {
                self.buf.drain(..used);
                let (id, header) = read_var_int(&body).unwrap().unwrap();
                let body = body[header..].to_vec();
                if self.compressed {
                    self.remember(id, &body);
                    if id == 0x0B {
                        self.send(0x0B, &64f32.to_be_bytes()).await;
                    }
                }
                return (id, body);
            }
            let read = timeout(PATIENCE, self.stream.read(&mut chunk))
                .await
                .expect("serveur muet")
                .unwrap();
            assert!(read > 0, "connexion fermée par le serveur");
            self.buf.extend_from_slice(&chunk[..read]);
        }
    }

    fn remember(&mut self, id: i32, body: &[u8]) {
        let mut cursor = body;
        match id {
            clientbound::LEVEL_CHUNK_WITH_LIGHT if body.starts_with(&[0; 8]) => {
                self.home = Some(body.to_vec());
            }
            clientbound::OPEN_SCREEN => self.window = take_var_int(&mut cursor),
            clientbound::CONTAINER_SET_CONTENT => {
                let (window, slots) = contents(body);
                if window == 0 {
                    self.inventory = slots;
                }
            }
            clientbound::ADD_ENTITY => {
                let entity = take_var_int(&mut cursor);
                cursor = &cursor[16..];
                let item = static_registry_id(ENTITY_TYPE_REGISTRY, "minecraft:item");
                if Some(take_var_int(&mut cursor)) == item {
                    self.ground.insert(entity, (0, 0));
                }
            }
            clientbound::SET_ENTITY_DATA => {
                let entity = take_var_int(&mut cursor);
                if let Some(lying) = self.ground.get_mut(&entity) {
                    cursor = &cursor[2..];
                    let (item, count, _) = take_stack(&mut cursor).unwrap();
                    *lying = (item, count);
                }
            }
            clientbound::REMOVE_ENTITIES => {
                for _ in 0..take_var_int(&mut cursor) {
                    self.ground.remove(&take_var_int(&mut cursor));
                }
            }
            _ => {}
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
            .unwrap_or_else(|_| panic!("paquet {wanted:#04x} jamais reçu"))
    }

    async fn enter(&mut self, mode: &str) {
        let mut body = Vec::new();
        write_string(&format!("gamemode {mode}"), &mut body);
        self.send(serverbound::CHAT_COMMAND, &body).await;
        self.hear(b"commands.gamemode.success.self").await;
    }

    async fn hear(&mut self, wanted: &[u8]) -> Vec<u8> {
        loop {
            let body = self.until(clientbound::SYSTEM_CHAT).await;
            if body.windows(wanted.len()).any(|part| part == wanted) {
                return body;
            }
        }
    }

    fn use_on(&mut self, pos: BlockPos) -> Vec<u8> {
        self.sequence += 1;
        let mut body = vec![0];
        write_i64(pos.to_long(), &mut body);
        write_var_int(1, &mut body);
        for _ in 0..3 {
            write_f32(0.5, &mut body);
        }
        body.extend([0, 0]);
        write_var_int(self.sequence, &mut body);
        self.frame(serverbound::USE_ITEM_ON, &body)
    }

    fn click(&self, window: i32, state: i32, slot: i16, mode: i32) -> Vec<u8> {
        let mut body = Vec::new();
        write_var_int(window, &mut body);
        write_var_int(state, &mut body);
        write_u16(slot as u16, &mut body);
        body.push(0);
        write_var_int(mode, &mut body);
        body.extend([0, 0]);
        self.frame(serverbound::CONTAINER_CLICK, &body)
    }

    fn act(&mut self, action: i32, pos: BlockPos) -> Vec<u8> {
        self.sequence += 1;
        let mut body = Vec::new();
        write_var_int(action, &mut body);
        write_i64(pos.to_long(), &mut body);
        body.push(1);
        write_var_int(self.sequence, &mut body);
        self.frame(serverbound::PLAYER_ACTION, &body)
    }

    async fn write(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).await.unwrap();
    }

    async fn settle(&mut self) -> Vec<i32> {
        let marker = self.act(ABORT, at(0, 0));
        self.write(&marker).await;
        let mut wanted = Vec::new();
        write_var_int(self.sequence, &mut wanted);
        let mut seen = Vec::new();
        loop {
            let (id, body) = self.next().await;
            if id == clientbound::BLOCK_CHANGED_ACK && body == wanted {
                return seen;
            }
            seen.push(id);
        }
    }

    async fn open(&mut self, pos: BlockPos) -> Contents {
        let usage = self.use_on(pos);
        self.write(&usage).await;
        self.until(clientbound::OPEN_SCREEN).await;
        chest_part(&self.until(clientbound::CONTAINER_SET_CONTENT).await)
    }

    async fn close_window(&mut self) {
        let window = self.window as u8;
        self.send(serverbound::CONTAINER_CLOSE, &[window]).await;
    }

    async fn holdings(&mut self) -> Totals {
        let resync = self.click(0, STALE, OUTSIDE, PICKUP);
        self.write(&resync).await;
        while contents(&self.until(clientbound::CONTAINER_SET_CONTENT).await).0 != 0 {}
        self.settle().await;
        let mut totals = Totals::new();
        for &(_, item, count, _) in &self.inventory {
            add(&mut totals, item, count);
        }
        for &(item, count) in self.ground.values() {
            add(&mut totals, item, count);
        }
        totals
    }

    async fn holds_exactly(&mut self, expected: &Totals) {
        for _ in 0..2 {
            let deadline = Instant::now() + PATIENCE;
            loop {
                let held = self.holdings().await;
                if held == *expected {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "{held:?} au lieu de {expected:?}"
                );
                sleep(TICK).await;
            }
            sleep(TICK * 3).await;
        }
    }
}

#[tokio::test]
async fn a_generated_chest_opens_with_the_vanilla_loot_and_keeps_it() {
    let chest = dungeon_chest(at(2, 0), 3);
    let vanilla = chest.case().1;
    let server = Server::start(std::slice::from_ref(&chest), |_| {}).await;
    let mut alice = Client::join(server.addr, "Alice").await;
    assert_eq!(alice.open(chest.pos).await, vanilla);
    let mut bob = Client::join(server.addr, "Bob").await;
    assert_eq!(bob.open(chest.pos).await, vanilla);

    let saved = server.stopped_with(chest.pos).await.unwrap();
    assert_eq!(saved.loot(), None);
    let slots = saved.non_empty_slots().map(|(slot, _)| slot);
    let expected = vanilla.iter().map(|slot| slot.0);
    assert!(slots.eq(expected));
}

#[tokio::test]
async fn a_spectator_leaves_the_chest_sealed() {
    let chest = dungeon_chest(at(2, 0), 4);
    let (seed, vanilla) = chest.case();
    let server = Server::start(std::slice::from_ref(&chest), |_| {}).await;
    let mut alice = Client::join(server.addr, "Alice").await;
    alice.enter("spectator").await;
    let usage = alice.use_on(chest.pos);
    alice.write(&usage).await;
    let mut refusal = Component::translate("container.spectatorCantOpen");
    refusal.style.color = Some("red".to_owned());
    assert_eq!(
        alice.hear(b"container.spectatorCantOpen").await,
        system_chat_payload(&refusal, true)
    );
    assert!(!alice.settle().await.contains(&clientbound::OPEN_SCREEN));

    let untouched = server.stopped_with(chest.pos).await.unwrap();
    assert_eq!(untouched.loot().map(|loot| loot.seed), Some(seed));
    assert_eq!(untouched.non_empty_slots().count(), 0);

    let server = Server::start(std::slice::from_ref(&chest), |_| {}).await;
    let mut alice = Client::join(server.addr, "Alice").await;
    alice.enter("spectator").await;
    let usage = alice.use_on(chest.pos);
    alice.write(&usage).await;
    alice.hear(b"container.spectatorCantOpen").await;
    alice.enter("creative").await;
    assert_eq!(alice.open(chest.pos).await, vanilla);
    assert_eq!(alice.window, 2);
    server.stopped_with(chest.pos).await;
}

#[tokio::test]
async fn a_sealed_barrel_drops_its_loot_when_broken() {
    let barrel = Sealed {
        pos: at(4, 0),
        block: "barrel",
        table: "chests/shipwreck_supply",
        case: 5,
    };
    let mut expected = Totals::new();
    for (_, item, count, _) in barrel.case().1 {
        add(&mut expected, item, count);
    }
    let server = Server::start(std::slice::from_ref(&barrel), |_| {}).await;
    let mut alice = Client::join(server.addr, "Alice").await;
    let dig = alice.act(START, barrel.pos);
    alice.write(&dig).await;
    alice.holds_exactly(&expected).await;
    assert_eq!(server.stopped_with(barrel.pos).await, None);
}

#[tokio::test]
async fn a_spawner_reaches_the_client_with_its_creature() {
    let spider = static_registry_id(ENTITY_TYPE_REGISTRY, "minecraft:spider").unwrap();
    let kind = static_registry_id(BLOCK_ENTITY_TYPE_REGISTRY, "minecraft:mob_spawner").unwrap();
    let mut spawner = BlockEntity::empty(kind);
    assert!(spawner.set_creature(spider));
    let mut described = vec![0x35];
    described.extend((-60i16).to_be_bytes());
    write_var_int(kind, &mut described);
    encode_network_nbt(&spawner.update_tag().unwrap(), 0, &mut described).unwrap();

    let furnish = |world: &World| place(world, at(3, 5), "spawner", |_| spawner.clone());
    let server = Server::start(&[], furnish).await;
    let mut alice = Client::join(server.addr, "Alice").await;
    while alice.home.is_none() {
        alice.until(clientbound::LEVEL_CHUNK_WITH_LIGHT).await;
    }
    let chunk = alice.home.take().unwrap();
    assert!(chunk.windows(described.len()).any(|part| part == described));
    let saved = server.stopped_with(at(3, 5)).await.unwrap();
    assert_eq!(saved.creature(), Some(spider));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn opening_while_another_breaks_neither_duplicates_nor_loses_loot() {
    let around = [
        (4, 0),
        (-4, 0),
        (0, 4),
        (0, -4),
        (3, 3),
        (-3, 3),
        (3, -3),
        (-3, -3),
    ];
    let chests: Vec<Sealed> = around
        .iter()
        .enumerate()
        .map(|(case, &(x, z))| dungeon_chest(at(x, z), case))
        .collect();
    let server = Server::start(&chests, |_| {}).await;
    let mut alice = Client::join(server.addr, "Alice").await;
    let mut bob = Client::join(server.addr, "Bob").await;
    let mut expected = Totals::new();
    for (round, chest) in chests.iter().enumerate() {
        let vanilla = chest.case().1;
        for &(_, item, count, _) in &vanilla {
            add(&mut expected, item, count);
        }
        let mut moves = Vec::new();
        let window = if round % 2 == 0 {
            assert_eq!(alice.open(chest.pos).await, vanilla);
            alice.window
        } else {
            moves.extend(alice.use_on(chest.pos));
            alice.window + 1
        };
        for slot in vanilla.iter().take(6) {
            moves.extend(alice.click(window, 1, slot.0 as i16, QUICK_MOVE));
        }
        let dig = bob.act(START, chest.pos);
        tokio::join!(alice.write(&moves), bob.write(&dig));
        bob.settle().await;
        alice.settle().await;
        alice.close_window().await;
        alice.holds_exactly(&expected).await;
    }
    assert_eq!(server.stopped_with(chests[0].pos).await, None);
}
