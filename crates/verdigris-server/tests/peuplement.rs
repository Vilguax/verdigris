use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant, timeout_at};

use verdigris_protocol::play::packet_ids::{clientbound as play, serverbound};
use verdigris_protocol::{
    BlockPos, ENTITY_POSITION_SYNC_ID, ENTITY_TYPE_REGISTRY, ItemStack, MOVE_ENTITY_POS_ID,
    MOVE_ENTITY_POS_ROT_ID, decode_compressed_frame, decode_frame, encode_compressed_frame,
    encode_frame, item_id_of_name, read_var_int, static_registry_id, write_f32, write_f64,
    write_item_stack, write_string, write_u16, write_var_int,
};
use verdigris_server::{KeepAliveConfig, PROPERTIES_FILE, ServerConfig, run_configured};

const THRESHOLD: usize = 256;
const PATIENCE: Duration = Duration::from_secs(120);
const STROLL: f64 = 4.0;
const FIRST_SLOT: i16 = 36;
const UP: i32 = 1;
const CHUNKS_PER_TICK: f32 = 25.0;

static ROOTS: AtomicU32 = AtomicU32::new(0);

struct Root(PathBuf);

impl Root {
    fn new(mode: &str) -> Root {
        let index = ROOTS.fetch_add(1, Ordering::Relaxed);
        let name = format!("verdigris-peuplement-{}-{index}", std::process::id());
        let root = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&root).unwrap();
        let text = format!(
            "level-type=minecraft\\:flat\nonline-mode=false\nwhite-list=false\ngamemode={mode}\n"
        );
        std::fs::write(root.join(PROPERTIES_FILE), text).unwrap();
        Root(root)
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Realm {
    addr: SocketAddr,
    stop: oneshot::Sender<()>,
    task: JoinHandle<std::io::Result<()>>,
}

impl Realm {
    async fn open(root: &Root) -> Realm {
        let config = ServerConfig::load(&root.0).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel();
        let stopped = async {
            let _ = stopped.await;
        };
        let keep_alive = KeepAliveConfig::default();
        let task = tokio::spawn(run_configured(listener, keep_alive, config, stopped));
        Realm { addr, stop, task }
    }

    async fn close(self) {
        self.stop.send(()).unwrap();
        let end = timeout_at(Instant::now() + PATIENCE, self.task).await;
        end.expect("arrêt dans le délai").unwrap().unwrap();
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

#[derive(Debug, Clone, PartialEq)]
struct Beast {
    uuid: [u8; 16],
    kind: i32,
    first: [f64; 3],
    pos: [f64; 3],
    looks: Option<Vec<u8>>,
}

fn place(bytes: &[u8]) -> [f64; 3] {
    std::array::from_fn(|axis| {
        f64::from_be_bytes(bytes[axis * 8..axis * 8 + 8].try_into().unwrap())
    })
}

fn animals() -> [i32; 4] {
    ["cow", "pig", "sheep", "chicken"]
        .map(|name| static_registry_id(ENTITY_TYPE_REGISTRY, &format!("minecraft:{name}")).unwrap())
}

#[derive(Default)]
struct Sight {
    beasts: HashMap<i32, Beast>,
}

impl Sight {
    fn watch(&mut self, frame: &Frame) {
        let followed = [
            play::ADD_ENTITY,
            play::SET_ENTITY_DATA,
            ENTITY_POSITION_SYNC_ID,
            MOVE_ENTITY_POS_ID,
            MOVE_ENTITY_POS_ROT_ID,
        ];
        if !followed.contains(&frame.id) {
            return;
        }
        let (entity, used) = read_var_int(&frame.body).unwrap().unwrap();
        let body = &frame.body[used..];
        if frame.id == play::ADD_ENTITY {
            let (kind, used) = read_var_int(&body[16..]).unwrap().unwrap();
            if animals().contains(&kind) {
                let first = place(&body[16 + used..]);
                let beast = Beast {
                    uuid: body[..16].try_into().unwrap(),
                    kind,
                    first,
                    pos: first,
                    looks: None,
                };
                assert!(self.beasts.insert(entity, beast).is_none());
            }
            return;
        }
        let Some(beast) = self.beasts.get_mut(&entity) else {
            return;
        };
        if frame.id == play::SET_ENTITY_DATA {
            beast.looks.get_or_insert_with(|| body.to_vec());
            return;
        }
        let (_, used) = read_var_int(body).unwrap().unwrap();
        let body = &body[used..];
        match frame.id {
            ENTITY_POSITION_SYNC_ID => beast.pos = place(body),
            _ => {
                for (axis, side) in beast.pos.iter_mut().enumerate() {
                    let steps = i16::from_be_bytes([body[axis * 2], body[axis * 2 + 1]]);
                    *side += f64::from(steps) / 4096.0;
                }
            }
        }
    }

    fn dressed(&self) -> HashMap<[u8; 16], Beast> {
        let dressed = self.beasts.values().filter(|beast| beast.looks.is_some());
        dressed.map(|beast| (beast.uuid, beast.clone())).collect()
    }
}

struct Client {
    stream: OwnedWriteHalf,
    frames: UnboundedReceiver<Frame>,
    sight: Sight,
    deadline: Instant,
}

impl Client {
    async fn join(realm: &Realm, name: &str) -> Client {
        let mut stream = TcpStream::connect(realm.addr).await.unwrap();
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
        client.wait_for(play::LOGIN).await;
        client.sight = Sight::default();
        let frame = client.wait_for(play::PLAYER_POSITION).await;
        client.accept(&frame.body).await;
        client.send(serverbound::PLAYER_LOADED, &[]).await;
        client
    }

    async fn accept(&mut self, position: &[u8]) {
        let (id, used) = read_var_int(position).unwrap().unwrap();
        let mut body = Vec::new();
        write_var_int(id, &mut body);
        for side in place(&position[used..]) {
            write_f64(side, &mut body);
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
        match frame.id {
            play::KEEP_ALIVE => self.send(serverbound::KEEP_ALIVE, &frame.body).await,
            play::CHUNK_BATCH_FINISHED => {
                let mut pace = Vec::new();
                write_f32(CHUNKS_PER_TICK, &mut pace);
                self.send(serverbound::CHUNK_BATCH_RECEIVED, &pace).await;
            }
            _ => {}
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

    async fn farewell(mut self, realm: Realm) -> HashMap<[u8; 16], Beast> {
        realm.close().await;
        while let Ok(Some(frame)) = timeout_at(self.deadline, self.frames.recv()).await {
            self.sight.watch(&frame);
        }
        self.sight.dressed()
    }

    async fn hold(&mut self, name: &str) {
        let item = item_id_of_name(name).unwrap();
        let mut body = FIRST_SLOT.to_be_bytes().to_vec();
        write_item_stack(&ItemStack::new(item, 1), &mut body);
        self.send(serverbound::SET_CREATIVE_MODE_SLOT, &body).await;
    }

    async fn use_on(&mut self, pos: BlockPos) {
        let mut body = vec![0];
        body.extend_from_slice(&pos.to_long().to_be_bytes());
        write_var_int(UP, &mut body);
        for value in [0.5, 1.0, 0.5] {
            write_f32(value, &mut body);
        }
        body.extend([0, 0]);
        write_var_int(1, &mut body);
        self.send(serverbound::USE_ITEM_ON, &body).await;
    }
}

async fn find_again(root: &Root, left: &HashMap<[u8; 16], Beast>) {
    let realm = Realm::open(root).await;
    let mut client = Client::join(&realm, "Alice").await;
    client
        .see("les mêmes créatures après la relance", |sight| {
            let found = sight.dressed();
            left.keys().all(|uuid| found.contains_key(uuid))
        })
        .await;
    let found = client.farewell(realm).await;
    for (uuid, before) in left {
        let after = &found[uuid];
        assert_eq!((after.kind, &after.looks), (before.kind, &before.looks));
        let away = (0..3).map(|axis| (after.first[axis] - before.pos[axis]).powi(2));
        let away = away.sum::<f64>().sqrt();
        assert!(away < STROLL, "{before:?} {after:?}");
    }
}

#[tokio::test]
async fn les_animaux_nes_dans_l_herbe_sont_la_apres_un_redemarrage() {
    let root = Root::new("survival");
    let realm = Realm::open(&root).await;
    let mut client = Client::join(&realm, "Alice").await;
    client
        .see("un animal né tout seul", |sight| {
            !sight.dressed().is_empty()
        })
        .await;
    let left = client.farewell(realm).await;
    assert!(!left.is_empty());
    find_again(&root, &left).await;
}

#[tokio::test]
async fn un_animal_sorti_de_son_oeuf_est_la_apres_un_redemarrage() {
    let root = Root::new("creative");
    let realm = Realm::open(&root).await;
    let mut client = Client::join(&realm, "Alice").await;
    client.hold("minecraft:sheep_spawn_egg").await;
    client.use_on(BlockPos { x: 2, y: -61, z: 2 }).await;
    let sheep = animals()[2];
    let hatched = |sight: &Sight| {
        let mut beasts = sight.dressed().into_values();
        beasts.any(|it| it.kind == sheep && it.first == [2.5, -60.0, 2.5])
    };
    client.see("le mouton de l'œuf", hatched).await;
    let left = client.farewell(realm).await;
    find_again(&root, &left).await;
}
