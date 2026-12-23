#[path = "common/arrival.rs"]
mod arrival;

use arrival::whole_view;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Duration, timeout};

use verdigris_protocol::component_nbt::component_from_nbt;
use verdigris_protocol::level_packets::BLOCK_ENTITY_DATA_ID;
use verdigris_protocol::nbtfile::{Compound, Tag, TagList, decode_network_nbt};
use verdigris_protocol::play::packet_ids::{clientbound, serverbound};
use verdigris_protocol::{
    BlockPos, GameMode, ItemComponents, component_type_id, decode_compressed_frame, decode_frame,
    encode_compressed_frame, encode_frame, item_id_of_name, read_var_int, write_f32, write_f64,
    write_i64, write_string, write_u16, write_var_int,
};
use verdigris_server::{ChunkStore, KeepAliveConfig, PlayerRegistry, run_with_registry};

const THRESHOLD: usize = 256;
const START: i32 = 0;
const STOP: i32 = 3;
const TOP: i32 = 1;
const ON_GROUND: u8 = 0x01;
const HAND_CASE: u16 = 36;
const GROUND_ITEM: u8 = 72;
const LOGIN: i32 = 0x32;
const SYSTEM_CHAT: i32 = 0x7C;
const TAB_LIST: i32 = 0x7D;
const CHEST_MENU: i32 = 2;
const SPOT: BlockPos = BlockPos { x: 4, y: -60, z: 0 };
const PATIENCE: Duration = Duration::from_secs(30);

static WORLDS: AtomicU64 = AtomicU64::new(0);

type Stack = (i32, i32, ItemComponents);

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn new_folder() -> Folder {
    let sequence = WORLDS.fetch_add(1, Ordering::Relaxed);
    let name = format!("verdigris-porteurs-{}-{sequence}", std::process::id());
    let folder = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&folder);
    Folder(folder)
}

struct Server {
    addr: SocketAddr,
    stop: oneshot::Sender<()>,
    handle: JoinHandle<std::io::Result<()>>,
}

impl Server {
    async fn start(folder: &Path) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let players = PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 4)
            .with_gamemode(GameMode::Creative);
        let handle = tokio::spawn(run_with_registry(
            listener,
            KeepAliveConfig::default(),
            Arc::new(ChunkStore::new(folder)),
            Arc::new(players),
            async move {
                let _ = stopped.await;
            },
        ));
        Server { addr, stop, handle }
    }

    async fn close(self) {
        self.stop.send(()).unwrap();
        timeout(PATIENCE, self.handle)
            .await
            .expect("arret trop long")
            .unwrap()
            .unwrap();
    }
}

fn packet(id: i32, write: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(id, &mut body);
    write(&mut body);
    body
}

fn item(name: &str) -> i32 {
    item_id_of_name(&format!("minecraft:{name}")).unwrap()
}

fn compound(fields: Vec<(&str, Tag)>) -> Compound {
    let mut compound = Compound::new();
    for (name, tag) in fields {
        compound.set(name, tag);
    }
    compound
}

fn dressed(components: &[(&str, Tag)]) -> ItemComponents {
    let mut dressed = ItemComponents::EMPTY;
    for (name, tag) in components {
        let ty = component_type_id(&format!("minecraft:{name}")).unwrap();
        let value = component_from_nbt(ty, tag).unwrap();
        dressed = dressed.with(ty, value).unwrap();
    }
    dressed
}

fn filled(name: &str) -> ItemComponents {
    let slot = |slot: i32, id: &str, count: i32| {
        let stack = compound(vec![("id", Tag::text(id)), ("count", Tag::Int(count))]);
        compound(vec![
            ("slot", Tag::Int(slot)),
            ("item", Tag::Compound(stack)),
        ])
    };
    let slots = vec![
        slot(0, "minecraft:stone", 64),
        slot(26, "minecraft:dirt", 3),
    ];
    dressed(&[
        ("custom_name", Tag::text(name)),
        ("container", Tag::List(TagList::compounds(slots))),
    ])
}

fn var_int(cursor: &mut &[u8]) -> i32 {
    let (value, used) = read_var_int(cursor).unwrap().unwrap();
    *cursor = &cursor[used..];
    value
}

struct Client {
    stream: TcpStream,
    buf: Vec<u8>,
    sequence: i32,
    chunks: Vec<u8>,
}

impl Client {
    async fn join(server: &Server, name: &str) -> Client {
        let mut client = Client {
            stream: TcpStream::connect(server.addr).await.unwrap(),
            buf: Vec::new(),
            sequence: 0,
            chunks: Vec::new(),
        };
        let handshake = packet(0x00, |body| {
            write_var_int(777, body);
            write_string("127.0.0.1", body);
            write_u16(25565, body);
            write_var_int(2, body);
        });
        let login = packet(0x00, |body| {
            write_string(name, body);
            body.extend_from_slice(&[0u8; 16]);
        });
        for body in [handshake, login] {
            client.stream.write_all(&encode_frame(&body)).await.unwrap();
        }
        client.skip_uncompressed_frame().await;
        client.until(0x02).await;
        client.send(0x03, |_| {}).await;
        client.until(0x0F).await;
        client
            .send(0x07, |body| {
                write_var_int(1, body);
                for text in ["minecraft", "core", "26.3"] {
                    write_string(text, body);
                }
            })
            .await;
        client.until(0x03).await;
        client.send(0x03, |_| {}).await;
        client.until(LOGIN).await;
        client.until(TAB_LIST).await;
        whole_view(&mut client.stream, &mut client.buf, THRESHOLD).await;
        client
    }

    async fn fill(&mut self) {
        let mut chunk = [0u8; 4096];
        let read = timeout(PATIENCE, self.stream.read(&mut chunk))
            .await
            .expect("serveur muet")
            .unwrap();
        assert!(read > 0, "connexion fermee par le serveur");
        self.buf.extend_from_slice(&chunk[..read]);
    }

    async fn skip_uncompressed_frame(&mut self) {
        loop {
            let used = decode_frame(&self.buf).unwrap().map(|(_, used)| used);
            if let Some(used) = used {
                self.buf.drain(..used);
                return;
            }
            self.fill().await;
        }
    }

    async fn next(&mut self) -> (i32, Vec<u8>) {
        loop {
            if let Some((body, used)) = decode_compressed_frame(&self.buf, THRESHOLD).unwrap() {
                self.buf.drain(..used);
                let (id, header) = read_var_int(&body).unwrap().unwrap();
                if id == 0x0B {
                    let pace = 64f32.to_be_bytes();
                    self.send(0x0B, |body| body.extend_from_slice(&pace)).await;
                }
                let body = body[header..].to_vec();
                if id == clientbound::LEVEL_CHUNK_WITH_LIGHT && body[..8] == [0; 8] {
                    self.chunks.clone_from(&body);
                }
                return (id, body);
            }
            self.fill().await;
        }
    }

    async fn until(&mut self, wanted: i32) -> Vec<u8> {
        let search = async {
            loop {
                let (id, body) = self.next().await;
                if id == wanted {
                    return body;
                }
            }
        };
        timeout(PATIENCE, search)
            .await
            .unwrap_or_else(|_| panic!("paquet {wanted:#04x} jamais recu"))
    }

    async fn send(&mut self, id: i32, write: impl FnOnce(&mut Vec<u8>)) {
        let frame = encode_compressed_frame(&packet(id, write), THRESHOLD);
        self.stream.write_all(&frame).await.unwrap();
    }

    async fn stand(&mut self) {
        self.send(serverbound::MOVE_PLAYER_POS, |body| {
            write_f64(0.5, body);
            write_f64(-60.0, body);
            write_f64(0.5, body);
            body.push(ON_GROUND);
        })
        .await;
    }

    async fn switch_to_survival(&mut self) {
        self.send(0x07, |body| write_string("gamemode survival", body))
            .await;
        self.until(SYSTEM_CHAT).await;
    }

    async fn hold(&mut self, name: &str, components: &ItemComponents) {
        self.send(serverbound::SET_CREATIVE_MODE_SLOT, |body| {
            write_u16(HAND_CASE, body);
            write_var_int(1, body);
            write_var_int(item(name), body);
            components.write_delimited(body);
        })
        .await;
    }

    async fn use_on(&mut self, pos: BlockPos) {
        self.sequence += 1;
        let sequence = self.sequence;
        self.send(serverbound::USE_ITEM_ON, |body| {
            body.push(0);
            write_i64(pos.to_long(), body);
            write_var_int(TOP, body);
            for _ in 0..3 {
                write_f32(0.5, body);
            }
            body.extend([0, 0]);
            write_var_int(sequence, body);
        })
        .await;
    }

    async fn place(&mut self, name: &str, components: &ItemComponents) {
        self.hold(name, components).await;
        self.use_on(SPOT.offset(0, -1, 0)).await;
        let ack = self.until(clientbound::BLOCK_CHANGED_ACK).await;
        assert_eq!(var_int(&mut &ack[..]), self.sequence);
    }

    async fn open(&mut self) -> Vec<u8> {
        self.use_on(SPOT).await;
        let screen = self.until(clientbound::OPEN_SCREEN).await;
        let mut cursor = &screen[..];
        let window = var_int(&mut cursor);
        assert_eq!(var_int(&mut cursor), CHEST_MENU);
        self.send(serverbound::CONTAINER_CLOSE, |body| {
            write_var_int(window, body);
        })
        .await;
        cursor.to_vec()
    }

    async fn dig(&mut self) {
        for action in [START, STOP] {
            self.sequence += 1;
            let sequence = self.sequence;
            self.send(serverbound::PLAYER_ACTION, |body| {
                write_var_int(action, body);
                write_i64(SPOT.to_long(), body);
                body.push(TOP as u8);
                write_var_int(sequence, body);
            })
            .await;
        }
    }

    async fn block_entity(&mut self) -> (i32, Vec<u8>) {
        let body = self.until(BLOCK_ENTITY_DATA_ID).await;
        let mut cursor = &body[8..];
        assert_eq!(body[..8], SPOT.to_long().to_be_bytes());
        (var_int(&mut cursor), cursor.to_vec())
    }

    async fn ground_item(&mut self) -> Stack {
        loop {
            let entity = self.until(clientbound::ADD_ENTITY).await;
            let (_, used) = read_var_int(&entity).unwrap().unwrap();
            if entity[used + 16] != GROUND_ITEM {
                continue;
            }
            let data = self.until(clientbound::SET_ENTITY_DATA).await;
            let mut cursor = &data[used + 2..];
            let count = var_int(&mut cursor);
            let item = var_int(&mut cursor);
            return (item, count, ItemComponents::read(&mut cursor).unwrap());
        }
    }
}

#[tokio::test]
async fn une_boite_de_shulker_garde_son_contenu_apres_un_redemarrage() {
    let folder = new_folder();
    let server = Server::start(&folder.0).await;
    let mut alice = Client::join(&server, "Alice").await;
    alice.stand().await;
    let full = filled("Coffre de voyage");
    let whole = (item("red_shulker_box"), 1, full.clone());

    alice.place("red_shulker_box", &full).await;
    alice.dig().await;
    assert_eq!(alice.ground_item().await, whole);

    alice.place("red_shulker_box", &full).await;
    drop(alice);
    server.close().await;

    let server = Server::start(&folder.0).await;
    let mut bob = Client::join(&server, "Bob").await;
    bob.hold("diamond_pickaxe", &ItemComponents::EMPTY).await;
    bob.stand().await;
    bob.switch_to_survival().await;
    bob.dig().await;
    assert_eq!(bob.ground_item().await, whole);
    server.close().await;
}

#[tokio::test]
async fn une_banniere_montre_ses_motifs_a_tous_puis_les_rend() {
    let folder = new_folder();
    let server = Server::start(&folder.0).await;
    let mut alice = Client::join(&server, "Alice").await;
    let mut bob = Client::join(&server, "Bob").await;
    alice.stand().await;
    let layer = compound(vec![
        ("pattern", Tag::text("minecraft:creeper")),
        ("color", Tag::text("red")),
    ]);
    let layers = Tag::List(TagList::compounds(vec![layer]));
    let painted = dressed(&[
        ("custom_name", Tag::text("Etendard")),
        ("banner_patterns", layers.clone()),
    ]);

    alice.place("white_banner", &painted).await;
    let shown = bob.block_entity().await;
    assert_eq!(alice.block_entity().await, shown);
    let tag = decode_network_nbt(&mut &shown.1[..]).unwrap();
    let tag = tag.as_compound().unwrap();
    assert_eq!(tag.get("CustomName"), Some(&Tag::text("Etendard")));
    assert_eq!(tag.get("patterns"), Some(&layers));

    let mut carol = Client::join(&server, "Carol").await;
    while carol.chunks.is_empty() {
        carol.next().await;
    }
    let listed = carol
        .chunks
        .windows(shown.1.len())
        .any(|window| window == shown.1);
    assert!(listed, "motifs absents du chunk envoye a l'arrivee");

    alice.switch_to_survival().await;
    alice.dig().await;
    let rendered = (item("white_banner"), 1, painted);
    assert_eq!(alice.ground_item().await, rendered);
    server.close().await;
}

#[tokio::test]
async fn un_coffre_nomme_s_ouvre_sous_son_nom_et_le_garde() {
    let folder = new_folder();
    let server = Server::start(&folder.0).await;
    let mut alice = Client::join(&server, "Alice").await;
    alice.stand().await;
    let named = dressed(&[("custom_name", Tag::text("Reserve"))]);

    alice.place("chest", &filled("Reserve")).await;
    let ty = component_type_id("minecraft:custom_name").unwrap();
    assert_eq!(Some(&alice.open().await[..]), named.get(ty));
    alice.hold("diamond_axe", &ItemComponents::EMPTY).await;
    alice.switch_to_survival().await;
    alice.dig().await;
    let mut lost = Vec::new();
    while lost.iter().map(|(_, count, _)| count).sum::<i32>() < 68 {
        lost.push(alice.ground_item().await);
    }
    assert!(lost.contains(&(item("chest"), 1, named)));
    for (name, wanted) in [("stone", 64), ("dirt", 3)] {
        let stacks = lost.iter().filter(|(kind, ..)| *kind == item(name));
        assert!(stacks.clone().all(|(.., own)| own.is_empty()), "{name}");
        assert_eq!(stacks.map(|(_, count, _)| count).sum::<i32>(), wanted);
    }
    server.close().await;
}
