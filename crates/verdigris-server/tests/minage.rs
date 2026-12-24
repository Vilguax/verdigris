#[path = "common/arrival.rs"]
mod arrival;
mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Duration, Instant, sleep, timeout};

use verdigris_protocol::{
    BlockPos, FlatGenerator, GameMode, World, decode_compressed_frame, decode_frame,
    default_state_of_name, encode_compressed_frame, encode_frame, item_id_of_name, read_i64,
    read_var_int, write_f64, write_i64, write_string, write_u16, write_var_int,
};
use verdigris_server::{
    ChunkStore, KeepAliveConfig, PlayerRegistry, flush_dirty, run_with_registry,
};

use arrival::whole_view;
use common::{NEAR, client_information};

const THRESHOLD: usize = 256;
const START: i32 = 0;
const ABORT: i32 = 2;
const STOP: i32 = 3;

const ADD_ENTITY: i32 = 0x01;
const BLOCK_CHANGED_ACK: i32 = 0x04;
const BLOCK_DESTRUCTION: i32 = 0x05;
const BLOCK_UPDATE: i32 = 0x08;
const CONTAINER_SET_SLOT: i32 = 0x14;
const LOGIN: i32 = 0x32;
const PLAYER_LOADED: i32 = 0x2C;
const PLAYER_INFO_UPDATE: i32 = 0x47;
const SET_ENTITY_DATA: i32 = 0x65;
const SYSTEM_CHAT: i32 = 0x7C;
const TAB_LIST: i32 = 0x7D;
const TAKE_ITEM_ENTITY: i32 = 0x7F;

const GAMEMODE_ENTRY: u8 = 0x04;
const ON_GROUND: u8 = 0x01;
const ITEM_ENTITY: u8 = 72;
const TARGET: BlockPos = BlockPos { x: 2, y: -60, z: 0 };
const TICK: Duration = Duration::from_millis(50);
const PATIENCE: Duration = Duration::from_secs(30);

static WORLDS: AtomicU64 = AtomicU64::new(0);

struct TestWorld {
    addr: SocketAddr,
    base: std::path::PathBuf,
}

impl Drop for TestWorld {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

async fn world_with(block: &str) -> TestWorld {
    let sequence = WORLDS.fetch_add(1, Ordering::Relaxed);
    let base = std::env::temp_dir().join(format!(
        "verdigris-minage-{}-{sequence}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    let store = Arc::new(ChunkStore::new(&base));
    let world = World::new(Box::new(FlatGenerator::new().unwrap()));
    world.set_state(TARGET.x, TARGET.y, TARGET.z, state(block) as u16);
    assert_eq!(flush_dirty(&world, &store), 1);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let players = PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 4)
        .with_gamemode(GameMode::Creative)
        .with_random_tick_speed(0);
    tokio::spawn(run_with_registry(
        listener,
        KeepAliveConfig::default(),
        store,
        Arc::new(players),
        std::future::pending::<()>(),
    ));
    TestWorld { addr, base }
}

fn state(block: &str) -> i32 {
    default_state_of_name(&format!("minecraft:{block}")).unwrap()
}

fn packet(id: i32, write: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(id, &mut body);
    write(&mut body);
    body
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
        client
            .send(0x00, |body| body.extend(client_information(NEAR, 0, 1)))
            .await;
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

    async fn command(&mut self, command: &str) {
        self.send(0x07, |body| write_string(command, body)).await;
    }

    async fn enter(&mut self, mode: &str) {
        self.command(&format!("gamemode {mode}")).await;
        self.until(SYSTEM_CHAT).await;
    }

    async fn hold(&mut self, name: &str, item: &str) {
        assert!(item_id_of_name(&format!("minecraft:{item}")).is_some());
        self.command(&format!("give {name} minecraft:{item} 1"))
            .await;
        self.until(SYSTEM_CHAT).await;
        self.send(0x36, |body| write_u16(0, body)).await;
    }

    async fn stand_at(&mut self, x: f64, z: f64) {
        self.walk_to(x, z).await;
        assert!(self.updates_before_ack(ABORT).await.is_empty());
    }

    async fn walk_to(&mut self, x: f64, z: f64) {
        self.send(0x1E, |body| {
            write_f64(x, body);
            write_f64(-60.0, body);
            write_f64(z, body);
            body.push(ON_GROUND);
        })
        .await;
    }

    async fn act(&mut self, action: i32) -> i32 {
        self.sequence += 1;
        let sequence = self.sequence;
        self.send(0x29, |body| {
            write_var_int(action, body);
            write_i64(TARGET.to_long(), body);
            body.push(1);
            write_var_int(sequence, body);
        })
        .await;
        sequence
    }

    async fn updates_before_ack(&mut self, action: i32) -> Vec<(BlockPos, i32)> {
        let sequence = self.act(action).await;
        let mut updates = Vec::new();
        loop {
            let (id, body) = self.next().await;
            match id {
                BLOCK_UPDATE => updates.push(block_update(&body)),
                BLOCK_DESTRUCTION => panic!("le casseur ne recoit pas ses fissures"),
                BLOCK_CHANGED_ACK => {
                    assert_eq!(read_var_int(&body).unwrap().unwrap().0, sequence);
                    return updates;
                }
                _ => {}
            }
        }
    }

    async fn cracks_until_erased(&mut self, digger: i32) -> Vec<i8> {
        let mut stages = Vec::new();
        while stages.last() != Some(&-1) {
            stages.push(crack(&self.until(BLOCK_DESTRUCTION).await, digger));
        }
        stages
    }

    async fn next_ground_item(&mut self, stack: &[u8]) -> (i32, [f64; 3]) {
        loop {
            let body = self.until(ADD_ENTITY).await;
            let (entity_id, used) = read_var_int(&body).unwrap().unwrap();
            let described = &body[used + 16..];
            if described[0] != ITEM_ENTITY {
                continue;
            }
            let pos = std::array::from_fn(|axis| {
                let start = 1 + axis * 8;
                f64::from_be_bytes(described[start..start + 8].try_into().unwrap())
            });
            if contains(&self.until(SET_ENTITY_DATA).await, stack) {
                return (entity_id, pos);
            }
        }
    }

    async fn block_packets_during(&mut self, window: Duration) -> Vec<i32> {
        let deadline = Instant::now() + window;
        let mut seen = Vec::new();
        while let Ok((id, _)) = timeout(
            deadline.saturating_duration_since(Instant::now()),
            self.next(),
        )
        .await
        {
            if [BLOCK_UPDATE, BLOCK_DESTRUCTION, BLOCK_CHANGED_ACK].contains(&id) {
                seen.push(id);
            }
        }
        seen
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|part| part == needle)
}

fn block_update(body: &[u8]) -> (BlockPos, i32) {
    let (packed, used) = read_i64(body).unwrap().unwrap();
    let (state, _) = read_var_int(&body[used..]).unwrap().unwrap();
    (BlockPos::from_long(packed), state)
}

fn crack(body: &[u8], digger: i32) -> i8 {
    let (entity_id, used) = read_var_int(body).unwrap().unwrap();
    assert_eq!(entity_id, digger);
    let (packed, read) = read_i64(&body[used..]).unwrap().unwrap();
    assert_eq!(BlockPos::from_long(packed), TARGET);
    assert_eq!(body.len(), used + read + 1);
    body[used + read] as i8
}

async fn alice_and_bob(block: &str, mode: &str, item: Option<&str>) -> (TestWorld, Client, Client) {
    let world = world_with(block).await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    if let Some(item) = item {
        alice.hold("Alice", item).await;
    }
    if mode != "creative" {
        alice.enter(mode).await;
        while bob.until(PLAYER_INFO_UPDATE).await[0] != GAMEMODE_ENTRY {}
    }
    alice.stand_at(0.5, 0.5).await;
    (world, alice, bob)
}

fn ticks(count: u32) -> Duration {
    TICK * count
}

#[tokio::test]
async fn stone_takes_the_time_of_the_tool() {
    let (_world, mut alice, mut bob) =
        alice_and_bob("stone", "survival", Some("wooden_pickaxe")).await;
    assert!(alice.updates_before_ack(START).await.is_empty());
    sleep(ticks(21)).await;
    assert_eq!(alice.updates_before_ack(STOP).await, [(TARGET, 0)]);

    let stages = bob.cracks_until_erased(alice.entity_id).await;
    let shown = &stages[..stages.len() - 1];
    assert_eq!(shown[0], 0);
    assert!(shown.is_sorted_by(|a, b| a < b), "{stages:?}");
    assert!(
        shown.len() >= 6 && shown[shown.len() - 1] >= 8,
        "{stages:?}"
    );
    assert_eq!(block_update(&bob.until(BLOCK_UPDATE).await), (TARGET, 0));
}

#[tokio::test]
async fn mined_stone_falls_and_is_picked_up() {
    let (_world, mut alice, mut bob) =
        alice_and_bob("stone", "survival", Some("wooden_pickaxe")).await;
    bob.stand_at(0.5, 8.5).await;
    alice.updates_before_ack(START).await;
    sleep(ticks(22)).await;
    alice.act(STOP).await;

    let cobblestone = item_id_of_name("minecraft:cobblestone").unwrap();
    let mut single = Vec::new();
    write_var_int(1, &mut single);
    write_var_int(cobblestone, &mut single);
    let (entity_id, pos) = alice.next_ground_item(&single).await;
    let center = [2.5, -59.625, 0.5];
    for axis in 0..3 {
        assert!((pos[axis] - center[axis]).abs() <= 0.25, "{pos:?}");
    }
    assert_eq!(bob.next_ground_item(&single).await.0, entity_id);

    alice.walk_to(pos[0], pos[2]).await;
    let taken = alice.until(TAKE_ITEM_ENTITY).await;
    assert_eq!(read_var_int(&taken).unwrap().unwrap().0, entity_id);
    assert_eq!(taken.last(), Some(&1));
    let slot = alice.until(CONTAINER_SET_SLOT).await;
    assert!(contains(&slot, &single), "{slot:?}");
    assert_eq!(bob.until(TAKE_ITEM_ENTITY).await, taken);
}

#[tokio::test]
async fn early_stop_is_finished_by_the_server() {
    let (_world, mut alice, mut bob) = alice_and_bob("oak_log", "survival", None).await;
    let started = Instant::now();
    alice.updates_before_ack(START).await;
    sleep(ticks(10)).await;
    assert!(alice.updates_before_ack(STOP).await.is_empty());

    assert_eq!(block_update(&alice.until(BLOCK_UPDATE).await), (TARGET, 0));
    let elapsed = started.elapsed();
    assert!(elapsed >= ticks(58), "{elapsed:?}");
    assert!(elapsed < ticks(120), "{elapsed:?}");
    let stages = bob.cracks_until_erased(alice.entity_id).await;
    assert!(stages[stages.len() - 2] >= 8, "{stages:?}");
    assert_eq!(block_update(&bob.until(BLOCK_UPDATE).await), (TARGET, 0));
}

#[tokio::test]
async fn stop_after_seven_tenths_breaks_at_once() {
    let (_world, mut alice, _bob) =
        alice_and_bob("stone", "survival", Some("wooden_pickaxe")).await;
    alice.updates_before_ack(START).await;
    sleep(ticks(16)).await;
    assert_eq!(alice.updates_before_ack(STOP).await, [(TARGET, 0)]);
}

#[tokio::test]
async fn abort_erases_the_cracks_and_keeps_the_block() {
    let (_world, mut alice, mut bob) =
        alice_and_bob("stone", "survival", Some("wooden_pickaxe")).await;
    alice.updates_before_ack(START).await;
    sleep(ticks(5)).await;
    assert!(alice.updates_before_ack(ABORT).await.is_empty());
    let stages = bob.cracks_until_erased(alice.entity_id).await;
    assert_eq!(stages[0], 0);
    sleep(ticks(25)).await;
    assert!(alice.updates_before_ack(STOP).await.is_empty());
    assert!(bob.block_packets_during(ticks(10)).await.is_empty());
}

#[tokio::test]
async fn packets_without_time_do_not_break_by_hand() {
    let (_world, mut alice, mut bob) = alice_and_bob("stone", "survival", None).await;
    assert!(alice.updates_before_ack(START).await.is_empty());
    assert!(alice.updates_before_ack(STOP).await.is_empty());
    assert_eq!(
        crack(&bob.until(BLOCK_DESTRUCTION).await, alice.entity_id),
        0
    );
    assert!(alice.block_packets_during(ticks(10)).await.is_empty());
}

#[tokio::test]
async fn short_grass_breaks_on_start_without_cracks() {
    let (_world, mut alice, mut bob) = alice_and_bob("short_grass", "survival", None).await;
    assert_eq!(alice.updates_before_ack(START).await, [(TARGET, 0)]);
    assert_eq!(bob.block_packets_during(ticks(10)).await, [BLOCK_UPDATE]);
}

#[tokio::test]
async fn adventure_only_receives_acks() {
    let (_world, mut alice, mut bob) =
        alice_and_bob("dirt", "adventure", Some("diamond_shovel")).await;
    assert!(alice.updates_before_ack(START).await.is_empty());
    sleep(ticks(10)).await;
    assert!(alice.updates_before_ack(STOP).await.is_empty());
    assert!(bob.block_packets_during(ticks(10)).await.is_empty());
}

#[tokio::test]
async fn sword_does_not_break_in_creative() {
    let (_world, mut alice, _bob) = alice_and_bob("stone", "creative", Some("iron_sword")).await;
    assert_eq!(
        alice.updates_before_ack(START).await,
        [(TARGET, state("stone"))]
    );
}

#[tokio::test]
async fn bare_hand_breaks_at_once_in_creative() {
    let (_world, mut alice, mut bob) = alice_and_bob("stone", "creative", None).await;
    assert_eq!(alice.updates_before_ack(START).await, [(TARGET, 0)]);
    assert_eq!(bob.block_packets_during(ticks(10)).await, [BLOCK_UPDATE]);
}

#[tokio::test]
async fn bedrock_is_resynced_in_survival() {
    let (_world, mut alice, _bob) =
        alice_and_bob("bedrock", "survival", Some("netherite_pickaxe")).await;
    assert!(alice.updates_before_ack(START).await.is_empty());
    sleep(ticks(5)).await;
    assert_eq!(
        alice.updates_before_ack(STOP).await,
        [(TARGET, state("bedrock"))]
    );
}

#[tokio::test]
async fn leaving_or_changing_mode_erases_the_cracks() {
    let (_world, mut alice, mut bob) = alice_and_bob("stone", "survival", None).await;
    alice.updates_before_ack(START).await;
    alice.enter("creative").await;
    assert_eq!(bob.cracks_until_erased(alice.entity_id).await[0], 0);

    alice.enter("survival").await;
    alice.updates_before_ack(START).await;
    let digger = alice.entity_id;
    drop(alice);
    assert_eq!(bob.cracks_until_erased(digger).await[0], 0);
}

#[tokio::test]
async fn dying_ends_the_dig_and_erases_the_cracks() {
    let (_world, mut alice, mut bob) =
        alice_and_bob("stone", "survival", Some("wooden_pickaxe")).await;
    alice.send(PLAYER_LOADED, |_| {}).await;
    alice.updates_before_ack(START).await;
    alice.act(STOP).await;
    alice.command("kill").await;
    let stages = bob.cracks_until_erased(alice.entity_id).await;
    assert_eq!(stages[0], 0);
    assert!(bob.block_packets_during(ticks(25)).await.is_empty());
}

#[tokio::test]
async fn cracks_are_seen_within_thirty_two_blocks() {
    let (_world, mut alice, mut bob) = alice_and_bob("stone", "survival", None).await;
    bob.stand_at(0.5, 33.0).await;
    alice.updates_before_ack(START).await;
    alice.updates_before_ack(ABORT).await;
    assert!(bob.block_packets_during(ticks(6)).await.is_empty());

    bob.stand_at(0.5, 31.0).await;
    alice.updates_before_ack(START).await;
    alice.updates_before_ack(ABORT).await;
    assert_eq!(bob.cracks_until_erased(alice.entity_id).await[0], 0);
}
