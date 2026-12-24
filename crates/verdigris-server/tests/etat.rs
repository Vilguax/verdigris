mod common;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Duration, timeout};

use verdigris_protocol::nbtfile::{Compound, Tag, decode_nbt_gzip};
use verdigris_protocol::play::packet_ids::{clientbound as play_cb, serverbound as play_sb};
use verdigris_protocol::{
    decode_compressed_frame, decode_frame, encode_compressed_frame, encode_frame, network_data,
    offline_uuid, read_var_int, write_string, write_var_int,
};
use verdigris_server::{
    KeepAliveConfig, OPS_FILE, PROPERTIES_FILE, ServerConfig, dashed_uuid, run_configured,
};

use common::{NEAR, client_information};

const STEP: Duration = Duration::from_secs(30);
const CLIENT_THRESHOLD: usize = 256;
const CHIEF: &str = "Chef";
const WAIT_FOR_CHUNKS: u8 = 13;
const RULES_IN_LOGIN: usize = 4 + 1 + 1 + 20;

static ROOT_SEQ: AtomicU64 = AtomicU64::new(0);

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Folder {
    fn new(tag: &str) -> Folder {
        let seq = ROOT_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = format!("verdigris-etat-{}-{tag}-{seq}", std::process::id());
        let root = std::env::temp_dir().join(root);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let uuid = dashed_uuid(offline_uuid(CHIEF));
        let chief = format!(
            r#"[{{"uuid":"{uuid}","name":"{CHIEF}","level":4,"bypassesPlayerLimit":false}}]"#
        );
        std::fs::write(root.join(OPS_FILE), chief).unwrap();
        let properties = "level-type=minecraft\\:flat\nonline-mode=false\nwhite-list=false\n\
                          difficulty=peaceful\n";
        std::fs::write(root.join(PROPERTIES_FILE), properties).unwrap();
        Folder(root)
    }

    fn data(&self, name: &str) -> Compound {
        let path = self.0.join("world/data/minecraft").join(name);
        let mut root = decode_nbt_gzip(&std::fs::read(path).unwrap()).unwrap();
        match root.remove("data") {
            Some(Tag::Compound(data)) => data,
            other => panic!("{name} sans données : {other:?}"),
        }
    }
}

struct Server {
    addr: SocketAddr,
    stop: oneshot::Sender<()>,
    task: JoinHandle<std::io::Result<()>>,
}

impl Server {
    async fn start(folder: &Folder) -> Server {
        let config = ServerConfig::load(&folder.0).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel();
        let keep_alive = KeepAliveConfig::default();
        let task = tokio::spawn(run_configured(listener, keep_alive, config, async move {
            let _ = stopped.await;
        }));
        Server { addr, stop, task }
    }

    async fn close(self) {
        self.stop.send(()).unwrap();
        let ended = timeout(STEP, self.task).await.expect("arrêt dans le délai");
        ended.unwrap().unwrap();
    }
}

fn frame(id: i32, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(id, &mut body);
    body.extend_from_slice(payload);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

struct Client {
    stream: TcpStream,
    buf: Vec<u8>,
    arrival: Vec<(i32, Vec<u8>)>,
}

impl Client {
    async fn enter(addr: SocketAddr, name: &str) -> Client {
        let mut client = Client {
            stream: TcpStream::connect(addr).await.unwrap(),
            buf: Vec::new(),
            arrival: Vec::new(),
        };
        let mut hello = vec![0x00];
        write_var_int(777, &mut hello);
        write_string("127.0.0.1", &mut hello);
        hello.extend_from_slice(&25565u16.to_be_bytes());
        write_var_int(2, &mut hello);
        client.write(&encode_frame(&hello)).await;
        let mut login = vec![0x00];
        write_string(name, &mut login);
        login.extend_from_slice(&[0; 16]);
        client.write(&encode_frame(&login)).await;
        client.accept_compression().await;
        client.until(0x02).await;
        client.write(&frame(0x03, &[])).await;
        client
            .write(&frame(0x00, &client_information(NEAR, 0, 1)))
            .await;
        client.until(0x0F).await;
        let mut packs = Vec::new();
        write_var_int(1, &mut packs);
        for text in ["minecraft", "core", "26.3"] {
            write_string(text, &mut packs);
        }
        client.write(&frame(0x07, &packs)).await;
        for _ in 0..network_data().registries.len() {
            client.until(0x07).await;
        }
        client.until(0x03).await;
        client.write(&frame(0x03, &[])).await;
        client.arrival = client.through(play_cb::TAB_LIST).await;
        client.write(&frame(play_sb::PLAYER_LOADED, &[])).await;
        client
    }

    async fn write(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).await.unwrap();
    }

    async fn fill(&mut self) {
        let mut chunk = [0; 16 * 1024];
        let read = timeout(STEP, self.stream.read(&mut chunk)).await;
        let read = read.expect("lecture dans le délai").unwrap();
        assert!(read > 0, "connexion fermée trop tôt");
        self.buf.extend_from_slice(&chunk[..read]);
    }

    async fn accept_compression(&mut self) {
        loop {
            if let Some((_, used)) = decode_frame(&self.buf).unwrap() {
                self.buf.drain(..used);
                return;
            }
            self.fill().await;
        }
    }

    async fn next(&mut self) -> (i32, Vec<u8>) {
        loop {
            if let Some((body, used)) = decode_compressed_frame(&self.buf, 0).unwrap() {
                self.buf.drain(..used);
                let (id, header) = read_var_int(&body).unwrap().unwrap();
                return (id, body[header..].to_vec());
            }
            self.fill().await;
        }
    }

    async fn through(&mut self, wanted: i32) -> Vec<(i32, Vec<u8>)> {
        let search = async {
            let mut passed = Vec::new();
            loop {
                let packet = self.next().await;
                let found = packet.0 == wanted;
                passed.push(packet);
                if found {
                    return passed;
                }
            }
        };
        timeout(STEP, search).await.expect("paquet dans le délai")
    }

    async fn until(&mut self, wanted: i32) -> Vec<u8> {
        self.through(wanted).await.pop().unwrap().1
    }

    async fn run(&mut self, commands: &[&str], expected: &str) {
        let burst = commands.iter().flat_map(|command| {
            let mut body = Vec::new();
            write_string(command, &mut body);
            frame(play_sb::CHAT_COMMAND, &body)
        });
        self.write(&burst.collect::<Vec<u8>>()).await;
        for command in commands {
            let line = self.until(play_cb::SYSTEM_CHAT).await;
            let told = String::from_utf8_lossy(&line);
            assert!(told.contains(expected), "{command} : {told}");
        }
    }

    fn arrived_with(&self, wanted: i32) -> &[u8] {
        let mut packets = self.arrival.iter();
        let found = packets.find(|(id, _)| *id == wanted);
        &found.expect("paquet reçu à l'arrivée").1
    }

    fn arrival_weather(&self) -> Vec<(u8, f32)> {
        let packets = self.arrival.iter();
        let events =
            packets.filter(|(id, body)| *id == play_cb::GAME_EVENT && body[0] != WAIT_FOR_CHUNKS);
        let level = |body: &[u8]| f32::from_be_bytes(body[1..].try_into().unwrap());
        events.map(|(_, body)| (body[0], level(body))).collect()
    }

    fn login_rules(&self) -> [u8; 3] {
        let login = self.arrived_with(play_cb::LOGIN);
        let mut at = RULES_IN_LOGIN;
        for _ in 0..3 {
            at += read_var_int(&login[at..]).unwrap().unwrap().1;
        }
        login[at..at + 3].try_into().unwrap()
    }
}

#[tokio::test]
async fn les_regles_survivent_a_un_redemarrage() {
    let folder = Folder::new("regles");
    let server = Server::start(&folder).await;
    let mut chief = Client::enter(server.addr, CHIEF).await;
    assert_eq!(chief.login_rules(), [0, 1, 0]);
    let changes = [
        "gamerule reduced_debug_info true",
        "gamerule immediate_respawn true",
        "gamerule limited_crafting true",
        "gamerule random_tick_speed 7",
    ];
    chief.run(&changes, "commands.gamerule.set").await;
    drop(chief);
    server.close().await;
    let rules = folder.data("game_rules.dat");
    assert_eq!(rules.len(), 58);
    let speed = rules.get("minecraft:random_tick_speed");
    assert_eq!(speed, Some(&Tag::Int(7)));

    let server = Server::start(&folder).await;
    let chief = Client::enter(server.addr, CHIEF).await;
    assert_eq!(chief.login_rules(), [1, 0, 1]);
    drop(chief);
    server.close().await;
    assert_eq!(folder.data("game_rules.dat"), rules);
}

#[tokio::test]
async fn la_meteo_survit_a_un_redemarrage() {
    let folder = Folder::new("meteo");
    let server = Server::start(&folder).await;
    let mut chief = Client::enter(server.addr, CHIEF).await;
    assert!(chief.arrival_weather().is_empty());
    let storm = ["weather thunder 90000"];
    chief.run(&storm, "commands.weather.set.thunder").await;
    drop(chief);
    server.close().await;
    let weather = folder.data("weather.dat");
    let number = |name| weather.get(name).and_then(Tag::as_i32).unwrap();
    assert_eq!([number("raining"), number("thundering")], [1, 1]);
    assert_eq!(number("clear_weather_time"), 0);
    assert_eq!(number("rain_time"), number("thunder_time"));
    assert!((80_000..=90_000).contains(&number("rain_time")));

    let server = Server::start(&folder).await;
    let chief = Client::enter(server.addr, CHIEF).await;
    assert_eq!(chief.arrival_weather(), [(1, 0.0), (7, 1.0), (8, 1.0)]);
    drop(chief);
    server.close().await;
}
