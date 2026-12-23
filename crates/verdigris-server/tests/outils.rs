#[path = "common/arrival.rs"]
mod arrival;

use arrival::whole_view;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Duration, timeout};

use verdigris_protocol::mining_enchantments::{
    AttributeState, Operation, UPDATE_ATTRIBUTES, mining_attributes_payload,
};
use verdigris_protocol::{
    BlockPos, FlatGenerator, GameMode, ItemComponents, World, component_type_id,
    decode_compressed_frame, decode_frame, default_state_of_name, encode_compressed_frame,
    encode_frame, item_id_of_name, network_data, read_var_int, write_f64, write_i64, write_string,
    write_u16, write_var_int,
};
use verdigris_server::{
    ChunkStore, KeepAliveConfig, PlayerRegistry, flush_dirty, run_with_registry,
};

const THRESHOLD: usize = 256;

const START: i32 = 0;
const STOP: i32 = 3;

const ADD_ENTITY: i32 = 0x01;
const BLOCK_CHANGED_ACK: i32 = 0x04;
const CONTAINER_SET_SLOT: i32 = 0x14;
const ENTITY_EVENT: i32 = 0x22;
const LOGIN: i32 = 0x32;
const RESPAWN: i32 = 0x54;
const SET_ENTITY_DATA: i32 = 0x65;
const SET_EQUIPMENT: i32 = 0x68;
const SYSTEM_CHAT: i32 = 0x7C;
const TAB_LIST: i32 = 0x7D;

const ON_GROUND: u8 = 0x01;
const HAND_CASE: u16 = 36;
const GROUND_ITEM: u8 = 72;
const MAIN_HAND_BREAKS: u8 = 47;
const FIRST: BlockPos = BlockPos { x: 4, y: -60, z: 0 };
const SECOND: BlockPos = BlockPos { x: 4, y: -60, z: 1 };
const PATIENCE: Duration = Duration::from_secs(30);

static WORLDS: AtomicU64 = AtomicU64::new(0);

struct TestWorld {
    addr: SocketAddr,
    base: PathBuf,
}

impl Drop for TestWorld {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

async fn world_with(blocks: &[(BlockPos, &str)]) -> TestWorld {
    let sequence = WORLDS.fetch_add(1, Ordering::Relaxed);
    let base = std::env::temp_dir().join(format!(
        "verdigris-outils-{}-{sequence}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    let store = Arc::new(ChunkStore::new(&base));
    let world = World::new(Box::new(FlatGenerator::new().unwrap()));
    for (pos, block) in blocks {
        let state = default_state_of_name(&format!("minecraft:{block}")).unwrap();
        world.set_state(pos.x, pos.y, pos.z, state as u16);
    }
    flush_dirty(&world, &store);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let players = PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 4)
        .with_gamemode(GameMode::Creative);
    tokio::spawn(run_with_registry(
        listener,
        KeepAliveConfig::default(),
        store,
        Arc::new(players),
        std::future::pending::<()>(),
    ));
    TestWorld { addr, base }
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

fn worn_out(damage: i32) -> ItemComponents {
    ItemComponents::default().with_damage(damage)
}

fn enchanted(levels: &[(&str, i32)]) -> ItemComponents {
    let registry = network_data().registry("minecraft:enchantment").unwrap();
    let mut value = Vec::new();
    write_var_int(levels.len() as i32, &mut value);
    for (name, level) in levels {
        let id = registry.entry_id(&format!("minecraft:{name}")).unwrap();
        write_var_int(id, &mut value);
        write_var_int(*level, &mut value);
    }
    let ty = component_type_id("minecraft:enchantments").unwrap();
    ItemComponents::default().with(ty, value).unwrap()
}

fn var_int(cursor: &mut &[u8]) -> i32 {
    let (value, used) = read_var_int(cursor).unwrap().unwrap();
    *cursor = &cursor[used..];
    value
}

fn stack(mut cursor: &[u8]) -> Option<(i32, ItemComponents)> {
    if var_int(&mut cursor) == 0 {
        assert!(cursor.is_empty());
        return None;
    }
    let item = var_int(&mut cursor);
    let components = ItemComponents::read(&mut cursor).unwrap();
    assert!(cursor.is_empty());
    Some((item, components))
}

struct Client {
    stream: TcpStream,
    buf: Vec<u8>,
    entity_id: i32,
    sequence: i32,
}

impl Client {
    async fn join(world: &TestWorld, name: &str) -> Client {
        let mut client = Client {
            stream: TcpStream::connect(world.addr).await.unwrap(),
            buf: Vec::new(),
            entity_id: 0,
            sequence: 0,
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
        let login = client.until(LOGIN).await;
        client.entity_id = i32::from_be_bytes([login[0], login[1], login[2], login[3]]);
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
                return (id, body[header..].to_vec());
            }
            self.fill().await;
        }
    }

    async fn until(&mut self, wanted: i32) -> Vec<u8> {
        self.first_of(&[wanted]).await.1
    }

    async fn shown_efficiency(&mut self) -> Vec<u8> {
        let nothing = efficiency(self.entity_id, None);
        loop {
            let shown = self.until(UPDATE_ATTRIBUTES).await;
            if shown.starts_with(&nothing[..nothing.len() - 1]) {
                return shown;
            }
        }
    }

    async fn first_of(&mut self, wanted: &[i32]) -> (i32, Vec<u8>) {
        let search = async {
            loop {
                let (id, body) = self.next().await;
                if wanted.contains(&id) {
                    return (id, body);
                }
            }
        };
        timeout(PATIENCE, search)
            .await
            .unwrap_or_else(|_| panic!("paquets {wanted:02x?} jamais recus"))
    }

    async fn send(&mut self, id: i32, write: impl FnOnce(&mut Vec<u8>)) {
        let frame = encode_compressed_frame(&packet(id, write), THRESHOLD);
        self.stream.write_all(&frame).await.unwrap();
    }

    async fn hold(&mut self, name: &str, components: &ItemComponents) {
        self.send(0x39, |body| {
            write_u16(HAND_CASE, body);
            write_var_int(1, body);
            write_var_int(item(name), body);
            components.write_delimited(body);
        })
        .await;
    }

    async fn stand_in_survival(&mut self) {
        self.send(0x1E, |body| {
            write_f64(0.5, body);
            write_f64(-60.0, body);
            write_f64(0.5, body);
            body.push(ON_GROUND);
        })
        .await;
        self.send(0x07, |body| write_string("gamemode survival", body))
            .await;
        self.until(SYSTEM_CHAT).await;
    }

    async fn act(&mut self, action: i32, pos: BlockPos) {
        self.sequence += 1;
        let sequence = self.sequence;
        self.send(0x29, |body| {
            write_var_int(action, body);
            write_i64(pos.to_long(), body);
            body.push(1);
            write_var_int(sequence, body);
        })
        .await;
    }

    async fn dig(&mut self, pos: BlockPos) {
        self.act(START, pos).await;
        self.act(STOP, pos).await;
    }

    async fn dig_without_wear(&mut self, pos: BlockPos) {
        self.dig(pos).await;
        let notable = [CONTAINER_SET_SLOT, BLOCK_CHANGED_ACK];
        for _ in [START, STOP] {
            assert_eq!(self.first_of(&notable).await.0, BLOCK_CHANGED_ACK);
        }
    }

    async fn ground_item(&mut self) -> i32 {
        loop {
            let entity = self.until(ADD_ENTITY).await;
            let (_, used) = read_var_int(&entity).unwrap().unwrap();
            if entity[used + 16] != GROUND_ITEM {
                continue;
            }
            let data = self.until(SET_ENTITY_DATA).await;
            let mut cursor = &data[used + 2..];
            assert_eq!(var_int(&mut cursor), 1);
            return var_int(&mut cursor);
        }
    }

    async fn hand_case(&mut self) -> Option<(i32, ItemComponents)> {
        hand_case(&self.until(CONTAINER_SET_SLOT).await)
    }
}

fn hand_case(body: &[u8]) -> Option<(i32, ItemComponents)> {
    let mut cursor = body;
    assert_eq!(var_int(&mut cursor), 0);
    var_int(&mut cursor);
    assert_eq!(cursor[..2], HAND_CASE.to_be_bytes());
    stack(&cursor[2..])
}

fn shown_in_hand(body: &[u8], owner: i32) -> Option<(i32, ItemComponents)> {
    let mut cursor = body;
    assert_eq!(var_int(&mut cursor), owner);
    assert_eq!(cursor[0], 0);
    stack(&cursor[1..])
}

fn efficiency(owner: i32, bonus: Option<f64>) -> Vec<u8> {
    let id = "minecraft:enchantment.efficiency/mainhand".to_owned();
    let state = AttributeState {
        attribute: "minecraft:mining_efficiency",
        base: 0.0,
        modifiers: bonus
            .map(|amount| (id, amount, Operation::AddValue))
            .into_iter()
            .collect(),
    };
    mining_attributes_payload(owner, &[state])
}

fn breaking(owner: i32) -> Vec<u8> {
    let mut event = owner.to_be_bytes().to_vec();
    event.push(MAIN_HAND_BREAKS);
    event
}

#[tokio::test]
async fn pioche_usee_puis_cassee_devant_un_temoin() {
    let world = world_with(&[(FIRST, "stone"), (SECOND, "stone")]).await;
    let mut alice = Client::join(&world, "Alice").await;
    alice.hold("wooden_pickaxe", &worn_out(57)).await;
    alice.stand_in_survival().await;
    let mut bob = Client::join(&world, "Bob").await;
    let last = Some((item("wooden_pickaxe"), worn_out(58)));

    alice.dig(FIRST).await;
    assert_eq!(alice.hand_case().await, last);
    loop {
        let shown = shown_in_hand(&bob.until(SET_EQUIPMENT).await, alice.entity_id);
        if shown == last {
            break;
        }
    }

    alice.dig(SECOND).await;
    let notable = [ENTITY_EVENT, CONTAINER_SET_SLOT];
    let (id, event) = alice.first_of(&notable).await;
    assert_eq!((id, event), (ENTITY_EVENT, breaking(alice.entity_id)));
    assert_eq!(alice.hand_case().await, None);
    let notable = [ENTITY_EVENT, SET_EQUIPMENT];
    let (id, event) = bob.first_of(&notable).await;
    assert_eq!((id, event), (ENTITY_EVENT, breaking(alice.entity_id)));
    let shown = shown_in_hand(&bob.until(SET_EQUIPMENT).await, alice.entity_id);
    assert_eq!(shown, None);
}

#[tokio::test]
async fn herbe_et_mode_creatif_sans_usure() {
    let world = world_with(&[(FIRST, "stone"), (SECOND, "short_grass")]).await;
    let mut alice = Client::join(&world, "Alice").await;
    alice.hold("shears", &worn_out(5)).await;
    alice.dig_without_wear(FIRST).await;
    alice.stand_in_survival().await;
    alice.dig_without_wear(SECOND).await;
}

#[tokio::test]
async fn enchantements_montres_au_client_et_appliques_au_bloc() {
    let world = world_with(&[(FIRST, "stone"), (SECOND, "coal_ore")]).await;
    let mut alice = Client::join(&world, "Alice").await;
    let levels = [("efficiency", 5), ("silk_touch", 1)];
    alice.hold("iron_pickaxe", &enchanted(&levels)).await;
    let boosted = efficiency(alice.entity_id, Some(26.0));
    assert_eq!(alice.shown_efficiency().await, boosted);

    alice.stand_in_survival().await;
    alice.dig(FIRST).await;
    assert_eq!(alice.ground_item().await, item("stone"));
    alice.dig(SECOND).await;
    assert_eq!(alice.ground_item().await, item("coal_ore"));

    alice.send(0x36, |body| write_u16(1, body)).await;
    let bare = efficiency(alice.entity_id, None);
    assert_eq!(alice.shown_efficiency().await, bare);
}

#[tokio::test]
async fn attributs_renvoyes_a_la_reapparition_d_un_spectateur() {
    let world = world_with(&[]).await;
    let mut alice = Client::join(&world, "Alice").await;
    let levels = [("efficiency", 5)];
    alice.hold("iron_pickaxe", &enchanted(&levels)).await;
    let boosted = efficiency(alice.entity_id, Some(26.0));
    assert_eq!(alice.shown_efficiency().await, boosted);

    alice.send(0x2C, |_| {}).await;
    for command in ["gamemode spectator", "kill"] {
        alice.send(0x07, |body| write_string(command, body)).await;
    }
    alice.send(0x0C, |body| write_var_int(0, body)).await;
    alice.until(RESPAWN).await;
    assert_eq!(alice.shown_efficiency().await, boosted);
}
