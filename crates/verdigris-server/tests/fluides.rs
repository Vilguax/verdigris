mod common;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant, timeout_at};

use verdigris_protocol::collision::FluidKind;
use verdigris_protocol::level_packets::{
    ADD_TRANSIENT_BLOCK_ID, EXPLODE_ID, LEVEL_EVENT_ID, SECTION_BLOCKS_UPDATE_ID,
};
use verdigris_protocol::physics_tables::FluidState;
use verdigris_protocol::play::packet_ids::clientbound as play;
use verdigris_protocol::survival::packet_ids::clientbound as survival;
use verdigris_protocol::{
    AIR_STATE, BlockPos, ChunkLoader, GameMode, SOUND_EVENT_REGISTRY, World,
    decode_compressed_frame, decode_frame, default_state_of_name, encode_compressed_frame,
    encode_frame, read_var_int, static_registry_id, write_f32, write_f64, write_string, write_u16,
    write_var_int,
};
use verdigris_server::{
    ChunkStore, DiskLoader, KeepAliveConfig, PlayerRegistry, flush_dirty, run_with_registry,
};

use common::{NEAR, client_information};

const THRESHOLD: usize = 256;
const NEAR_CHUNKS: usize = 49;
const TAB_LIST: i32 = 0x7D;
const SYSTEM_CHAT: i32 = 0x7C;
const ENTITY_POSITION_SYNC: i32 = 0x23;
const MOVE_ENTITY_POS: i32 = 0x36;
const MOVE_ENTITY_POS_ROT: i32 = 0x37;
const ITEM_ENTITY_TYPE: u8 = 72;
const FALLING_BLOCK_TYPE: u8 = 52;
const FALLING_ANVIL: u8 = 11;
const EXPLOSION_DAMAGE: u8 = 35;
const TNT_TYPE: [u8; 2] = [0x88, 0x01];
const FIZZ: i32 = 1501;
const EXTINGUISHED: i32 = 1009;
const PATIENCE: Duration = Duration::from_secs(30);

static WORLDS: AtomicU32 = AtomicU32::new(0);

type Cell = (i32, i32, i32);

fn fresh_store() -> Arc<ChunkStore> {
    let index = WORLDS.fetch_add(1, Ordering::Relaxed);
    let dir = format!("verdigris-fluides-{}-{index}", std::process::id());
    Arc::new(ChunkStore::new(std::env::temp_dir().join(dir)))
}

fn state(name: &str) -> u16 {
    default_state_of_name(&format!("minecraft:{name}")).expect(name) as u16
}

fn liquid(kind: FluidKind, distance: i32, drop: i32) -> u16 {
    if distance == 0 {
        FluidState::source(kind).block_state()
    } else {
        FluidState::flowing(kind, (8 - distance * drop) as u8).block_state()
    }
}

fn prepared(blocks: &[(Cell, u16)]) -> Arc<ChunkStore> {
    let store = fresh_store();
    let world = World::flat().unwrap();
    for &((x, y, z), state) in blocks {
        world.set_state(x, y, z, state);
    }
    flush_dirty(&world, &store);
    store
}

struct Realm {
    addr: SocketAddr,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Realm {
    async fn open(store: &Arc<ChunkStore>, mode: GameMode) -> Realm {
        let players = PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 4)
            .with_gamemode(mode)
            .with_random_tick_speed(0);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let store = Arc::clone(store);
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
            let stopped = async {
                let _ = stopped.await;
            };
            let config = KeepAliveConfig::default();
            let _ = run_with_registry(listener, config, store, Arc::new(players), stopped).await;
        });
        Realm { addr, stop, task }
    }

    async fn close(self) {
        self.stop.send(()).unwrap();
        timeout_at(Instant::now() + PATIENCE, self.task)
            .await
            .expect("arrêt dans le délai")
            .unwrap();
    }
}

struct Frame {
    id: i32,
    body: Vec<u8>,
}

async fn read_frames(mut stream: OwnedReadHalf, frames: UnboundedSender<Frame>) {
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    while let Ok(count) = stream.read(&mut chunk).await {
        if count == 0 {
            return;
        }
        buf.extend_from_slice(&chunk[..count]);
        let mut start = 0;
        while let Some((body, used)) = decode_compressed_frame(&buf[start..], THRESHOLD).unwrap() {
            start += used;
            let (id, header) = read_var_int(&body).unwrap().unwrap();
            let body = body[header..].to_vec();
            if frames.send(Frame { id, body }).is_err() {
                return;
            }
        }
        buf.drain(..start);
    }
}

struct Item {
    pos: [f64; 3],
    gone: bool,
}

#[derive(Default)]
struct Sight {
    blocks: HashMap<Cell, Vec<u16>>,
    events: Vec<(i32, Cell)>,
    sounds: Vec<i32>,
    items: HashMap<i32, Item>,
    falling: HashMap<i32, u16>,
    removed: Vec<i32>,
    settled: Vec<(Cell, u16)>,
    blows: Vec<u8>,
    health: Vec<f32>,
    tnt: Vec<i32>,
    shocks: Vec<Shock>,
}

struct Shock {
    center: [f64; 3],
    push: Option<[f64; 3]>,
}

fn cell_of(packed: u64) -> Cell {
    let part = |shift: u32, bits: u32| (packed << (64 - shift - bits)) as i64 >> (64 - bits);
    (part(38, 26) as i32, part(0, 12) as i32, part(12, 26) as i32)
}

fn packed((x, y, z): Cell) -> u64 {
    (x as u64 & 0x3FF_FFFF) << 38 | (z as u64 & 0x3FF_FFFF) << 12 | (y as u64 & 0xFFF)
}

fn long(body: &[u8]) -> u64 {
    u64::from_be_bytes(body[..8].try_into().unwrap())
}

fn var_long(body: &[u8], at: &mut usize) -> u64 {
    let mut value = 0;
    for shift in (0..).step_by(7) {
        let byte = body[*at];
        *at += 1;
        value |= u64::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            break;
        }
    }
    value
}

impl Sight {
    fn watch(&mut self, frame: &Frame) {
        let body = &frame.body[..];
        let entity = || read_var_int(body).unwrap().unwrap();
        match frame.id {
            play::BLOCK_UPDATE => {
                let (state, _) = read_var_int(&body[8..]).unwrap().unwrap();
                self.change(cell_of(long(body)), state as u16);
            }
            SECTION_BLOCKS_UPDATE_ID => {
                let packed = long(body);
                let part = |shift: u32, bits: u32| {
                    ((packed << (64 - shift - bits)) as i64 >> (64 - bits)) as i32 * 16
                };
                let (x, y, z) = (part(42, 22), part(0, 20), part(20, 22));
                let (count, used) = read_var_int(&body[8..]).unwrap().unwrap();
                let mut at = 8 + used;
                for _ in 0..count {
                    let entry = var_long(body, &mut at);
                    let local = (entry & 0xFFF) as i32;
                    let cell = (x + (local >> 8), y + (local & 15), z + (local >> 4 & 15));
                    self.change(cell, (entry >> 12) as u16);
                }
            }
            LEVEL_EVENT_ID => {
                let kind = i32::from_be_bytes(body[..4].try_into().unwrap());
                self.events.push((kind, cell_of(long(&body[4..]))));
            }
            survival::SOUND => self.sounds.push(entity().0 - 1),
            play::ADD_ENTITY => {
                let (id, header) = entity();
                if body[header + 16] == ITEM_ENTITY_TYPE {
                    let pos = position(&body[header + 17..]);
                    self.items.insert(id, Item { pos, gone: false });
                }
                if body[header + 16..].starts_with(&TNT_TYPE) {
                    self.tnt.push(id);
                }
                if body[header + 16] == FALLING_BLOCK_TYPE {
                    let (state, _) = read_var_int(&body[header + 45..]).unwrap().unwrap();
                    self.falling.insert(id, state as u16);
                }
            }
            ADD_TRANSIENT_BLOCK_ID => {
                let (state, _) = read_var_int(&body[8..]).unwrap().unwrap();
                self.settled.push((cell_of(long(body)), state as u16));
            }
            EXPLODE_ID => self.shocks.push(Shock {
                center: position(body),
                push: (body[32] == 1).then(|| position(&body[33..])),
            }),
            survival::DAMAGE_EVENT => self.blows.push(body[entity().1]),
            survival::SET_HEALTH => {
                self.health
                    .push(f32::from_be_bytes(body[..4].try_into().unwrap()));
            }
            ENTITY_POSITION_SYNC => {
                let (id, header) = entity();
                if let Some(item) = self.items.get_mut(&id) {
                    item.pos = position(&body[header + 1..]);
                }
            }
            MOVE_ENTITY_POS | MOVE_ENTITY_POS_ROT => {
                let (id, header) = entity();
                if let Some(item) = self.items.get_mut(&id) {
                    for (axis, value) in item.pos.iter_mut().enumerate() {
                        let at = header + axis * 2;
                        let step = i16::from_be_bytes(body[at..at + 2].try_into().unwrap());
                        *value += f64::from(step) / 4096.0;
                    }
                }
            }
            play::REMOVE_ENTITIES => {
                let (count, mut at) = entity();
                for _ in 0..count {
                    let (id, used) = read_var_int(&body[at..]).unwrap().unwrap();
                    at += used;
                    self.removed.push(id);
                    if let Some(item) = self.items.get_mut(&id) {
                        item.gone = true;
                    }
                }
            }
            _ => {}
        }
    }

    fn change(&mut self, cell: Cell, state: u16) {
        self.blocks.entry(cell).or_default().push(state);
    }

    fn last(&self, cell: Cell) -> Option<u16> {
        self.blocks.get(&cell)?.last().copied()
    }
}

fn position(body: &[u8]) -> [f64; 3] {
    std::array::from_fn(|axis| f64::from_bits(long(&body[axis * 8..])))
}

struct Client {
    stream: OwnedWriteHalf,
    frames: UnboundedReceiver<Frame>,
    sight: Sight,
    deadline: Instant,
    chunks: usize,
}

impl Client {
    async fn join(addr: SocketAddr, name: &str) -> Client {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let mut hello = vec![0x00];
        write_var_int(777, &mut hello);
        write_string("127.0.0.1", &mut hello);
        write_u16(25565, &mut hello);
        write_var_int(2, &mut hello);
        stream.write_all(&encode_frame(&hello)).await.unwrap();
        let mut login = vec![0x00];
        write_string(name, &mut login);
        login.extend_from_slice(&[0u8; 16]);
        stream.write_all(&encode_frame(&login)).await.unwrap();
        let mut buf = Vec::new();
        while decode_frame(&buf).unwrap().is_none() {
            buf.push(stream.read_u8().await.unwrap());
        }
        let (reader, writer) = stream.into_split();
        let (tx, rx) = unbounded_channel();
        tokio::spawn(read_frames(reader, tx));
        let mut client = Client {
            stream: writer,
            frames: rx,
            sight: Sight::default(),
            deadline: Instant::now() + PATIENCE,
            chunks: 0,
        };
        client.wait_for(0x02).await;
        client.send(0x03, &[]).await;
        client.send(0x00, &client_information(NEAR, 0, 1)).await;
        client.wait_for(0x0F).await;
        let mut packs = vec![0x01];
        for text in ["minecraft", "core", "26.3"] {
            write_string(text, &mut packs);
        }
        client.send(0x07, &packs).await;
        client.wait_for(0x03).await;
        client.send(0x03, &[]).await;
        client.sight = Sight::default();
        client.wait_for(TAB_LIST).await;
        let mut accept = vec![0x01];
        for value in [0.5, -60.0, 0.5] {
            write_f64(value, &mut accept);
        }
        accept.extend_from_slice(&[0; 8]);
        client.send(0x00, &accept).await;
        client.send(0x2C, &[]).await;
        client.wait_for(survival::SET_EXPERIENCE).await;
        while client.chunks < NEAR_CHUNKS {
            client.next("terrain").await;
        }
        client
    }

    async fn send(&mut self, id: i32, body: &[u8]) {
        let mut packet = Vec::new();
        write_var_int(id, &mut packet);
        packet.extend_from_slice(body);
        let frame = encode_compressed_frame(&packet, THRESHOLD);
        self.stream.write_all(&frame).await.unwrap();
    }

    async fn next(&mut self, awaited: &str) -> i32 {
        let frame = timeout_at(self.deadline, self.frames.recv())
            .await
            .unwrap_or_else(|_| panic!("{awaited} : rien avant le délai"))
            .unwrap_or_else(|| panic!("{awaited} : connexion fermée"));
        self.sight.watch(&frame);
        if frame.id == 0x2E {
            self.chunks += 1;
        }
        if frame.id == 0x0B {
            self.send(0x0B, &64f32.to_be_bytes()).await;
        }
        frame.id
    }

    async fn wait_for(&mut self, id: i32) {
        while self.next(&format!("trame {id:#04x}")).await != id {}
    }

    async fn see(&mut self, awaited: &str, seen: impl Fn(&Sight) -> bool) {
        while !seen(&self.sight) {
            self.next(awaited).await;
        }
    }

    async fn give(&mut self, item: &str) {
        self.command(&format!("give @s {item}")).await;
        self.wait_for(SYSTEM_CHAT).await;
    }

    async fn command(&mut self, text: &str) {
        let mut body = Vec::new();
        write_string(text, &mut body);
        self.send(0x07, &body).await;
    }

    async fn use_item(&mut self, sequence: u8, yaw: f32, pitch: f32) {
        let mut body = vec![0, sequence];
        write_f32(yaw, &mut body);
        write_f32(pitch, &mut body);
        self.send(0x43, &body).await;
    }

    async fn use_item_on(&mut self, cell: Cell, face: u8, sequence: u8) {
        let mut body = vec![0];
        body.extend_from_slice(&packed(cell).to_be_bytes());
        body.push(face);
        for _ in 0..3 {
            write_f32(0.5, &mut body);
        }
        body.extend_from_slice(&[0, 0, sequence]);
        self.send(0x42, &body).await;
    }

    async fn player_action(&mut self, action: u8, cell: Cell, sequence: u8) {
        let mut body = vec![action];
        body.extend_from_slice(&packed(cell).to_be_bytes());
        body.extend_from_slice(&[1, sequence]);
        self.send(0x29, &body).await;
    }
}

fn diamond(center: Cell, radius: i32) -> Vec<(Cell, i32)> {
    let mut cells = Vec::new();
    for dx in -radius..=radius {
        for dz in -radius..=radius {
            let distance = dx.abs() + dz.abs();
            if distance <= radius {
                cells.push(((center.0 + dx, center.1, center.2 + dz), distance));
            }
        }
    }
    cells
}

#[tokio::test]
async fn la_coulee_reprend_apres_un_redemarrage() {
    const HEART: Cell = (8, -60, 8);
    let (x, y, z) = HEART;
    let lava = |distance| liquid(FluidKind::Lava, distance, 2);
    let store = fresh_store();
    let world = World::flat().unwrap();
    world.set_state(x, y, z, lava(0));
    let kind = FluidState::source(FluidKind::Lava).type_id();
    assert!(world.ticks().schedule_fluid(BlockPos { x, y, z }, kind, 20));
    flush_dirty(&world, &store);

    let realm = Realm::open(&store, GameMode::Creative).await;
    let mut alice = Client::join(realm.addr, "Alice").await;
    let near = (x + 1, y, z);
    alice
        .see("premier anneau", |sight| sight.last(near) == Some(lava(1)))
        .await;
    realm.close().await;
    let halfway = DiskLoader::new(Arc::clone(&store)).load(0, 0).unwrap();
    assert!(!halfway.ticks.fluids.is_empty());
    assert_eq!(halfway.state_at(x as usize + 3, 4, z as usize), AIR_STATE);

    let realm = Realm::open(&store, GameMode::Creative).await;
    let mut alice = Client::join(realm.addr, "Alice").await;
    let cells = diamond(HEART, 3);
    alice
        .see("dernier anneau", |sight| {
            let mut last = cells.iter().filter(|(_, distance)| *distance == 3);
            last.all(|&(cell, _)| sight.last(cell) == Some(lava(3)))
        })
        .await;
    assert_eq!(alice.sight.last(near), None);
    realm.close().await;
    let after = DiskLoader::new(store).load(0, 0).unwrap();
    for ((x, _, z), distance) in cells {
        let found = after.state_at(x as usize, 4, z as usize);
        assert_eq!(found, lava(distance), "{x} {z}");
    }
}

#[tokio::test]
async fn une_digue_rompue_laisse_passer_l_eau_sous_les_yeux_de_tous() {
    let water = |distance| liquid(FluidKind::Water, distance, 1);
    let stone = state("stone");
    let blocks = [
        ((4, -60, 0), water(0)),
        ((3, -60, 0), stone),
        ((5, -60, 0), stone),
        ((4, -60, -1), stone),
        ((4, -60, 1), stone),
    ];
    let realm = Realm::open(&prepared(&blocks), GameMode::Creative).await;
    let mut alice = Client::join(realm.addr, "Alice").await;
    let mut bob = Client::join(realm.addr, "Bob").await;
    alice.player_action(0, (3, -60, 0), 1).await;
    for client in [&mut alice, &mut bob] {
        client
            .see("eau à trois blocs", |sight| {
                sight.last((1, -60, 0)) == Some(water(3))
            })
            .await;
        let passage = &client.sight.blocks[&(3, -60, 0)];
        assert_eq!(passage.first(), Some(&AIR_STATE));
        assert_eq!(passage.last(), Some(&water(1)));
        assert_eq!(client.sight.last((2, -60, 0)), Some(water(2)));
        assert_eq!(client.sight.last((5, -60, 0)), None);
    }
    for sight in [alice.sight, bob.sight] {
        assert_eq!(sight.blocks[&(3, -60, 0)], [AIR_STATE, water(1)]);
    }
}

#[tokio::test]
async fn un_seau_d_eau_change_la_lave_en_obsidienne() {
    const POURED: Cell = (1, -60, 0);
    const LAVA: Cell = (2, -61, 0);
    let water = |distance| liquid(FluidKind::Water, distance, 1);
    let store = prepared(&[(LAVA, liquid(FluidKind::Lava, 0, 2))]);
    let realm = Realm::open(&store, GameMode::Creative).await;
    let mut alice = Client::join(realm.addr, "Alice").await;
    let mut bob = Client::join(realm.addr, "Bob").await;
    alice.give("minecraft:water_bucket").await;
    alice.use_item(1, -90.0, 58.3).await;
    for client in [&mut alice, &mut bob] {
        client
            .see("obsidienne", |sight| sight.last(LAVA).is_some())
            .await;
        client
            .see("grésillement", |sight| {
                sight.events.contains(&(FIZZ, LAVA))
            })
            .await;
        assert_eq!(client.sight.last(LAVA), Some(state("obsidian")));
        assert_eq!(client.sight.blocks[&POURED], [water(0)]);
        assert_eq!(client.sight.last((2, -60, 0)), Some(water(1)));
    }
    let poured = static_registry_id(SOUND_EVENT_REGISTRY, "minecraft:item.bucket.empty").unwrap();
    assert!(bob.sight.sounds.contains(&poured));
    assert!(!alice.sight.sounds.contains(&poured));
}

#[tokio::test]
async fn un_objet_suit_le_courant_puis_disparait_dans_la_lave() {
    let mut blocks = vec![((0, -60, 9), liquid(FluidKind::Lava, 0, 2))];
    for z in 1..=10 {
        blocks.extend([-1, 1].map(|x| ((x, -60, z), state("stone"))));
    }
    blocks.push(((0, -60, 10), state("stone")));
    blocks.extend((1..=8).map(|z| ((0, -60, z), liquid(FluidKind::Water, z - 1, 1))));
    let realm = Realm::open(&prepared(&blocks), GameMode::Survival).await;
    let mut alice = Client::join(realm.addr, "Alice").await;
    let mut bob = Client::join(realm.addr, "Bob").await;
    alice.give("minecraft:stone").await;
    alice.player_action(4, (0, 0, 0), 0).await;
    for client in [&mut alice, &mut bob] {
        client
            .see("objet jeté", |sight| !sight.items.is_empty())
            .await;
        client
            .see("objet emporté", |sight| {
                sight.items.values().any(|item| item.pos[2] > 5.0)
            })
            .await;
        client
            .see("objet détruit", |sight| {
                sight.items.values().all(|item| item.gone)
            })
            .await;
        let mut items = client.sight.items.values();
        let item = items.find(|item| item.pos[2] > 5.0).unwrap();
        assert!((5.0..10.0).contains(&item.pos[2]), "{:?}", item.pos);
        assert!((item.pos[0] - 0.5).abs() < 0.4, "{:?}", item.pos);
    }
}

#[tokio::test]
async fn un_feu_s_allume_s_eteint_et_brule_la_laine() {
    const HEARTH: Cell = (3, -61, 0);
    const FLAME: Cell = (3, -60, 0);
    let wool = [(4, -60, 0), (3, -60, 1), (3, -60, -1), (3, -59, 0)];
    let mut blocks = vec![(HEARTH, state("netherrack"))];
    blocks.extend(wool.map(|cell| (cell, state("white_wool"))));
    let realm = Realm::open(&prepared(&blocks), GameMode::Creative).await;
    let mut alice = Client::join(realm.addr, "Alice").await;
    let mut bob = Client::join(realm.addr, "Bob").await;
    alice.give("minecraft:flint_and_steel").await;
    alice.use_item_on(HEARTH, 1, 1).await;
    for client in [&mut alice, &mut bob] {
        client
            .see("feu allumé", |sight| {
                sight.last(FLAME) == Some(state("fire"))
            })
            .await;
    }
    let strike = static_registry_id(SOUND_EVENT_REGISTRY, "minecraft:item.flintandsteel.use");
    bob.see("briquet", |sight| sight.sounds.contains(&strike.unwrap()))
        .await;
    assert!(!alice.sight.sounds.contains(&strike.unwrap()));

    alice.player_action(0, FLAME, 2).await;
    for client in [&mut alice, &mut bob] {
        client
            .see("feu éteint", |sight| {
                sight.last(FLAME) == Some(AIR_STATE)
                    && sight.events.contains(&(EXTINGUISHED, FLAME))
            })
            .await;
    }

    alice.use_item_on(HEARTH, 1, 3).await;
    for client in [&mut alice, &mut bob] {
        client
            .see("laine brûlée", |sight| {
                wool.iter().any(|&cell| sight.last(cell).is_some())
            })
            .await;
    }
    realm.close().await;
}

#[tokio::test]
async fn le_sable_prive_d_appui_tombe_sous_les_yeux_de_tous() {
    const SUPPORT: Cell = (3, -57, 0);
    const TOP: Cell = (3, -56, 0);
    const FLOOR: Cell = (3, -60, 0);
    let sand = state("sand");
    let store = prepared(&[(SUPPORT, state("stone")), (TOP, sand)]);
    let realm = Realm::open(&store, GameMode::Creative).await;
    let mut alice = Client::join(realm.addr, "Alice").await;
    let mut bob = Client::join(realm.addr, "Bob").await;
    alice.player_action(0, SUPPORT, 1).await;
    for client in [&mut alice, &mut bob] {
        client
            .see("sable posé", |sight| !sight.settled.is_empty())
            .await;
        client
            .see("corps retiré", |sight| !sight.removed.is_empty())
            .await;
        let sight = &client.sight;
        assert_eq!(sight.settled, [(FLOOR, sand)]);
        assert_eq!(sight.last(TOP), Some(AIR_STATE));
        assert_eq!(sight.last(FLOOR), Some(sand));
        let fallen = sight.falling.iter().next().unwrap();
        assert_eq!((sight.falling.len(), *fallen.1), (1, sand));
        assert_eq!(sight.removed, [*fallen.0]);
        assert!(sight.items.is_empty());
    }
    realm.close().await;
    let after = DiskLoader::new(store).load(0, 0).unwrap();
    assert_eq!(after.state_at(3, 4, 0), sand);
    assert_eq!(after.state_at(3, 8, 0), AIR_STATE);
}

#[tokio::test]
async fn une_enclume_blesse_le_joueur_qu_elle_ecrase() {
    const SUPPORT: Cell = (3, -56, 0);
    const TOP: Cell = (3, -55, 0);
    const LANDED: i32 = 1031;
    let store = prepared(&[(SUPPORT, state("stone")), (TOP, state("anvil"))]);
    let realm = Realm::open(&store, GameMode::Survival).await;
    let mut alice = Client::join(realm.addr, "Alice").await;
    let mut bob = Client::join(realm.addr, "Bob").await;
    alice.command("gamemode creative").await;
    alice.wait_for(play::PLAYER_ABILITIES).await;
    bob.command("tp 3.5 -60 0.5").await;
    bob.wait_for(play::PLAYER_POSITION).await;
    alice.player_action(0, SUPPORT, 1).await;
    bob.see("coup d'enclume", |sight| sight.health.last() == Some(&12.0))
        .await;
    assert_eq!(bob.sight.blows, [FALLING_ANVIL]);
    alice
        .see("enclume posée", |sight| {
            sight.events.contains(&(LANDED, (3, -60, 0)))
        })
        .await;
    assert!(alice.sight.health.iter().all(|&health| health == 20.0));
    realm.close().await;
}

#[tokio::test]
async fn une_tnt_allumee_au_briquet_creuse_blesse_et_repousse() {
    const CHARGE: Cell = (4, -60, 0);
    const CHEST: Cell = (4, -60, 1);
    const HOP_REACH: f64 = 0.2035;
    let blocks = [(CHARGE, state("tnt")), (CHEST, state("chest"))];
    let store = prepared(&blocks);
    let realm = Realm::open(&store, GameMode::Survival).await;
    let mut alice = Client::join(realm.addr, "Alice").await;
    let mut bob = Client::join(realm.addr, "Bob").await;
    alice.command("gamemode creative").await;
    alice.wait_for(play::PLAYER_ABILITIES).await;
    bob.command("tp -1.5 -60 0.5").await;
    bob.wait_for(play::PLAYER_POSITION).await;
    alice.give("minecraft:flint_and_steel").await;
    alice.use_item_on(CHARGE, 1, 1).await;
    let hiss = static_registry_id(SOUND_EVENT_REGISTRY, "minecraft:entity.tnt.primed").unwrap();
    for client in [&mut alice, &mut bob] {
        client
            .see("mèche", |sight| {
                sight.sounds.contains(&hiss) && !sight.tnt.is_empty()
            })
            .await;
        assert_eq!(client.sight.last(CHARGE), Some(AIR_STATE));
        client
            .see("explosion", |sight| !sight.shocks.is_empty())
            .await;
        client
            .see("cratère", |sight| {
                sight.last((4, -61, 0)) == Some(AIR_STATE) && sight.last(CHEST) == Some(AIR_STATE)
            })
            .await;
        let mut removed = client.sight.removed.iter();
        let removed = removed.find(|id| !client.sight.items.contains_key(id));
        assert_eq!(removed, client.sight.tnt.first());
        let shock = &client.sight.shocks[0];
        let [x, y, z] = shock.center;
        assert!((x - 4.5).hypot(z - 0.5) < HOP_REACH, "{:?}", shock.center);
        assert!((y + 59.93875).abs() < 1e-6, "{:?}", shock.center);
    }
    let push = bob.sight.shocks[0].push.expect("Bob est repoussé");
    assert!(push[0] < 0.0 && push[1] > 0.0, "{push:?}");
    bob.see("blessure", |sight| {
        sight.health.last().is_some_and(|&health| health < 20.0)
    })
    .await;
    assert_eq!(bob.sight.blows, [EXPLOSION_DAMAGE]);
    let health = bob.sight.health.last().copied().unwrap();
    assert!((8.0..14.0).contains(&health), "{health}");
    assert!(alice.sight.health.iter().all(|&health| health == 20.0));
    realm.close().await;
    let after = DiskLoader::new(store).load(0, 0).unwrap();
    assert_eq!(after.state_at(4, 3, 0), AIR_STATE);
    assert_eq!(after.block_entities().count(), 0);
}
