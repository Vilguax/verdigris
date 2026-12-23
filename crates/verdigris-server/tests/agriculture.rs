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

use verdigris_protocol::level_packets::{LEVEL_EVENT_ID, SECTION_BLOCKS_UPDATE_ID};
use verdigris_protocol::play::packet_ids::{clientbound as play, serverbound};
use verdigris_protocol::survival::packet_ids::clientbound as survival;
use verdigris_protocol::{
    AIR_STATE, BlockPos, GameMode, SOUND_EVENT_REGISTRY, World, block_id_of_name,
    decode_compressed_frame, decode_frame, encode_compressed_frame, encode_frame, item_id_of_name,
    read_var_int, state_with, static_registry_id, write_f32, write_f64, write_string, write_u16,
    write_var_int,
};
use verdigris_server::{
    ChunkStore, KeepAliveConfig, PlayerRegistry, flush_dirty, run_with_registry,
};

const THRESHOLD: usize = 256;
const NEAR_CHUNKS: usize = 49;
const ITEM_ENTITY_TYPE: u8 = 72;
const ITEM_FIELD: u8 = 8;
const STACK_KIND: u8 = 7;
const PATIENCE: Duration = Duration::from_secs(120);
const UP: i32 = 1;
const GROWTH: (i32, i32) = (1505, 15);

static WORLDS: AtomicU32 = AtomicU32::new(0);

type Cell = (i32, i32, i32);

fn state(name: &str, properties: &[(&str, &str)]) -> u16 {
    let block = block_id_of_name(&format!("minecraft:{name}")).expect(name);
    state_with(block, properties).expect(name) as u16
}

fn field(moisture: &str) -> u16 {
    state("farmland", &[("moisture", moisture)])
}

fn wheat(age: i32) -> u16 {
    state("wheat", &[("age", &age.to_string())])
}

fn item(name: &str) -> i32 {
    item_id_of_name(&format!("minecraft:{name}")).expect(name)
}

fn sound(name: &str) -> i32 {
    static_registry_id(SOUND_EVENT_REGISTRY, name).expect(name)
}

fn prepared(blocks: &[(Cell, u16)]) -> Arc<ChunkStore> {
    let index = WORLDS.fetch_add(1, Ordering::Relaxed);
    let dir = format!("verdigris-agriculture-{}-{index}", std::process::id());
    let store = Arc::new(ChunkStore::new(std::env::temp_dir().join(dir)));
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
    async fn open(blocks: &[(Cell, u16)]) -> Realm {
        let players = PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 4)
            .with_gamemode(GameMode::Survival)
            .with_random_tick_speed(0);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let store = prepared(blocks);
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

#[derive(Default)]
struct Sight {
    blocks: HashMap<Cell, Vec<u16>>,
    events: Vec<(i32, Cell, i32)>,
    sounds: Vec<i32>,
    dropped: Vec<i32>,
    items: HashMap<i32, i32>,
    slots: HashMap<i16, (i32, Vec<u8>)>,
}

fn cell_of(packed: u64) -> Cell {
    let part = |shift: u32, bits: u32| (packed << (64 - shift - bits)) as i64 >> (64 - bits);
    (part(38, 26) as i32, part(0, 12) as i32, part(12, 26) as i32)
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
        let first = || read_var_int(body).unwrap().unwrap();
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
                let number = |at: usize| i32::from_be_bytes(body[at..at + 4].try_into().unwrap());
                self.events
                    .push((number(0), cell_of(long(&body[4..])), number(12)));
            }
            survival::SOUND => self.sounds.push(first().0 - 1),
            play::ADD_ENTITY => {
                let (id, header) = first();
                if body[header + 16] == ITEM_ENTITY_TYPE {
                    self.dropped.push(id);
                }
            }
            play::SET_ENTITY_DATA => {
                let (id, header) = first();
                if self.dropped.contains(&id)
                    && body[header..].starts_with(&[ITEM_FIELD, STACK_KIND])
                {
                    let (_, used) = read_var_int(&body[header + 2..]).unwrap().unwrap();
                    let (kind, _) = read_var_int(&body[header + 2 + used..]).unwrap().unwrap();
                    self.items.insert(id, kind);
                }
            }
            play::CONTAINER_SET_SLOT => {
                let (_, window) = first();
                let (_, revision) = read_var_int(&body[window..]).unwrap().unwrap();
                let at = window + revision;
                let slot = i16::from_be_bytes([body[at], body[at + 1]]);
                let (count, used) = read_var_int(&body[at + 2..]).unwrap().unwrap();
                self.slots
                    .insert(slot, (count, body[at + 2 + used..].to_vec()));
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

    fn boosts(&self, cell: Cell) -> usize {
        let wanted = (GROWTH.0, cell, GROWTH.1);
        self.events.iter().filter(|&&event| event == wanted).count()
    }

    fn lies(&self, name: &str) -> bool {
        let wanted = item(name);
        self.items.values().any(|&kind| kind == wanted)
    }
}

struct Client {
    stream: OwnedWriteHalf,
    frames: UnboundedReceiver<Frame>,
    sight: Sight,
    deadline: Instant,
    sequence: i32,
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
            sequence: 0,
            chunks: 0,
        };
        client.wait_for(0x02).await;
        client.send(0x03, &[]).await;
        client.wait_for(0x0F).await;
        let mut packs = vec![0x01];
        for text in ["minecraft", "core", "26.3"] {
            write_string(text, &mut packs);
        }
        client.send(0x07, &packs).await;
        client.wait_for(0x03).await;
        client.send(0x03, &[]).await;
        client.sight = Sight::default();
        client.wait_for(play::TAB_LIST).await;
        client.accept(1, [0.5, -60.0, 0.5]).await;
        client.send(serverbound::PLAYER_LOADED, &[]).await;
        client.wait_for(survival::SET_EXPERIENCE).await;
        while client.chunks < NEAR_CHUNKS {
            client.next("terrain").await;
        }
        client
    }

    async fn accept(&mut self, id: i32, pos: [f64; 3]) {
        let mut body = Vec::new();
        write_var_int(id, &mut body);
        for value in pos {
            write_f64(value, &mut body);
        }
        body.extend_from_slice(&[0; 8]);
        self.send(serverbound::ACCEPT_TELEPORTATION, &body).await;
    }

    async fn send(&mut self, id: i32, body: &[u8]) {
        let mut packet = Vec::new();
        write_var_int(id, &mut packet);
        packet.extend_from_slice(body);
        let frame = encode_compressed_frame(&packet, THRESHOLD);
        self.stream.write_all(&frame).await.unwrap();
    }

    async fn next(&mut self, awaited: &str) -> Frame {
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
        frame
    }

    async fn wait_for(&mut self, id: i32) -> Frame {
        let awaited = format!("trame {id:#04x}");
        loop {
            let frame = self.next(&awaited).await;
            if frame.id == id {
                return frame;
            }
        }
    }

    async fn see(&mut self, awaited: &str, seen: impl Fn(&Sight) -> bool) {
        while !seen(&self.sight) {
            self.next(awaited).await;
        }
    }

    async fn command(&mut self, text: &str) {
        let mut body = Vec::new();
        write_string(text, &mut body);
        self.send(serverbound::CHAT_COMMAND, &body).await;
    }

    async fn give(&mut self, item: &str) {
        self.command(&format!("give @s minecraft:{item}")).await;
        self.wait_for(play::SYSTEM_CHAT).await;
    }

    async fn hold(&mut self, slot: u16) {
        self.send(serverbound::SET_CARRIED_ITEM, &slot.to_be_bytes())
            .await;
    }

    async fn use_on(&mut self, (x, y, z): Cell) {
        self.sequence += 1;
        let mut body = vec![0];
        body.extend_from_slice(&BlockPos { x, y, z }.to_long().to_be_bytes());
        write_var_int(UP, &mut body);
        for value in [0.5, 1.0, 0.5] {
            write_f32(value, &mut body);
        }
        body.extend([0, 0]);
        write_var_int(self.sequence, &mut body);
        self.send(serverbound::USE_ITEM_ON, &body).await;
    }

    async fn hit(&mut self, (x, y, z): Cell) {
        self.sequence += 1;
        let mut body = vec![0];
        body.extend_from_slice(&BlockPos { x, y, z }.to_long().to_be_bytes());
        body.push(1);
        write_var_int(self.sequence, &mut body);
        self.send(serverbound::PLAYER_ACTION, &body).await;
    }

    async fn walk(&mut self, pos: [f64; 3], on_ground: bool) {
        let mut body = Vec::new();
        for value in pos {
            write_f64(value, &mut body);
        }
        body.push(u8::from(on_ground));
        self.send(serverbound::MOVE_PLAYER_POS, &body).await;
    }

    async fn teleport(&mut self, pos: [f64; 3]) {
        let [x, y, z] = pos;
        self.command(&format!("tp @s {x} {y} {z}")).await;
        let frame = self.wait_for(play::PLAYER_POSITION).await;
        let (id, _) = read_var_int(&frame.body).unwrap().unwrap();
        self.accept(id, pos).await;
    }
}

#[tokio::test]
async fn labourer_puis_semer_sous_les_yeux_d_un_voisin() {
    const PLOT: Cell = (2, -61, 0);
    const CROP: Cell = (2, -60, 0);
    const DRY: Cell = (-2, -61, 0);
    let blocks = [
        ((3, -61, 0), state("water", &[])),
        ((-2, -60, 0), state("oak_planks", &[])),
    ];
    let realm = Realm::open(&blocks).await;
    let mut alice = Client::join(realm.addr, "Alice").await;
    let mut bob = Client::join(realm.addr, "Bob").await;
    alice.give("iron_hoe").await;
    alice.give("wheat_seeds").await;

    alice.hold(1).await;
    alice.use_on(PLOT).await;
    alice.hold(0).await;
    alice.use_on(DRY).await;
    alice.use_on(PLOT).await;
    for client in [&mut alice, &mut bob] {
        client
            .see("terre labourée", |sight| {
                sight.last(PLOT).is_some_and(|state| state == field("0"))
            })
            .await;
    }
    alice
        .see("houe usée", |sight| {
            sight.slots.get(&36).is_some_and(|(_, tail)| tail.len() > 4)
        })
        .await;
    alice.hold(1).await;
    alice.use_on(PLOT).await;
    for client in [&mut alice, &mut bob] {
        client
            .see("blé semé", |sight| sight.last(CROP) == Some(wheat(0)))
            .await;
        assert_ne!(client.sight.last(DRY), Some(field("0")));
    }
    let till = sound("minecraft:item.hoe.till");
    assert!(bob.sight.sounds.contains(&till));
    assert!(!alice.sight.sounds.contains(&till));
    realm.close().await;
}

#[tokio::test]
async fn recolter_et_pietiner_un_champ_a_deux() {
    const RIPE: Cell = (2, -60, 0);
    const LOW: Cell = (0, -60, 3);
    let blocks = [
        ((2, -61, 0), field("7")),
        ((3, -61, 0), state("water", &[])),
        (RIPE, wheat(7)),
        ((0, -61, 3), field("7")),
        (LOW, wheat(2)),
    ];
    let realm = Realm::open(&blocks).await;
    let mut alice = Client::join(realm.addr, "Alice").await;
    let mut bob = Client::join(realm.addr, "Bob").await;
    bob.walk([-6.5, -60.0, 0.5], true).await;
    alice.hit(RIPE).await;
    for client in [&mut alice, &mut bob] {
        client
            .see("blé récolté", |sight| {
                sight.last(RIPE) == Some(AIR_STATE) && sight.lies("wheat")
            })
            .await;
        client
            .see("graines", |sight| sight.lies("wheat_seeds"))
            .await;
        client.sight.items.clear();
    }
    let top = -58.0;
    alice.teleport([0.5, top, 3.5]).await;
    alice.walk([0.5, top - 1.0, 3.5], false).await;
    alice.walk([0.5, -60.0625, 3.5], true).await;
    for client in [&mut alice, &mut bob] {
        client
            .see("champ ruiné", |sight| {
                sight.last((0, -61, 3)) == Some(state("dirt", &[]))
                    && sight.last(LOW) == Some(AIR_STATE)
                    && sight.lies("wheat_seeds")
            })
            .await;
        assert_eq!(client.sight.last((2, -61, 0)), None);
    }
    realm.close().await;
}

#[tokio::test]
async fn poudre_d_os_sur_le_ble_et_sur_l_herbe() {
    const CROP: Cell = (2, -60, 0);
    const LAWN: Cell = (0, -61, 3);
    let blocks = [
        ((2, -61, 0), field("7")),
        ((3, -61, 0), state("water", &[])),
        (CROP, wheat(0)),
    ];
    let realm = Realm::open(&blocks).await;
    let mut alice = Client::join(realm.addr, "Alice").await;
    let mut bob = Client::join(realm.addr, "Bob").await;
    alice.give("bone_meal 64").await;
    alice.hold(0).await;
    alice.use_on(CROP).await;
    for client in [&mut alice, &mut bob] {
        client
            .see("blé poussé", |sight| {
                let grown = sight.last(CROP);
                sight.boosts(CROP) == 1 && grown.is_some_and(|state| state >= wheat(2))
            })
            .await;
    }
    alice
        .see("poudre dépensée", |sight| {
            sight.slots.get(&36).is_some_and(|(count, _)| *count == 63)
        })
        .await;
    alice.use_on(LAWN).await;
    let plants = [state("short_grass", &[]), state("dandelion", &[])];
    for client in [&mut alice, &mut bob] {
        client
            .see("herbe fleurie", |sight| {
                let mut seen = sight.blocks.iter();
                sight.boosts(LAWN) == 1
                    && seen.any(|(cell, states)| {
                        cell.1 == LAWN.1 + 1 && states.iter().any(|state| plants.contains(state))
                    })
            })
            .await;
    }
    realm.close().await;
}

#[tokio::test]
async fn pousse_de_chene_devenue_arbre_a_la_poudre_d_os() {
    const SAPLING: Cell = (3, -60, 3);
    let young = state("oak_sapling", &[("stage", "0")]);
    let trunk = state("oak_log", &[("axis", "y")]);
    let realm = Realm::open(&[(SAPLING, young)]).await;
    let mut alice = Client::join(realm.addr, "Alice").await;
    let mut bob = Client::join(realm.addr, "Bob").await;
    alice.give("bone_meal 64").await;
    alice.hold(0).await;
    while alice.sight.last(SAPLING) != Some(trunk) {
        let before = alice.sight.boosts(SAPLING);
        alice.use_on(SAPLING).await;
        alice
            .see("poudre sur la pousse", |sight| {
                sight.boosts(SAPLING) > before || sight.last(SAPLING) == Some(trunk)
            })
            .await;
    }
    for client in [&mut alice, &mut bob] {
        client
            .see("arbre entier", |sight| {
                let (x, y, z) = SAPLING;
                let logs = (0..4).all(|up| sight.last((x, y + up, z)) == Some(trunk));
                logs && sight.blocks.len() > 20
            })
            .await;
    }
    realm.close().await;
}
