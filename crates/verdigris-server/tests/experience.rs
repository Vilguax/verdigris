#[path = "common/arrival.rs"]
mod arrival;
mod common;

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant, sleep, timeout};

use verdigris_protocol::damage::GENERIC_KILL;
use verdigris_protocol::nbtfile::Tag;
use verdigris_protocol::{
    BlockPos, FlatGenerator, GameMode, ItemStack, World, decode_compressed_frame, decode_frame,
    default_state_of_name, encode_compressed_frame, encode_frame, item_id_of_name, offline_uuid,
    read_var_int, write_f32, write_f64, write_i64, write_string, write_u16, write_var_int,
};
use verdigris_server::{
    ChunkStore, DamageSource, KeepAliveConfig, PlayerRegistry, PlayerStore, SavedPlayer,
    flush_dirty, read_player, run_with_registry,
};

use arrival::whole_view;
use common::{NEAR, client_information};

const THRESHOLD: usize = 256;

const START: i32 = 0;
const STOP: i32 = 3;

const ADD_ENTITY: i32 = 0x01;
const CONTAINER_SET_CONTENT: i32 = 0x12;
const CONTAINER_SET_SLOT: i32 = 0x14;
const LOGIN: i32 = 0x32;
const REMOVE_ENTITIES: i32 = 0x4E;
const RESPAWN: i32 = 0x54;
const SET_ENTITY_DATA: i32 = 0x65;
const SET_EXPERIENCE: i32 = 0x69;
const SOUND: i32 = 0x77;
const SYSTEM_CHAT: i32 = 0x7C;
const TAB_LIST: i32 = 0x7D;
const TAKE_ITEM_ENTITY: i32 = 0x7F;
const EXPERIENCE_ORB: i32 = 50;
const GROUND_ITEM: u8 = 72;

const ON_GROUND: u8 = 0x01;
const LEVEL_UP: [u8; 3] = [0xaa, 0x0a, 7];
const TICK: Duration = Duration::from_millis(50);
const PATIENCE: Duration = Duration::from_secs(30);

static WORLDS: AtomicU64 = AtomicU64::new(0);

struct TestWorld {
    addr: SocketAddr,
    players: Arc<PlayerRegistry>,
    base: PathBuf,
    running: Option<(oneshot::Sender<()>, JoinHandle<std::io::Result<()>>)>,
}

impl TestWorld {
    async fn serve(base: PathBuf) -> TestWorld {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let ops = vec!["Alice".to_owned()];
        let players = PlayerRegistry::with_permissions("Verdigris", 20, ops, 0)
            .with_gamemode(GameMode::Survival)
            .with_player_store(PlayerStore::new(&base));
        let players = Arc::new(players);
        let (stop, stopped) = oneshot::channel();
        let running = tokio::spawn(run_with_registry(
            listener,
            KeepAliveConfig::default(),
            Arc::new(ChunkStore::new(&base)),
            Arc::clone(&players),
            async move {
                let _ = stopped.await;
            },
        ));
        TestWorld {
            addr,
            players,
            base,
            running: Some((stop, running)),
        }
    }

    async fn emptied(&self, count: usize) {
        let deadline = Instant::now() + PATIENCE;
        while self.players.count() > count {
            assert!(Instant::now() < deadline, "personne ne part");
            sleep(TICK).await;
        }
    }

    fn saved(&self, name: &str) -> SavedPlayer {
        let loaded = PlayerStore::new(&self.base).load(offline_uuid(name));
        read_player(&loaded.unwrap().root).unwrap()
    }

    async fn restart(&mut self) {
        let (stop, running) = self.running.take().unwrap();
        stop.send(()).unwrap();
        running.await.unwrap().unwrap();
        let base = std::mem::take(&mut self.base);
        *self = TestWorld::serve(base).await;
    }
}

impl Drop for TestWorld {
    fn drop(&mut self) {
        if self.base != PathBuf::new() {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }
}

async fn world_with(blocks: &[(BlockPos, &str)]) -> TestWorld {
    prepared(|world| {
        for (pos, block) in blocks {
            place(world, *pos, block);
        }
    })
    .await
}

fn place(world: &World, pos: BlockPos, block: &str) {
    let state = default_state_of_name(&format!("minecraft:{block}")).unwrap();
    world.set_state(pos.x, pos.y, pos.z, state as u16);
}

async fn prepared(prepare: impl FnOnce(&World)) -> TestWorld {
    let sequence = WORLDS.fetch_add(1, Ordering::Relaxed);
    let base = std::env::temp_dir().join(format!(
        "verdigris-experience-{}-{sequence}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    let store = ChunkStore::new(&base);
    let world = World::new(Box::new(FlatGenerator::new().unwrap()));
    prepare(&world);
    flush_dirty(&world, &store);
    TestWorld::serve(base).await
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
    total: i32,
}

impl Client {
    async fn join(world: &TestWorld, name: &str) -> Client {
        let mut client = Client {
            stream: TcpStream::connect(world.addr).await.unwrap(),
            buf: Vec::new(),
            entity_id: 0,
            total: 0,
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

    async fn command(&mut self, command: &str) -> Vec<u8> {
        self.send(0x07, |body| write_string(command, body)).await;
        loop {
            let chat = self.until(SYSTEM_CHAT).await;
            if !contains(&chat, b"multiplayer.player.joined") {
                return chat;
            }
        }
    }

    async fn fallen(&mut self) -> Vec<(i32, i32)> {
        sleep(TICK * 4).await;
        self.send(0x07, |body| write_string("xp query @s levels", body))
            .await;
        let mut fallen = Vec::new();
        loop {
            let (id, body) = self.next().await;
            if id == SYSTEM_CHAT && contains(&body, b"commands.experience.query") {
                return fallen.into_iter().map(|(_, stack)| stack).collect();
            }
            if id == REMOVE_ENTITIES {
                let gone = numbers(&body);
                fallen.retain(|(id, _)| !gone[1..].contains(id));
            }
            if id != ADD_ENTITY {
                continue;
            }
            let (entity, used) = read_var_int(&body).unwrap().unwrap();
            if body[used + 16] == GROUND_ITEM {
                let data = self.until(SET_ENTITY_DATA).await;
                let stack = numbers(&data[used + 2..]);
                fallen.push((entity, (stack[1], stack[0])));
            }
        }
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

    async fn bar(&mut self) -> (u32, i32, i32) {
        read_bar(&self.until(SET_EXPERIENCE).await)
    }

    async fn orb(&mut self) -> (i32, i32) {
        loop {
            let body = self.until(ADD_ENTITY).await;
            let (id, used) = read_var_int(&body).unwrap().unwrap();
            let (kind, _) = read_var_int(&body[used + 16..]).unwrap().unwrap();
            if kind != EXPERIENCE_ORB {
                continue;
            }
            let data = numbers(&self.until(SET_ENTITY_DATA).await);
            assert_eq!(data[..3], [id, 8, 1]);
            return (id, data[3]);
        }
    }

    async fn kill(&mut self) {
        self.send(0x2C, |_| {}).await;
        self.send(0x07, |body| write_string("kill", body)).await;
    }

    async fn die(&mut self, levels: i32) -> Vec<i32> {
        self.command(&format!("xp set @s {levels} levels")).await;
        while self.bar().await.1 != levels {}
        self.kill().await;
        let mut values = Vec::new();
        for _ in 0..4 {
            values.push(self.orb().await.1);
        }
        values.sort_unstable();
        values
    }

    async fn respawn(&mut self) -> (u32, i32, i32) {
        self.send(0x0C, |body| write_var_int(0, body)).await;
        self.until(RESPAWN).await;
        self.bar().await
    }

    async fn dig(&mut self, pos: BlockPos, time: Duration) {
        for (sequence, action) in [START, STOP].into_iter().enumerate() {
            self.send(0x29, |body| {
                write_var_int(action, body);
                write_i64(pos.to_long(), body);
                body.push(1);
                write_var_int(sequence as i32 + 1, body);
            })
            .await;
            sleep(time).await;
        }
    }

    async fn take_cooked(&mut self, furnace: BlockPos) {
        self.send(0x42, |body| {
            write_var_int(0, body);
            write_i64(furnace.to_long(), body);
            write_var_int(1, body);
            for _ in 0..3 {
                write_f32(0.5, body);
            }
            body.extend([0, 0]);
            write_var_int(9, body);
        })
        .await;
        let content = numbers(&self.until(CONTAINER_SET_CONTENT).await);
        self.send(0x12, |body| {
            write_var_int(content[0], body);
            write_var_int(content[1], body);
            write_u16(2, body);
            body.extend([0, 0, 0, 0]);
        })
        .await;
    }

    async fn gather(&mut self, source: [f64; 3]) -> i32 {
        let mut shown = HashSet::new();
        let mut orbs = HashMap::new();
        let mut gained = 0;
        loop {
            let (id, body) = self.next().await;
            match id {
                ADD_ENTITY => {
                    let (orb, used) = read_var_int(&body).unwrap().unwrap();
                    shown.insert(orb);
                    if body[used + 16] != EXPERIENCE_ORB as u8 {
                        continue;
                    }
                    let origin = &body[used + 17..used + 41];
                    assert_eq!(origin, source.map(f64::to_be_bytes).concat());
                    let data = numbers(&self.until(SET_ENTITY_DATA).await);
                    orbs.insert(orb, data[3]);
                }
                TAKE_ITEM_ENTITY => {
                    let taken = numbers(&body)[0];
                    assert!(shown.contains(&taken), "{taken} pris avant d'etre montre");
                    gained += orbs.get(&taken).copied().unwrap_or(0);
                }
                REMOVE_ENTITIES => {
                    orbs.remove(&numbers(&body)[1]);
                }
                SET_EXPERIENCE if gained > 0 && orbs.is_empty() => {
                    self.total += gained;
                    assert_eq!(read_bar(&body).2, self.total);
                    return gained;
                }
                _ => {}
            }
        }
    }

    async fn sound_before_bar(&mut self) -> Option<Vec<u8>> {
        let mut heard = None;
        loop {
            let (id, body) = self.next().await;
            match id {
                SOUND if body.starts_with(&LEVEL_UP) => heard = Some(body),
                SET_EXPERIENCE => return heard,
                _ => {}
            }
        }
    }

    async fn reach_level_fifteen(&mut self) -> Option<Vec<u8>> {
        self.command("xp set @s 14 levels").await;
        self.until(SET_EXPERIENCE).await;
        self.command("xp add @s 1 levels").await;
        self.sound_before_bar().await
    }
}

fn read_bar(body: &[u8]) -> (u32, i32, i32) {
    let progress = u32::from_be_bytes(body[..4].try_into().unwrap());
    let (level, used) = read_var_int(&body[4..]).unwrap().unwrap();
    let (total, read) = read_var_int(&body[4 + used..]).unwrap().unwrap();
    assert_eq!(body.len(), 4 + used + read);
    (progress, level, total)
}

fn numbers(body: &[u8]) -> Vec<i32> {
    let mut rest = body;
    let mut found = Vec::new();
    while let Ok(Some((value, used))) = read_var_int(rest) {
        found.push(value);
        rest = &rest[used..];
    }
    found
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|part| part == needle)
}

#[track_caller]
fn says(chat: &[u8], key: &str) {
    assert!(contains(chat, key.as_bytes()), "{key} absent de {chat:?}");
}

#[tokio::test]
async fn an_operator_gives_sets_and_reads_experience() {
    let world = world_with(&[]).await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    assert_eq!(alice.bar().await, (0, 0, 0));
    assert_eq!(bob.bar().await, (0, 0, 0));

    let chat = alice.command("xp add @s 7").await;
    says(&chat, "commands.experience.add.points.success.single");
    assert_eq!(alice.bar().await, (0, 1, 7));
    alice.command("experience add @s 100 points").await;
    assert_eq!(alice.bar().await, (0x3f43_0c31, 7, 107));

    let chat = alice.command("xp set Bob 20 levels").await;
    says(&chat, "commands.experience.set.levels.success.single");
    assert_eq!(bob.bar().await, (0, 20, 0));
    let chat = alice.command("xp query Bob levels").await;
    says(&chat, "commands.experience.query.levels");
    assert!(contains(&chat, &20i32.to_be_bytes()), "{chat:?}");

    let chat = alice.command("xp set @a 50").await;
    says(&chat, "commands.experience.set.points.success.single");
    says(&chat, "Bob");
    assert_eq!(bob.bar().await.1, 20);
    let chat = alice.command("xp set @a 62").await;
    says(&chat, "commands.experience.set.points.invalid");
    let chat = alice.command("xp add @a 1 levels").await;
    says(&chat, "commands.experience.add.levels.success.multiple");
    assert_eq!((alice.bar().await.1, bob.bar().await.1), (8, 21));

    says(
        &alice.command("xp query @a levels").await,
        "argument.player.toomany",
    );
    says(&alice.until(SYSTEM_CHAT).await, "command.context.here");
    says(
        &alice.command("xp add Carol 1").await,
        "argument.entity.notfound.player",
    );
    says(&bob.command("xp add @s 1").await, "command.unknown.command");
}

#[tokio::test]
async fn every_fifth_level_is_heard_around_then_silent_for_five_seconds() {
    let world = world_with(&[]).await;
    let joined = Instant::now();
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    alice.until(SET_EXPERIENCE).await;
    bob.walk_to(5.5, 0.5).await;

    let deadline = joined + PATIENCE;
    let heard = loop {
        if let Some(sound) = alice.reach_level_fifteen().await {
            break sound;
        }
        assert!(Instant::now() < deadline, "aucun son de niveau");
        sleep(TICK * 10).await;
    };
    assert!(joined.elapsed() > TICK * 90, "{:?}", joined.elapsed());
    assert_eq!(heard[15..19], 0.375f32.to_be_bytes());
    assert_eq!(heard[19..23], 1.0f32.to_be_bytes());
    assert_eq!(bob.until(SOUND).await, heard);
    assert_eq!(alice.reach_level_fifteen().await, None);
}

#[tokio::test]
async fn orbs_fly_to_the_player_and_fill_the_bar_one_by_one() {
    let world = world_with(&[]).await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    assert_eq!(alice.bar().await, (0, 0, 0));
    assert_eq!(bob.bar().await, (0, 0, 0));
    alice.command("gamemode spectator Bob").await;

    world.players.drop_experience([4.5, -59.5, 0.5], 24);
    let mut orbs = HashMap::from([alice.orb().await, alice.orb().await]);
    let mut seen = HashMap::from([bob.orb().await, bob.orb().await]);
    assert_eq!(orbs, seen);
    let mut values: Vec<i32> = orbs.values().copied().collect();
    values.sort_unstable();
    assert_eq!(values, [7, 17]);

    let mut total = 0;
    while !orbs.is_empty() {
        let taken = numbers(&alice.until(TAKE_ITEM_ENTITY).await);
        assert_eq!(taken[1..], [alice.entity_id, 1]);
        total += orbs.remove(&taken[0]).unwrap();
        let removed = numbers(&alice.until(REMOVE_ENTITIES).await);
        assert_eq!(removed, [1, taken[0]]);
        assert_eq!(alice.bar().await.2, total);
    }
    while !seen.is_empty() {
        let taken = numbers(&bob.until(TAKE_ITEM_ENTITY).await);
        assert_eq!(taken[1..], [alice.entity_id, 1]);
        assert!(seen.remove(&taken[0]).is_some());
        let removed = numbers(&bob.until(REMOVE_ENTITIES).await);
        assert_eq!(removed, [1, taken[0]]);
    }
    assert_eq!(total, 24);
    says(
        &alice.command("xp query Bob points").await,
        "commands.experience.query.points",
    );
}

#[tokio::test]
async fn a_mined_ore_pays_its_miner_from_the_block_center() {
    let ore = BlockPos { x: 2, y: -60, z: 0 };
    let world = world_with(&[(ore, "diamond_ore")]).await;
    let mut alice = Client::join(&world, "Alice").await;
    alice.command("give Alice minecraft:iron_pickaxe 1").await;
    alice.dig(ore, TICK * 20).await;
    let gained = timeout(PATIENCE, alice.gather([2.5, -59.5, 0.5])).await;
    let gained = gained.expect("aucune orbe ramassee");
    assert!((3..=7).contains(&gained), "{gained}");
}

#[tokio::test]
async fn experience_survives_a_quit_and_a_restart() {
    let mut world = world_with(&[]).await;
    let mut alice = Client::join(&world, "Alice").await;
    assert_eq!(alice.bar().await, (0, 0, 0));
    alice.command("xp add @s 7").await;
    alice.command("xp add @s 100").await;
    while alice.bar().await.2 != 107 {}
    world.restart().await;
    let mut alice = Client::join(&world, "Alice").await;
    assert_eq!(alice.bar().await, (0x3f43_0c31, 7, 107));

    alice.command("xp add @s 1 levels").await;
    while alice.bar().await.1 != 8 {}
    drop(alice);
    world.emptied(0).await;
    let mut alice = Client::join(&world, "Alice").await;
    assert_eq!(alice.bar().await, (0x3f43_0c31, 8, 107));
}

#[tokio::test]
async fn death_leaves_orbs_and_respawn_empties_the_bar() {
    let world = world_with(&[]).await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    alice.walk_to(9.5, 0.5).await;
    assert_eq!(alice.die(4).await, [1, 3, 7, 17]);
    bob.walk_to(9.5, 0.5).await;
    let gained = timeout(PATIENCE, bob.gather([9.5, -60.0, 0.5])).await;
    assert_eq!(gained.expect("aucune orbe ramassee"), 28);

    assert_eq!(alice.respawn().await, (0, 0, 0));
    assert_eq!(alice.die(40).await, [3, 7, 17, 73]);
    assert_eq!(alice.respawn().await, (0, 0, 0));
}

#[tokio::test]
async fn a_dead_spectator_keeps_its_levels() {
    let world = world_with(&[]).await;
    let mut alice = Client::join(&world, "Alice").await;
    alice.command("xp set @s 40 levels").await;
    while alice.bar().await.1 != 40 {}
    alice.command("gamemode spectator").await;
    alice.kill().await;
    assert_eq!(alice.respawn().await, (0, 40, 0));
}

fn item(name: &str) -> i32 {
    item_id_of_name(&format!("minecraft:{name}")).unwrap()
}

fn carried(player: &SavedPlayer) -> Vec<(i32, i32)> {
    let slots = player.inventory.iter().flatten();
    slots.map(|slot| (slot.item, slot.count)).collect()
}

#[tokio::test]
async fn a_player_who_quits_while_dying_leaves_each_item_in_one_place() {
    let world = world_with(&[]).await;
    let mut alice = Client::join(&world, "Alice").await;
    alice.command("gamemode spectator").await;
    let blow = DamageSource::environment(GENERIC_KILL);
    let deaths = [
        ("stone", 9.5, 0.5),
        ("dirt", -9.5, 0.5),
        ("bread", 0.5, 9.5),
        ("coal", 0.5, -9.5),
        ("stick", 9.5, 9.5),
        ("apple", -9.5, -9.5),
    ];
    for (index, (name, x, z)) in deaths.into_iter().enumerate() {
        let victim = format!("Bob{index}");
        let mut bob = Client::join(&world, &victim).await;
        bob.send(0x2C, |_| {}).await;
        bob.walk_to(x, z).await;
        bob.command("xp query @s levels").await;
        alice.command(&format!("give {victim} {name} 5")).await;
        bob.until(CONTAINER_SET_SLOT).await;
        let uuid = offline_uuid(&victim);
        if index % 2 == 0 {
            assert!(world.players.hurt(uuid, blow, f32::MAX));
            drop(bob);
        } else {
            drop(bob);
            world.players.hurt(uuid, blow, f32::MAX);
        }
        world.emptied(1).await;
        let saved = world.saved(&victim);
        let (fallen, kept) = (alice.fallen().await, carried(&saved));
        let whole = vec![(item(name), 5)];
        let expected = if saved.condition.health > 0.0 {
            (Vec::new(), whole)
        } else {
            (whole, Vec::new())
        };
        assert_eq!((fallen, kept), expected, "{victim}");
    }
}

#[tokio::test]
async fn a_dead_player_saved_with_items_drops_them_once() {
    let mut world = world_with(&[]).await;
    let mut bob = Client::join(&world, "Bob").await;
    let mut alice = Client::join(&world, "Alice").await;
    alice.command("give Bob stone 5").await;
    alice.command("give Bob iron_helmet 1").await;
    for _ in 0..2 {
        bob.until(CONTAINER_SET_SLOT).await;
    }
    drop((alice, bob));
    world.emptied(0).await;
    let store = PlayerStore::new(&world.base);
    let mut root = store.load(offline_uuid("Bob")).unwrap().root;
    root.set("Health", Tag::Float(0.0));
    store.save(offline_uuid("Bob"), &root).unwrap();
    assert_eq!(carried(&world.saved("Bob")).len(), 2);

    world.restart().await;
    let mut alice = Client::join(&world, "Alice").await;
    alice.command("gamemode spectator").await;
    let whole = [(item("stone"), 5), (item("iron_helmet"), 1)];
    for expected in [&whole[..], &[]] {
        let bob = Client::join(&world, "Bob").await;
        assert_eq!(alice.fallen().await, expected);
        drop(bob);
        world.emptied(1).await;
        let saved = world.saved("Bob");
        assert_eq!((carried(&saved), saved.condition.health), (Vec::new(), 0.0));
    }
    let mut bob = Client::join(&world, "Bob").await;
    bob.respawn().await;
    assert_eq!(alice.fallen().await, []);
}

#[tokio::test]
async fn cooked_items_pay_whoever_takes_them_or_breaks_the_furnace() {
    let emptied = BlockPos { x: 2, y: -60, z: 0 };
    let broken = BlockPos { x: 2, y: -60, z: 2 };
    let world = prepared(|world| {
        for BlockPos { x, y, z } in [emptied, broken] {
            place(world, BlockPos { x, y, z }, "blast_furnace");
            for (slot, name, count) in [(0, "raw_iron", 10), (1, "coal", 2)] {
                let item = item_id_of_name(&format!("minecraft:{name}")).unwrap();
                assert!(world.set_block_entity_slot(x, y, z, slot, ItemStack::new(item, count)));
            }
        }
        for _ in 0..1001 {
            world.tick_furnaces(|_, _| true);
        }
    })
    .await;
    let mut alice = Client::join(&world, "Alice").await;
    alice.walk_to(0.5, 0.5).await;
    alice.command("give Alice minecraft:iron_pickaxe 1").await;
    alice.take_cooked(emptied).await;
    let gained = timeout(PATIENCE, alice.gather([0.5, -60.0, 0.5])).await;
    assert_eq!(gained.expect("rien pour la prise"), 7);
    alice.send(0x13, |body| body.push(1)).await;
    alice.dig(broken, TICK * 25).await;
    let gained = timeout(PATIENCE, alice.gather([2.5, -59.5, 2.5])).await;
    assert_eq!(gained.expect("rien pour la casse"), 7);
}
