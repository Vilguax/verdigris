use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Duration, Instant, sleep, timeout};

use verdigris_protocol::survival::packet_ids::clientbound as cb;
use verdigris_protocol::{
    GameMode, decode_compressed_frame, decode_frame, encode_compressed_frame, encode_frame,
    read_var_int, write_f32, write_f64, write_string, write_u16, write_var_int,
};
use verdigris_server::{ChunkStore, KeepAliveConfig, PlayerRegistry, run_with_registry};

const THRESHOLD: usize = 256;
const PLAYER_POSITION: i32 = 0x49;
const SET_ENTITY_DATA: i32 = 0x65;
const SYSTEM_CHAT: i32 = 0x7C;
const TAB_LIST: i32 = 0x7D;
const PLAYER_ABILITIES: i32 = 0x41;
const SPAWN: [f64; 3] = [0.5, -60.0, 0.5];
const VOID: [f64; 3] = [0.5, -200.0, 0.5];

static WORLDS: AtomicU32 = AtomicU32::new(0);

async fn start_server() -> SocketAddr {
    let index = WORLDS.fetch_add(1, Ordering::Relaxed);
    let dir = format!("verdigris-survie-{}-{index}", std::process::id());
    let store = Arc::new(ChunkStore::new(std::env::temp_dir().join(dir)));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let players = PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 4)
        .with_gamemode(GameMode::Survival);
    tokio::spawn(async move {
        let _ = run_with_registry(
            listener,
            KeepAliveConfig::default(),
            store,
            Arc::new(players),
            std::future::pending::<()>(),
        )
        .await;
    });
    addr
}

fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    digits
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn var_int(value: i32) -> Vec<u8> {
    let mut out = Vec::new();
    write_var_int(value, &mut out);
    out
}

#[derive(Debug, Clone, PartialEq)]
struct Frame {
    at: Instant,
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
        let at = Instant::now();
        let mut start = 0;
        while let Some((body, used)) = decode_compressed_frame(&buf[start..], THRESHOLD).unwrap() {
            start += used;
            let (id, header) = read_var_int(&body).unwrap().unwrap();
            let body = body[header..].to_vec();
            if frames.send(Frame { at, id, body }).is_err() {
                return;
            }
        }
        buf.drain(..start);
    }
}

struct Client {
    stream: OwnedWriteHalf,
    frames: UnboundedReceiver<Frame>,
    entity_id: i32,
    joining: Vec<Frame>,
}

async fn handshake(stream: &mut TcpStream, name: &str) {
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
}

impl Client {
    async fn connect(addr: SocketAddr, name: &str) -> Client {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        handshake(&mut stream, name).await;
        let (reader, writer) = stream.into_split();
        let (tx, rx) = unbounded_channel();
        tokio::spawn(read_frames(reader, tx));
        let mut client = Client {
            stream: writer,
            frames: rx,
            entity_id: 0,
            joining: Vec::new(),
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
        loop {
            let frame = client.next().await;
            let last = frame.id == TAB_LIST;
            client.joining.push(frame);
            if last {
                break;
            }
        }
        let login = &client.joining[0];
        assert_eq!(login.id, 0x32);
        client.entity_id = i32::from_be_bytes(login.body[..4].try_into().unwrap());
        client.accept_teleport(1, SPAWN).await;
        client
    }

    async fn join(addr: SocketAddr, name: &str) -> Client {
        let mut client = Client::connect(addr, name).await;
        client.send(0x2C, &[]).await;
        client.wait_for(cb::SET_EXPERIENCE).await;
        client
    }

    async fn send(&mut self, id: i32, body: &[u8]) {
        let mut packet = var_int(id);
        packet.extend_from_slice(body);
        let frame = encode_compressed_frame(&packet, THRESHOLD);
        self.stream.write_all(&frame).await.unwrap();
    }

    async fn next(&mut self) -> Frame {
        timeout(Duration::from_secs(20), self.frames.recv())
            .await
            .expect("trame attendue")
            .expect("connexion ouverte")
    }

    async fn wait_for(&mut self, id: i32) -> Frame {
        loop {
            let frame = self.next().await;
            if frame.id == id {
                return frame;
            }
        }
    }

    async fn collect_for(&mut self, duration: Duration) -> Vec<Frame> {
        sleep(duration).await;
        let mut frames = Vec::new();
        while let Ok(frame) = self.frames.try_recv() {
            frames.push(frame);
        }
        frames
    }

    async fn command(&mut self, command: &str) {
        let mut body = Vec::new();
        write_string(command, &mut body);
        self.send(0x07, &body).await;
    }

    async fn accept_teleport(&mut self, id: i32, pos: [f64; 3]) {
        let mut body = var_int(id);
        for value in pos {
            write_f64(value, &mut body);
        }
        write_f32(0.0, &mut body);
        write_f32(0.0, &mut body);
        self.send(0x00, &body).await;
    }

    async fn teleport(&mut self, pos: [f64; 3]) {
        self.command(&format!("tp {} {} {}", pos[0], pos[1], pos[2]))
            .await;
        let frame = self.wait_for(PLAYER_POSITION).await;
        let (id, _) = read_var_int(&frame.body).unwrap().unwrap();
        self.accept_teleport(id, pos).await;
    }

    async fn game_mode(&mut self, mode: &str) {
        self.command(&format!("gamemode {mode}")).await;
        self.wait_for(SYSTEM_CHAT).await;
    }

    async fn walk_east(&mut self, from: f64, meters: u32) {
        for step in 1..=meters {
            self.move_to([from + f64::from(step), -60.0, 0.5], true)
                .await;
        }
    }

    async fn move_to(&mut self, pos: [f64; 3], on_ground: bool) {
        let mut body = Vec::new();
        for value in pos {
            write_f64(value, &mut body);
        }
        body.push(u8::from(on_ground));
        self.send(0x1E, &body).await;
        self.send(0x0D, &[]).await;
    }

    async fn sprint(&mut self) {
        let mut body = var_int(self.entity_id);
        body.extend_from_slice(&[0x01, 0x00]);
        self.send(0x2A, &body).await;
    }

    fn own(&self, tail: &str) -> Vec<u8> {
        owned_by(self.entity_id, tail)
    }
}

fn owned_by(entity_id: i32, tail: &str) -> Vec<u8> {
    let mut body = var_int(entity_id);
    body.extend_from_slice(&hex(tail));
    body
}

fn of(frames: &[Frame], id: i32) -> Vec<Vec<u8>> {
    frames
        .iter()
        .filter(|frame| frame.id == id)
        .map(|frame| frame.body.clone())
        .collect()
}

fn healths(frames: &[Frame]) -> Vec<f32> {
    of(frames, cb::SET_HEALTH)
        .iter()
        .map(|body| f32::from_be_bytes(body[..4].try_into().unwrap()))
        .collect()
}

fn shown_healths(frames: &[Frame], entity_id: i32) -> Vec<f32> {
    let prefix = owned_by(entity_id, "09 03");
    of(frames, SET_ENTITY_DATA)
        .iter()
        .filter_map(|body| body.strip_prefix(prefix.as_slice()))
        .map(|rest| f32::from_be_bytes(rest[..4].try_into().unwrap()))
        .collect()
}

fn assert_close(values: &[f32], expected: &[f32]) {
    let close = values
        .iter()
        .zip(expected)
        .all(|(value, wanted)| (value - wanted).abs() < 1e-3);
    assert!(
        values.len() == expected.len() && close,
        "{values:?} au lieu de {expected:?}"
    );
}

const VOID_HEALTHS: [f32; 11] = [
    16.0, 16.8333, 12.8333, 13.5, 9.5, 10.0, 6.0, 6.5, 2.5, 2.8333, 0.0,
];

fn sound_ids(frames: &[Frame]) -> Vec<i32> {
    of(frames, cb::SOUND)
        .iter()
        .map(|body| read_var_int(body).unwrap().unwrap().0)
        .collect()
}

#[tokio::test]
async fn connexion_en_survie_avec_jauges_pleines() {
    let addr = start_server().await;
    let mut alice = Client::connect(addr, "Alice").await;
    let order: Vec<i32> = alice.joining.iter().map(|frame| frame.id).take(3).collect();
    assert_eq!(order, [0x32, cb::CHANGE_DIFFICULTY, PLAYER_ABILITIES]);
    assert_eq!(alice.joining[1].body, hex("0200"));
    assert_eq!(alice.joining[2].body[0], 0x00);

    let frames = alice.collect_for(Duration::from_secs(1)).await;
    let gauges: Vec<(i32, Vec<u8>)> = frames
        .into_iter()
        .filter(|frame| [SET_ENTITY_DATA, cb::SET_HEALTH, cb::SET_EXPERIENCE].contains(&frame.id))
        .map(|frame| (frame.id, frame.body))
        .collect();
    assert_eq!(
        gauges,
        [
            (SET_ENTITY_DATA, alice.own("09 03 41a00000 ff")),
            (cb::SET_HEALTH, hex("41a00000 14 40a00000")),
            (cb::SET_EXPERIENCE, hex("00000000 00 00")),
        ]
    );
}

#[tokio::test]
async fn vide_tous_les_dix_ticks_vu_par_les_observateurs() {
    let addr = start_server().await;
    let mut alice = Client::join(addr, "Alice").await;
    let mut bob = Client::join(addr, "Bob").await;
    let mut carol = Client::join(addr, "Carol").await;
    bob.game_mode("creative").await;
    carol.game_mode("creative").await;
    bob.teleport([0.5, -125.0, 5.5]).await;
    carol.teleport([30.5, -125.0, 0.5]).await;
    alice.teleport([0.5, -120.0, 0.5]).await;
    sleep(Duration::from_millis(300)).await;
    for client in [&mut alice, &mut bob, &mut carol] {
        client.collect_for(Duration::ZERO).await;
    }

    alice.move_to([0.5, -129.0, 0.5], false).await;
    let frames = alice.collect_for(Duration::from_millis(3500)).await;

    let blow = alice.own("20 00 00 00");
    assert_eq!(of(&frames, cb::DAMAGE_EVENT), vec![blow.clone(); 6]);
    assert_close(&healths(&frames), &VOID_HEALTHS);
    let hits: Vec<Instant> = frames
        .iter()
        .filter(|frame| frame.id == cb::DAMAGE_EVENT)
        .map(|frame| frame.at)
        .collect();
    let total = hits[5] - hits[0];
    assert!(
        total > Duration::from_millis(2300) && total < Duration::from_millis(2900),
        "cinq intervalles de dix ticks, mesure {total:?}"
    );
    let first = frames
        .iter()
        .position(|frame| frame.id == cb::DAMAGE_EVENT)
        .unwrap();
    assert_eq!(frames[first + 1].id, cb::SET_HEALTH);
    assert_eq!(frames[first + 2].id, SET_ENTITY_DATA);
    assert_eq!(frames[first + 2].body, alice.own("09 03 41800000 ff"));
    assert!(sound_ids(&frames).is_empty());

    let seen = bob.collect_for(Duration::ZERO).await;
    assert_eq!(of(&seen, cb::DAMAGE_EVENT), vec![blow.clone(); 6]);
    assert_eq!(sound_ids(&seen), [1317, 1317, 1317, 1317, 1317, 1316]);
    assert_eq!(
        of(&seen, cb::SOUND)[0][..15],
        hex("a50a 07 00000004 fffffbf8 00000004")[..15]
    );
    assert_close(&shown_healths(&seen, alice.entity_id), &VOID_HEALTHS);

    let far = carol.collect_for(Duration::ZERO).await;
    assert_eq!(of(&far, cb::DAMAGE_EVENT), vec![blow; 6]);
    assert!(sound_ids(&far).is_empty());
}

#[tokio::test]
async fn createur_et_spectateur_meurent_dans_le_vide() {
    for mode in ["creative", "spectator"] {
        let addr = start_server().await;
        let mut alice = Client::join(addr, "Alice").await;
        alice.game_mode(mode).await;
        alice.teleport(VOID).await;
        let frames = alice.collect_for(Duration::from_millis(3500)).await;
        assert_eq!(
            of(&frames, cb::DAMAGE_EVENT),
            vec![alice.own("20 00 00 00"); 6],
            "{mode}"
        );
        assert_close(&healths(&frames), &VOID_HEALTHS);
    }
}

#[tokio::test]
async fn immunite_avant_chargement_puis_reconnexion_a_vingt() {
    let addr = start_server().await;
    let mut alice = Client::connect(addr, "Alice").await;
    alice.teleport(VOID).await;
    let frames = alice.collect_for(Duration::from_millis(1500)).await;
    assert!(of(&frames, cb::DAMAGE_EVENT).is_empty());
    alice.send(0x2C, &[]).await;
    let asked = Instant::now();
    let blow = alice.wait_for(cb::DAMAGE_EVENT).await;
    assert!(blow.at - asked < Duration::from_millis(400));
    drop(alice);
    sleep(Duration::from_millis(300)).await;

    let mut alice = Client::connect(addr, "Alice").await;
    assert_eq!(
        alice.wait_for(cb::SET_HEALTH).await.body,
        hex("41a00000 14 40a00000")
    );
}

#[tokio::test]
async fn sprinter_vide_la_saturation_puis_la_faim() {
    let addr = start_server().await;
    let mut alice = Client::join(addr, "Alice").await;
    alice.sprint().await;
    alice.walk_east(0.5, 210).await;
    assert_eq!(
        alice.wait_for(cb::SET_HEALTH).await.body,
        hex("41a00000 14 00000000")
    );
    alice.walk_east(210.5, 35).await;
    assert_eq!(
        alice.wait_for(cb::SET_HEALTH).await.body,
        hex("41a00000 13 00000000")
    );
}

#[tokio::test]
async fn createur_sprinte_sans_fatigue() {
    let addr = start_server().await;
    let mut alice = Client::join(addr, "Alice").await;
    alice.game_mode("creative").await;
    alice.sprint().await;
    alice.walk_east(0.5, 300).await;
    alice.command("list").await;
    alice.wait_for(SYSTEM_CHAT).await;
    let frames = alice.collect_for(Duration::from_millis(500)).await;
    assert!(of(&frames, cb::SET_HEALTH).is_empty());
}

#[tokio::test]
async fn regeneration_rapide_apres_un_coup_de_vide() {
    let addr = start_server().await;
    let mut alice = Client::join(addr, "Alice").await;
    alice.teleport(VOID).await;
    alice.wait_for(cb::DAMAGE_EVENT).await;
    alice.teleport(SPAWN).await;
    let frames = alice.collect_for(Duration::from_millis(4500)).await;
    let healths = healths(&frames);
    let expected = [16.8333, 17.5, 18.0, 18.5, 18.8333, 19.0, 19.1667, 19.3333];
    assert!(healths.len() >= expected.len(), "{healths:?}");
    assert_close(&healths[..expected.len()], &expected);
}
