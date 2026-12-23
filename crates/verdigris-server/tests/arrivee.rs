mod common;
#[path = "common/views.rs"]
mod views;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Duration, Instant, sleep, timeout_at};

use verdigris_protocol::level_packets::SECTION_BLOCKS_UPDATE_ID;
use verdigris_protocol::play::packet_ids::{clientbound, serverbound};
use verdigris_protocol::{
    AIR_STATE, BlockPos, GameMode, World, build_compressed_packet, build_packet,
    decode_compressed_frame, decode_frame, default_state_of_name, read_var_int, unpack_longs,
    write_string, write_u16, write_var_int,
};
use verdigris_server::{
    ChunkStore, KeepAliveConfig, PlayerRegistry, flush_dirty, run_with_registry,
};

use common::{NEAR, client_information};
use views::official_view;

const THRESHOLD: usize = 256;
const PATIENCE: Duration = Duration::from_secs(30);
const SECTIONS: usize = 24;
const LOWEST: i32 = -64;
const FULL_PACE: [u8; 4] = 64f32.to_be_bytes();

type Chunk = (i32, i32);
type Cell = (i32, i32, i32);

static ROOT_SEQ: AtomicU64 = AtomicU64::new(0);

struct Server {
    addr: SocketAddr,
    root: PathBuf,
    task: JoinHandle<()>,
}

impl Server {
    async fn start(view_distance: i32, keep_alive: KeepAliveConfig, world: &World) -> Server {
        let seq = ROOT_SEQ.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("verdigris-arrivee-{}-{seq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = Arc::new(ChunkStore::new(root.clone()));
        flush_dirty(world, &store);
        let registry = PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 4)
            .with_gamemode(GameMode::Creative)
            .with_random_tick_speed(0)
            .with_distances(view_distance, 4);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let forever = std::future::pending::<()>();
            run_with_registry(listener, keep_alive, store, Arc::new(registry), forever)
                .await
                .unwrap();
        });
        Server { addr, root, task }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let (head, rest) = self.0.split_at(N);
        self.0 = rest;
        head.try_into().unwrap()
    }

    fn var_int(&mut self) -> i32 {
        let (value, used) = read_var_int(self.0).unwrap().unwrap();
        self.0 = &self.0[used..];
        value
    }

    fn var_long(&mut self) -> u64 {
        let mut value = 0;
        for shift in (0..).step_by(7) {
            let [byte] = self.take();
            value |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                break;
            }
        }
        value
    }

    fn pair(&mut self) -> Chunk {
        (
            i32::from_be_bytes(self.take()),
            i32::from_be_bytes(self.take()),
        )
    }

    fn container(&mut self, count: usize, widest_palette: u8) -> Vec<u32> {
        let [bits] = self.take();
        if bits == 0 {
            return vec![self.var_int() as u32; count];
        }
        let palette: Option<Vec<u32>> = (bits <= widest_palette).then(|| {
            let size = self.var_int();
            (0..size).map(|_| self.var_int() as u32).collect()
        });
        let longs: Vec<i64> = (0..count.div_ceil(64 / usize::from(bits)))
            .map(|_| i64::from_be_bytes(self.take()))
            .collect();
        let mut values = unpack_longs(&longs, bits, count);
        if let Some(palette) = palette {
            for value in &mut values {
                *value = palette[*value as usize];
            }
        }
        values
    }

    fn blocks(&mut self) -> Vec<u32> {
        for _ in 0..self.var_int() {
            self.var_int();
            for _ in 0..self.var_int() {
                self.take::<8>();
            }
        }
        self.var_int();
        let mut blocks = Vec::with_capacity(SECTIONS * 4096);
        for _ in 0..SECTIONS {
            self.take::<4>();
            blocks.extend(self.container(4096, 8));
            self.container(64, 3);
        }
        blocks
    }
}

struct Client {
    stream: TcpStream,
    buf: Vec<u8>,
    compressed: bool,
    deadline: Instant,
    world: HashMap<Chunk, Vec<u32>>,
    sequence: i32,
}

impl Client {
    async fn join(server: &Server, name: &str, view_distance: i8) -> Client {
        let socket = TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(8 * 1024).unwrap();
        let mut client = Client {
            stream: socket.connect(server.addr).await.unwrap(),
            buf: Vec::new(),
            compressed: false,
            deadline: Instant::now() + PATIENCE,
            world: HashMap::new(),
            sequence: 0,
        };
        let mut handshake = Vec::new();
        write_var_int(777, &mut handshake);
        write_string("127.0.0.1", &mut handshake);
        write_u16(25565, &mut handshake);
        write_var_int(2, &mut handshake);
        client.send(0x00, &handshake).await;
        let mut hello = Vec::new();
        write_string(name, &mut hello);
        hello.extend_from_slice(&[0; 16]);
        client.send(0x00, &hello).await;
        client.raw_until(0x03).await;
        client.compressed = true;
        client.raw_until(0x02).await;
        client.send(0x03, &[]).await;
        let information = client_information(view_distance, 0, 1);
        client.send(0x00, &information).await;
        client.raw_until(0x0F).await;
        let mut packs = vec![1];
        for text in ["minecraft", "core", "26.3"] {
            write_string(text, &mut packs);
        }
        client.send(0x07, &packs).await;
        client.raw_until(0x03).await;
        client.send(0x03, &[]).await;
        client.raw_until(clientbound::LOGIN).await;
        client
    }

    async fn send(&mut self, id: i32, payload: &[u8]) {
        let frame = if self.compressed {
            build_compressed_packet(id, payload, THRESHOLD)
        } else {
            build_packet(id, payload)
        };
        self.stream.write_all(&frame.unwrap()).await.unwrap();
    }

    async fn raw_next(&mut self) -> (i32, Vec<u8>) {
        let mut chunk = [0; 16 * 1024];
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
                return (id, body[header..].to_vec());
            }
            let read = timeout_at(self.deadline, self.stream.read(&mut chunk))
                .await
                .expect("rien avant le délai")
                .unwrap();
            assert!(read > 0, "connexion fermée par le serveur");
            self.buf.extend_from_slice(&chunk[..read]);
        }
    }

    async fn raw_until(&mut self, wanted: i32) -> Vec<u8> {
        loop {
            let (id, body) = self.raw_next().await;
            if id == wanted {
                return body;
            }
        }
    }

    async fn next(&mut self) -> (i32, Vec<u8>) {
        let (id, body) = self.raw_next().await;
        let mut reader = Reader(&body);
        match id {
            clientbound::KEEP_ALIVE => self.send(serverbound::KEEP_ALIVE, &body).await,
            clientbound::LEVEL_CHUNK_WITH_LIGHT => {
                let chunk = reader.pair();
                self.world.insert(chunk, reader.blocks());
            }
            clientbound::CHUNK_BATCH_FINISHED => {
                self.send(serverbound::CHUNK_BATCH_RECEIVED, &FULL_PACE)
                    .await;
            }
            clientbound::FORGET_LEVEL_CHUNK => {
                let (z, x) = reader.pair();
                self.world.remove(&(x, z));
            }
            clientbound::BLOCK_UPDATE => {
                let pos = BlockPos::from_long(i64::from_be_bytes(reader.take()));
                self.change((pos.x, pos.y, pos.z), reader.var_int() as u32);
            }
            SECTION_BLOCKS_UPDATE_ID => {
                let place = i64::from_be_bytes(reader.take());
                let (x, y, z) = (place >> 42, place << 44 >> 44, place << 22 >> 42);
                for _ in 0..reader.var_int() {
                    let entry = reader.var_long();
                    let local = |shift: u32| (entry >> shift & 15) as i32;
                    let cell = (
                        x as i32 * 16 + local(8),
                        y as i32 * 16 + local(0),
                        z as i32 * 16 + local(4),
                    );
                    self.change(cell, (entry >> 12) as u32);
                }
            }
            _ => {}
        }
        (id, body)
    }

    fn change(&mut self, (x, y, z): Cell, state: u32) {
        if let Some(blocks) = self.world.get_mut(&(x >> 4, z >> 4)) {
            blocks[((y - LOWEST) << 8 | (z & 15) << 4 | x & 15) as usize] = state;
        }
    }

    fn block(&self, (x, y, z): Cell) -> Option<u32> {
        let blocks = self.world.get(&(x >> 4, z >> 4))?;
        Some(blocks[((y - LOWEST) << 8 | (z & 15) << 4 | x & 15) as usize])
    }

    async fn settle(&mut self) {
        let mut question = vec![1];
        write_string("/", &mut question);
        self.send(serverbound::COMMAND_SUGGESTION, &question).await;
        while self.next().await.0 != clientbound::COMMAND_SUGGESTIONS {}
    }

    async fn sees(&mut self, center: Chunk, distance: i32) {
        let expected = official_view(center, distance);
        while self.world.len() != expected.len()
            || !expected.iter().all(|chunk| self.world.contains_key(chunk))
        {
            self.next().await;
        }
        self.settle().await;
    }

    async fn teleport(&mut self, x: i32, z: i32) {
        let mut body = Vec::new();
        write_string(&format!("tp {x} -60 {z}"), &mut body);
        self.send(serverbound::CHAT_COMMAND, &body).await;
    }

    async fn dig(&mut self, (x, y, z): Cell) {
        self.sequence += 1;
        let mut body = vec![0];
        body.extend_from_slice(&BlockPos { x, y, z }.to_long().to_be_bytes());
        body.push(1);
        write_var_int(self.sequence, &mut body);
        self.send(serverbound::PLAYER_ACTION, &body).await;
    }
}

fn around((x, z): Chunk) -> Vec<Cell> {
    let column = (-3..=3).flat_map(|dx| (-3..=3).map(move |dz| (x + dx, z + dz)));
    [-61, -62, -63]
        .into_iter()
        .flat_map(|y| column.clone().map(move |(x, z)| (x, y, z)))
        .collect()
}

async fn travel(mut client: Client, distance: i32, finished: Arc<AtomicBool>) -> Client {
    let mut trips = 0;
    client.sees((0, 0), distance).await;
    while trips < 2 || !finished.load(Ordering::Relaxed) {
        client.teleport(1000, 1000).await;
        client.sees((62, 62), distance).await;
        client.teleport(0, 0).await;
        client.sees((0, 0), distance).await;
        trips += 1;
    }
    client
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_terrain_received_while_everything_changes_is_the_one_of_the_world() {
    const DISTANCE: i32 = 3;
    let world = World::flat().unwrap();
    let water = default_state_of_name("minecraft:water").unwrap() as u16;
    for (x, z) in [(3, 1), (-3, -2), (1, -3), (9, 9)] {
        world.set_state(x, -60, z, water);
    }
    let server = Server::start(DISTANCE, KeepAliveConfig::default(), &world).await;
    let posts = [(0, 0), (8, 0), (0, 8), (8, 8)];
    let mut diggers = Vec::new();
    for (index, (x, z)) in posts.into_iter().enumerate() {
        let mut digger = Client::join(&server, &format!("Mineur{index}"), NEAR).await;
        digger.sees((0, 0), i32::from(NEAR)).await;
        digger.teleport(x, z).await;
        digger.settle().await;
        diggers.push((digger, around((x, z))));
    }
    let finished = Arc::new(AtomicBool::new(false));
    let mut travellers = JoinSet::new();
    for index in 0..8 {
        let name = format!("Voyageur{index}");
        let client = Client::join(&server, &name, DISTANCE as i8).await;
        travellers.spawn(travel(client, DISTANCE, Arc::clone(&finished)));
    }
    let mut shifts = JoinSet::new();
    for (mut digger, cells) in diggers {
        shifts.spawn(async move {
            for cell in cells {
                digger.dig(cell).await;
                sleep(Duration::from_millis(5)).await;
            }
            digger
        });
    }
    let mut diggers = shifts.join_all().await;
    finished.store(true, Ordering::Relaxed);
    let travellers = travellers.join_all().await;
    sleep(Duration::from_secs(4)).await;

    let mut witness = Client::join(&server, "Temoin", DISTANCE as i8).await;
    witness.sees((0, 0), DISTANCE).await;
    let grass = default_state_of_name("minecraft:grass_block").unwrap() as u32;
    let dug: Vec<Cell> = posts.into_iter().flat_map(around).collect();
    let dry = dug
        .iter()
        .filter(|&&cell| witness.block(cell) == Some(u32::from(AIR_STATE)));
    assert!(dug.iter().all(|&cell| witness.block(cell) != Some(grass)));
    assert!((1..dug.len()).contains(&dry.count()), "eau et air attendus");
    let mut wrong = 0;
    for mut client in travellers {
        client.settle().await;
        for (chunk, blocks) in &witness.world {
            let seen = client.world[chunk].iter().zip(blocks);
            wrong += seen.filter(|(seen, block)| seen != block).count();
        }
    }
    assert_eq!(wrong, 0, "blocs différents de ceux du monde");
    diggers.clear();
}

fn rubble(world: &World, near: i32, far: i32) {
    let mut seed = 1u32;
    for (x, z) in (-far..=far).flat_map(|x| (-far..=far).map(move |z| (x, z))) {
        if x.abs().max(z.abs()) <= near {
            continue;
        }
        let column = world.chunk(x, z);
        for section in &mut column.lock().unwrap().sections[..8] {
            for state in &mut section.states {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *state = (seed >> 26) as u16 + 1;
            }
        }
        world.set_state(x * 16, 100, z * 16, 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_that_stops_reading_still_acts_then_is_let_go() {
    const TARGET: Cell = (2, -61, 2);
    const DISTANCE: i32 = 7;
    let keep_alive = KeepAliveConfig {
        interval: Duration::from_secs(3),
        timeout: Duration::from_secs(3),
        check_period: Duration::from_millis(100),
    };
    let world = World::flat().unwrap();
    rubble(&world, 2, DISTANCE);
    let server = Server::start(DISTANCE, keep_alive, &world).await;
    let mut witness = Client::join(&server, "Temoin", NEAR).await;
    witness.sees((0, 0), i32::from(NEAR)).await;
    let mut silent = Client::join(&server, "Muet", DISTANCE as i8).await;
    for _ in 0..15 {
        silent
            .send(serverbound::CHUNK_BATCH_RECEIVED, &FULL_PACE)
            .await;
        sleep(Duration::from_millis(100)).await;
    }
    let asked = Instant::now();
    silent.dig(TARGET).await;
    while witness.block(TARGET) != Some(u32::from(AIR_STATE)) {
        witness.next().await;
    }
    assert!(asked.elapsed() < Duration::from_secs(1));
    while witness.next().await.0 != clientbound::PLAYER_INFO_REMOVE {}
    assert!(asked.elapsed() < Duration::from_secs(9));
}
