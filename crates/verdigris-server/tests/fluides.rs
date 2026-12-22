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
use verdigris_protocol::level_packets::SECTION_BLOCKS_UPDATE_ID;
use verdigris_protocol::physics_tables::FluidState;
use verdigris_protocol::play::packet_ids::clientbound as play;
use verdigris_protocol::survival::packet_ids::clientbound as survival;
use verdigris_protocol::{
    AIR_STATE, BlockPos, ChunkLoader, GameMode, World, decode_compressed_frame, decode_frame,
    default_state_of_name, encode_compressed_frame, encode_frame, read_var_int, write_f64,
    write_string, write_u16, write_var_int,
};
use verdigris_server::{
    ChunkStore, DiskLoader, KeepAliveConfig, PlayerRegistry, flush_dirty, run_with_registry,
};

const THRESHOLD: usize = 256;
const TAB_LIST: i32 = 0x7D;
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
        let players =
            PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 4).with_gamemode(mode);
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

#[derive(Default)]
struct Sight {
    blocks: HashMap<Cell, Vec<u16>>,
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

struct Client {
    stream: OwnedWriteHalf,
    frames: UnboundedReceiver<Frame>,
    sight: Sight,
    deadline: Instant,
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
        client.wait_for(TAB_LIST).await;
        let mut accept = vec![0x01];
        for value in [0.5, -60.0, 0.5] {
            write_f64(value, &mut accept);
        }
        accept.extend_from_slice(&[0; 8]);
        client.send(0x00, &accept).await;
        client.send(0x2C, &[]).await;
        client.wait_for(survival::SET_EXPERIENCE).await;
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

    async fn player_action(&mut self, action: u8, (x, y, z): Cell, sequence: u8) {
        let packed =
            (x as u64 & 0x3FF_FFFF) << 38 | (z as u64 & 0x3FF_FFFF) << 12 | (y as u64 & 0xFFF);
        let mut body = vec![action];
        body.extend_from_slice(&packed.to_be_bytes());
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
