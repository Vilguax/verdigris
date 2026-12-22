use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use aes::Aes128;
use aes::cipher::{BlockCipherEncrypt, KeyInit};
use rsa::{BoxedUint, Pkcs1v15Encrypt, PublicKey};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant, timeout};

use verdigris_protocol::crypt::random_challenge;
use verdigris_protocol::play::packet_ids::{clientbound as play_cb, serverbound as play_sb};
use verdigris_protocol::{
    Component, MAX_STRING_LEN, decode_compressed_frame, decode_frame, encode_compressed_frame,
    encode_frame, network_data, offline_uuid, read_string, read_var_int, write_nbt, write_string,
    write_var_int,
};
use verdigris_server::{KeepAliveConfig, PROPERTIES_FILE, ServerConfig, run_configured};

const STEP: Duration = Duration::from_secs(30);
const PROMPT: Duration = Duration::from_secs(5);
const CLIENT_THRESHOLD: usize = 256;
const PLAY_DISCONNECT: i32 = 0x20;
const HIDDEN: &str = "level-type=minecraft\\:flat\nwhite-list=false\nonline-mode=false\n\
                      verdigris-encrypt-offline=true\n";

static ROOT_SEQ: AtomicU64 = AtomicU64::new(0);
static PANICS: AtomicUsize = AtomicUsize::new(0);
static WATCH_PANICS: Once = Once::new();

struct Server {
    addr: SocketAddr,
    root: PathBuf,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<std::io::Result<()>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Server {
    async fn start(tag: &str, properties: &str) -> Server {
        Server::start_with(tag, properties, KeepAliveConfig::default(), None).await
    }

    async fn start_with(
        tag: &str,
        properties: &str,
        keep_alive: KeepAliveConfig,
        login_budget: Option<Duration>,
    ) -> Server {
        WATCH_PANICS.call_once(|| {
            let report = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |panic| {
                PANICS.fetch_add(1, Ordering::Relaxed);
                report(panic);
            }));
        });
        let seq = ROOT_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "verdigris-connexion-{}-{tag}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(PROPERTIES_FILE), properties).unwrap();
        let mut config = ServerConfig::load(&root).unwrap();
        if let Some(budget) = login_budget {
            config.login_budget = budget;
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(run_configured(listener, keep_alive, config, async move {
            let _ = stopped.await;
        }));
        Server {
            addr,
            root,
            stop: Some(stop),
            task,
        }
    }

    async fn stop(mut self) {
        let _ = self.stop.take().unwrap().send(());
        let ended = timeout(STEP, &mut self.task).await;
        ended.expect("arrêt dans le délai").unwrap().unwrap();
    }

    async fn is_unharmed(&self) {
        let json = status(self.addr).await;
        assert!(json.contains("\"online\":0"), "{json}");
        assert_eq!(PANICS.load(Ordering::Relaxed), 0, "aucune panique");
    }
}

async fn status(addr: SocketAddr) -> String {
    let mut client = Client::open(addr, 1).await;
    client.send_plain(&[0x00]).await;
    let (id, body) = client.plain().await.unwrap();
    assert_eq!(id, 0x00);
    read_string(&body, MAX_STRING_LEN).unwrap().unwrap().0
}

struct Cfb8 {
    cipher: Aes128,
    register: [u8; 16],
}

impl Cfb8 {
    fn new(secret: [u8; 16]) -> Cfb8 {
        Cfb8 {
            cipher: Aes128::new(&secret.into()),
            register: secret,
        }
    }

    fn next(&mut self, byte: u8, encrypting: bool) -> u8 {
        let mut block = self.register.into();
        self.cipher.encrypt_block(&mut block);
        let output = byte ^ block[0];
        self.register.rotate_left(1);
        self.register[15] = if encrypting { output } else { byte };
        output
    }

    fn seal(&mut self, bytes: &[u8]) -> Vec<u8> {
        bytes.iter().map(|&byte| self.next(byte, true)).collect()
    }

    fn open(&mut self, bytes: &mut [u8]) {
        for byte in bytes {
            *byte = self.next(*byte, false);
        }
    }
}

struct Request {
    der: Vec<u8>,
    challenge: Vec<u8>,
    authenticate: bool,
}

impl Request {
    fn read(body: &[u8]) -> Request {
        assert_eq!(body.len(), 171);
        assert_eq!(body[0], 0, "identifiant de serveur vide");
        assert_eq!(body[1..3], [0xa2, 0x01]);
        assert_eq!(body[165], 4);
        Request {
            der: body[3..165].to_vec(),
            challenge: body[166..170].to_vec(),
            authenticate: body[170] == 1,
        }
    }

    fn seal(&self, message: &[u8]) -> Vec<u8> {
        let modulus = BoxedUint::from_be_slice(&self.der[29..157], 1024).unwrap();
        let key = PublicKey::new(modulus, BoxedUint::from(65537u32)).unwrap();
        let mut rng = SystemRandom;
        key.encrypt(&mut rng, Pkcs1v15Encrypt, message).unwrap()
    }

    fn answer(&self, secret: &[u8]) -> Vec<u8> {
        key_packet(&self.seal(secret), &self.seal(&self.challenge))
    }
}

struct SystemRandom;

impl rsa::rand_core::TryRng for SystemRandom {
    type Error = std::convert::Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        Ok(u32::from_ne_bytes(random_challenge().unwrap()))
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        Ok(u64::from(self.try_next_u32()?) << 32 | u64::from(self.try_next_u32()?))
    }

    fn try_fill_bytes(&mut self, bytes: &mut [u8]) -> Result<(), Self::Error> {
        for piece in bytes.chunks_mut(4) {
            piece.copy_from_slice(&random_challenge().unwrap()[..piece.len()]);
        }
        Ok(())
    }
}

impl rsa::rand_core::TryCryptoRng for SystemRandom {}

fn random_secret() -> [u8; 16] {
    let mut secret = [0; 16];
    for piece in secret.chunks_mut(4) {
        piece.copy_from_slice(&random_challenge().unwrap());
    }
    secret
}

fn key_packet(secret: &[u8], challenge: &[u8]) -> Vec<u8> {
    let mut body = vec![0x01];
    for field in [secret, challenge] {
        write_var_int(field.len() as i32, &mut body);
        body.extend_from_slice(field);
    }
    body
}

fn hello_packet(name: &str) -> Vec<u8> {
    let mut body = vec![0x00];
    write_string(name, &mut body);
    body.extend_from_slice(&[0u8; 16]);
    body
}

struct Client {
    stream: TcpStream,
    ciphers: Option<(Cfb8, Cfb8)>,
    buf: Vec<u8>,
}

impl Client {
    async fn open(addr: SocketAddr, intent: i32) -> Client {
        let mut client = Client {
            stream: TcpStream::connect(addr).await.unwrap(),
            ciphers: None,
            buf: Vec::new(),
        };
        let mut body = vec![0x00];
        write_var_int(777, &mut body);
        write_string("127.0.0.1", &mut body);
        body.extend_from_slice(&25565u16.to_be_bytes());
        write_var_int(intent, &mut body);
        client.send_plain(&body).await;
        client
    }

    async fn hello(addr: SocketAddr, name: &str) -> (Client, Request) {
        let mut client = Client::open(addr, 2).await;
        client.send_plain(&hello_packet(name)).await;
        let (id, body) = client.plain().await.expect("demande de chiffrement");
        assert_eq!(id, 0x01);
        (client, Request::read(&body))
    }

    async fn encrypted(addr: SocketAddr, name: &str) -> (Client, Request, [u8; 16]) {
        let (mut client, request) = Client::hello(addr, name).await;
        let secret = random_secret();
        client.send_plain(&request.answer(&secret)).await;
        client.start_encryption(secret);
        (client, request, secret)
    }

    fn start_encryption(&mut self, secret: [u8; 16]) {
        assert!(self.buf.is_empty(), "rien en clair après la demande");
        self.ciphers = Some((Cfb8::new(secret), Cfb8::new(secret)));
    }

    async fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        match &mut self.ciphers {
            Some((sealing, _)) => self.stream.write_all(&sealing.seal(bytes)).await,
            None => self.stream.write_all(bytes).await,
        }
    }

    async fn send_plain(&mut self, body: &[u8]) {
        self.write(&encode_frame(body)).await.unwrap();
    }

    async fn send(&mut self, id: i32, payload: &[u8]) {
        let mut body = Vec::new();
        write_var_int(id, &mut body);
        body.extend_from_slice(payload);
        let frame = encode_compressed_frame(&body, CLIENT_THRESHOLD);
        self.write(&frame).await.unwrap();
    }

    async fn fill(&mut self) -> bool {
        let mut chunk = [0u8; 16384];
        let read = timeout(STEP, self.stream.read(&mut chunk))
            .await
            .expect("lecture dans le délai")
            .unwrap_or(0);
        if let Some((_, opening)) = &mut self.ciphers {
            opening.open(&mut chunk[..read]);
        }
        self.buf.extend_from_slice(&chunk[..read]);
        read > 0
    }

    async fn plain(&mut self) -> Option<(i32, Vec<u8>)> {
        loop {
            let decoded = decode_frame(&self.buf).unwrap();
            if let Some((body, consumed)) = decoded {
                let (id, header) = read_var_int(body).unwrap().unwrap();
                let payload = body[header..].to_vec();
                self.buf.drain(..consumed);
                return Some((id, payload));
            }
            if !self.fill().await {
                return None;
            }
        }
    }

    async fn next(&mut self) -> Option<(i32, Vec<u8>)> {
        loop {
            if let Some((body, consumed)) = decode_compressed_frame(&self.buf, 0).unwrap() {
                self.buf.drain(..consumed);
                let (id, header) = read_var_int(&body).unwrap().unwrap();
                return Some((id, body[header..].to_vec()));
            }
            if !self.fill().await {
                return None;
            }
        }
    }

    async fn until(&mut self, wanted: i32) -> Vec<u8> {
        let search = async {
            loop {
                let (id, payload) = self.next().await.expect("connexion encore ouverte");
                if id == wanted {
                    return payload;
                }
            }
        };
        timeout(STEP, search).await.expect("trame attendue")
    }

    async fn refusal(&mut self) -> String {
        let (id, body) = self.plain().await.expect("login_disconnect attendu");
        assert_eq!(id, 0x00);
        assert!(self.is_closed().await);
        read_string(&body, MAX_STRING_LEN).unwrap().unwrap().0
    }

    async fn is_closed(&mut self) -> bool {
        let closing = async {
            while self.fill().await {}
            self.buf.is_empty()
        };
        timeout(PROMPT, closing).await.unwrap_or(false)
    }

    async fn finish_login(&mut self) -> (u128, String) {
        let (id, _) = self.plain().await.unwrap();
        assert_eq!(id, 0x03, "set_compression attendu");
        let (id, body) = self.next().await.unwrap();
        assert_eq!(id, 0x02, "login_finished attendu");
        let uuid = u128::from_be_bytes(body[..16].try_into().unwrap());
        let (name, _) = read_string(&body[16..], 16).unwrap().unwrap();
        self.send(0x03, &[]).await;
        (uuid, name)
    }

    async fn configure(&mut self) {
        self.until(0x0F).await;
        let mut packs = Vec::new();
        write_var_int(1, &mut packs);
        for text in ["minecraft", "core", "26.3"] {
            write_string(text, &mut packs);
        }
        self.send(0x07, &packs).await;
        for _ in 0..network_data().registries.len() {
            self.until(0x07).await;
        }
        self.until(0x03).await;
        self.send(0x03, &[]).await;
    }

    async fn enter(addr: SocketAddr, name: &str) -> Client {
        let (mut client, _, _) = Client::encrypted(addr, name).await;
        client.finish_login().await;
        client.configure().await;
        client.until(play_cb::TAB_LIST).await;
        client.send(play_sb::PLAYER_LOADED, &[]).await;
        client
    }
}

fn translated(key: &str) -> String {
    format!("{{\"translate\":\"{key}\"}}")
}

#[tokio::test]
async fn an_offline_player_plays_on_an_encrypted_stream() {
    let keep_alive = KeepAliveConfig {
        interval: Duration::from_millis(200),
        timeout: Duration::from_secs(20),
        check_period: Duration::from_millis(50),
    };
    let server = Server::start_with("jeu", HIDDEN, keep_alive, None).await;
    let (mut client, request, _) = Client::encrypted(server.addr, "Verdi").await;
    assert!(!request.authenticate);
    let (uuid, name) = client.finish_login().await;
    assert_eq!((uuid, name.as_str()), (offline_uuid("Verdi"), "Verdi"));
    client.configure().await;
    client.until(play_cb::TAB_LIST).await;
    client.send(play_sb::PLAYER_LOADED, &[]).await;
    for _ in 0..10 {
        let id = client.until(play_cb::KEEP_ALIVE).await;
        client.send(play_sb::KEEP_ALIVE, &id).await;
    }
    drop(client);
    server.stop().await;
}

#[tokio::test]
async fn frames_of_other_tasks_and_disconnections_are_encrypted() {
    let server = Server::start("autres", HIDDEN).await;
    let mut first = Client::enter(server.addr, "Alice").await;
    let mut second = Client::enter(server.addr, "Bob").await;
    first.until(play_cb::PLAYER_INFO_UPDATE).await;
    let mut command = Vec::new();
    write_string("msg Alice coucou", &mut command);
    second.send(play_sb::CHAT_COMMAND, &command).await;
    first.until(play_cb::PLAYER_CHAT).await;

    let _again = Client::enter(server.addr, "Alice").await;
    let mut expected = Vec::new();
    write_nbt(
        &mut expected,
        &Component::translate("multiplayer.disconnect.duplicate_login"),
    );
    assert_eq!(first.until(PLAY_DISCONNECT).await, expected);
    assert!(first.is_closed().await);

    server.stop().await;
    let mut expected = Vec::new();
    write_nbt(
        &mut expected,
        &Component::translate("multiplayer.disconnect.server_shutdown"),
    );
    assert_eq!(second.until(PLAY_DISCONNECT).await, expected);
}

#[tokio::test]
async fn login_order_is_the_vanilla_one() {
    let server = Server::start("ordre", HIDDEN).await;
    let (mut client, request, _) = Client::encrypted(server.addr, "Verdi").await;
    let (id, threshold) = client.plain().await.unwrap();
    assert_eq!((id, threshold), (0x03, vec![0x80, 0x02]));
    assert_eq!(client.next().await.unwrap().0, 0x02);
    let (_, other) = Client::hello(server.addr, "Verdi").await;
    assert_eq!(request.der, other.der, "une clé par démarrage");
    assert_ne!(request.challenge, other.challenge, "un défi par connexion");
}

#[tokio::test]
async fn a_wrong_answer_closes_without_a_word() {
    let server = Server::start("faux", HIDDEN).await;
    let secret = random_secret();
    for attempt in 0..9 {
        let (mut client, request) = Client::hello(server.addr, "Verdi").await;
        let mut wrong = request.challenge.clone();
        wrong[0] ^= 0x80;
        let good = request.seal(&request.challenge);
        let body = match attempt {
            0 => key_packet(&request.seal(&secret), &request.seal(&wrong)),
            1 => key_packet(&request.seal(&secret), &request.seal(&[])),
            2 => key_packet(&request.seal(&secret[..15]), &good),
            3 => key_packet(&request.seal(&[7; 32]), &good),
            4 => key_packet(&secret, &request.challenge),
            5 => key_packet(&[0xff; 128], &good),
            6 => key_packet(&request.seal(&secret), &[0; 128]),
            7 => key_packet(&[1; 129], &good),
            _ => vec![0x01],
        };
        client.send_plain(&body).await;
        assert!(client.is_closed().await, "essai {attempt}");
    }
    server.is_unharmed().await;
}

#[tokio::test]
async fn a_key_out_of_turn_closes_the_connection() {
    let server = Server::start("sequence", HIDDEN).await;

    let mut early = Client::open(server.addr, 2).await;
    early.send_plain(&key_packet(&[1; 128], &[1; 128])).await;
    assert!(early.is_closed().await, "clé avant le nom");

    for body in [hello_packet("Autre"), vec![0x03], vec![0x02, 0x00, 0x00]] {
        let (mut client, _) = Client::hello(server.addr, "Verdi").await;
        client.send_plain(&body).await;
        assert!(
            client.is_closed().await,
            "autre paquet à la place de la clé"
        );
    }

    let (mut twice, request) = Client::hello(server.addr, "Verdi").await;
    let frame = encode_frame(&request.answer(&random_secret()));
    twice.write(&[frame.clone(), frame].concat()).await.unwrap();
    assert!(twice.is_closed().await, "deux clés d'un coup");

    let (mut later, request, secret) = Client::encrypted(server.addr, "Verdi").await;
    let (id, _) = later.plain().await.unwrap();
    assert_eq!(id, 0x03);
    assert_eq!(later.next().await.unwrap().0, 0x02);
    let again = encode_compressed_frame(&request.answer(&secret), CLIENT_THRESHOLD);
    later.write(&again).await.unwrap();
    while later.fill().await {}
    server.is_unharmed().await;
}

#[tokio::test]
async fn an_oversized_login_frame_is_refused_before_its_body() {
    let server = Server::start("gros", HIDDEN).await;
    for announced in [2049, 2_097_151, i32::MAX, -1] {
        let (mut client, _) = Client::hello(server.addr, "Verdi").await;
        let mut header = Vec::new();
        write_var_int(announced, &mut header);
        client.write(&header).await.unwrap();
        assert!(client.is_closed().await, "{announced}");
    }
    server.is_unharmed().await;
}

#[tokio::test]
async fn login_time_is_bounded_even_when_the_client_drips() {
    let budget = Duration::from_secs(2);
    let server = Server::start_with("lent", HIDDEN, KeepAliveConfig::default(), Some(budget)).await;
    let slow = translated("multiplayer.disconnect.slow_login");

    let silent = async {
        let started = Instant::now();
        let (mut client, _) = Client::hello(server.addr, "Muet").await;
        assert_eq!(client.refusal().await, slow);
        assert!(started.elapsed() < budget + PROMPT);
    };
    let dripping = async {
        let started = Instant::now();
        let (mut client, request) = Client::hello(server.addr, "Goutte").await;
        for byte in encode_frame(&request.answer(&random_secret())) {
            client.write(&[byte]).await.unwrap();
            let pause = Duration::from_millis(100);
            if timeout(pause, client.fill()).await.is_ok() {
                break;
            }
        }
        assert_eq!(client.refusal().await, slow);
        assert!(started.elapsed() < budget * 2 + PROMPT);
    };
    let nameless = async {
        let mut client = Client::open(server.addr, 2).await;
        assert_eq!(client.refusal().await, slow);
    };
    let mute = async {
        let mut client = Client {
            stream: TcpStream::connect(server.addr).await.unwrap(),
            ciphers: None,
            buf: Vec::new(),
        };
        assert!(client.is_closed().await);
    };
    let unacknowledged = async {
        let (mut client, _, _) = Client::encrypted(server.addr, "Distrait").await;
        assert_eq!(client.plain().await.unwrap().0, 0x03);
        assert_eq!(client.next().await.unwrap().0, 0x02);
        let (id, reason) = client.next().await.unwrap();
        assert_eq!(id, 0x00);
        assert_eq!(read_string(&reason, 1024).unwrap().unwrap().0, slow);
    };
    tokio::join!(silent, dripping, nameless, mute, unacknowledged);
    server.is_unharmed().await;
}
