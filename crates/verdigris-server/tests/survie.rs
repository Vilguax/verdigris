mod common;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant, sleep, timeout};

use verdigris_protocol::nbtfile::{Compound, Tag, TagList};
use verdigris_protocol::survival::packet_ids::clientbound as cb;
use verdigris_protocol::{
    GameMode, World, decode_compressed_frame, decode_frame, default_state_of_name,
    encode_compressed_frame, encode_frame, item_id_of_name, offline_uuid, read_var_int, write_f32,
    write_f64, write_string, write_u16, write_var_int,
};
use verdigris_server::{
    ChunkStore, FileState, KeepAliveConfig, OPS_FILE, PROPERTIES_FILE, PlayerRegistry, PlayerStore,
    ServerConfig, dashed_uuid, flush_dirty, run_configured, run_with_registry,
};

use common::{NEAR, client_information};

const THRESHOLD: usize = 256;
const NEAR_CHUNKS: usize = 49;
const PLAYER_POSITION: i32 = 0x49;
const SET_ENTITY_DATA: i32 = 0x65;
const SYSTEM_CHAT: i32 = 0x7C;
const TAB_LIST: i32 = 0x7D;
const PLAYER_ABILITIES: i32 = 0x41;
const CONTAINER_SET_SLOT: i32 = 0x14;
const SET_EQUIPMENT: i32 = 0x68;
const REMOVE_ENTITIES: i32 = 0x4E;
const MOVE_ENTITY_POS: i32 = 0x36;
const SET_TIME: i32 = 0x73;
const COMMANDS: i32 = 0x10;
const CONTAINER_SET_CONTENT: i32 = 0x12;
const GAME_EVENT: i32 = 0x27;
const BUNDLE_DELIMITER: i32 = 0x00;
const BLOCK_CHANGED_ACK: i32 = 0x04;
const ADD_ENTITY: i32 = 0x01;
const UPDATE_ATTRIBUTES: i32 = 0x86;
const ITEM_ENTITY_TYPE: u8 = 72;
const ITEM_FRAMES: [i32; 7] = [
    ADD_ENTITY,
    0x23,
    MOVE_ENTITY_POS,
    0x37,
    REMOVE_ENTITIES,
    SET_ENTITY_DATA,
    0x67,
];
const SPAWN: [f64; 3] = [0.5, -60.0, 0.5];
const AWAY: [f64; 3] = [10.5, -60.0, 0.5];
const VOID: [f64; 3] = [0.5, -200.0, 0.5];

static WORLDS: AtomicU32 = AtomicU32::new(0);

fn players() -> PlayerRegistry {
    PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 4)
        .with_gamemode(GameMode::Survival)
}

async fn start_server() -> SocketAddr {
    start_server_with(players()).await
}

async fn start_server_with(players: PlayerRegistry) -> SocketAddr {
    serve(players, fresh_store()).await
}

async fn start_server_on(blocks: &[([i32; 3], &str)]) -> SocketAddr {
    let store = fresh_store();
    let world = World::flat().unwrap();
    for &([x, y, z], name) in blocks {
        let state = default_state_of_name(&format!("minecraft:{name}")).expect(name);
        world.set_state(x, y, z, state as u16);
    }
    flush_dirty(&world, &store);
    serve(players(), store).await
}

fn fresh_store() -> Arc<ChunkStore> {
    let index = WORLDS.fetch_add(1, Ordering::Relaxed);
    let dir = format!("verdigris-survie-{}-{index}", std::process::id());
    let dir = std::env::temp_dir().join(dir);
    let _ = std::fs::remove_dir_all(&dir);
    Arc::new(ChunkStore::new(dir))
}

async fn serve(players: PlayerRegistry, store: Arc<ChunkStore>) -> SocketAddr {
    serve_until(players, store, std::future::pending()).await.0
}

async fn serve_until(
    players: PlayerRegistry,
    store: Arc<ChunkStore>,
    stopped: impl Future<Output = ()> + Send + 'static,
) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let config = KeepAliveConfig::default();
        let _ = run_with_registry(listener, config, store, Arc::new(players), stopped).await;
    });
    (addr, task)
}

async fn open_configured(root: &Path) -> Realm {
    let config = ServerConfig::load(root).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(async move {
        let stopped = async {
            let _ = stopped.await;
        };
        run_configured(listener, KeepAliveConfig::default(), config, stopped)
            .await
            .unwrap();
    });
    Realm { addr, stop, task }
}

struct Realm {
    addr: SocketAddr,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Realm {
    async fn open(store: &Arc<ChunkStore>) -> Realm {
        let (stop, stopped) = oneshot::channel();
        let players = players().with_player_store(PlayerStore::new(store.base()));
        let stopped = async {
            let _ = stopped.await;
        };
        let (addr, task) = serve_until(players, Arc::clone(store), stopped).await;
        Realm { addr, stop, task }
    }

    async fn close(self) {
        self.stop.send(()).unwrap();
        timeout(Duration::from_secs(20), self.task)
            .await
            .expect("arrêt dans le délai")
            .unwrap();
    }
}

fn saved_root(store: &ChunkStore, name: &str) -> Compound {
    let loaded = PlayerStore::new(store.base()).load(offline_uuid(name));
    let loaded = loaded.unwrap();
    assert_eq!(loaded.state, FileState::Found);
    loaded.root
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
    chunks: usize,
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
        while client.chunks < NEAR_CHUNKS {
            client.next().await;
        }
        client
    }

    async fn send(&mut self, id: i32, body: &[u8]) {
        let mut packet = var_int(id);
        packet.extend_from_slice(body);
        let frame = encode_compressed_frame(&packet, THRESHOLD);
        self.stream.write_all(&frame).await.unwrap();
    }

    async fn next(&mut self) -> Frame {
        let frame = timeout(Duration::from_secs(20), self.frames.recv())
            .await
            .expect("trame attendue")
            .expect("connexion ouverte");
        if frame.id == 0x2E {
            self.chunks += 1;
        }
        if frame.id == 0x0B {
            self.send(0x0B, &64f32.to_be_bytes()).await;
        }
        frame
    }

    async fn wait_for(&mut self, id: i32) -> Frame {
        let search = async {
            loop {
                let frame = self.next().await;
                if frame.id == id {
                    return frame;
                }
            }
        };
        timeout(Duration::from_secs(20), search)
            .await
            .unwrap_or_else(|_| panic!("trame {id:#04x} attendue"))
    }

    async fn collect_until(&mut self, id: i32) -> Vec<Frame> {
        let search = async {
            let mut frames = vec![self.next().await];
            while frames.last().is_some_and(|frame| frame.id != id) {
                frames.push(self.next().await);
            }
            frames
        };
        timeout(Duration::from_secs(20), search)
            .await
            .unwrap_or_else(|_| panic!("trame {id:#04x} attendue"))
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

    async fn respawn(&mut self) -> (Frame, i32) {
        self.send(0x0C, &[0x00]).await;
        let respawn = self.wait_for(cb::RESPAWN).await;
        let position = self.wait_for(PLAYER_POSITION).await;
        let (id, header) = read_var_int(&position.body).unwrap().unwrap();
        assert_eq!(position.body[header..], position_tail(SPAWN));
        self.accept_teleport(id, SPAWN).await;
        (respawn, id)
    }

    async fn game_mode(&mut self, mode: &str) {
        self.command(&format!("gamemode {mode}")).await;
        self.wait_for(SYSTEM_CHAT).await;
    }

    async fn pace(&mut self, meters: u32) {
        for step in 1..=meters {
            let phase = step % 16;
            let east = f64::from(phase.min(16 - phase));
            self.move_to([0.5 + east, -60.0, 0.5], true).await;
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

    async fn fall(&mut self, blocks: u32) {
        let top = SPAWN[1] + f64::from(blocks);
        self.teleport([0.5, top, 0.5]).await;
        for step in 1..=blocks {
            let y = top - f64::from(step);
            self.move_to([0.5, y, 0.5], step == blocks).await;
        }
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

fn position_tail(pos: [f64; 3]) -> Vec<u8> {
    let mut body = Vec::new();
    for value in pos.into_iter().chain([0.0; 3]) {
        write_f64(value, &mut body);
    }
    body.extend_from_slice(&[0; 12]);
    body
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

struct GroundItem {
    entity_id: i32,
    item: i32,
    count: i32,
}

fn leading_id(frame: &Frame) -> Option<i32> {
    read_var_int(&frame.body).ok().flatten().map(|(id, _)| id)
}

fn ground_items(frames: &[Frame]) -> Vec<GroundItem> {
    frames
        .windows(2)
        .filter(|pair| pair[0].id == ADD_ENTITY && pair[1].id == SET_ENTITY_DATA)
        .filter_map(|pair| {
            let (entity_id, header) = read_var_int(&pair[0].body).unwrap().unwrap();
            if pair[0].body[header + 16] != ITEM_ENTITY_TYPE {
                return None;
            }
            let data = &pair[1].body[header + 2..];
            let (count, used) = read_var_int(data).unwrap().unwrap();
            let (item, _) = read_var_int(&data[used..]).unwrap().unwrap();
            Some(GroundItem {
                entity_id,
                item,
                count,
            })
        })
        .collect()
}

fn without_ground_items(frames: &[Frame]) -> Vec<Frame> {
    let items: Vec<i32> = ground_items(frames)
        .iter()
        .map(|item| item.entity_id)
        .collect();
    let about_item = |frame: &Frame| {
        let id = match frame.id {
            REMOVE_ENTITIES => read_var_int(&frame.body[1..]).ok().flatten().map(|id| id.0),
            _ => leading_id(frame),
        };
        ITEM_FRAMES.contains(&frame.id) && id.is_some_and(|id| items.contains(&id))
    };
    let mut kept = Vec::new();
    for (index, frame) in frames.iter().enumerate() {
        let edge = frame.id == BUNDLE_DELIMITER
            && (frames.get(index + 1).is_some_and(about_item)
                || index > 0 && about_item(&frames[index - 1]));
        if !edge && !about_item(frame) {
            kept.push(frame.clone());
        }
    }
    kept
}

fn without_other_entities(frames: &[Frame], entity_id: i32) -> Vec<Frame> {
    frames
        .iter()
        .filter(|frame| !ITEM_FRAMES.contains(&frame.id) || leading_id(frame) == Some(entity_id))
        .cloned()
        .collect()
}

fn is_periodic(frame: &Frame) -> bool {
    let motionless = frame.id == MOVE_ENTITY_POS && frame.body.ends_with(&[0; 6]);
    frame.id == SET_TIME || motionless
}

fn order(frames: &[Frame]) -> Vec<i32> {
    without_ground_items(frames)
        .iter()
        .filter(|frame| !is_periodic(frame))
        .map(|frame| frame.id)
        .collect()
}

fn mentions(body: &[u8], text: &str) -> bool {
    body.windows(text.len()).any(|part| part == text.as_bytes())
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
        total > Duration::from_millis(2300) && total < Duration::from_millis(3500),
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
        alice.command("give Alice stone 5").await;
        alice.wait_for(SYSTEM_CHAT).await;
        alice.game_mode(mode).await;
        alice.teleport(VOID).await;
        let frames = alice.collect_for(Duration::from_millis(3500)).await;
        assert_eq!(
            of(&frames, cb::DAMAGE_EVENT),
            vec![alice.own("20 00 00 00"); 6],
            "{mode}"
        );
        assert_close(&healths(&frames), &VOID_HEALTHS);
        let screens = of(&frames, cb::PLAYER_COMBAT_KILL);
        assert_eq!(screens.len(), 1);
        assert!(mentions(&screens[0], "death.attack.outOfWorld"));
        let emptied = of(&frames, CONTAINER_SET_SLOT).len();
        assert_eq!(emptied, usize::from(mode == "creative"), "{mode}");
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
    assert!(blow.at - asked < Duration::from_millis(1500));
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
    alice.pace(210).await;
    assert_eq!(
        alice.wait_for(cb::SET_HEALTH).await.body,
        hex("41a00000 14 00000000")
    );
    alice.pace(35).await;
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
    alice.pace(300).await;
    alice.command("list").await;
    alice.wait_for(SYSTEM_CHAT).await;
    let frames = alice.collect_for(Duration::from_millis(500)).await;
    assert!(of(&frames, cb::SET_HEALTH).is_empty());
}

#[tokio::test]
async fn regeneration_rapide_apres_une_chute() {
    let addr = start_server().await;
    let mut alice = Client::join(addr, "Alice").await;
    alice.fall(7).await;
    alice.wait_for(cb::DAMAGE_EVENT).await;
    let expected = [
        16.0, 16.8333, 17.5, 18.0, 18.5, 18.8333, 19.0, 19.1667, 19.3333,
    ];
    let mut gauges = Vec::new();
    for _ in expected {
        gauges.push(alice.wait_for(cb::SET_HEALTH).await);
    }
    assert_close(&healths(&gauges), &expected);
}

#[tokio::test]
async fn kill_sur_soi_suit_l_ordre_vanilla() {
    let addr = start_server().await;
    let mut alice = Client::join(addr, "Alice").await;
    let mut bob = Client::join(addr, "Bob").await;
    alice.move_to(AWAY, true).await;
    bob.collect_for(Duration::from_millis(400)).await;
    for item in ["stone 5", "dirt 3", "bread 2"] {
        alice.command(&format!("give Alice {item}")).await;
        alice.wait_for(SYSTEM_CHAT).await;
    }
    bob.wait_for(SET_EQUIPMENT).await;
    for client in [&mut alice, &mut bob] {
        client.collect_for(Duration::from_millis(200)).await;
    }

    alice.command("kill").await;
    let frames = alice.collect_for(Duration::from_millis(700)).await;
    assert_eq!(
        order(&frames),
        [
            cb::DAMAGE_EVENT,
            cb::PLAYER_COMBAT_KILL,
            SYSTEM_CHAT,
            CONTAINER_SET_SLOT,
            CONTAINER_SET_SLOT,
            CONTAINER_SET_SLOT,
            cb::ENTITY_EVENT,
            SET_ENTITY_DATA,
            cb::SET_HEALTH,
            SYSTEM_CHAT,
        ]
    );
    assert_eq!(of(&frames, cb::DAMAGE_EVENT), [alice.own("13 00 00 00")]);
    let screen = &of(&frames, cb::PLAYER_COMBAT_KILL)[0];
    assert!(mentions(screen, "death.attack.genericKill"));
    assert!(mentions(screen, "/tell Alice "));
    let lines = of(&frames, SYSTEM_CHAT);
    let mut announced = screen[1..].to_vec();
    announced.push(0);
    assert_eq!(lines[0], announced);
    assert!(mentions(&lines[1], "commands.kill.success.single"));
    let emptied = of(&frames, CONTAINER_SET_SLOT);
    let states: Vec<u8> = emptied.iter().map(|body| body[1]).collect();
    assert_eq!(states, [states[0], states[0] + 1, states[0] + 2]);
    for (body, case) in emptied.iter().zip([36u8, 37, 38]) {
        assert_eq!(body[..1], [0x00]);
        assert_eq!(body[2..], [0x00, case, 0x00]);
    }
    let mut collapse = alice.entity_id.to_be_bytes().to_vec();
    collapse.push(0x03);
    assert_eq!(of(&frames, cb::ENTITY_EVENT), [collapse.clone()]);
    assert_eq!(
        of(&without_ground_items(&frames), SET_ENTITY_DATA),
        [alice.own("09 03 00000000 ff")]
    );
    assert_eq!(of(&frames, cb::SET_HEALTH), [hex("00000000 14 40a00000")]);

    alice.move_to([5.5, -60.0, 0.5], true).await;
    let seen = bob.collect_for(Duration::from_millis(900)).await;
    assert_eq!(
        order(&seen),
        [
            cb::DAMAGE_EVENT,
            cb::SOUND,
            SYSTEM_CHAT,
            SET_EQUIPMENT,
            cb::ENTITY_EVENT,
            SET_ENTITY_DATA,
            cb::ENTITY_EVENT,
            REMOVE_ENTITIES,
        ],
        "aucun deplacement apres la mort"
    );
    assert_eq!(sound_ids(&seen), [1316]);
    assert_eq!(of(&seen, SYSTEM_CHAT), [lines[0].clone()]);
    assert_eq!(of(&seen, SET_EQUIPMENT), [alice.own("00 00")]);
    let mut smoke = alice.entity_id.to_be_bytes().to_vec();
    smoke.push(0x3C);
    assert_eq!(of(&seen, cb::ENTITY_EVENT), [collapse, smoke.clone()]);
    let mut removed = vec![0x01];
    removed.extend_from_slice(&var_int(alice.entity_id));
    assert_eq!(of(&without_ground_items(&seen), REMOVE_ENTITIES), [removed]);
    let fallen: Vec<(i32, i32)> = ground_items(&seen)
        .iter()
        .map(|item| (item.item, item.count))
        .collect();
    let given = [("stone", 5), ("dirt", 3), ("bread", 2)];
    assert_eq!(
        fallen,
        given.map(|(name, count)| (
            item_id_of_name(&format!("minecraft:{name}")).unwrap(),
            count
        )),
        "l'inventaire tombe au sol"
    );
    let events: Vec<&Frame> = seen
        .iter()
        .filter(|frame| frame.id == cb::ENTITY_EVENT)
        .collect();
    let delay = events[1].at - events[0].at;
    assert!(
        delay > Duration::from_millis(900) && delay < Duration::from_millis(1800),
        "vingt ticks attendus, mesure {delay:?}"
    );
    let mut all = frames;
    all.extend(alice.collect_for(Duration::from_millis(100)).await);
    assert_eq!(ground_items(&all).len(), 3, "le mort voit aussi ses objets");
    assert_eq!(order(&all)[10..], [cb::ENTITY_EVENT, REMOVE_ENTITIES]);
    assert_eq!(of(&all, cb::ENTITY_EVENT)[1], smoke);
}

#[tokio::test]
async fn kill_sur_des_cibles() {
    let addr = start_server().await;
    let mut alice = Client::join(addr, "Alice").await;
    let mut bob = Client::join(addr, "Bob").await;
    let mut carol = Client::join(addr, "Carol").await;
    alice.collect_for(Duration::from_millis(200)).await;

    alice.command("kill Carol").await;
    let line = alice.wait_for(SYSTEM_CHAT).await;
    assert!(mentions(&line.body, "death.attack.genericKill"));
    let line = alice.wait_for(SYSTEM_CHAT).await;
    assert!(mentions(&line.body, "commands.kill.success.single"));
    assert!(mentions(&line.body, "/tell Carol "));
    let screen = carol.wait_for(cb::PLAYER_COMBAT_KILL).await;
    assert!(mentions(&screen.body, "/tell Carol "));
    alice.collect_for(Duration::from_millis(200)).await;

    alice.command("kill @a").await;
    bob.wait_for(cb::PLAYER_COMBAT_KILL).await;
    let frames = alice.collect_for(Duration::from_millis(500)).await;
    let lines = of(&frames, SYSTEM_CHAT);
    let feedback = lines
        .iter()
        .find(|body| mentions(body, "commands.kill.success.multiple"))
        .expect("retour multiple");
    assert!(
        feedback.windows(4).any(|part| part == [0, 0, 0, 3]),
        "Carol, deja morte, est comptee"
    );

    let deaths = lines
        .iter()
        .filter(|body| mentions(body, "death.attack.genericKill"));
    assert_eq!(deaths.count(), 2, "Carol ne meurt pas une seconde fois");

    alice.command("kill Bob").await;
    let line = alice.wait_for(SYSTEM_CHAT).await;
    assert!(mentions(&line.body, "commands.kill.success.single"));
}

#[tokio::test]
async fn reapparition_remet_le_joueur_en_jeu() {
    let addr = start_server().await;
    let mut alice = Client::join(addr, "Alice").await;
    let mut bob = Client::join(addr, "Bob").await;
    alice.move_to(AWAY, true).await;
    bob.collect_for(Duration::from_millis(400)).await;
    alice.send(0x0C, &[0x00]).await;
    alice.command("give Alice stone 5").await;
    alice.wait_for(SYSTEM_CHAT).await;
    let frames = alice.collect_for(Duration::from_millis(300)).await;
    assert!(of(&frames, cb::RESPAWN).is_empty(), "vivante : rien");

    alice.command("kill").await;
    let mut body = vec![1];
    write_var_int(alice.entity_id, &mut body);
    while bob.wait_for(REMOVE_ENTITIES).await.body != body {}
    alice.collect_for(Duration::from_millis(200)).await;
    alice.send(0x0C, &[0x00]).await;
    let frames = alice.collect_for(Duration::from_millis(800)).await;
    let (own, frames): (Vec<Frame>, Vec<Frame>) = frames.into_iter().partition(|frame| {
        frame.id == UPDATE_ATTRIBUTES && leading_id(frame) == Some(alice.entity_id)
    });
    assert_eq!(own.len(), 1, "attributs renvoyés une fois");
    assert_eq!(
        order(&frames),
        [
            PLAYER_ABILITIES,
            cb::RESPAWN,
            PLAYER_POSITION,
            cb::SET_DEFAULT_SPAWN_POSITION,
            cb::CHANGE_DIFFICULTY,
            cb::SET_EXPERIENCE,
            GAME_EVENT,
            cb::ENTITY_EVENT,
            COMMANDS,
            CONTAINER_SET_CONTENT,
            SET_ENTITY_DATA,
            cb::SET_HEALTH,
            BUNDLE_DELIMITER,
            ADD_ENTITY,
            SET_ENTITY_DATA,
            UPDATE_ATTRIBUTES,
            BUNDLE_DELIMITER,
        ]
    );
    let overworld = "13 6d696e6563726166743a6f766572776f726c64";
    let respawn = format!(
        "00 {overworld} 0000000000000000 00 00 00 00 01 {overworld} 0000028000000fc4 00 3f 00"
    );
    assert_eq!(of(&frames, cb::RESPAWN), [hex(&respawn)]);
    let position = &of(&frames, PLAYER_POSITION)[0];
    assert_eq!(position[0], 0x02);
    assert_eq!(position[1..], position_tail(SPAWN));
    let anchor = format!("{overworld} 0000000000000fc4 00000000 00000000");
    assert_eq!(of(&frames, cb::SET_DEFAULT_SPAWN_POSITION), [hex(&anchor)]);
    assert_eq!(of(&frames, cb::CHANGE_DIFFICULTY), [hex("0200")]);
    assert_eq!(of(&frames, cb::SET_EXPERIENCE), [hex("00000000 00 00")]);
    assert_eq!(of(&frames, GAME_EVENT), [hex("0d 00000000")]);
    let content = &of(&frames, CONTAINER_SET_CONTENT)[0];
    assert_eq!(content[0], 0x00);
    assert_eq!(content[2], 46);
    assert_eq!(content[3..], [0; 47]);
    assert_eq!(
        of(&frames, SET_ENTITY_DATA)[0],
        alice.own("09 03 41a00000 ff")
    );
    assert_eq!(of(&frames, cb::SET_HEALTH), [hex("41a00000 14 40a00000")]);

    let seen = bob.collect_for(Duration::ZERO).await;
    let seen = without_other_entities(&seen, alice.entity_id);
    assert_eq!(
        order(&seen)[..5],
        [
            BUNDLE_DELIMITER,
            ADD_ENTITY,
            SET_ENTITY_DATA,
            UPDATE_ATTRIBUTES,
            BUNDLE_DELIMITER
        ]
    );
    let later = &order(&seen)[5..];
    assert!(
        matches!(later, [] | [UPDATE_ATTRIBUTES]),
        "attributs renvoyés au plus une fois : {later:?}"
    );
    let entity = &of(&seen, ADD_ENTITY)[0];
    let (entity_id, header) = read_var_int(entity).unwrap().unwrap();
    assert_eq!(entity_id, alice.entity_id);
    let (kind, _) = read_var_int(&entity[header + 16..]).unwrap().unwrap();
    assert_eq!(kind, 159);
    let mut place = Vec::new();
    for value in SPAWN {
        write_f64(value, &mut place);
    }
    let start = header + 16 + 2;
    assert_eq!(entity[start..start + 24], place[..]);
    assert_eq!(shown_healths(&seen, alice.entity_id), [20.0]);

    alice.accept_teleport(2, SPAWN).await;
    alice.move_to([1.5, -60.0, 0.5], true).await;
    let seen = bob.collect_for(Duration::from_millis(300)).await;
    let seen = without_other_entities(&seen, alice.entity_id);
    assert_eq!(order(&seen), [0; 0], "client pas encore charge");
    alice.send(0x2C, &[]).await;
    alice.move_to([2.5, -60.0, 0.5], true).await;
    let seen = bob.collect_for(Duration::from_millis(300)).await;
    let seen = without_other_entities(&seen, alice.entity_id);
    assert!(!order(&seen).is_empty(), "les deplacements reprennent");
}

#[tokio::test]
async fn jauges_retrouvees_apres_un_redemarrage() {
    let store = fresh_store();
    let mut hungry = Compound::new();
    hungry.set("DataVersion", Tag::Int(5023));
    hungry.set("foodLevel", Tag::Int(7));
    hungry.set("foodSaturationLevel", Tag::Float(0.0));
    hungry.set("foodExhaustionLevel", Tag::Float(1.5));
    PlayerStore::new(store.base())
        .save(offline_uuid("Alice"), &hungry)
        .unwrap();

    let realm = Realm::open(&store).await;
    let mut alice = Client::connect(realm.addr, "Alice").await;
    let gauges = alice.wait_for(cb::SET_HEALTH).await;
    assert_eq!(gauges.body, hex("41a00000 07 00000000"));
    alice.send(0x2C, &[]).await;
    alice.fall(10).await;
    let gauges = alice.wait_for(cb::SET_HEALTH).await;
    assert_eq!(gauges.body, hex("41500000 07 00000000"));
    alice.teleport([0.5, -50.0, 0.5]).await;
    for y in [-51.0, -52.0, -53.0, -54.0] {
        alice.move_to([0.5, y, 0.5], false).await;
    }
    alice.command("difficulty").await;
    while !mentions(
        &alice.wait_for(SYSTEM_CHAT).await.body,
        "commands.difficulty.query",
    ) {}
    realm.close().await;

    let root = saved_root(&store, "Alice");
    for (name, tag) in [
        ("Health", Tag::Float(13.0)),
        ("foodLevel", Tag::Int(7)),
        ("foodSaturationLevel", Tag::Float(0.0)),
        ("foodExhaustionLevel", Tag::Float(1.5)),
        ("Air", Tag::Short(300)),
        ("Fire", Tag::Short(-20)),
        ("fall_distance", Tag::Double(4.0)),
        ("DeathTime", Tag::Short(0)),
    ] {
        assert_eq!(root.get(name), Some(&tag), "{name}");
    }

    let realm = Realm::open(&store).await;
    let mut alice = Client::connect(realm.addr, "Alice").await;
    let position = &of(&alice.joining, PLAYER_POSITION)[0];
    assert_eq!(position[1..], position_tail([0.5, -54.0, 0.5]));
    let data = alice.wait_for(SET_ENTITY_DATA).await;
    assert_eq!(data.body, alice.own("09 03 41500000 ff"));
    let gauges = alice.wait_for(cb::SET_HEALTH).await;
    assert_eq!(gauges.body, hex("41500000 07 00000000"));
    alice.send(0x2C, &[]).await;
    for step in 1..=6 {
        let y = -54.0 - f64::from(step);
        alice.move_to([0.5, y, 0.5], step == 6).await;
    }
    let gauges = alice.wait_for(cb::SET_HEALTH).await;
    assert_eq!(
        gauges.body,
        hex("40c00000 07 00000000"),
        "quatre blocs avant l'arrêt et six après"
    );
    realm.close().await;
}

#[tokio::test]
async fn mort_deconnecte_revient_mort_et_peut_reapparaitre() {
    let store = fresh_store();
    let realm = Realm::open(&store).await;
    let mut alice = Client::join(realm.addr, "Alice").await;
    alice.move_to(AWAY, true).await;
    alice.command("give Alice stone 5").await;
    alice.wait_for(SYSTEM_CHAT).await;
    alice.command("kill").await;
    alice.wait_for(cb::PLAYER_COMBAT_KILL).await;
    let gauges = alice.wait_for(cb::SET_HEALTH).await;
    assert_eq!(gauges.body, hex("00000000 14 40a00000"));
    drop(alice);
    realm.close().await;

    let root = saved_root(&store, "Alice");
    assert_eq!(root.get("Health"), Some(&Tag::Float(0.0)));
    let nothing = Tag::List(TagList::compounds(Vec::new()));
    assert_eq!(root.get("Inventory"), Some(&nothing));
    let place = root.get("LastDeathLocation").unwrap();
    let place = place.as_compound().unwrap();
    assert_eq!(place.get("pos"), Some(&Tag::IntArray(vec![10, -60, 0])));

    let realm = Realm::open(&store).await;
    let mut bob = Client::join(realm.addr, "Bob").await;
    bob.collect_for(Duration::from_millis(300)).await;
    let mut alice = Client::connect(realm.addr, "Alice").await;
    let overworld = "13 6d696e6563726166743a6f766572776f726c64";
    let grave = hex(&format!("01 {overworld} 0000028000000fc4"));
    let holds_grave = |body: &[u8]| body.windows(grave.len()).any(|part| part == grave);
    assert!(holds_grave(&alice.joining[0].body), "lieu de mort au login");
    let frames = alice.collect_for(Duration::from_millis(1600)).await;
    assert!(of(&frames, cb::PLAYER_COMBAT_KILL).is_empty());
    assert_eq!(shown_healths(&frames, alice.entity_id), [0.0]);
    assert_eq!(of(&frames, cb::SET_HEALTH), [hex("00000000 14 40a00000")]);
    let mut smoke = alice.entity_id.to_be_bytes().to_vec();
    smoke.push(0x3C);
    assert_eq!(of(&frames, cb::ENTITY_EVENT), [smoke]);

    bob.collect_for(Duration::ZERO).await;
    alice.send(0x2C, &[]).await;
    alice.move_to([12.5, -60.0, 0.5], true).await;
    let seen = bob.collect_for(Duration::from_millis(400)).await;
    assert_eq!(order(&seen), [0; 0], "un mort ne bouge pas");

    let (respawn, _) = alice.respawn().await;
    assert!(holds_grave(&respawn.body), "lieu de mort au respawn");
    let gauges = alice.wait_for(cb::SET_HEALTH).await;
    assert_eq!(gauges.body, hex("41a00000 14 40a00000"));
    bob.wait_for(ADD_ENTITY).await;
    realm.close().await;
    let root = saved_root(&store, "Alice");
    assert_eq!(root.get("Health"), Some(&Tag::Float(20.0)));
    assert_eq!(root.get("DeathTime"), Some(&Tag::Short(0)));
    assert!(root.get("LastDeathLocation").is_some());
}

#[tokio::test]
async fn immunite_jusqu_au_chargement_apres_reapparition() {
    let addr = start_server().await;
    let mut alice = Client::join(addr, "Alice").await;
    alice.command("kill").await;
    alice.wait_for(cb::PLAYER_COMBAT_KILL).await;
    let asked = Instant::now();
    let (respawn, first) = alice.respawn().await;
    alice.teleport(VOID).await;
    let mut blows = Vec::new();
    for _ in 0..5 {
        blows.push(alice.wait_for(cb::DAMAGE_EVENT).await.at);
    }
    let [longest, shortest] = [asked, respawn.at].map(|from| blows[0] - from);
    assert!(
        longest > Duration::from_millis(2850) && shortest < Duration::from_millis(4000),
        "soixante ticks attendus, mesure entre {shortest:?} et {longest:?}"
    );
    let gap = (blows[4] - blows[0]) / 4;
    assert!(
        gap > Duration::from_millis(300) && gap < Duration::from_millis(900),
        "dix ticks attendus, mesure {gap:?}"
    );

    alice.wait_for(cb::PLAYER_COMBAT_KILL).await;
    let (body, second) = alice.respawn().await;
    assert!(first > 1 && second > first, "{first} puis {second}");
    let tail = hex("0000000000000f38 00 3f 00");
    assert!(body.body.ends_with(&tail), "mort en (0, -200, 0)");
    alice.teleport(VOID).await;
    let quiet = alice.collect_for(Duration::from_millis(300)).await;
    assert!(of(&quiet, cb::DAMAGE_EVENT).is_empty());
    let loaded = Instant::now();
    alice.send(0x2C, &[]).await;
    let blow = alice.wait_for(cb::DAMAGE_EVENT).await;
    let delay = blow.at - loaded;
    assert!(delay < Duration::from_millis(1500), "mesure {delay:?}");
}

async fn difficulties(clients: [&mut Client; 2]) -> [Vec<Vec<u8>>; 2] {
    sleep(Duration::from_millis(300)).await;
    let mut seen = [Vec::new(), Vec::new()];
    for (client, bodies) in clients.into_iter().zip(&mut seen) {
        let frames = client.collect_for(Duration::ZERO).await;
        *bodies = of(&frames, cb::CHANGE_DIFFICULTY);
    }
    seen
}

#[tokio::test]
async fn difficulte_par_commande_et_par_paquet() {
    let ops = vec!["Alice".to_owned()];
    let registry = PlayerRegistry::with_permissions("Verdigris", 20, ops, 0);
    let addr = start_server_with(registry).await;
    let mut alice = Client::join(addr, "Alice").await;
    let mut bob = Client::join(addr, "Bob").await;
    alice.collect_for(Duration::from_millis(300)).await;
    bob.collect_for(Duration::ZERO).await;

    let asked = [
        ("difficulty", "query", "options.difficulty.normal"),
        ("difficulty normal", "failure", "options.difficulty.normal"),
    ];
    for (command, key, value) in asked {
        alice.command(command).await;
        let line = alice.wait_for(SYSTEM_CHAT).await.body;
        assert!(mentions(&line, &format!("commands.difficulty.{key}")));
        assert!(mentions(&line, value));
        let seen = difficulties([&mut alice, &mut bob]).await;
        assert!(seen.iter().all(Vec::is_empty), "{command}");
    }

    for (name, body) in [("hard", "0300"), ("easy", "0100")] {
        alice.command(&format!("difficulty {name}")).await;
        let change = alice.wait_for(cb::CHANGE_DIFFICULTY).await.body;
        assert_eq!(change, hex(body));
        let line = alice.wait_for(SYSTEM_CHAT).await.body;
        assert!(mentions(&line, "commands.difficulty.success"));
        assert!(mentions(&line, &format!("options.difficulty.{name}")));
        assert_eq!(bob.wait_for(cb::CHANGE_DIFFICULTY).await.body, hex(body));
    }

    bob.send(0x04, &[0x03]).await;
    bob.send(0x1D, &[0x01]).await;
    let seen = difficulties([&mut alice, &mut bob]).await;
    assert!(seen.iter().all(Vec::is_empty), "Bob n'a pas la permission");

    let packets = [
        (0x04, 0x02, "0200"),
        (0x04, 0x02, "0200"),
        (0x1D, 0x01, "0201"),
    ];
    for (id, value, body) in packets {
        alice.send(id, &[value]).await;
        let seen = difficulties([&mut alice, &mut bob]).await;
        assert!(seen.iter().all(|bodies| *bodies == [hex(body)]), "{seen:?}");
    }
    for value in [0x03, 0x07] {
        alice.send(0x04, &[value]).await;
        let seen = difficulties([&mut alice, &mut bob]).await;
        assert!(seen.iter().all(Vec::is_empty), "monde verrouille");
    }
    alice.command("difficulty peaceful").await;
    let seen = difficulties([&mut alice, &mut bob]).await;
    assert!(
        seen.iter().all(|bodies| *bodies == [hex("0001")]),
        "la commande passe malgre le verrou"
    );
}

#[tokio::test]
async fn difficulte_du_fichier_et_verrou_gardes_au_redemarrage() {
    let store = fresh_store();
    let root = store.base();
    std::fs::create_dir_all(root).unwrap();
    std::fs::write(
        root.join(PROPERTIES_FILE),
        "level-type=minecraft\\:flat\nonline-mode=false\nwhite-list=false\ndifficulty=hard\n",
    )
    .unwrap();
    let uuid = dashed_uuid(offline_uuid("Alice"));
    let ops =
        format!(r#"[{{"uuid":"{uuid}","name":"Alice","level":4,"bypassesPlayerLimit":false}}]"#);
    std::fs::write(root.join(OPS_FILE), ops).unwrap();

    let realm = open_configured(root).await;
    let mut alice = Client::connect(realm.addr, "Alice").await;
    assert_eq!(alice.joining[1].body, hex("0300"));
    alice.send(0x1D, &[0x01]).await;
    let change = alice.wait_for(cb::CHANGE_DIFFICULTY).await;
    assert_eq!(change.body, hex("0301"));
    alice.command("difficulty easy").await;
    let change = alice.wait_for(cb::CHANGE_DIFFICULTY).await;
    assert_eq!(change.body, hex("0101"), "la commande passe le verrou");
    realm.close().await;

    let realm = open_configured(root).await;
    let alice = Client::connect(realm.addr, "Alice").await;
    assert_eq!(
        alice.joining[1].body,
        hex("0301"),
        "le fichier reprend la main, le verrou reste"
    );
    realm.close().await;
}

#[tokio::test]
async fn regeneration_en_paisible() {
    let addr = start_server().await;
    let mut alice = Client::join(addr, "Alice").await;
    alice.command("difficulty peaceful").await;
    alice.wait_for(SYSTEM_CHAT).await;
    alice.teleport(VOID).await;
    alice.wait_for(cb::DAMAGE_EVENT).await;
    alice.teleport(SPAWN).await;
    let frames = alice.collect_for(Duration::from_millis(4500)).await;
    let healths = healths(&frames);
    assert!(
        healths.windows(2).all(|pair| pair[1] > pair[0]),
        "{healths:?}"
    );
    assert_eq!(healths.last(), Some(&20.0));
    let last = of(&frames, cb::SET_HEALTH).pop().unwrap();
    assert_eq!(last[4], 20, "la faim ne baisse pas");
}

#[tokio::test]
async fn chute_de_dix_blocs_vue_par_un_voisin() {
    let addr = start_server().await;
    let mut alice = Client::join(addr, "Alice").await;
    let mut bob = Client::join(addr, "Bob").await;
    bob.move_to([5.5, -60.0, 0.5], true).await;
    alice.collect_for(Duration::from_millis(300)).await;

    alice.fall(2).await;
    let frames = alice.collect_for(Duration::from_millis(300)).await;
    assert!(of(&frames, cb::DAMAGE_EVENT).is_empty(), "deux blocs");
    alice.teleport([0.5, -58.0, 0.5]).await;
    for (y, on_ground) in [(-56.0, false), (-57.0, false), (-58.0, true)] {
        alice.move_to([0.5, y, 0.5], on_ground).await;
    }
    let frames = alice.collect_for(Duration::from_millis(300)).await;
    assert!(of(&frames, cb::DAMAGE_EVENT).is_empty(), "montee puis deux");

    bob.collect_for(Duration::ZERO).await;
    alice.fall(10).await;
    let blow = alice.wait_for(cb::DAMAGE_EVENT).await;
    assert_eq!(blow.body, alice.own("0a 00 00 00"));
    let gauges = alice.wait_for(cb::SET_HEALTH).await;
    assert_eq!(gauges.body, hex("41500000 14 40a00000"));
    let seen = bob.collect_for(Duration::from_millis(300)).await;
    let wanted = [cb::SOUND, cb::DAMAGE_EVENT, SET_ENTITY_DATA];
    let mut order = order(&seen);
    order.retain(|id| wanted.contains(id));
    assert_eq!(
        order[..4],
        [cb::SOUND, cb::DAMAGE_EVENT, cb::SOUND, SET_ENTITY_DATA]
    );
    assert_eq!(sound_ids(&seen), [1313, 1317]);
    assert_eq!(
        shown_healths(&seen, alice.entity_id).first(),
        Some(&13.0),
        "vingt moins sept"
    );
}

#[tokio::test]
async fn chute_mortelle_selon_la_hauteur() {
    let addr = start_server().await;
    let mut alice = Client::join(addr, "Alice").await;
    alice.fall(40).await;
    let screen = alice.wait_for(cb::PLAYER_COMBAT_KILL).await;
    assert!(mentions(&screen.body, "death.fell.accident.generic"));

    let mut bob = Client::join(addr, "Bob").await;
    bob.game_mode("creative").await;
    bob.fall(40).await;
    let frames = bob.collect_for(Duration::from_millis(300)).await;
    assert!(of(&frames, cb::DAMAGE_EVENT).is_empty(), "createur");
}

fn airs(frames: &[Frame], entity_id: i32) -> Vec<i32> {
    let prefix = owned_by(entity_id, "01 01");
    of(frames, SET_ENTITY_DATA)
        .iter()
        .filter_map(|body| body.strip_prefix(&prefix[..]))
        .map(|rest| read_var_int(rest).unwrap().unwrap().0)
        .collect()
}

#[tokio::test]
async fn noyade_apres_seize_secondes_puis_reprise_d_air() {
    let pool = [-60, -59, -58].map(|y| ([4, y, 0], "water"));
    let addr = start_server_on(&pool).await;
    let mut alice = Client::join(addr, "Alice").await;
    let mut bob = Client::join(addr, "Bob").await;
    bob.collect_for(Duration::from_millis(300)).await;
    alice.teleport([4.5, -60.0, 0.5]).await;
    let mut frames = Vec::new();
    while frames
        .last()
        .is_none_or(|frame: &Frame| frame.id != cb::SET_HEALTH)
    {
        frames.push(alice.next().await);
    }
    frames.push(alice.wait_for(SET_ENTITY_DATA).await);
    let expected: Vec<i32> = (-19..300).rev().chain([0]).collect();
    assert_eq!(airs(&frames, alice.entity_id), expected);
    assert_eq!(
        of(&frames, SET_ENTITY_DATA).last(),
        Some(&alice.own("01 01 00 09 03 41900000 ff"))
    );
    let bubbles = [alice.entity_id.to_be_bytes().as_slice(), &[67]].concat();
    let drowned: Vec<Frame> = frames[frames.len() - 4..].to_vec();
    assert_eq!(
        order(&drowned),
        [
            cb::ENTITY_EVENT,
            cb::DAMAGE_EVENT,
            cb::SET_HEALTH,
            SET_ENTITY_DATA
        ]
    );
    assert_eq!(drowned[0].body, bubbles);
    assert_eq!(drowned[1].body, alice.own("06 00 00 00"));
    assert_eq!(drowned[2].body, hex("41900000 14 40a00000"));

    alice.teleport(SPAWN).await;
    let frames = alice.collect_for(Duration::from_millis(500)).await;
    let recovered = airs(&frames, alice.entity_id);
    assert!(recovered.len() > 4);
    assert!(
        recovered.windows(2).all(|pair| pair[1] - pair[0] == 4),
        "{recovered:?}"
    );

    let seen = bob.collect_for(Duration::ZERO).await;
    assert_eq!(airs(&seen, alice.entity_id)[..320], expected);
    assert!(of(&seen, cb::ENTITY_EVENT).contains(&bubbles));
    assert_eq!(sound_ids(&seen), [1318]);
}

#[tokio::test]
async fn suffocation_seulement_dans_un_bloc_qui_etouffe() {
    let addr = start_server_on(&[
        ([4, -60, 0], "stone"),
        ([4, -59, 0], "stone"),
        ([6, -60, 0], "glass"),
        ([6, -59, 0], "glass"),
        ([8, -59, 0], "stone"),
    ])
    .await;
    let mut alice = Client::join(addr, "Alice").await;
    let mut blows = Vec::new();
    for (x, mode) in [
        (4.5, "survival"),
        (6.5, "survival"),
        (8.5, "survival"),
        (4.5, "spectator"),
    ] {
        alice.command(&format!("gamemode {mode}")).await;
        alice.teleport([x, -60.0, 0.5]).await;
        let frames = alice.collect_for(Duration::from_millis(1300)).await;
        alice.teleport(SPAWN).await;
        alice.collect_for(Duration::from_millis(600)).await;
        let bodies = of(&frames, cb::DAMAGE_EVENT);
        assert!(bodies.iter().all(|body| *body == alice.own("16 00 00 00")));
        blows.push(bodies.len());
    }
    assert!((2..=3).contains(&blows[0]), "{blows:?}");
    assert_eq!(blows[1..], [0, 1, 0], "verre, tete seule, spectateur");
}

#[tokio::test]
async fn echelle_et_eau_arretent_la_chute() {
    let mut blocks = vec![([4, -60, 0], "water")];
    blocks.extend((-60..-55).map(|y| ([6, y, 0], "ladder")));
    let addr = start_server_on(&blocks).await;
    let mut alice = Client::join(addr, "Alice").await;
    for x in [4.5, 6.5, 8.5] {
        alice.teleport([x, -48.0, 0.5]).await;
        for step in 1..=6 {
            let y = -48.0 - 2.0 * f64::from(step);
            alice.move_to([x, y, 0.5], step == 6).await;
        }
        let frames = alice.collect_for(Duration::from_millis(300)).await;
        let expected = usize::from(x == 8.5);
        assert_eq!(of(&frames, cb::DAMAGE_EVENT).len(), expected, "{x}");
    }
}

fn fire_flags(frames: &[Frame], entity_id: i32) -> Vec<bool> {
    let prefix = owned_by(entity_id, "00 00");
    of(frames, SET_ENTITY_DATA)
        .iter()
        .filter_map(|body| body.strip_prefix(&prefix[..]))
        .map(|rest| rest[0] & 1 != 0)
        .collect()
}

fn blows(frames: &[Frame], entity_id: i32) -> Vec<u8> {
    let header = var_int(entity_id).len();
    of(frames, cb::DAMAGE_EVENT)
        .iter()
        .map(|body| body[header])
        .collect()
}

#[tokio::test]
async fn lave_feu_sur_soi_puis_extinction() {
    let addr = start_server_on(&[
        ([4, -61, 0], "stone"),
        ([4, -60, 0], "lava"),
        ([8, -61, 0], "stone"),
        ([8, -60, 0], "water"),
    ])
    .await;
    let mut alice = Client::join(addr, "Alice").await;
    let mut bob = Client::join(addr, "Bob").await;
    bob.collect_for(Duration::from_millis(300)).await;
    alice.teleport([4.5, -60.0, 0.5]).await;
    let first = alice.wait_for(cb::DAMAGE_EVENT).await;
    assert_eq!(first.body, alice.own("18 00 00 00"));
    assert_eq!(sound_ids(&[alice.wait_for(cb::SOUND).await]), [700]);
    let gauges = alice.wait_for(cb::SET_HEALTH).await;
    assert_eq!(gauges.body, hex("41800000 14 40a00000"));
    let bathed = alice.collect_until(cb::DAMAGE_EVENT).await;
    assert_eq!(blows(&bathed, alice.entity_id), [0x18]);
    assert_eq!(fire_flags(&bathed, alice.entity_id), [true]);

    alice.teleport([12.5, -60.0, 0.5]).await;
    let mut dried = Vec::new();
    while !blows(&dried, alice.entity_id).contains(&0x1F) {
        dried.extend(alice.collect_until(cb::DAMAGE_EVENT).await);
    }
    let hits = blows(&dried, alice.entity_id);
    let scalds = hits.iter().filter(|&&kind| kind == 0x18).count();
    assert_eq!(hits.len(), scalds + 1, "{hits:?}");

    alice.teleport([8.5, -60.0, 0.5]).await;
    let doused = alice.collect_until(cb::SOUND).await;
    assert!(
        blows(&doused, alice.entity_id)
            .iter()
            .all(|&kind| kind == 0x1F)
    );
    assert_eq!(sound_ids(&doused), [705]);
    let calm = alice.collect_for(Duration::from_millis(1500)).await;
    assert!(blows(&calm, alice.entity_id).is_empty(), "eteinte");
    assert!(sound_ids(&calm).is_empty());
    let flags = [&dried[..], &doused, &calm].map(|part| fire_flags(part, alice.entity_id));
    assert_eq!(flags.concat(), [false]);

    let seen = bob.collect_for(Duration::ZERO).await;
    assert_eq!(fire_flags(&seen, alice.entity_id), [true, false]);
    let heard = sound_ids(&seen);
    let sizzles = heard.iter().filter(|&&id| id == 700).count();
    assert!(sizzles >= 2 + scalds, "{heard:?}");
    assert_eq!(heard.last(), Some(&705));
    assert!(heard.contains(&1320), "{heard:?}");
}

#[tokio::test]
async fn mort_dans_la_lave_eteint_le_feu() {
    let addr = start_server_on(&[([4, -60, 0], "lava")]).await;
    let mut alice = Client::join(addr, "Alice").await;
    alice.game_mode("creative").await;
    alice.teleport([4.5, -60.0, 0.5]).await;
    let frames = alice.collect_for(Duration::from_millis(400)).await;
    assert!(of(&frames, cb::DAMAGE_EVENT).is_empty(), "createur");
    assert!(fire_flags(&frames, alice.entity_id).is_empty());
    alice.game_mode("survival").await;
    let mut frames = Vec::new();
    while frames
        .last()
        .is_none_or(|frame: &Frame| frame.id != cb::PLAYER_COMBAT_KILL)
    {
        frames.push(alice.next().await);
    }
    let screen = &frames.last().unwrap().body;
    assert!(mentions(screen, "death.attack.lava"));
    frames.extend(alice.collect_for(Duration::from_millis(500)).await);
    assert_eq!(fire_flags(&frames, alice.entity_id), [true, false]);
}

#[tokio::test]
async fn feu_braises_et_magma() {
    let addr = start_server_on(&[
        ([4, -60, 0], "fire"),
        ([6, -60, 0], "soul_campfire"),
        ([8, -61, 0], "magma_block"),
    ])
    .await;
    let mut alice = Client::join(addr, "Alice").await;
    for (x, kind) in [(6.5, 0x03), (8.5, 0x14)] {
        alice.teleport([x, -60.0, 0.5]).await;
        alice.move_to([x, -60.0, 0.5], true).await;
        let blow = alice.wait_for(cb::DAMAGE_EVENT).await;
        assert_eq!(blows(&[blow], alice.entity_id), [kind]);
        let gauges = alice.wait_for(cb::SET_HEALTH).await;
        if x == 6.5 {
            assert_eq!(healths(&[gauges]), [18.0], "feu de camp des ames");
        }
        alice.teleport(SPAWN).await;
        alice.collect_for(Duration::from_millis(700)).await;
    }
    alice.teleport([4.5, -60.0, 0.5]).await;
    let frames = alice.collect_for(Duration::from_millis(1300)).await;
    let kinds = blows(&frames, alice.entity_id);
    assert_eq!(kinds[..3], [0x15, 0x15, 0x1F]);
    assert_eq!(fire_flags(&frames, alice.entity_id), [true]);
}

const USING: u8 = 0x01;
const OFF_HAND: u8 = 0x02;

impl Client {
    async fn use_item(&mut self, hand: u8, sequence: u8) {
        self.send(0x43, &[hand, sequence, 0, 0, 0, 0, 0, 0, 0, 0])
            .await;
    }

    async fn give(&mut self, item: &str) {
        self.command(&format!("give @s {item}")).await;
        self.wait_for(SYSTEM_CHAT).await;
        self.collect_for(Duration::from_millis(200)).await;
    }

    async fn player_action(&mut self, action: u8) {
        self.send(0x29, &[action, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
            .await;
    }
}

fn hand_flags(frames: &[Frame], entity_id: i32) -> Vec<u8> {
    let prefix = owned_by(entity_id, "08 00");
    of(frames, SET_ENTITY_DATA)
        .iter()
        .filter_map(|body| body.strip_prefix(&prefix[..]))
        .map(|rest| rest[0])
        .collect()
}

#[tokio::test]
async fn pain_mange_en_trente_deux_ticks_sous_les_yeux_d_un_voisin() {
    let addr = start_server().await;
    let mut alice = Client::join(addr, "Alice").await;
    let mut bob = Client::join(addr, "Bob").await;
    alice.sprint().await;
    alice.pace(245).await;
    alice.teleport(SPAWN).await;
    alice.give("bread 2").await;
    let frames = alice.collect_for(Duration::from_millis(400)).await;
    assert!(of(&frames, cb::DAMAGE_EVENT).is_empty());
    bob.collect_for(Duration::ZERO).await;

    alice.use_item(0, 1).await;
    let begun = alice.wait_for(SET_ENTITY_DATA).await;
    assert_eq!(begun.body, alice.own("08 00 01 ff"));
    assert_eq!(alice.next().await.id, BLOCK_CHANGED_ACK);
    let done = alice.wait_for(cb::ENTITY_EVENT).await;
    let took = done.at - begun.at;
    assert!(
        took > Duration::from_millis(1450) && took < Duration::from_millis(2600),
        "trente deux ticks attendus, mesure {took:?}"
    );
    let complete = [alice.entity_id.to_be_bytes().as_slice(), &[9]].concat();
    assert_eq!(done.body, complete);
    let frames = alice.collect_for(Duration::from_millis(400)).await;
    assert_eq!(
        order(&frames),
        [
            cb::SOUND,
            cb::SOUND,
            cb::SET_HEALTH,
            SET_ENTITY_DATA,
            CONTAINER_SET_SLOT
        ]
    );
    assert_eq!(sound_ids(&frames), [703, 1315]);
    assert_eq!(of(&frames, cb::SET_HEALTH), [hex("41a00000 14 40c00000")]);
    assert_eq!(hand_flags(&frames, alice.entity_id), [0]);
    let slot = &of(&frames, CONTAINER_SET_SLOT)[0];
    assert!(slot.ends_with(&hex("0024 01 ab08 00 00")), "{slot:02x?}");

    let seen = bob.collect_for(Duration::ZERO).await;
    assert_eq!(sound_ids(&seen), [vec![703; 8], vec![1315]].concat());
    let sources: Vec<u8> = of(&seen, cb::SOUND).iter().map(|body| body[2]).collect();
    assert_eq!(sources, [7, 7, 7, 7, 7, 7, 7, 6, 7]);
    assert_eq!(hand_flags(&seen, alice.entity_id), [USING, 0]);
    assert!(of(&seen, cb::ENTITY_EVENT).is_empty());
    let shown = alice.own("00 01 ab08 00 00");
    assert_eq!(of(&seen, SET_EQUIPMENT), [shown]);
}

#[tokio::test]
async fn repas_refuse_ou_interrompu() {
    let addr = start_server().await;
    let mut alice = Client::join(addr, "Alice").await;
    alice.give("bread 2").await;
    alice.use_item(0, 1).await;
    let frames = alice.collect_for(Duration::from_millis(400)).await;
    assert!(
        hand_flags(&frames, alice.entity_id).is_empty(),
        "faim pleine"
    );
    assert_eq!(of(&frames, BLOCK_CHANGED_ACK), [[1]]);

    alice.send(0x36, &[0, 1]).await;
    alice.give("golden_apple 2").await;
    alice.send(0x36, &[0, 1]).await;
    for (sequence, gesture) in ["relache", "case", "mort"].into_iter().enumerate() {
        alice.use_item(0, sequence as u8 + 2).await;
        alice.collect_for(Duration::from_millis(400)).await;
        match gesture {
            "relache" => alice.player_action(6).await,
            "case" => alice.send(0x36, &[0, 0]).await,
            _ => alice.command("kill").await,
        }
        let frames = alice.collect_for(Duration::from_millis(400)).await;
        let flags = hand_flags(&frames, alice.entity_id);
        assert_eq!(flags.last().or(Some(&0)), Some(&0), "{gesture}");
        assert!(sound_ids(&frames).is_empty(), "{gesture}");
        if gesture != "mort" {
            assert_eq!(flags, [0], "{gesture}");
            assert!(of(&frames, CONTAINER_SET_SLOT).is_empty(), "{gesture}");
        }
        alice.send(0x36, &[0, 1]).await;
    }
    let frames = alice.collect_for(Duration::from_millis(1800)).await;
    assert!(sound_ids(&frames).is_empty(), "aucun repas ne se termine");
}

#[tokio::test]
async fn pomme_doree_en_main_secondaire() {
    let addr = start_server().await;
    let mut alice = Client::join(addr, "Alice").await;
    let mut bob = Client::join(addr, "Bob").await;
    alice.give("golden_apple 2").await;
    alice.player_action(7).await;
    alice.collect_for(Duration::from_millis(300)).await;
    let apple = alice.own("80 00 01 02 cc08 00 00");
    let seen = bob.collect_for(Duration::ZERO).await;
    assert_eq!(of(&seen, SET_EQUIPMENT).last(), Some(&apple));

    alice.use_item(0, 1).await;
    let frames = alice.collect_for(Duration::from_millis(300)).await;
    assert!(hand_flags(&frames, alice.entity_id).is_empty(), "main vide");
    alice.use_item(1, 2).await;
    alice.send(0x36, &[0, 4]).await;
    alice.wait_for(cb::ENTITY_EVENT).await;
    let frames = alice.collect_for(Duration::from_millis(400)).await;
    assert_eq!(hand_flags(&frames, alice.entity_id), [OFF_HAND]);
    let slot = &of(&frames, CONTAINER_SET_SLOT)[0];
    assert!(slot.ends_with(&hex("002d 01 cc08 00 00")), "{slot:02x?}");
    let seen = bob.collect_for(Duration::ZERO).await;
    assert_eq!(
        hand_flags(&seen, alice.entity_id),
        [USING | OFF_HAND, OFF_HAND]
    );
}
