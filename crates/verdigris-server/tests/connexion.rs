use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once};

use aes::Aes128;
use aes::cipher::{BlockCipherEncrypt, KeyInit};
use rsa::{BoxedUint, Pkcs1v15Encrypt, PublicKey};
use sha1::{Digest, Sha1};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant, timeout};

use verdigris_protocol::crypt::random_challenge;
use verdigris_protocol::play::packet_ids::{clientbound as play_cb, serverbound as play_sb};
use verdigris_protocol::{
    Component, DISGUISED_CHAT, MAX_STRING_LEN, decode_compressed_frame, decode_frame,
    encode_compressed_frame, encode_frame, network_data, offline_uuid, read_string, read_var_int,
    write_nbt, write_string, write_var_int,
};
use verdigris_server::{
    KeepAliveConfig, PROPERTIES_FILE, ServerConfig, log_filter, run_configured,
};

const STEP: Duration = Duration::from_secs(30);
const PROMPT: Duration = Duration::from_secs(5);
const CLIENT_THRESHOLD: usize = 256;
const PLAY_DISCONNECT: i32 = 0x20;
const HIDDEN: &str = "level-type=minecraft\\:flat\nwhite-list=false\nonline-mode=false\n\
                      verdigris-encrypt-offline=true\n";

const NOTCH: u128 = 0x069a79f4_44e9_4726_a5be_fca90e38aaf5;
const NOTCH_FILE: &str = "069a79f4-44e9-4726-a5be-fca90e38aaf5.dat";
const NOTCH_OP: &str = r#"[{"uuid":"069a79f4-44e9-4726-a5be-fca90e38aaf5","name":"Notch","level":4,"bypassesPlayerLimit":false}]"#;
const UNVERIFIED: &str = "multiplayer.disconnect.unverified_username";
const UNAVAILABLE: &str = "multiplayer.disconnect.authservers_down";

static ROOT_SEQ: AtomicU64 = AtomicU64::new(0);
static PANICS: AtomicUsize = AtomicUsize::new(0);
static WATCH_PANICS: Once = Once::new();

fn new_root(tag: &str) -> PathBuf {
    let seq = ROOT_SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "verdigris-connexion-{}-{tag}-{seq}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

struct Reply {
    delay: Duration,
    text: String,
}

fn reply(code: u16, body: &str) -> Reply {
    Reply {
        delay: Duration::ZERO,
        text: format!(
            "HTTP/1.1 {code} X\r\nLocation: /ailleurs\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    }
}

struct Accounts {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<String>>>,
    task: JoinHandle<()>,
}

impl Drop for Accounts {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Accounts {
    async fn start(answer: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Accounts {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (log, answer) = (Arc::clone(&seen), Arc::new(answer));
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (log, answer) = (Arc::clone(&log), Arc::clone(&answer));
                tokio::spawn(async move {
                    let (mut request, mut chunk) = (Vec::new(), [0u8; 1024]);
                    while !request.ends_with(b"\r\n\r\n") {
                        match stream.read(&mut chunk).await {
                            Ok(read) if read > 0 => request.extend_from_slice(&chunk[..read]),
                            _ => return,
                        }
                    }
                    let request = String::from_utf8(request).unwrap();
                    let line = request.lines().next().unwrap().to_owned();
                    let Reply { delay, text } = answer(&line);
                    log.lock().unwrap().push(line);
                    tokio::time::sleep(delay).await;
                    let _ = stream.write_all(text.as_bytes()).await;
                    let _ = stream.read(&mut chunk).await;
                });
            }
        });
        Accounts { addr, seen, task }
    }

    fn properties(&self, more: &str) -> String {
        online(self.addr, more)
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

fn online(services: SocketAddr, more: &str) -> String {
    format!(
        "level-type=minecraft\\:flat\nwhite-list=false\nonline-mode=true\n\
         session-server-url=http://{services}\nprofile-server-url=http://{services}/\n{more}"
    )
}

fn notch(name: &str) -> String {
    account(NOTCH, name, "dGV4dHVyZQ==", "c2lnbmF0dXJl")
}

fn account(uuid: u128, name: &str, skin: &str, signature: &str) -> String {
    format!(
        r#"{{"id":"{uuid:032x}","name":"{name}","properties":[{{"name":"textures","value":"{skin}","signature":"{signature}"}}],"profileActions":[]}}"#
    )
}

fn expected_hash(secret: &[u8], der: &[u8]) -> String {
    let mut digest = Sha1::digest([secret, der].concat()).to_vec();
    let negative = digest[0] >= 0x80;
    if negative {
        let mut carry = true;
        for byte in digest.iter_mut().rev() {
            let (sum, overflow) = (!*byte).overflowing_add(u8::from(carry));
            (*byte, carry) = (sum, overflow);
        }
    }
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let sign = if negative { "-" } else { "" };
    format!("{sign}{}", hex.trim_start_matches('0'))
}

fn dashed(uuid: u128) -> String {
    let hex = format!("{uuid:032x}");
    [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ]
    .join("-")
}

fn player_files(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root.join("world/players/data")) else {
        return Vec::new();
    };
    entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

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
        Server::start_in(new_root(tag), properties, keep_alive, login_budget).await
    }

    async fn start_in(
        root: PathBuf,
        properties: &str,
        keep_alive: KeepAliveConfig,
        login_budget: Option<Duration>,
    ) -> Server {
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

    async fn command(&mut self, text: &str) {
        let mut command = Vec::new();
        write_string(text, &mut command);
        self.send(play_sb::CHAT_COMMAND, &command).await;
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
    second.command("msg Alice coucou").await;
    let whisper = first.until(DISGUISED_CHAT).await;
    assert!(contains(&whisper, "coucou"));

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
async fn waiting_connections_are_counted_by_address_and_players_are_not() {
    let properties = format!("{HIDDEN}verdigris-pending-per-address=1\n");
    let server = Server::start("attente", &properties).await;
    let alice = Client::enter(server.addr, "Alice").await;
    let idle = TcpStream::connect(server.addr).await.unwrap();
    let mut refused = TcpStream::connect(server.addr).await.unwrap();
    let read = timeout(PROMPT, refused.read(&mut [0; 16])).await.unwrap();
    assert!(matches!(read, Ok(0) | Err(_)));
    drop(idle);
    let freed = async {
        loop {
            let mut retry = TcpStream::connect(server.addr).await.unwrap();
            if timeout(Duration::from_millis(200), retry.read(&mut [0; 16]))
                .await
                .is_err()
            {
                return;
            }
        }
    };
    timeout(STEP, freed).await.unwrap();
    drop(alice);
    server.stop().await;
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

#[tokio::test]
async fn a_verified_account_enters_with_its_real_identity() {
    let accounts = Accounts::start(|_| reply(200, &notch("Notch"))).await;
    let mut server = Server::start("reel", &accounts.properties("")).await;
    let (mut client, request, secret) = Client::encrypted(server.addr, "notch").await;
    assert!(request.authenticate);

    assert_eq!(client.plain().await.unwrap().0, 0x03);
    let (id, body) = client.next().await.unwrap();
    assert_eq!(id, 0x02);
    let mut expected = NOTCH.to_be_bytes().to_vec();
    write_string("notch", &mut expected);
    expected.push(1);
    for text in ["textures", "dGV4dHVyZQ=="] {
        write_string(text, &mut expected);
    }
    expected.push(1);
    write_string("c2lnbmF0dXJl", &mut expected);
    assert_eq!(body[..expected.len()], expected);
    assert_eq!(body.len(), expected.len() + 16, "identifiant de session");

    client.send(0x03, &[]).await;
    client.configure().await;
    let login = client.until(play_cb::LOGIN).await;
    assert!(login.ends_with(&[1, 0]), "comptes vérifiés, chat non signé");
    client.until(play_cb::TAB_LIST).await;
    let hash = expected_hash(&secret, &request.der);
    assert_eq!(
        accounts.seen(),
        [format!(
            "GET /session/minecraft/hasJoined?username=notch&serverId={hash} HTTP/1.1"
        )]
    );

    drop(client);
    server.stop.take().unwrap().send(()).unwrap();
    timeout(STEP, &mut server.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(player_files(&server.root), [NOTCH_FILE]);
}

#[tokio::test]
async fn the_address_is_checked_only_on_demand() {
    let accounts = Accounts::start(|_| reply(200, &notch("Notch"))).await;
    let properties = accounts.properties("prevent-proxy-connections=true\n");
    let server = Server::start("adresse", &properties).await;
    let (mut client, request, secret) = Client::encrypted(server.addr, "Notch").await;
    assert_eq!(client.finish_login().await, (NOTCH, "Notch".to_owned()));
    let hash = expected_hash(&secret, &request.der);
    assert_eq!(
        accounts.seen(),
        [format!(
            "GET /session/minecraft/hasJoined?username=Notch&serverId={hash}&ip=127.0.0.1 HTTP/1.1"
        )]
    );
}

#[tokio::test]
async fn a_doubtful_answer_never_lets_anyone_in() {
    let bad_property = r#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Notch","properties":[{"name":"textures"}]}"#;
    let huge = format!("{}{}", notch("Notch"), " ".repeat(1024 * 1024));
    let good = notch("Notch");
    let cases = [
        (204, "", UNVERIFIED),
        (400, good.as_str(), UNVERIFIED),
        (403, good.as_str(), UNVERIFIED),
        (404, good.as_str(), UNVERIFIED),
        (429, "", UNVERIFIED),
        (200, r#"{"name":"Notch"}"#, UNVERIFIED),
        (200, r#"{"id":"zz","name":"Notch"}"#, UNVERIFIED),
        (
            200,
            r#"{"id":"069a79f444e94726a5befca90e38aaf5"}"#,
            UNVERIFIED,
        ),
        (200, &notch("Autre"), UNVERIFIED),
        (201, good.as_str(), UNAVAILABLE),
        (302, good.as_str(), UNAVAILABLE),
        (500, good.as_str(), UNAVAILABLE),
        (503, "", UNAVAILABLE),
        (200, "", UNVERIFIED),
        (200, "<html>", UNVERIFIED),
        (200, "[]", UNVERIFIED),
        (200, bad_property, UNAVAILABLE),
        (200, huge.as_str(), UNAVAILABLE),
    ]
    .map(|(code, body, reason)| (code, body.to_owned(), reason));
    let replies: Vec<_> = cases
        .iter()
        .map(|(code, body, _)| (*code, body.clone()))
        .collect();
    let turn = AtomicUsize::new(0);
    let accounts = Accounts::start(move |_| {
        let (code, body) = &replies[turn.fetch_add(1, Ordering::Relaxed)];
        reply(*code, body)
    })
    .await;
    let server = Server::start("doute", &accounts.properties("")).await;
    for (case, (code, _, reason)) in cases.iter().enumerate() {
        let (mut client, _, _) = Client::encrypted(server.addr, "Notch").await;
        let refusal = client.refusal().await;
        assert_eq!(refusal, translated(reason), "cas {case}, réponse {code}");
    }
    assert_eq!(accounts.seen().len(), cases.len(), "ni reprise ni renvoi");
    server.is_unharmed().await;
    assert!(player_files(&server.root).is_empty());
    assert!(!server.root.join("usercache.json").exists());
}

#[tokio::test]
async fn an_unreachable_session_server_is_a_refusal() {
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = closed.local_addr().unwrap();
    drop(closed);
    let accounts = Accounts::start(|_| reply(200, &notch("Notch"))).await;
    let clear_behind_https = accounts.properties("").replace("http://", "https://");
    for properties in [online(addr, ""), clear_behind_https] {
        let server = Server::start("injoignable", &properties).await;
        let (mut client, _, _) = Client::encrypted(server.addr, "Notch").await;
        assert_eq!(client.refusal().await, translated(UNAVAILABLE));
        server.is_unharmed().await;
    }
    assert!(accounts.seen().is_empty());
}

#[tokio::test]
async fn a_slow_session_server_is_a_refusal() {
    let accounts = Accounts::start(|line| {
        let mut late = reply(200, &notch("Notch"));
        if line.contains("username=Notch&") {
            late.delay = Duration::from_secs(25);
        } else {
            late.text.truncate(late.text.len() - 1);
        }
        late
    })
    .await;
    let server = Server::start("lenteur", &accounts.properties("")).await;
    let refused = async |name: &str| {
        let started = Instant::now();
        let (mut client, _, _) = Client::encrypted(server.addr, name).await;
        assert_eq!(client.refusal().await, translated(UNAVAILABLE), "{name}");
        assert!(started.elapsed() < Duration::from_secs(20), "{name}");
    };
    tokio::join!(refused("Notch"), refused("notch"));
    server.is_unharmed().await;
}

#[tokio::test]
async fn a_client_that_does_not_wait_for_the_check_is_dropped() {
    let accounts = Accounts::start(|_| Reply {
        delay: Duration::from_secs(3),
        ..reply(200, &notch("Notch"))
    })
    .await;
    let server = Server::start("impatient", &accounts.properties("")).await;
    let secret = random_secret();

    let (mut twice, request) = Client::hello(server.addr, "Notch").await;
    let answer = request.answer(&secret);
    twice.send_plain(&answer).await;
    twice.start_encryption(secret);
    tokio::time::sleep(Duration::from_millis(500)).await;
    twice.send_plain(&answer).await;
    assert!(twice.is_closed().await, "clé répétée pendant l'appel");

    let (gone, _, _) = Client::encrypted(server.addr, "Notch").await;
    drop(gone);
    tokio::time::sleep(Duration::from_secs(4)).await;
    server.is_unharmed().await;
    assert!(player_files(&server.root).is_empty());
}

#[tokio::test]
async fn signed_skins_reach_every_player() {
    let accounts = Accounts::start(|line| {
        if line.contains("username=Alice&") {
            reply(200, &account(0xa11ce, "Alice", "cGVhdS1h", "c2lnbi1h"))
        } else {
            reply(200, &account(0xb0b, "Bob", "cGVhdS1i", "c2lnbi1i"))
        }
    })
    .await;
    let server = Server::start("apparences", &accounts.properties("")).await;
    let mut alice = Client::enter(server.addr, "Alice").await;
    let (mut bob, _, _) = Client::encrypted(server.addr, "Bob").await;
    assert_eq!(bob.finish_login().await, (0xb0b, "Bob".to_owned()));
    bob.configure().await;

    let listing = bob.until(play_cb::PLAYER_INFO_UPDATE).await;
    for text in ["cGVhdS1h", "c2lnbi1h", "cGVhdS1i", "c2lnbi1i"] {
        assert!(contains(&listing, text), "{text} chez Bob");
    }
    loop {
        let update = alice.until(play_cb::PLAYER_INFO_UPDATE).await;
        if contains(&update, "Bob") {
            assert!(contains(&update, "cGVhdS1i") && contains(&update, "c2lnbi1i"));
            break;
        }
    }
}

#[tokio::test]
async fn lists_follow_the_verified_identifier() {
    let accounts = Accounts::start(|line| {
        let name = line.split(['=', '&']).nth(1).unwrap();
        let uuid = match name {
            "Admis" => 0xa,
            "Banni" => 0xb,
            _ => 0xc,
        };
        reply(200, &account(uuid, name, "", ""))
    })
    .await;
    let root = new_root("listes");
    let listed = [
        (0xa, "AncienNom"),
        (0xb, "Banni"),
        (offline_uuid("Usurpateur"), "Usurpateur"),
    ]
    .map(|(uuid, name)| format!(r#"{{"uuid":"{}","name":"{name}"}}"#, dashed(uuid)));
    std::fs::write(
        root.join("whitelist.json"),
        format!("[{}]", listed.join(",")),
    )
    .unwrap();
    std::fs::write(
        root.join("banned-players.json"),
        format!(
            r#"[{{"uuid":"{}","name":"AutreNom","created":"2026-01-01 00:00:00 +0000","source":"Server","expires":"forever","reason":"non"}}]"#,
            dashed(0xb)
        ),
    )
    .unwrap();
    let properties = accounts
        .properties("")
        .replace("white-list=false", "white-list=true");
    let server = Server::start_in(root, &properties, KeepAliveConfig::default(), None).await;

    let (mut client, _, _) = Client::encrypted(server.addr, "Admis").await;
    assert_eq!(client.finish_login().await, (0xa, "Admis".to_owned()));
    let (mut client, _, _) = Client::encrypted(server.addr, "Banni").await;
    let refusal = client.refusal().await;
    assert!(
        refusal.contains("multiplayer.disconnect.banned"),
        "{refusal}"
    );
    let (mut client, _, _) = Client::encrypted(server.addr, "Usurpateur").await;
    assert_eq!(
        client.refusal().await,
        translated("multiplayer.disconnect.not_whitelisted"),
        "un UUID hors ligne ne donne aucun droit"
    );
}

#[tokio::test]
async fn unknown_players_are_named_by_the_profile_service() {
    let accounts = Accounts::start(|line| match line.split('/').nth(4) {
        Some("jeb_ HTTP") => reply(
            200,
            r#"{"id":"853c80ef3c3749fdaa49938b674adae6","name":"Jeb_"}"#,
        ),
        Some("Panne HTTP") => reply(500, &notch("Panne")),
        Some("Autre HTTP") => reply(200, &notch("Notch")),
        Some("Personne HTTP") => reply(404, ""),
        _ => reply(200, &notch("Notch")),
    })
    .await;
    let root = new_root("profils");
    std::fs::write(root.join("ops.json"), NOTCH_OP).unwrap();
    let list = root.join("whitelist.json");
    let server = Server::start_in(
        root,
        &accounts.properties(""),
        KeepAliveConfig::default(),
        None,
    )
    .await;
    let mut chief = Client::enter(server.addr, "Notch").await;
    let mut say = async |command: &str, wanted: &str| {
        chief.command(command).await;
        loop {
            let line = chief.until(play_cb::SYSTEM_CHAT).await;
            if contains(&line, wanted) {
                break;
            }
        }
    };
    for name in ["Panne", "Autre", "Personne"] {
        say(&format!("whitelist add {name}"), "argument.player.unknown").await;
    }
    assert!(!std::fs::read_to_string(&list).is_ok_and(|text| text.contains("name")));
    say("whitelist add jeb_", "commands.whitelist.add.success").await;
    let text = std::fs::read_to_string(&list).unwrap();
    assert!(
        text.contains("853c80ef-3c37-49fd-aa49-938b674adae6") && text.contains("\"Jeb_\""),
        "{text}"
    );
    let asked: Vec<_> = accounts.seen().split_off(1);
    assert_eq!(
        asked,
        ["Panne", "Autre", "Personne", "jeb_"]
            .map(|name| format!("GET /users/profiles/minecraft/{name} HTTP/1.1"))
    );
}

#[tokio::test]
async fn a_slow_profile_service_does_not_hold_the_author() {
    let accounts = Accounts::start(|line| {
        let mut found = reply(200, &notch("Notch"));
        if line.contains("/Lent ") {
            found = reply(200, &account(0x1e47, "Lent", "", ""));
            found.delay = Duration::from_secs(2);
        }
        found
    })
    .await;
    let root = new_root("patience");
    std::fs::write(root.join("ops.json"), NOTCH_OP).unwrap();
    let list = root.join("whitelist.json");
    let server = Server::start_in(
        root,
        &accounts.properties(""),
        KeepAliveConfig::default(),
        None,
    )
    .await;
    let mut chief = Client::enter(server.addr, "Notch").await;
    for command in [
        "whitelist add Lent",
        "whitelist remove Lent",
        "deop Notch",
        "whitelist add Suivant",
        "list",
    ] {
        chief.command(command).await;
    }
    let mut question = vec![7];
    write_string("/gamemode c", &mut question);
    chief.send(play_sb::COMMAND_SUGGESTION, &question).await;
    let proposed = loop {
        let (id, payload) = chief.next().await.expect("connexion encore ouverte");
        assert_ne!(id, play_cb::SYSTEM_CHAT, "la complétion n'attend personne");
        if id == play_cb::COMMAND_SUGGESTIONS {
            break payload;
        }
    };
    assert!(contains(&proposed, "creative"));
    for expected in [
        "commands.whitelist.add.success",
        "commands.whitelist.remove.success",
        "commands.deop.success",
        "command.unknown.command",
        "command.context.here",
        "commands.list.players",
    ] {
        let line = chief.until(play_cb::SYSTEM_CHAT).await;
        assert!(
            contains(&line, expected),
            "{expected} attendu, reçu {}",
            String::from_utf8_lossy(&line)
        );
    }
    assert!(!std::fs::read_to_string(&list).unwrap().contains("name"));
    assert!(!accounts.seen().iter().any(|line| line.contains("Suivant")));
}

#[tokio::test]
async fn an_offline_server_asks_nobody() {
    let accounts = Accounts::start(|_| reply(200, &notch("Notch"))).await;
    let root = new_root("muet");
    let properties = accounts
        .properties("verdigris-encrypt-offline=true\n")
        .replace("online-mode=true", "online-mode=false");
    let list = root.join("whitelist.json");
    let uuid = dashed(offline_uuid("Notch"));
    std::fs::write(
        root.join("ops.json"),
        format!(r#"[{{"uuid":"{uuid}","name":"Notch","level":4,"bypassesPlayerLimit":false}}]"#),
    )
    .unwrap();
    let server = Server::start_in(root, &properties, KeepAliveConfig::default(), None).await;
    let mut chief = Client::enter(server.addr, "Notch").await;
    chief.command("whitelist add jeb_").await;
    loop {
        let line = chief.until(play_cb::SYSTEM_CHAT).await;
        if contains(&line, "commands.whitelist.add.success") {
            break;
        }
    }
    assert!(std::fs::read_to_string(&list).unwrap().contains("jeb_"));
    assert!(accounts.seen().is_empty());
}

#[derive(Clone, Default)]
struct Journal(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Journal {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Journal {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

fn listen() -> (Journal, tracing::subscriber::DefaultGuard) {
    let journal = Journal::default();
    let writer = journal.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    (journal, tracing::subscriber::set_default(subscriber))
}

#[tokio::test]
async fn the_journal_names_the_active_mode() {
    let accounts = Accounts::start(|_| reply(204, "")).await;
    let clear = HIDDEN.replace("offline=true", "offline=false");
    for (properties, mode, exposed) in [
        (
            accounts.properties(""),
            "mode en ligne actif (online-mode=true)",
            false,
        ),
        (
            HIDDEN.to_owned(),
            "mode hors ligne actif (online-mode=false): connexions chiffrées",
            true,
        ),
        (
            clear,
            "mode hors ligne actif (online-mode=false): connexions en clair",
            true,
        ),
    ] {
        let (journal, _guard) = listen();
        let server = Server::start("mode", &properties).await;
        status(server.addr).await;
        let text = journal.text();
        let told = |level: &str, message: &str| {
            text.lines()
                .any(|line| line.contains(level) && line.contains(message))
        };
        assert!(told(" INFO ", mode), "{text}");
        let warning = "n'importe qui peut entrer sous le pseudo d'un joueur autorisé";
        assert_eq!(told(" WARN ", warning), exposed, "{text}");
    }
}

#[tokio::test]
async fn players_left_behind_are_announced() {
    let accounts = Accounts::start(|_| reply(204, "")).await;
    let online = accounts.properties("");
    let offline = online.replace("online-mode=true", "online-mode=false");
    let old = [offline_uuid("Alice"), offline_uuid("Bob")];
    for (properties, players, announced) in [
        (&online, &[old[0], old[1], NOTCH][..], true),
        (&online, &[NOTCH][..], false),
        (&online, &[][..], false),
        (&offline, &old[..], false),
    ] {
        let root = new_root("anciens");
        let data = root.join("world/players/data");
        std::fs::create_dir_all(&data).unwrap();
        for &uuid in players {
            std::fs::write(data.join(format!("{}.dat", dashed(uuid))), "").unwrap();
            std::fs::write(data.join(format!("{}.dat_old", dashed(uuid))), "").unwrap();
        }
        let (journal, _guard) = listen();
        let server = Server::start_in(root, properties, KeepAliveConfig::default(), None).await;
        status(server.addr).await;
        let text = journal.text();
        let warning = text
            .lines()
            .find(|line| line.contains("joueurs enregistrés hors ligne"));
        assert_eq!(warning.is_some(), announced, "{text}");
        if let Some(line) = warning {
            assert!(
                line.contains(" WARN ") && line.contains("joueurs=2"),
                "{line}"
            );
        }
    }
}

#[tokio::test]
async fn no_secret_reaches_the_most_verbose_journal() {
    let journal = Journal::default();
    let writer = journal.clone();
    tracing_subscriber::fmt()
        .with_env_filter(log_filter(Some("trace")))
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();
    let accounts = Accounts::start(|line| {
        if line.contains("username=Notch&") {
            reply(200, &notch("Notch"))
        } else {
            reply(500, "")
        }
    })
    .await;
    let server = Server::start("journal", &accounts.properties("")).await;
    let (mut accepted, request, secret) = Client::encrypted(server.addr, "Notch").await;
    accepted.finish_login().await;
    let (mut refused, other_request, other_secret) = Client::encrypted(server.addr, "Refus").await;
    refused.refusal().await;

    let text = journal.text();
    assert!(text.contains("compte vérifié"), "journal en service");
    assert!(text.contains("vérification impossible"));
    assert!(!text.contains("hasJoined"));
    for (request, secret) in [(request, secret), (other_request, other_secret)] {
        assert!(!text.contains(&expected_hash(&secret, &request.der)));
        for hidden in [&secret[..], &request.challenge] {
            let hex: String = hidden.iter().map(|byte| format!("{byte:02x}")).collect();
            assert!(!text.to_lowercase().contains(&hex));
            assert!(!text.contains(format!("{hidden:?}").trim_matches(['[', ']'])));
        }
    }
}

#[tokio::test]
async fn an_unusable_session_address_prevents_the_start() {
    for url in [
        "exemple.test",
        "ftp://exemple.test",
        "https://a:b@exemple.test",
    ] {
        let properties = format!("online-mode=true\nsession-server-url={url}\n");
        let mut server = Server::start("url", &properties).await;
        let ended = timeout(STEP, &mut server.task).await.unwrap().unwrap();
        assert!(ended.is_err(), "{url}");
    }
}
