mod common;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Duration, timeout};

use verdigris_protocol::play::packet_ids::{clientbound as play_cb, serverbound as play_sb};
use verdigris_protocol::{
    Arg, Bound, CHAT_TYPE_EMOTE_HOLDER, CHAT_TYPE_MSG_INCOMING_HOLDER,
    CHAT_TYPE_MSG_OUTGOING_HOLDER, CHAT_TYPE_SAY_HOLDER, Component, DISGUISED_CHAT,
    decode_compressed_frame, decode_frame, disguised_chat_payload, encode_compressed_frame,
    encode_frame, network_data, offline_uuid, player_display_name, read_string, read_var_int,
    system_chat_payload, write_string, write_var_int,
};
use verdigris_server::{
    KeepAliveConfig, OPS_FILE, PROPERTIES_FILE, ServerConfig, dashed_uuid, run_configured,
};

use common::{NEAR, client_information};

const STEP: Duration = Duration::from_secs(30);
const CLIENT_THRESHOLD: usize = 256;
const DISCONNECT: i32 = 0x20;
const GIFTS: usize = 20;
const QUESTION: i32 = 77;

static ROOT_SEQ: AtomicU64 = AtomicU64::new(0);

struct Server {
    addr: SocketAddr,
    root: PathBuf,
    _stop: oneshot::Sender<()>,
    task: JoinHandle<std::io::Result<()>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn frame(id: i32, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(id, &mut body);
    body.extend_from_slice(payload);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn typed(command: &str) -> Vec<u8> {
    let mut body = Vec::new();
    write_string(command, &mut body);
    frame(play_sb::CHAT_COMMAND, &body)
}

fn question(id: i32, line: &str) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(id, &mut body);
    write_string(line, &mut body);
    frame(play_sb::COMMAND_SUGGESTION, &body)
}

fn contains(bytes: &[u8], wanted: &str) -> bool {
    bytes
        .windows(wanted.len())
        .any(|part| part == wanted.as_bytes())
}

async fn serve(tag: &str, operators: &[&str]) -> Server {
    let seq = ROOT_SEQ.fetch_add(1, Ordering::Relaxed);
    let root = format!("verdigris-commandes-tcp-{}-{tag}-{seq}", std::process::id());
    let root = std::env::temp_dir().join(root);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let operators = operators.iter().map(|name| {
        let uuid = dashed_uuid(offline_uuid(name));
        format!(r#"{{"uuid":"{uuid}","name":"{name}","level":4,"bypassesPlayerLimit":false}}"#)
    });
    let operators = operators.collect::<Vec<_>>().join(",");
    std::fs::write(root.join(OPS_FILE), format!("[{operators}]")).unwrap();
    let properties = "level-type=minecraft\\:flat\nonline-mode=false\nwhite-list=false\n\
                      difficulty=peaceful\n";
    std::fs::write(root.join(PROPERTIES_FILE), properties).unwrap();
    let config = ServerConfig::load(&root).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel();
    let keep_alive = KeepAliveConfig::default();
    let task = tokio::spawn(run_configured(listener, keep_alive, config, async move {
        let _ = stopped.await;
    }));
    Server {
        addr,
        root,
        _stop: stop,
        task,
    }
}

struct Client {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl Client {
    async fn enter(addr: SocketAddr, name: &str) -> Client {
        let mut client = Client {
            stream: TcpStream::connect(addr).await.unwrap(),
            buf: Vec::new(),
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
        client.until(play_cb::TAB_LIST).await;
        client.write(&frame(play_sb::PLAYER_LOADED, &[])).await;
        client
    }

    async fn write(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).await.unwrap();
    }

    async fn fill(&mut self) -> bool {
        let mut chunk = [0; 16 * 1024];
        let read = timeout(STEP, self.stream.read(&mut chunk)).await;
        let read = read.expect("lecture dans le délai").unwrap_or(0);
        self.buf.extend_from_slice(&chunk[..read]);
        read > 0
    }

    async fn accept_compression(&mut self) {
        loop {
            if let Some((_, used)) = decode_frame(&self.buf).unwrap() {
                self.buf.drain(..used);
                return;
            }
            assert!(self.fill().await, "connexion fermée avant la compression");
        }
    }

    async fn next(&mut self) -> Option<(i32, Vec<u8>)> {
        loop {
            if let Some((body, used)) = decode_compressed_frame(&self.buf, 0).unwrap() {
                self.buf.drain(..used);
                let (id, header) = read_var_int(&body).unwrap().unwrap();
                return Some((id, body[header..].to_vec()));
            }
            if !self.fill().await {
                return None;
            }
        }
    }

    async fn until(&mut self, wanted: i32) -> Vec<u8> {
        self.first_of(&[wanted]).await.1
    }

    async fn first_of(&mut self, wanted: &[i32]) -> (i32, Vec<u8>) {
        let search = async {
            loop {
                let (id, payload) = self.next().await.expect("connexion encore ouverte");
                if wanted.contains(&id) {
                    return (id, payload);
                }
            }
        };
        timeout(STEP, search).await.expect("paquet dans le délai")
    }

    async fn run(&mut self, command: &str) {
        self.write(&typed(command)).await;
    }

    async fn hears(&mut self, wanted: &str) -> Vec<u8> {
        let line = self.until(play_cb::SYSTEM_CHAT).await;
        let told = String::from_utf8_lossy(&line);
        assert!(contains(&line, wanted), "{wanted} attendu, reçu {told}");
        line
    }

    async fn suggestions(&mut self, line: &str) -> Vec<String> {
        self.write(&question(QUESTION, line)).await;
        let payload = self.until(play_cb::COMMAND_SUGGESTIONS).await;
        let mut at = 0;
        let mut number = |payload: &[u8]| {
            let (value, read) = read_var_int(&payload[at..]).unwrap().unwrap();
            at += read;
            value
        };
        let [id, _, _, count] = [(); 4].map(|()| number(&payload));
        assert_eq!(id, QUESTION);
        let mut proposed = Vec::new();
        for _ in 0..count {
            let (text, read) = read_string(&payload[at..], 32_767).unwrap().unwrap();
            at += read;
            assert_eq!(payload[at], 0, "aucune infobulle attendue pour {line:?}");
            at += 1;
            proposed.push(text);
        }
        proposed
    }
}

fn announced(teller: &str, line: Component) -> Vec<u8> {
    let teller = player_display_name(teller, offline_uuid(teller));
    let mut told = Component::translate("chat.type.admin")
        .with(Arg::Comp(Box::new(teller)))
        .with(Arg::Comp(Box::new(line)))
        .color("gray");
    told.style.italic = Some(true);
    system_chat_payload(&told, false)
}

#[tokio::test]
async fn a_burst_of_commands_is_answered_in_its_order() {
    let server = serve("rafale", &["Chef"]).await;
    let mut chief = Client::enter(server.addr, "Chef").await;
    let script = [
        ("time set 100", "commands.time.set.absolute"),
        ("list", "commands.list.players"),
        ("difficulty hard", "commands.difficulty.success"),
        ("difficulty", "options.difficulty.hard"),
        (
            "gamemode creative Personne",
            "argument.entity.notfound.player",
        ),
        ("give Chef stone 3", "commands.give.success.single"),
        ("difficulty easy", "commands.difficulty.success"),
        ("difficulty", "options.difficulty.easy"),
        ("whitelist add Chef", "commands.whitelist.add.success"),
        ("whitelist list", "commands.whitelist.list"),
        ("deop Chef", "commands.deop.success"),
        ("difficulty hard", "command.unknown.command"),
    ];
    let burst: Vec<Vec<u8>> = script.iter().map(|(command, _)| typed(command)).collect();
    chief.write(&burst.concat()).await;
    for (_, expected) in script {
        chief.hears(expected).await;
    }
}

#[tokio::test]
async fn an_operator_hears_what_another_one_did() {
    let server = serve("annonce", &["Chef", "Adjoint"]).await;
    let mut chief = Client::enter(server.addr, "Chef").await;
    let mut deputy = Client::enter(server.addr, "Adjoint").await;
    let mut guest = Client::enter(server.addr, "Passant").await;
    for name in ["Adjoint", "Passant"] {
        let joined = chief.hears("multiplayer.player.joined").await;
        assert!(contains(&joined, name));
    }
    deputy.hears("multiplayer.player.joined").await;

    deputy.run("weather rain").await;
    deputy.run("difficulty").await;
    deputy.run("say fini").await;
    let rain = Component::translate("commands.weather.set.rain");
    let own = deputy.until(play_cb::SYSTEM_CHAT).await;
    assert_eq!(own, system_chat_payload(&rain, false));
    let news = chief.until(play_cb::SYSTEM_CHAT).await;
    assert_eq!(news, announced("Adjoint", rain));
    for client in [&mut chief, &mut guest] {
        let wanted = [play_cb::SYSTEM_CHAT, DISGUISED_CHAT];
        let (id, line) = client.first_of(&wanted).await;
        assert_eq!(id, DISGUISED_CHAT, "une lecture ne s'annonce pas");
        assert!(contains(&line, "fini"));
    }
}

#[tokio::test]
async fn spoken_commands_arrive_as_chat_of_their_kind() {
    let server = serve("parole", &["Chef"]).await;
    let mut chief = Client::enter(server.addr, "Chef").await;
    let mut guest = Client::enter(server.addr, "Passant").await;
    let [name, other] =
        ["Chef", "Passant"].map(|name| player_display_name(name, offline_uuid(name)));
    let spoken = |text: &str, chat_type, target| {
        let name = &name;
        let bound = Bound {
            chat_type,
            name,
            target,
        };
        disguised_chat_payload(&Component::text(text), &bound)
    };
    chief.run("say Bonjour").await;
    chief.run("me salue").await;
    chief.run("tell Passant psst").await;
    let said = spoken("Bonjour", CHAT_TYPE_SAY_HOLDER, None);
    let done = spoken("salue", CHAT_TYPE_EMOTE_HOLDER, None);
    for client in [&mut chief, &mut guest] {
        assert_eq!(client.until(DISGUISED_CHAT).await, said);
        assert_eq!(client.until(DISGUISED_CHAT).await, done);
    }
    let sent = spoken("psst", CHAT_TYPE_MSG_OUTGOING_HOLDER, Some(&other));
    assert_eq!(chief.until(DISGUISED_CHAT).await, sent);
    let received = spoken("psst", CHAT_TYPE_MSG_INCOMING_HOLDER, None);
    assert_eq!(guest.until(DISGUISED_CHAT).await, received);
}

#[tokio::test]
async fn completions_follow_the_line_the_level_and_the_players() {
    let server = serve("completion", &["Chef"]).await;
    let mut chief = Client::enter(server.addr, "Chef").await;
    let mut guest = Client::enter(server.addr, "Passant").await;
    chief.hears("multiplayer.player.joined").await;
    for (line, expected) in [
        ("/gamemode c", &["creative"][..]),
        ("/time set mid", &["minecraft:midnight"]),
        ("/give Passant diamond_he", &["minecraft:diamond_helmet"]),
        ("/whitelist re", &["reload", "remove"]),
        ("/kick P", &["Passant"]),
        ("/weather ", &["clear", "rain", "thunder"]),
    ] {
        let proposed = chief.suggestions(line).await;
        assert_eq!(proposed, expected, "{line}");
    }
    assert!(guest.suggestions("/gamemode c").await.is_empty());
    assert_eq!(guest.suggestions("/msg ").await, ["Chef", "Passant"]);
}

#[tokio::test]
async fn a_departure_never_holds_the_commands() {
    let server = serve("depart", &["Chef"]).await;
    let mut chief = Client::enter(server.addr, "Chef").await;
    let guest = Client::enter(server.addr, "Passant").await;
    chief.hears("multiplayer.player.joined").await;
    let gift = "give Passant stone";
    chief.write(&typed(gift).repeat(GIFTS)).await;
    drop(guest);
    let (mut answers, mut gone, mut left) = (0, false, false);
    while !(gone && left && answers >= GIFTS) {
        let line = chief.until(play_cb::SYSTEM_CHAT).await;
        if contains(&line, "multiplayer.player.left") {
            left = true;
            continue;
        }
        answers += 1;
        gone = contains(&line, "argument.entity.notfound.player");
        assert!(gone || contains(&line, "commands.give.success.single"));
        if answers >= GIFTS && !gone {
            chief.run(gift).await;
        }
    }
    chief.run("list").await;
    let line = chief.hears("commands.list.players").await;
    assert!(contains(&line, "Chef") && !contains(&line, "Passant"));
}

#[tokio::test]
async fn a_forbidden_character_ends_the_connection_at_once() {
    let server = serve("interdit", &["Chef"]).await;
    let mut chief = Client::enter(server.addr, "Chef").await;
    let mut guest = Client::enter(server.addr, "Passant").await;
    chief.hears("multiplayer.player.joined").await;
    chief.run("say \u{a7}cRouge").await;
    guest.hears("multiplayer.player.left").await;
    let reason = chief.until(DISCONNECT).await;
    let expected = "multiplayer.disconnect.illegal_characters";
    assert!(contains(&reason, expected));
    while chief.next().await.is_some() {}
}
