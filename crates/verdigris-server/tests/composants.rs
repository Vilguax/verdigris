#[path = "common/arrival.rs"]
mod arrival;
mod common;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Duration, timeout};

use verdigris_protocol::play::packet_ids::{clientbound, serverbound};
use verdigris_protocol::{
    BlockPos, Component, GameMode, ItemComponents, ItemStack, MOVE_ENTITY_POS_ID, WORLD_MIN_Y,
    build_compressed_packet, build_packet, container_set_slot_payload, decode_compressed_frame,
    decode_frame, item_entity_data_payload, item_id_of_name, network_data, read_var_int,
    set_cursor_item_payload, set_equipment_payload, write_f32, write_f64, write_i64,
    write_item_stack, write_string, write_u16, write_var_int,
};
use verdigris_server::{
    ChunkStore, KeepAliveConfig, LoadOutcome, PlayerRegistry, run_with_registry,
};

use arrival::whole_view;
use common::{NEAR, client_information};

#[path = "composants/fourneaux.rs"]
mod fourneaux;
#[path = "composants/livre.rs"]
mod livre;

const THRESHOLD: usize = 256;
const CORPUS: &str = include_str!("../../verdigris-protocol/tests/data/components-26.3.txt");
const COMPONENT_TYPES: usize = 122;
const CAPTURE: &str = include_str!("data/fabrication-26.3.txt");
type Frame = (i32, Vec<u8>);

const MENU_FRAMES: [i32; 6] = [
    clientbound::CONTAINER_SET_SLOT,
    clientbound::CONTAINER_SET_DATA,
    clientbound::CONTAINER_SET_CONTENT,
    clientbound::SET_CURSOR_ITEM,
    clientbound::SET_PLAYER_INVENTORY,
    clientbound::OPEN_SCREEN,
];

const PICKUP: i32 = 0;
const QUICK_MOVE: i32 = 1;
const QUICK_CRAFT: i32 = 5;

struct Server {
    addr: SocketAddr,
    stop: oneshot::Sender<()>,
    handle: JoinHandle<()>,
    store: Arc<ChunkStore>,
    dir: PathBuf,
}

impl Server {
    async fn start(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("verdigris-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self::open(dir).await
    }

    async fn open(dir: PathBuf) -> Self {
        Self::serve(dir, Self::players()).await
    }

    fn players() -> PlayerRegistry {
        PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 4)
            .with_gamemode(GameMode::Creative)
    }

    async fn serve(dir: PathBuf, players: PlayerRegistry) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let store = Arc::new(ChunkStore::new(&dir));
        let players = Arc::new(players);
        let (stop, stopped) = oneshot::channel::<()>();
        let served = Arc::clone(&store);
        let handle = tokio::spawn(async move {
            let _ = run_with_registry(
                listener,
                KeepAliveConfig::default(),
                served,
                players,
                async move {
                    let _ = stopped.await;
                },
            )
            .await;
        });
        Self {
            addr,
            stop,
            handle,
            store,
            dir,
        }
    }

    async fn close(self) -> (Arc<ChunkStore>, PathBuf) {
        self.stop.send(()).unwrap();
        self.handle.await.unwrap();
        (self.store, self.dir)
    }

    async fn discard(self) {
        let (_, dir) = self.close().await;
        let _ = std::fs::remove_dir_all(dir);
    }
}

struct Client {
    stream: TcpStream,
    buf: Vec<u8>,
    compressed: bool,
    sequence: i32,
}

impl Client {
    async fn join(addr: SocketAddr, name: &str) -> Self {
        let mut client = Self::enter(addr, name).await;
        client.until(clientbound::TAB_LIST).await;
        whole_view(&mut client.stream, &mut client.buf, THRESHOLD).await;
        client
    }

    async fn enter(addr: SocketAddr, name: &str) -> Self {
        let mut client = Client {
            stream: TcpStream::connect(addr).await.unwrap(),
            buf: Vec::new(),
            compressed: false,
            sequence: 0,
        };
        let mut handshake = Vec::new();
        write_var_int(777, &mut handshake);
        write_string("127.0.0.1", &mut handshake);
        write_u16(25565, &mut handshake);
        write_var_int(2, &mut handshake);
        client.send(0x00, &handshake).await;
        let mut login = Vec::new();
        write_string(name, &mut login);
        login.extend_from_slice(&[0; 16]);
        client.send(0x00, &login).await;
        client.until(0x03).await;
        client.compressed = true;
        client.until(0x02).await;
        client.send(0x03, &[]).await;
        client.send(0x00, &client_information(NEAR, 0, 1)).await;
        client.until(0x0F).await;
        let mut packs = vec![1];
        for text in ["minecraft", "core", "26.3"] {
            write_string(text, &mut packs);
        }
        client.send(0x07, &packs).await;
        for _ in 0..network_data().registries.len() {
            client.until(0x07).await;
        }
        client.until(0x03).await;
        client.send(0x03, &[]).await;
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

    async fn next(&mut self) -> Option<(i32, Vec<u8>)> {
        let mut chunk = vec![0; 16 * 1024];
        loop {
            let frame = if self.compressed {
                decode_compressed_frame(&self.buf, THRESHOLD).unwrap()
            } else {
                decode_frame(&self.buf)
                    .unwrap()
                    .map(|(body, consumed)| (body.to_vec(), consumed))
            };
            if let Some((body, consumed)) = frame {
                self.buf.drain(..consumed);
                let (id, header) = read_var_int(&body).unwrap().unwrap();
                if id == 0x0B && self.compressed {
                    self.send(0x0B, &64f32.to_be_bytes()).await;
                }
                return Some((id, body[header..].to_vec()));
            }
            let read = timeout(Duration::from_secs(20), self.stream.read(&mut chunk))
                .await
                .expect("le serveur ne répond plus")
                .expect("connexion rompue brutalement");
            if read == 0 {
                assert!(self.buf.is_empty(), "trame coupée avant la fermeture");
                return None;
            }
            self.buf.extend_from_slice(&chunk[..read]);
        }
    }

    async fn until(&mut self, wanted: i32) -> Vec<u8> {
        let search = async {
            loop {
                let (id, body) = self.next().await.expect("connexion fermée");
                if id == wanted {
                    return body;
                }
            }
        };
        timeout(Duration::from_secs(60), search)
            .await
            .unwrap_or_else(|_| panic!("paquet {wanted:#04x} jamais reçu"))
    }

    async fn wait_for_close(&mut self) {
        while self.next().await.is_some() {}
    }

    async fn creative_slot(&mut self, slot: i16, stack: &ItemStack) {
        let mut body = Vec::new();
        write_u16(slot as u16, &mut body);
        match stack {
            ItemStack::Empty => body.push(0),
            ItemStack::Item {
                count,
                item,
                components,
            } => {
                write_var_int(*count, &mut body);
                write_var_int(*item, &mut body);
                components.write_delimited(&mut body);
            }
        }
        self.send(serverbound::SET_CREATIVE_MODE_SLOT, &body).await;
    }

    async fn hold(&mut self, slot: u16) {
        self.send(serverbound::SET_CARRIED_ITEM, &slot.to_be_bytes())
            .await;
    }

    async fn look(&mut self, yaw: f32, pitch: f32) {
        let mut body = Vec::new();
        write_f32(yaw, &mut body);
        write_f32(pitch, &mut body);
        body.push(1);
        self.send(serverbound::MOVE_PLAYER_ROT, &body).await;
    }

    async fn step_to(&mut self, x: f64, y: f64, z: f64) {
        let mut body = Vec::new();
        for axis in [x, y, z] {
            write_f64(axis, &mut body);
        }
        body.push(1);
        self.send(serverbound::MOVE_PLAYER_POS, &body).await;
    }

    async fn drop_held(&mut self) {
        let mut body = vec![4];
        write_i64(0, &mut body);
        body.extend([0, 0]);
        self.send(serverbound::PLAYER_ACTION, &body).await;
    }

    async fn use_item_on(&mut self, pos: BlockPos) {
        self.sequence += 1;
        let mut body = vec![0];
        write_i64(pos.to_long(), &mut body);
        write_var_int(1, &mut body);
        for _ in 0..3 {
            write_f32(0.5, &mut body);
        }
        body.extend([0, 0]);
        write_var_int(self.sequence, &mut body);
        self.send(serverbound::USE_ITEM_ON, &body).await;
    }

    async fn click(&mut self, window: i32, state: i32, slot: i16, mode: i32) {
        self.press(window, state, slot, 0, mode).await;
    }

    async fn press(&mut self, window: i32, state: i32, slot: i16, button: u8, mode: i32) {
        let mut body = Vec::new();
        write_var_int(window, &mut body);
        write_var_int(state, &mut body);
        write_u16(slot as u16, &mut body);
        body.push(button);
        write_var_int(mode, &mut body);
        body.extend([0, 0]);
        self.send(serverbound::CONTAINER_CLICK, &body).await;
    }

    async fn command(&mut self, command: &str) {
        let mut body = Vec::new();
        write_string(command, &mut body);
        self.send(serverbound::CHAT_COMMAND, &body).await;
    }

    async fn close_window(&mut self, window: u8) {
        self.send(serverbound::CONTAINER_CLOSE, &[window]).await;
    }

    async fn settle(&mut self) -> Vec<Frame> {
        self.settle_on(&MENU_FRAMES).await
    }

    async fn settle_on(&mut self, kept: &[i32]) -> Vec<Frame> {
        self.sequence += 1;
        let mut body = vec![1];
        write_i64(0, &mut body);
        body.push(0);
        write_var_int(self.sequence, &mut body);
        self.send(serverbound::PLAYER_ACTION, &body).await;
        let mut acknowledged = Vec::new();
        write_var_int(self.sequence, &mut acknowledged);
        let mut frames = Vec::new();
        loop {
            let (id, body) = self.next().await.expect("connexion fermée");
            if id == clientbound::BLOCK_CHANGED_ACK && body == acknowledged {
                return frames;
            }
            if kept.contains(&id) {
                frames.push((id, body));
            }
        }
    }

    async fn replay(&mut self, section: &str, shift: i32) {
        let title = format!("# {section}");
        let lines = CAPTURE.lines().skip_while(|line| *line != title).skip(1);
        let mut steps: Vec<(&str, Vec<u8>, Vec<Frame>)> = Vec::new();
        let mut label = "";
        for line in lines.take_while(|line| !line.starts_with('#')) {
            let (kind, value) = line.split_once(' ').unwrap();
            if kind == "=" {
                label = value;
                continue;
            }
            let mut bytes: Vec<u8> = (0..value.len() / 2)
                .map(|index| u8::from_str_radix(&value[2 * index..2 * index + 2], 16).unwrap())
                .collect();
            if kind != "curseur" {
                bytes[1] = (i32::from(bytes[1]) + shift) as u8;
            }
            match kind {
                ">" => steps.push((label, bytes, Vec::new())),
                "slot" => {
                    let frame = (clientbound::CONTAINER_SET_SLOT, bytes);
                    steps.last_mut().unwrap().2.push(frame);
                }
                _ => {
                    let frame = (clientbound::SET_CURSOR_ITEM, bytes);
                    steps.last_mut().unwrap().2.push(frame);
                }
            }
        }
        assert!(!steps.is_empty(), "section {section} absente");
        for (label, click, expected) in steps {
            self.send(serverbound::CONTAINER_CLICK, &click).await;
            assert_eq!(self.settle().await, expected, "{label}");
        }
    }
}

fn id(name: &str) -> i32 {
    item_id_of_name(name).unwrap()
}

fn every_component() -> ItemComponents {
    let mut patch = ItemComponents::EMPTY;
    for line in CORPUS.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        let length: usize = fields[2].parse().unwrap();
        if fields[1] == "y" {
            let value = (0..length)
                .map(|index| u8::from_str_radix(&fields[3][2 * index..2 * index + 2], 16).unwrap())
                .collect();
            patch = patch.with(fields[0].parse().unwrap(), value).unwrap();
        }
    }
    assert_eq!(patch.added().count(), COMPONENT_TYPES);
    patch
}

fn named(text: &str) -> ItemComponents {
    let mut value = vec![8, 0, text.len() as u8];
    value.extend_from_slice(text.as_bytes());
    ItemComponents::EMPTY.with(6, value).unwrap()
}

#[tokio::test]
async fn every_component_reaches_other_players_chests_and_the_disk() {
    let server = Server::start("composants").await;
    let mut alice = Client::join(server.addr, "Alice").await;
    let mut bob = Client::join(server.addr, "Bob").await;
    let chest = BlockPos { x: 2, y: -60, z: 0 };
    let stack = ItemStack::with_components(id("minecraft:stone"), 1, every_component());

    alice
        .creative_slot(37, &ItemStack::new(id("minecraft:chest"), 1))
        .await;
    alice.hold(1).await;
    alice.use_item_on(chest.offset(0, -1, 0)).await;
    alice.until(clientbound::BLOCK_CHANGED_ACK).await;

    alice.creative_slot(36, &stack).await;
    alice.hold(0).await;
    loop {
        let body = bob.until(clientbound::SET_EQUIPMENT).await;
        let (entity, _) = read_var_int(&body).unwrap().unwrap();
        if body == set_equipment_payload(entity, &[(0, stack.clone())]) {
            break;
        }
    }

    alice.use_item_on(chest).await;
    alice.until(clientbound::OPEN_SCREEN).await;
    alice.until(clientbound::CONTAINER_SET_CONTENT).await;
    alice.click(1, 1, 54, QUICK_MOVE).await;
    assert_eq!(
        alice.until(clientbound::CONTAINER_SET_SLOT).await,
        container_set_slot_payload(1, 2, 0, stack.clone())
    );

    let (store, dir) = server.close().await;
    let LoadOutcome::Loaded(column) = store.load_chunk(0, 0) else {
        panic!("chunk du coffre illisible");
    };
    assert_ne!(column.state_at(2, (-60 - WORLD_MIN_Y) as usize, 0), 0);
    assert_eq!(column.block_entity(2, -60, 0).unwrap().slot(0), stack);

    let server = Server::open(dir).await;
    let mut carol = Client::join(server.addr, "Carol").await;
    carol.use_item_on(chest).await;
    carol.until(clientbound::OPEN_SCREEN).await;
    let content = carol.until(clientbound::CONTAINER_SET_CONTENT).await;
    let mut expected = vec![1, 1, 63];
    write_item_stack(&stack, &mut expected);
    assert_eq!(content[..expected.len()], expected);
    server.discard().await;
}

#[tokio::test]
async fn stacks_with_other_components_never_merge() {
    let server = Server::start("piles").await;
    let mut alice = Client::join(server.addr, "Alice").await;
    let stone = id("minecraft:stone");
    let named = ItemStack::with_components(stone, 10, named("Bob"));
    alice.creative_slot(9, &ItemStack::new(stone, 10)).await;
    alice.creative_slot(10, &named).await;
    alice.click(0, 1, 10, PICKUP).await;
    assert_eq!(
        alice.until(clientbound::SET_CURSOR_ITEM).await,
        set_cursor_item_payload(named.clone())
    );
    alice.click(0, 2, 9, PICKUP).await;
    let swapped = alice.until(clientbound::CONTAINER_SET_SLOT).await;
    let mut content = Vec::new();
    write_item_stack(&named, &mut content);
    assert!(
        swapped.ends_with(&content),
        "les deux piles s'échangent sans fusionner"
    );
    server.discard().await;
}

#[tokio::test]
async fn a_thrown_item_comes_back_with_every_component() {
    let server = Server::start("jet").await;
    let mut alice = Client::join(server.addr, "Alice").await;
    let mut bob = Client::join(server.addr, "Bob").await;
    bob.step_to(6.5, -60.0, 0.5).await;
    alice.until(MOVE_ENTITY_POS_ID).await;
    let stack = ItemStack::with_components(id("minecraft:stone"), 1, every_component());
    alice.look(0.0, 90.0).await;
    alice.creative_slot(36, &stack).await;
    alice.hold(0).await;
    alice.drop_held().await;
    for client in [&mut alice, &mut bob] {
        loop {
            let body = client.until(clientbound::SET_ENTITY_DATA).await;
            let (entity, _) = read_var_int(&body).unwrap().unwrap();
            if body == item_entity_data_payload(entity, &stack) {
                break;
            }
        }
    }
    alice.until(clientbound::TAKE_ITEM_ENTITY).await;
    assert_eq!(
        alice.until(clientbound::CONTAINER_SET_SLOT).await,
        container_set_slot_payload(0, 2, 36, stack.clone())
    );
    alice.click(0, 2, 36, PICKUP).await;
    assert_eq!(
        alice.until(clientbound::SET_CURSOR_ITEM).await,
        set_cursor_item_payload(stack)
    );
    server.discard().await;
}

fn inventory_frame(index: u8, name: &str, count: i32) -> Frame {
    let mut body = vec![index];
    write_item_stack(&ItemStack::new(id(name), count), &mut body);
    (clientbound::SET_PLAYER_INVENTORY, body)
}

#[tokio::test]
async fn crafting_in_the_inventory_matches_the_capture() {
    let server = Server::start("grille").await;
    let mut alice = Client::join(server.addr, "Alice").await;
    alice.command("gamemode survival").await;
    alice.command("give Alice minecraft:oak_log 3").await;
    alice.command("give Alice minecraft:stone 1").await;
    alice.settle().await;
    alice.replay("inventaire", 0).await;
    alice.close_window(0).await;
    let emptied = |state, slot| {
        (
            clientbound::CONTAINER_SET_SLOT,
            container_set_slot_payload(0, state, slot, ItemStack::Empty),
        )
    };
    assert_eq!(
        alice.settle().await,
        [
            inventory_frame(9, "minecraft:oak_planks", 7),
            inventory_frame(9, "minecraft:oak_planks", 8),
            emptied(43, 0),
            emptied(44, 1),
            emptied(45, 3),
        ]
    );

    let mut bob = Client::join(server.addr, "Bob").await;
    bob.command("gamemode survival").await;
    bob.command("give Bob minecraft:oak_planks 4").await;
    bob.command("give Bob minecraft:stone 1").await;
    bob.settle().await;
    bob.replay("prediction", 0).await;
    let button = ItemStack::new(id("minecraft:oak_button"), 1);
    loop {
        let body = alice.until(clientbound::SET_ENTITY_DATA).await;
        let (entity, _) = read_var_int(&body).unwrap().unwrap();
        if body == item_entity_data_payload(entity, &button) {
            break;
        }
    }
    server.discard().await;
}

#[tokio::test]
async fn crafting_at_the_table_matches_the_capture() {
    let server = Server::start("etabli").await;
    let mut alice = Client::join(server.addr, "Alice").await;
    let table = BlockPos { x: 2, y: -60, z: 0 };
    let stacks = [
        ("milk_bucket", 1),
        ("milk_bucket", 1),
        ("milk_bucket", 1),
        ("sugar", 2),
        ("egg", 1),
        ("wheat", 3),
        ("crafting_table", 1),
    ];
    for (slot, (name, count)) in (36..).zip(stacks) {
        let stack = ItemStack::new(id(&format!("minecraft:{name}")), count);
        alice.creative_slot(slot, &stack).await;
    }
    alice.hold(6).await;
    alice.use_item_on(table.offset(0, -1, 0)).await;
    alice.command("gamemode survival").await;
    alice.use_item_on(table).await;
    alice.until(clientbound::OPEN_SCREEN).await;
    alice.settle().await;
    alice.replay("gateau", 0).await;

    alice.command("give Alice minecraft:honey_bottle 2").await;
    alice.settle().await;
    alice.replay("miel", 0).await;

    alice.click(1, 0x147, 37, PICKUP).await;
    alice.click(1, 0x148, 5, PICKUP).await;
    alice.settle().await;
    alice.close_window(1).await;
    assert_eq!(
        alice.settle().await,
        [inventory_frame(0, "minecraft:glass_bottle", 2)]
    );
    server.discard().await;
}

#[tokio::test]
async fn mass_crafting_at_the_table_matches_the_capture() {
    let server = Server::start("masse").await;
    let mut alice = Client::join(server.addr, "Alice").await;
    let table = BlockPos { x: 2, y: -60, z: 0 };
    let table_item = ItemStack::new(id("minecraft:crafting_table"), 1);
    alice.creative_slot(37, &table_item).await;
    alice.hold(1).await;
    alice.use_item_on(table.offset(0, -1, 0)).await;
    alice.creative_slot(37, &ItemStack::Empty).await;
    let planks = ItemStack::new(id("minecraft:oak_planks"), 64);
    alice.creative_slot(36, &planks).await;
    alice.command("gamemode survival").await;
    alice.use_item_on(table).await;
    alice.until(clientbound::OPEN_SCREEN).await;
    alice.click(1, 1, 37, PICKUP).await;
    for (slot, button) in [(-999, 0), (2, 1), (5, 1), (-999, 2)] {
        alice.press(1, 2, slot, button, QUICK_CRAFT).await;
    }
    let frames = alice.settle().await;
    let half = ItemStack::new(id("minecraft:oak_planks"), 32);
    assert_eq!(
        frames.last(),
        Some(&(
            clientbound::CONTAINER_SET_SLOT,
            container_set_slot_payload(1, 6, 5, half)
        ))
    );
    alice.replay("masse", 6 - 14).await;
    server.discard().await;
}

#[tokio::test]
async fn a_creative_write_in_the_grid_updates_the_result() {
    let server = Server::start("creatif").await;
    let mut alice = Client::join(server.addr, "Alice").await;
    let log = ItemStack::new(id("minecraft:oak_log"), 1);
    alice.creative_slot(1, &log).await;
    let planks = ItemStack::new(id("minecraft:oak_planks"), 4);
    let shown = |state, stack| {
        (
            clientbound::CONTAINER_SET_SLOT,
            container_set_slot_payload(0, state, 0, stack),
        )
    };
    assert_eq!(alice.settle().await, [shown(2, planks)]);
    alice.creative_slot(1, &ItemStack::Empty).await;
    assert_eq!(alice.settle().await, [shown(3, ItemStack::Empty)]);
    server.discard().await;
}

#[tokio::test]
async fn malformed_components_close_only_the_guilty_connection() {
    let server = Server::start("malformes").await;
    let mut witness = Client::join(server.addr, "Temoin").await;
    let patches: [&[u8]; 6] = [
        &[1, 0, 122, 0],
        &[1, 0, 1, 1, 100],
        &[1, 0, 52, 5, 0xFF, 0xFF, 0xFF, 0xFF, 0x07],
        b"\x01\x00\x06\x1a\x0a\x08\x00\x04text\x00\x01a\x08\x00\x05color\x00\x04roux\x00",
        b"\x01\x00\x51\x10\x0a\x08\x00\x05items\x00\x04rien\x00",
        b"\x01\x00\x0a\x05\x04..:a",
    ];
    for (index, patch) in patches.iter().enumerate() {
        let mut client = Client::join(server.addr, &format!("Client{index}")).await;
        let mut body = vec![0, 36, 1, 1];
        body.extend_from_slice(patch);
        client
            .send(serverbound::SET_CREATIVE_MODE_SLOT, &body)
            .await;
        client.wait_for_close().await;
    }
    let stack = ItemStack::with_components(id("minecraft:stone"), 1, named("Eve"));
    witness.creative_slot(36, &stack).await;
    witness.click(0, 1, 36, PICKUP).await;
    assert_eq!(
        witness.until(clientbound::SET_CURSOR_ITEM).await,
        set_cursor_item_payload(stack)
    );
    server.discard().await;
}
