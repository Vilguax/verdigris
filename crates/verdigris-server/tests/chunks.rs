mod common;
#[path = "common/views.rs"]
mod views;

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant, timeout_at};

use verdigris_protocol::play::packet_ids::{clientbound, serverbound};
use verdigris_protocol::{
    GameMode, build_compressed_packet, build_packet, decode_compressed_frame, decode_frame,
    read_var_int, write_f64, write_string, write_u16, write_var_int,
};
use verdigris_server::{ChunkStore, KeepAliveConfig, PlayerRegistry, run_with_registry};

use common::{NEAR, client_information};
use views::{official_view, oracle};

const THRESHOLD: usize = 256;
const PATIENCE: Duration = Duration::from_secs(120);
const SET_CHUNK_CACHE_RADIUS: i32 = 0x61;
const SET_SIMULATION_DISTANCE: i32 = 0x71;

type Chunk = (i32, i32);

static ROOT_SEQ: AtomicU64 = AtomicU64::new(0);

struct Server {
    addr: SocketAddr,
    root: std::path::PathBuf,
    task: JoinHandle<()>,
}

impl Server {
    async fn start(view_distance: i32) -> Server {
        let seq = ROOT_SEQ.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("verdigris-chunks-{}-{seq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = Arc::new(ChunkStore::new(root.clone()));
        let registry = PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 4)
            .with_gamemode(GameMode::Creative)
            .with_distances(view_distance, 4);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let keep_alive = KeepAliveConfig::default();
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

struct Client {
    stream: TcpStream,
    buf: Vec<u8>,
    compressed: bool,
    deadline: Instant,
    login: Vec<u8>,
    world: HashSet<Chunk>,
    centers: Vec<Chunk>,
    batch: Option<i32>,
    seen: HashMap<i32, usize>,
}

fn pair(body: &[u8]) -> Chunk {
    let half = |at: usize| i32::from_be_bytes(body[at..at + 4].try_into().unwrap());
    (half(0), half(4))
}

impl Client {
    async fn join(server: &Server, name: &str, view_distance: Option<i8>) -> Client {
        let mut client = Client {
            stream: TcpStream::connect(server.addr).await.unwrap(),
            buf: Vec::new(),
            compressed: false,
            deadline: Instant::now() + PATIENCE,
            login: Vec::new(),
            world: HashSet::new(),
            centers: Vec::new(),
            batch: None,
            seen: HashMap::new(),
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
        if let Some(distance) = view_distance {
            client.send(0x00, &client_information(distance, 0, 1)).await;
        }
        client.raw_until(0x0F).await;
        let mut packs = vec![1];
        for text in ["minecraft", "core", "26.3"] {
            write_string(text, &mut packs);
        }
        client.send(0x07, &packs).await;
        client.raw_until(0x03).await;
        client.send(0x03, &[]).await;
        client.login = client.raw_until(clientbound::LOGIN).await;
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

    async fn next(&mut self) -> i32 {
        let (id, body) = self.raw_next().await;
        *self.seen.entry(id).or_default() += 1;
        match id {
            clientbound::SET_CHUNK_CACHE_CENTER => {
                let (x, used) = read_var_int(&body).unwrap().unwrap();
                let (z, _) = read_var_int(&body[used..]).unwrap().unwrap();
                self.centers.push((x, z));
            }
            clientbound::CHUNK_BATCH_START => {
                assert_eq!(self.batch.replace(0), None, "lot ouvert deux fois");
            }
            clientbound::LEVEL_CHUNK_WITH_LIGHT => {
                *self.batch.as_mut().expect("chunk hors d'un lot") += 1;
                let chunk = pair(&body);
                assert!(self.world.insert(chunk), "{chunk:?} envoyé deux fois");
            }
            clientbound::CHUNK_BATCH_FINISHED => {
                let (count, _) = read_var_int(&body).unwrap().unwrap();
                assert_eq!(self.batch.take(), Some(count), "taille du lot");
                assert!(count > 0, "lot vide");
                self.send(serverbound::CHUNK_BATCH_RECEIVED, &64f32.to_be_bytes())
                    .await;
            }
            clientbound::FORGET_LEVEL_CHUNK => {
                let (z, x) = pair(&body);
                assert!(self.world.remove(&(x, z)), "({x}, {z}) oublié sans envoi");
            }
            _ => {}
        }
        id
    }

    async fn settle(&mut self) {
        let mut question = vec![1];
        write_string("/", &mut question);
        self.send(serverbound::COMMAND_SUGGESTION, &question).await;
        while self.next().await != clientbound::COMMAND_SUGGESTIONS {}
    }

    async fn sees(&mut self, center: Chunk, distance: i32) {
        let expected = official_view(center, distance);
        while self.world != expected {
            self.next().await;
        }
        self.settle().await;
        assert_eq!(self.world, expected, "vue de rayon {distance}");
    }

    async fn see(&mut self, view_distance: i8) {
        let information = client_information(view_distance, 0, 1);
        self.send(serverbound::CLIENT_INFORMATION, &information)
            .await;
    }

    async fn teleport(&mut self, x: i32, z: i32) {
        let mut body = Vec::new();
        write_string(&format!("tp {x} -60 {z}"), &mut body);
        self.send(serverbound::CHAT_COMMAND, &body).await;
    }

    async fn walk(&mut self, x: f64, z: f64) {
        let mut body = Vec::new();
        for value in [x, -60.0, z] {
            write_f64(value, &mut body);
        }
        body.push(1);
        self.send(serverbound::MOVE_PLAYER_POS, &body).await;
    }

    fn count(&self, id: i32) -> usize {
        self.seen.get(&id).copied().unwrap_or(0)
    }
}

fn announced_distances(login: &[u8]) -> (i32, i32) {
    let mut cursor = &login[5..];
    let mut number = || {
        let (value, used) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[used..];
        value
    };
    assert_eq!(number(), 1);
    let name = number() as usize;
    cursor = &cursor[name..];
    let mut number = || {
        let (value, used) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[used..];
        value
    };
    number();
    (number(), number())
}

#[tokio::test]
async fn every_client_receives_the_official_view() {
    let server = Server::start(12).await;
    for (index, (announced, granted)) in [
        (Some(2), 2),
        (Some(5), 5),
        (Some(12), 12),
        (Some(127), 12),
        (Some(1), 2),
        (Some(0), 2),
        (Some(-1), 2),
        (Some(-128), 2),
        (None, 2),
    ]
    .into_iter()
    .enumerate()
    {
        let mut client = Client::join(&server, &format!("Vue{index}"), announced).await;
        assert_eq!(announced_distances(&client.login), (12, 4));
        client.sees((0, 0), granted).await;
        assert_eq!(client.centers, [(0, 0)]);
        assert_eq!(client.count(SET_CHUNK_CACHE_RADIUS), 0);
        assert_eq!(client.count(SET_SIMULATION_DISTANCE), 0);
    }
}

#[tokio::test]
async fn the_distance_changes_during_the_game() {
    let server = Server::start(10).await;
    let mut client = Client::join(&server, "Change", Some(6)).await;
    client.sees((0, 0), 6).await;
    for case in oracle()["changes"].as_array().unwrap() {
        let announced = i8::try_from(case["announced"].as_i64().unwrap()).unwrap();
        client.see(announced).await;
        client.sees((0, 0), i32::from(announced).clamp(2, 10)).await;
    }
    client.see(4).await;
    client.sees((0, 0), 4).await;
    let batches = client.count(clientbound::CHUNK_BATCH_START);
    client.see(4).await;
    client.sees((0, 0), 4).await;
    assert_eq!(client.count(clientbound::CHUNK_BATCH_START), batches);
    assert_eq!(client.centers, [(0, 0)]);
    assert_eq!(client.count(SET_CHUNK_CACHE_RADIUS), 0);
}

#[tokio::test]
async fn the_view_follows_every_move() {
    let server = Server::start(10).await;
    let mut client = Client::join(&server, "Marche", Some(5)).await;
    client.sees((0, 0), 5).await;
    client
        .send(
            serverbound::ACCEPT_TELEPORTATION,
            &[
                &[1][..],
                &0.5f64.to_be_bytes(),
                &(-60f64).to_be_bytes(),
                &0.5f64.to_be_bytes(),
                &[0; 8],
            ]
            .concat(),
        )
        .await;
    for step in 1..=12 {
        client.walk(0.5 + 4.0 * f64::from(step), 0.5).await;
    }
    client.sees((3, 0), 5).await;
    assert_eq!(client.centers, [(0, 0), (1, 0), (2, 0), (3, 0)]);
    client.teleport(3 * 16 + 40, -40).await;
    client.sees((5, -3), 5).await;
    client.teleport(-16000, 16000).await;
    client.sees((-1000, 1000), 5).await;
    assert_eq!(client.centers[4..], [(5, -3), (-1000, 1000)]);
    client.see(NEAR).await;
    client.sees((-1000, 1000), 2).await;
}
