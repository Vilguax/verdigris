use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Duration, Instant, sleep, timeout, timeout_at};

use verdigris_protocol::combat::packet_ids::clientbound as fight;
use verdigris_protocol::combat::packet_ids::serverbound::ATTACK;
use verdigris_protocol::play::packet_ids::{clientbound as cb, serverbound as sb};
use verdigris_protocol::survival::packet_ids::clientbound as life;
use verdigris_protocol::{
    GameMode, ItemComponents, ItemStack, SOUND_EVENT_REGISTRY, World, component_type_id,
    decode_compressed_frame, decode_frame, default_state_of_name, encode_compressed_frame,
    encode_frame, item_id_of_name, network_data, packet_ids, quantize_velocity, read_var_int,
    read_velocity, static_registry_name, write_f64, write_string, write_u16, write_var_int,
};
use verdigris_server::{
    ChunkStore, KeepAliveConfig, PlayerRegistry, flush_dirty, run_with_registry,
};

const THRESHOLD: usize = 256;
const NEAR_CHUNKS: usize = 49;
const CLIENT_TICK_END: i32 = 0x0D;
const PLAYER_ATTACK: u8 = 34;
const SPEAR: u8 = 37;
const THORNS: u8 = 44;
const STAB: u8 = 8;
const RELEASE: u8 = 6;
const RECHARGED: Duration = Duration::from_millis(1500);
const DEADLINE: Duration = Duration::from_secs(30);
const QUIET_TURN: Duration = Duration::from_millis(50);
const QUIET_TURNS: usize = 8;
const FLOOR: f64 = -60.0;
const SPAWN: [f64; 3] = [0.5, FLOOR, 0.5];
const FEET: i16 = 8;
const LEGS: i16 = 7;
const CHEST: i16 = 6;
const HEAD: i16 = 5;
const HOTBAR: i16 = 36;
const OFFHAND: i16 = 45;

static WORLDS: AtomicU32 = AtomicU32::new(0);

async fn start(blocks: &[([i32; 3], &str)]) -> SocketAddr {
    start_with(blocks, true).await
}

async fn start_with(blocks: &[([i32; 3], &str)], pvp: bool) -> SocketAddr {
    let index = WORLDS.fetch_add(1, Ordering::Relaxed);
    let dir = format!("verdigris-combat-{}-{index}", std::process::id());
    let store = Arc::new(ChunkStore::new(std::env::temp_dir().join(dir)));
    let world = World::flat().unwrap();
    for &([x, y, z], name) in blocks {
        let state = default_state_of_name(&format!("minecraft:{name}")).expect(name);
        world.set_state(x, y, z, state as u16);
    }
    flush_dirty(&world, &store);
    let players = PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 4)
        .with_gamemode(GameMode::Survival)
        .with_pvp(pvp);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let config = KeepAliveConfig::default();
        let forever = std::future::pending();
        let _ = run_with_registry(listener, config, store, Arc::new(players), forever).await;
    });
    addr
}

#[derive(Debug, Clone, PartialEq)]
struct Frame {
    id: i32,
    body: Vec<u8>,
}

impl Frame {
    fn leading(&self) -> i32 {
        read_var_int(&self.body).unwrap().unwrap().0
    }

    fn tail(&self) -> &[u8] {
        let used = read_var_int(&self.body).unwrap().unwrap().1;
        &self.body[used..]
    }

    fn label(&self) -> String {
        let name = match self.id {
            life::SOUND => {
                let name = static_registry_name(SOUND_EVENT_REGISTRY, self.leading() - 1).unwrap();
                return format!("son {}", name.trim_start_matches("minecraft:"));
            }
            life::ENTITY_EVENT => return format!("evenement {}", self.body[4]),
            life::DAMAGE_EVENT => "coup recu",
            fight::HURT_ANIMATION => "secousse",
            fight::COOLDOWN => "recharge",
            fight::LEVEL_PARTICLES => return format!("particules {}", self.leading()),
            fight::ANIMATE => return format!("animation {}", self.tail()[0]),
            cb::SWING_ANIMATION => "balancement",
            life::SET_HEALTH => "jauges",
            cb::SET_ENTITY_DATA => "etat",
            cb::SET_ENTITY_MOTION => "vitesse",
            cb::SET_EQUIPMENT => "equipement",
            cb::CONTAINER_SET_SLOT => "case",
            fight::UPDATE_ATTRIBUTES => "attributs",
            other => return format!("{other:#04x}"),
        };
        name.to_owned()
    }

    fn is_background(&self) -> bool {
        matches!(self.id, cb::SET_TIME | cb::KEEP_ALIVE | 0x35..=0x38 | 0x52..=0x53)
    }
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

fn var_int(value: i32) -> Vec<u8> {
    let mut out = Vec::new();
    write_var_int(value, &mut out);
    out
}

struct Client {
    stream: OwnedWriteHalf,
    frames: UnboundedReceiver<Frame>,
    early: VecDeque<Frame>,
    entity_id: i32,
    chunks: usize,
}

impl Client {
    async fn join(addr: SocketAddr, name: &str, at: [f64; 3]) -> Client {
        let mut stream = TcpStream::connect(addr).await.unwrap();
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
            early: VecDeque::new(),
            entity_id: 0,
            chunks: 0,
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
        let login = client.wait_for(cb::LOGIN).await;
        client.entity_id = i32::from_be_bytes(login.body[..4].try_into().unwrap());
        client.wait_for(cb::TAB_LIST).await;
        let mut accept = var_int(1);
        for value in SPAWN {
            write_f64(value, &mut accept);
        }
        accept.extend_from_slice(&[0; 8]);
        client.send(sb::ACCEPT_TELEPORTATION, &accept).await;
        client.send(sb::PLAYER_LOADED, &[]).await;
        let mut early = VecDeque::new();
        let mut ready = false;
        loop {
            let frame = client.next().await;
            let own = frame.id == fight::UPDATE_ATTRIBUTES && frame.leading() == client.entity_id;
            early.push_back(frame);
            ready |= own;
            if ready && client.chunks >= NEAR_CHUNKS {
                break;
            }
        }
        client.early = early;
        client.move_to(at).await;
        client
    }

    async fn send(&mut self, id: i32, body: &[u8]) {
        let mut packet = var_int(id);
        packet.extend_from_slice(body);
        let frame = encode_compressed_frame(&packet, THRESHOLD);
        self.stream.write_all(&frame).await.unwrap();
    }

    async fn receive(&mut self) -> Option<Frame> {
        match self.early.pop_front() {
            Some(frame) => Some(frame),
            None => self.frames.recv().await,
        }
    }

    async fn next(&mut self) -> Frame {
        let frame = timeout(DEADLINE, self.receive())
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
        self.wait_until(|frame| frame.id == id).await
    }

    async fn wait_until(&mut self, wanted: impl Fn(&Frame) -> bool) -> Frame {
        let deadline = Instant::now() + DEADLINE;
        loop {
            let frame = timeout_at(deadline, self.next())
                .await
                .expect("trame attendue avant le délai");
            if wanted(&frame) {
                return frame;
            }
        }
    }

    async fn up_to(&mut self, label: &str) -> Vec<Frame> {
        let deadline = Instant::now() + DEADLINE;
        let mut frames = Vec::new();
        loop {
            let frame = timeout_at(deadline, self.next()).await;
            let frame = frame.unwrap_or_else(|_| panic!("{label} attendu"));
            let last = frame.label() == label;
            if !frame.is_background() {
                frames.push(frame);
            }
            if last {
                return frames;
            }
        }
    }

    async fn calm(&mut self) -> Vec<Frame> {
        let deadline = Instant::now() + DEADLINE;
        let mut frames = Vec::new();
        let mut quiet = 0;
        while Instant::now() < deadline {
            match timeout(QUIET_TURN, self.receive()).await {
                Err(_) => quiet += 1,
                Ok(None) => panic!("connexion fermée"),
                Ok(Some(frame)) if frame.is_background() => {}
                Ok(Some(frame)) => {
                    frames.push(frame);
                    quiet = 0;
                }
            }
            if quiet == QUIET_TURNS {
                return frames;
            }
        }
        panic!("le calme ne revient pas : {:?}", labels(&frames));
    }

    async fn command(&mut self, command: &str) {
        let mut body = Vec::new();
        write_string(command, &mut body);
        self.send(sb::CHAT_COMMAND, &body).await;
        self.wait_for(cb::SYSTEM_CHAT).await;
    }

    async fn move_to(&mut self, pos: [f64; 3]) {
        self.step(pos, true).await;
    }

    async fn step(&mut self, pos: [f64; 3], on_ground: bool) {
        let mut body = Vec::new();
        for value in pos {
            write_f64(value, &mut body);
        }
        body.push(u8::from(on_ground));
        self.send(sb::MOVE_PLAYER_POS, &body).await;
        self.send(CLIENT_TICK_END, &[]).await;
    }

    async fn hit(&mut self, target: i32) {
        self.send(ATTACK, &var_int(target)).await;
        self.send(sb::PUNCH, &[]).await;
        self.send(CLIENT_TICK_END, &[]).await;
    }

    async fn sprint(&mut self) {
        let mut body = var_int(self.entity_id);
        body.extend([1, 0]);
        self.send(sb::PLAYER_COMMAND, &body).await;
    }

    async fn look(&mut self, yaw: f32) {
        let mut body = yaw.to_be_bytes().to_vec();
        body.extend([0, 0, 0, 0, 1]);
        self.send(sb::MOVE_PLAYER_ROT, &body).await;
        self.send(CLIENT_TICK_END, &[]).await;
    }

    async fn raise(&mut self, hand: u8, yaw: f32) {
        let mut body = vec![hand, 1];
        body.extend(yaw.to_be_bytes());
        body.extend([0; 4]);
        self.send(sb::USE_ITEM, &body).await;
    }

    async fn act(&mut self, action: u8) {
        let mut body = vec![action];
        body.extend([0; 10]);
        self.send(sb::PLAYER_ACTION, &body).await;
    }

    async fn hold(&mut self, index: u8) {
        self.send(sb::SET_CARRIED_ITEM, &[0, index]).await;
    }

    async fn equip(&mut self, items: &[(i16, ItemStack)]) {
        self.command("gamemode creative").await;
        for (slot, stack) in items {
            let mut body = Vec::new();
            write_u16(*slot as u16, &mut body);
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
            self.send(sb::SET_CREATIVE_MODE_SLOT, &body).await;
        }
        self.command("gamemode survival").await;
    }
}

fn labels(frames: &[Frame]) -> Vec<String> {
    frames.iter().map(Frame::label).collect()
}

fn of(frames: &[Frame], id: i32) -> Vec<&Frame> {
    frames.iter().filter(|frame| frame.id == id).collect()
}

fn renamed(stack: ItemStack, name: &str) -> ItemStack {
    let ItemStack::Item {
        count,
        item,
        components,
    } = stack
    else {
        panic!("un objet est attendu");
    };
    let mut value = vec![0x08];
    write_u16(name.len() as u16, &mut value);
    value.extend(name.as_bytes());
    let ty = component_type_id("minecraft:custom_name").unwrap();
    ItemStack::Item {
        count,
        item,
        components: components.with(ty, value).unwrap(),
    }
}

fn item(name: &str, damage: i32, levels: &[(&str, i32)]) -> ItemStack {
    let id = item_id_of_name(&format!("minecraft:{name}")).expect(name);
    let mut components = ItemComponents::EMPTY;
    if damage > 0 {
        components = components.with_damage(damage);
    }
    if !levels.is_empty() {
        let registry = network_data().registry("minecraft:enchantment").unwrap();
        let mut value = var_int(levels.len() as i32);
        for (name, level) in levels {
            let id = registry.entry_id(&format!("minecraft:{name}")).expect(name);
            write_var_int(id, &mut value);
            write_var_int(*level, &mut value);
        }
        let ty = component_type_id("minecraft:enchantments").unwrap();
        components = components.with(ty, value).unwrap();
    }
    ItemStack::Item {
        count: 1,
        item: id,
        components,
    }
}

const IRON: [(i16, &str); 4] = [
    (HEAD, "iron_helmet"),
    (CHEST, "iron_chestplate"),
    (LEGS, "iron_leggings"),
    (FEET, "iron_boots"),
];

fn iron_suit() -> Vec<(i16, ItemStack)> {
    IRON.map(|(slot, name)| (slot, item(name, 0, &[]))).into()
}

#[tokio::test]
async fn armure_enfilee_entendue_et_vue() {
    let addr = start(&[]).await;
    let mut alice = Client::join(addr, "Alice", SPAWN).await;
    let mut bob = Client::join(addr, "Bob", [4.5, FLOOR, 0.5]).await;
    bob.wait_for(cb::ADD_ENTITY).await;
    alice.calm().await;
    bob.calm().await;
    alice.equip(&iron_suit()).await;
    let seen = bob.calm().await;
    let sounds = seen.iter().filter(|frame| frame.id == life::SOUND);
    let sounds: Vec<String> = sounds.map(Frame::label).collect();
    assert_eq!(sounds.len(), 4, "{sounds:?}");
    assert!(
        sounds
            .iter()
            .all(|sound| sound == "son item.armor.equip_iron"),
        "{sounds:?}"
    );
    assert!(!of(&seen, cb::SET_EQUIPMENT).is_empty());
    let armor = of(&seen, fight::UPDATE_ATTRIBUTES);
    assert!(
        armor.iter().any(|frame| {
            let text = String::from_utf8_lossy(&frame.body).into_owned();
            text.contains("minecraft:armor.chestplate")
        }),
        "attributs d'armure envoyés aux témoins"
    );
    let own = alice.calm().await;
    assert_eq!(
        of(&own, cb::SET_EQUIPMENT),
        Vec::<&Frame>::new(),
        "rien à soi-même"
    );

    let mut carol = Client::join(addr, "Carol", [2.5, FLOOR, 3.5]).await;
    let worn = carol
        .wait_until(|frame| frame.id == cb::SET_EQUIPMENT && frame.leading() == alice.entity_id)
        .await;
    assert_eq!(worn.tail()[0], 2 | 0x80, "pieds en premier, suite annoncée");
}

#[tokio::test]
async fn magma_use_l_armure_et_la_casse() {
    let addr = start(&[([10, -61, 0], "magma_block")]).await;
    let mut alice = Client::join(addr, "Alice", SPAWN).await;
    let mut bob = Client::join(addr, "Bob", [4.5, FLOOR, 0.5]).await;
    alice
        .equip(&[
            (HEAD, item("iron_helmet", 0, &[])),
            (CHEST, item("golden_chestplate", 111, &[])),
            (FEET, item("netherite_boots", 0, &[])),
        ])
        .await;
    alice.calm().await;
    bob.calm().await;
    alice.move_to([10.5, FLOOR, 0.5]).await;
    let hit = alice.wait_for(life::SET_HEALTH).await;
    alice.move_to(SPAWN).await;
    let health = f32::from_be_bytes(hit.body[..4].try_into().unwrap());
    let armor = 2.0 + 3.0;
    let expected = 20.0 - (1.0 - f32::max(armor - 1.0 / 2.75, armor * 0.2) / 25.0);
    assert_eq!(health, expected, "le plastron cassé ne protège pas");
    let seen = bob.calm().await;
    let order = labels(&seen);
    let snap = order.iter().position(|label| label == "evenement 50");
    let struck = order.iter().position(|label| label == "coup recu");
    assert!(snap.is_some() && snap < struck, "{order:?}");
    assert!(
        order.iter().any(|label| label == "equipement"),
        "pièces usées montrées : {order:?}"
    );
    assert!(
        !order.iter().any(|label| label.contains("equip_")),
        "aucun son d'équipement : {order:?}"
    );
}

#[tokio::test]
async fn balancement_selon_l_objet_tenu() {
    let addr = start(&[]).await;
    let mut alice = Client::join(addr, "Alice", SPAWN).await;
    let mut bob = Client::join(addr, "Bob", [4.5, FLOOR, 0.5]).await;
    alice.equip(&[(HOTBAR, item("iron_spear", 0, &[]))]).await;
    alice.calm().await;
    bob.calm().await;
    alice.send(sb::PUNCH, &[]).await;
    let swing = bob.wait_for(cb::SWING_ANIMATION).await;
    assert_eq!(swing.leading(), alice.entity_id);
    assert_eq!(swing.tail(), [0, 2, 19]);
    alice.calm().await;
    alice.send(sb::SET_CARRIED_ITEM, &[0, 1]).await;
    alice.send(sb::PUNCH, &[]).await;
    let swing = bob.wait_for(cb::SWING_ANIMATION).await;
    assert_eq!(swing.tail(), [0, 1, 6]);
    let mine = alice.calm().await;
    assert!(of(&mine, cb::SWING_ANIMATION).is_empty(), "rien à soi-même");
}

const FRONT: [f64; 3] = [0.5, FLOOR, 3.0];
const ASIDE: [f64; 3] = [8.5, FLOOR, 0.5];

struct Ring {
    alice: Client,
    bob: Client,
    carol: Client,
}

impl Ring {
    async fn new(addr: SocketAddr, weapon: ItemStack, suit: &[(i16, ItemStack)]) -> Ring {
        let mut ring = Ring {
            alice: Client::join(addr, "Alice", SPAWN).await,
            bob: Client::join(addr, "Bob", FRONT).await,
            carol: Client::join(addr, "Carol", ASIDE).await,
        };
        ring.alice.equip(&[(HOTBAR, weapon)]).await;
        ring.bob.equip(suit).await;
        ring.rest().await;
        ring
    }

    async fn rest(&mut self) {
        sleep(RECHARGED).await;
        self.settle().await;
    }

    async fn settle(&mut self) -> [Vec<Frame>; 3] {
        [
            self.alice.calm().await,
            self.bob.calm().await,
            self.carol.calm().await,
        ]
    }

    async fn strike(&mut self) -> [Vec<Frame>; 3] {
        self.alice.hit(self.bob.entity_id).await;
        self.settle().await
    }
}

fn blows(frames: &[Frame]) -> Vec<String> {
    let kept = frames.iter().filter(|frame| {
        matches!(
            frame.id,
            life::SOUND
                | life::ENTITY_EVENT
                | life::DAMAGE_EVENT
                | fight::HURT_ANIMATION
                | fight::COOLDOWN
                | fight::LEVEL_PARTICLES
                | fight::ANIMATE
                | cb::SWING_ANIMATION
        )
    });
    kept.map(Frame::label).collect()
}

fn motions(frames: &[Frame], entity_id: i32) -> Vec<[f64; 3]> {
    of(frames, cb::SET_ENTITY_MOTION)
        .into_iter()
        .filter(|frame| frame.leading() == entity_id)
        .map(|frame| read_velocity(frame.tail()).unwrap().0)
        .collect()
}

fn lowest(frames: &[Frame]) -> Option<f32> {
    of(frames, life::SET_HEALTH)
        .into_iter()
        .map(|frame| f32::from_be_bytes(frame.body[..4].try_into().unwrap()))
        .min_by(f32::total_cmp)
}

fn is_struck(frames: &[Frame], entity_id: i32) -> bool {
    of(frames, life::DAMAGE_EVENT)
        .iter()
        .any(|frame| frame.leading() == entity_id)
}

#[tokio::test]
async fn coup_plein_vu_par_les_trois() {
    let addr = start(&[]).await;
    let mut ring = Ring::new(addr, item("diamond_sword", 0, &[]), &[]).await;
    let (alice, bob) = (ring.alice.entity_id, ring.bob.entity_id);
    let [own, hurt, seen] = ring.strike().await;
    let common = [
        "son entity.player.attack.sweep",
        "particules 77",
        "particules 14",
    ];
    let watched = ["coup recu", "son entity.player.hurt"];
    assert_eq!(blows(&own), [&watched[..], &common].concat());
    assert_eq!(
        blows(&seen),
        [&watched[..], &common, &["balancement"]].concat()
    );
    let felt = ["coup recu", "secousse"];
    assert_eq!(
        blows(&hurt),
        [&felt[..], &common, &["balancement"]].concat()
    );

    let blow = of(&hurt, life::DAMAGE_EVENT)[0];
    let author = var_int(alice + 1);
    let mut expected = var_int(bob);
    expected.push(PLAYER_ATTACK);
    expected.extend([&author[..], &author, &[0]].concat());
    assert_eq!(blow.body, expected);
    let shake = of(&hurt, fight::HURT_ANIMATION)[0];
    let angle = f32::from_be_bytes(shake.tail().try_into().unwrap());
    assert!((angle + 90.0).abs() < 1.0e-4, "{angle}");
    let thrown = quantize_velocity([0.0, 0.36080000519752503, 0.4000000059604645]);
    assert_eq!(motions(&hurt, bob), [thrown], "une seule poussée, directe");
    let rest = quantize_velocity([0.0, -0.0784000015258789, 0.0]);
    assert_eq!(motions(&seen, bob), [rest], "les témoins gardent le repos");
    assert_eq!(lowest(&hurt), Some(13.0));
    assert_eq!(lowest(&own), None);
    let worn = of(&own, cb::CONTAINER_SET_SLOT);
    assert_eq!(worn.len(), 1, "épée usée une fois");
    let shown = of(&seen, cb::SET_EQUIPMENT);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].leading(), alice);
}

#[tokio::test]
async fn coup_de_sprint() {
    let addr = start(&[]).await;
    let mut ring = Ring::new(addr, item("diamond_sword", 0, &[]), &[]).await;
    let (alice, bob) = (ring.alice.entity_id, ring.bob.entity_id);
    ring.alice.sprint().await;
    ring.settle().await;
    let [own, hurt, seen] = ring.strike().await;
    let expected = [
        "son entity.player.attack.knockback",
        "coup recu",
        "son entity.player.hurt",
        "son entity.player.attack.strong",
        "particules 14",
    ];
    assert_eq!(blows(&own), expected);
    assert_eq!(blows(&hurt)[..3], [expected[0], expected[1], "secousse"]);
    let thrown = motions(&hurt, bob);
    let far = quantize_velocity([0.0, 0.4, 0.7000000029802322]);
    assert_eq!(thrown, [far]);
    let stopped = of(&seen, cb::SET_ENTITY_DATA);
    let stopped = stopped.iter().filter(|frame| frame.leading() == alice);
    assert_eq!(stopped.count(), 1, "le sprint est coupé");
}

#[tokio::test]
async fn coup_critique_en_retombant() {
    let addr = start(&[]).await;
    let mut ring = Ring::new(addr, item("diamond_sword", 0, &[]), &[]).await;
    let [x, _, z] = SPAWN;
    ring.alice.step([x, FLOOR + 1.0, z], false).await;
    ring.alice.step([x, FLOOR + 0.5, z], false).await;
    let [own, hurt, _] = ring.strike().await;
    let expected = [
        "coup recu",
        "son entity.player.hurt",
        "son entity.player.attack.crit",
        "animation 1",
        "particules 14",
    ];
    assert_eq!(blows(&own), expected);
    assert_eq!(lowest(&hurt), Some(20.0 - 10.5));
}

#[tokio::test]
async fn balayage_du_voisin() {
    let addr = start(&[]).await;
    let mut ring = Ring::new(addr, item("diamond_sword", 0, &[]), &[]).await;
    ring.carol.move_to([1.5, FLOOR, 3.0]).await;
    ring.settle().await;
    let [own, hurt, swept] = ring.strike().await;
    let expected = [
        "coup recu",
        "son entity.player.hurt",
        "son entity.player.attack.sweep",
        "coup recu",
        "son entity.player.hurt",
        "particules 77",
        "particules 14",
    ];
    assert_eq!(blows(&own), expected);
    assert_eq!((lowest(&hurt), lowest(&swept)), (Some(13.0), Some(19.0)));
    assert_eq!(of(&swept, fight::HURT_ANIMATION).len(), 1);
    let carol = ring.carol.entity_id;
    let own_motion = motions(&swept, carol);
    assert_eq!(own_motion, motions(&own, carol), "même poussée pour tous");
    assert_eq!(own_motion.len(), 1);
    assert!(own_motion[0][1] > 0.35 && own_motion[0][2] > 0.4);
}

#[tokio::test]
async fn coup_partiel_puis_coup_refuse() {
    let addr = start(&[]).await;
    let mut ring = Ring::new(addr, item("diamond_sword", 0, &[]), &[]).await;
    ring.alice.hold(1).await;
    ring.rest().await;
    ring.alice.hit(ring.bob.entity_id).await;
    ring.alice.wait_for(life::DAMAGE_EVENT).await;
    ring.alice.hold(0).await;
    sleep(Duration::from_millis(150)).await;
    ring.alice.hit(ring.bob.entity_id).await;
    ring.alice.hit(ring.bob.entity_id).await;
    let [own, hurt, _] = ring.settle().await;
    let sounds = [
        "son entity.player.attack.strong",
        "son entity.player.attack.weak",
        "son entity.player.attack.nodamage",
    ];
    let heard: Vec<String> = blows(&own)
        .into_iter()
        .filter(|label| label.contains("attack"))
        .collect();
    assert_eq!(heard, sounds);
    assert_eq!(
        of(&hurt, life::DAMAGE_EVENT).len(),
        1,
        "un seul coup entier"
    );
    let left = lowest(&hurt).unwrap();
    let after = |ticks: u8| {
        let charge = (f32::from(ticks) + 0.5) / 12.5;
        20.0 - 7.0 * (0.2 + 0.8 * charge * charge)
    };
    assert!(
        (0..10).any(|ticks| (after(ticks) - left).abs() < 1.0e-3),
        "seule la différence compte : {left}"
    );
}

#[tokio::test]
async fn cibles_refusees_sans_effet() {
    let addr = start(&[]).await;
    let mut ring = Ring::new(addr, item("diamond_sword", 0, &[]), &[]).await;
    let bob = ring.bob.entity_id;
    let only_swing = ["balancement"];
    ring.bob.move_to([0.5, FLOOR, 7.0]).await;
    ring.settle().await;
    let [own, hurt, seen] = ring.strike().await;
    assert_eq!(blows(&own), Vec::<String>::new(), "hors de portée");
    assert_eq!(
        (blows(&hurt), blows(&seen)),
        (blows(&seen), vec![only_swing[0].to_owned()])
    );
    ring.bob.move_to([0.5, FLOOR, 6.7]).await;
    ring.settle().await;
    let [_, hurt, _] = ring.strike().await;
    assert!(is_struck(&hurt, bob), "à portée");

    for unknown in [bob + 1000, -1, i32::MAX] {
        ring.alice.hit(unknown).await;
        let [own, _, seen] = ring.settle().await;
        assert_eq!(blows(&own), Vec::<String>::new(), "cible {unknown}");
        assert_eq!(blows(&seen), only_swing);
    }

    ring.alice.command("gamemode spectator Bob").await;
    ring.rest().await;
    let [own, hurt, _] = ring.strike().await;
    assert_eq!(blows(&own), ["son entity.player.attack.nodamage"]);
    assert!(!is_struck(&hurt, bob));
    ring.alice.command("gamemode creative Bob").await;
    ring.rest().await;
    let [own, _, _] = ring.strike().await;
    assert_eq!(blows(&own), ["son entity.player.attack.nodamage"]);
}

#[tokio::test]
async fn mort_puis_cible_morte() {
    let addr = start(&[]).await;
    let sword = item("netherite_sword", 0, &[("sharpness", 60)]);
    let mut ring = Ring::new(addr, sword, &[]).await;
    ring.alice.hit(ring.bob.entity_id).await;
    let own = ring
        .alice
        .wait_until(|frame| frame.id == fight::ANIMATE)
        .await;
    assert_eq!(own.tail(), [2], "enchantement visible");
    sleep(Duration::from_millis(200)).await;
    ring.alice.hit(ring.bob.entity_id).await;
    let refused = ring
        .alice
        .wait_until(|frame| frame.id == life::SOUND && frame.label().contains("attack"))
        .await;
    assert_eq!(refused.label(), "son entity.player.attack.nodamage");
    let hurt = ring.bob.calm().await;
    assert_eq!(lowest(&hurt), Some(0.0));
    assert_eq!(of(&hurt, life::PLAYER_COMBAT_KILL).len(), 1);
}

#[tokio::test]
async fn combat_interdit_par_la_regle() {
    let addr = start_with(&[], false).await;
    let mut ring = Ring::new(addr, item("diamond_sword", 0, &[]), &[]).await;
    let [own, hurt, _] = ring.strike().await;
    assert_eq!(blows(&own), ["son entity.player.attack.nodamage"]);
    assert_eq!(lowest(&hurt), None);
}

#[tokio::test]
async fn attaquer_soi_ou_un_objet_au_sol_deconnecte() {
    let addr = start(&[]).await;
    let mut alice = Client::join(addr, "Alice", SPAWN).await;
    let mut bob = Client::join(addr, "Bob", ASIDE).await;
    alice.equip(&[(HOTBAR, item("dirt", 0, &[]))]).await;
    alice.act(4).await;
    let dropped = bob.wait_for(cb::ADD_ENTITY).await;
    let dropped = if dropped.leading() == alice.entity_id {
        bob.wait_for(cb::ADD_ENTITY).await
    } else {
        dropped
    };
    alice.hit(dropped.leading()).await;
    let refused = |frame: Frame| {
        let text = String::from_utf8_lossy(&frame.body).into_owned();
        assert!(text.contains("multiplayer.disconnect.invalid_entity_attacked"));
    };
    refused(alice.wait_for(packet_ids::play::DISCONNECT).await);
    let own_id = bob.entity_id;
    bob.hit(own_id).await;
    refused(bob.wait_for(packet_ids::play::DISCONNECT).await);
}

#[tokio::test]
async fn arme_usee_puis_cassee() {
    let addr = start(&[]).await;
    let mut ring = Ring::new(addr, item("diamond_axe", 1559, &[]), &[]).await;
    let [own, hurt, seen] = ring.strike().await;
    let expected = [
        "coup recu",
        "son entity.player.hurt",
        "son entity.player.attack.strong",
        "evenement 47",
        "particules 14",
    ];
    assert_eq!(blows(&own), expected);
    assert_eq!(lowest(&hurt), Some(11.0));
    let emptied = of(&own, cb::CONTAINER_SET_SLOT);
    assert_eq!(emptied.last().unwrap().body.last(), Some(&0));
    let bare = of(&own, fight::UPDATE_ATTRIBUTES);
    assert_eq!(bare.len(), 1, "vitesse d'attaque rendue");
    assert_eq!(of(&seen, cb::SET_EQUIPMENT).len(), 1);
    ring.rest().await;
    let [own, _, _] = ring.strike().await;
    assert_eq!(blows(&own), expected[..3], "poing nu, sans éclat");
}

#[tokio::test]
async fn aura_de_feu_recul_et_armure() {
    let addr = start(&[]).await;
    let sword = item("iron_sword", 0, &[("fire_aspect", 1), ("knockback", 1)]);
    let mut ring = Ring::new(addr, sword, &iron_suit()).await;
    let [_, hurt, seen] = ring.strike().await;
    let bob = ring.bob.entity_id;
    let far = quantize_velocity([0.0, 0.4, 0.7000000029802322]);
    assert_eq!(motions(&hurt, bob), [far]);
    let flags = of(&seen, cb::SET_ENTITY_DATA);
    let flags: Vec<&[u8]> = flags
        .iter()
        .filter(|frame| frame.leading() == bob)
        .map(|frame| frame.tail())
        .collect();
    assert!(
        flags.iter().any(|tail| tail.starts_with(&[0, 0, 1])),
        "{flags:?}"
    );
    let first = of(&hurt, life::SET_HEALTH)[0];
    let left = f32::from_be_bytes(first.body[..4].try_into().unwrap());
    let share = (15.0f32 - 6.0 / 2.0) / 25.0;
    assert_eq!(left, 20.0 - 6.0 * (1.0 - share));
}

#[tokio::test]
async fn epines_rendues_a_l_attaquant() {
    let addr = start(&[]).await;
    let chest = item("diamond_chestplate", 0, &[("thorns", 7)]);
    let mut ring = Ring::new(addr, item("stick", 0, &[]), &[(CHEST, chest)]).await;
    let (alice, bob) = (ring.alice.entity_id, ring.bob.entity_id);
    let [own, hurt, _] = ring.strike().await;
    let expected = [
        "coup recu",
        "son entity.player.hurt",
        "son entity.player.attack.strong",
        "coup recu",
        "secousse",
        "son enchant.thorns.hit",
    ];
    assert_eq!(blows(&own), expected);
    let back = of(&own, life::DAMAGE_EVENT)[1];
    assert_eq!((back.leading(), back.tail()[0]), (alice, THORNS));
    let left = lowest(&own).unwrap();
    assert!((15.0..=19.0).contains(&left), "{left}");
    let pushed = motions(&own, alice);
    assert_eq!(pushed.len(), 1);
    assert_eq!(pushed, motions(&hurt, alice), "vitesse gardée et montrée");
    assert!(pushed[0][2] < -0.39);
    assert_eq!(of(&hurt, cb::CONTAINER_SET_SLOT).len(), 1, "plastron usé");
    assert_eq!(motions(&hurt, bob).len(), 1);
}

fn using(frames: &[Frame], entity_id: i32) -> Option<u8> {
    let states = of(frames, cb::SET_ENTITY_DATA);
    let mut states = states
        .iter()
        .filter(|frame| frame.leading() == entity_id)
        .filter(|frame| frame.tail()[..2] == [8, 0]);
    states.next_back().map(|frame| frame.tail()[2])
}

#[tokio::test]
async fn epee_arretee_par_le_bouclier() {
    let addr = start(&[]).await;
    let shield = item("shield", 0, &[]);
    let suit = [(OFFHAND, shield)];
    let mut ring = Ring::new(addr, item("diamond_sword", 0, &[]), &suit).await;
    let bob = ring.bob.entity_id;
    ring.bob.look(180.0).await;
    ring.bob.raise(1, 180.0).await;
    let [_, hurt, seen] = ring.settle().await;
    assert_eq!((using(&hurt, bob), using(&seen, bob)), (Some(3), Some(3)));

    let [own, hurt, seen] = ring.strike().await;
    let block = "son item.shield.block";
    let refused = "son entity.player.attack.nodamage";
    let expected = [block, "son entity.player.hurt", refused];
    assert_eq!(blows(&own), expected);
    assert_eq!(blows(&seen), [&expected[..], &["balancement"]].concat());
    assert_eq!(blows(&hurt), [block, refused, "balancement"]);
    assert!(motions(&hurt, bob).is_empty() && motions(&seen, bob).is_empty());
    assert_eq!(of(&hurt, cb::CONTAINER_SET_SLOT).len(), 1, "bouclier usé");
    assert!(of(&own, cb::CONTAINER_SET_SLOT).is_empty(), "épée intacte");
    let sound = of(&own, life::SOUND)[0].body.clone();
    let end = sound.len() - 8;
    let pitch = f32::from_be_bytes(sound[end - 4..end].try_into().unwrap());
    assert!((0.8..1.2).contains(&pitch), "{pitch}");

    ring.bob.look(0.0).await;
    ring.rest().await;
    let [own, _, _] = ring.strike().await;
    assert!(is_struck(&own, bob), "frappé dans le dos");
    ring.bob.act(RELEASE).await;
    let [_, hurt, _] = ring.settle().await;
    assert_eq!(using(&hurt, bob), Some(2), "bouclier baissé");
    ring.bob.look(180.0).await;
    ring.rest().await;
    let [own, _, _] = ring.strike().await;
    assert!(is_struck(&own, bob), "bouclier non levé");
}

#[tokio::test]
async fn hache_desactive_le_bouclier() {
    let addr = start(&[]).await;
    let suit = [(OFFHAND, item("shield", 0, &[]))];
    let mut ring = Ring::new(addr, item("iron_axe", 0, &[]), &suit).await;
    let bob = ring.bob.entity_id;
    ring.bob.look(180.0).await;
    ring.bob.raise(1, 180.0).await;
    ring.settle().await;
    let [_, hurt, seen] = ring.strike().await;
    let expected = [
        "recharge",
        "son item.shield.break",
        "son item.shield.block",
        "son entity.player.attack.nodamage",
        "balancement",
    ];
    assert_eq!(blows(&hurt), expected);
    assert_eq!(using(&seen, bob), Some(2));
    let mut wanted = Vec::new();
    write_string("minecraft:shield", &mut wanted);
    wanted.push(100);
    assert_eq!(of(&hurt, fight::COOLDOWN)[0].body, wanted);
    ring.bob.raise(1, 180.0).await;
    let [_, hurt, _] = ring.settle().await;
    assert_eq!(using(&hurt, bob), None, "levée refusée pendant la recharge");
    let over = ring.bob.wait_for(fight::COOLDOWN).await;
    *wanted.last_mut().unwrap() = 0;
    assert_eq!(over.body, wanted);
    ring.bob.raise(1, 180.0).await;
    let [_, hurt, _] = ring.settle().await;
    assert_eq!(using(&hurt, bob), Some(3));
}

#[tokio::test]
async fn bouclier_casse_en_bloquant() {
    let addr = start(&[]).await;
    let suit = [(OFFHAND, item("shield", 335, &[]))];
    let mut ring = Ring::new(addr, item("diamond_sword", 0, &[]), &suit).await;
    let bob = ring.bob.entity_id;
    ring.bob.look(180.0).await;
    ring.bob.raise(1, 180.0).await;
    ring.settle().await;
    let [own, hurt, _] = ring.strike().await;
    let expected = [
        "evenement 48",
        "coup recu",
        "son entity.player.hurt",
        "son entity.player.attack.nodamage",
    ];
    assert_eq!(blows(&own), expected);
    assert_eq!(lowest(&hurt), None, "aucun dégât");
    assert_eq!(using(&hurt, bob), Some(2));
}

#[tokio::test]
async fn masse_en_chute_et_son_onde() {
    let addr = start(&[]).await;
    let mut ring = Ring::new(addr, item("mace", 0, &[]), &iron_suit()).await;
    let (alice, carol) = (ring.alice.entity_id, ring.carol.entity_id);
    ring.carol.move_to([1.5, FLOOR, 3.0]).await;
    let [x, _, z] = SPAWN;
    ring.alice.step([x, FLOOR + 3.0, z], false).await;
    ring.alice.step([x, FLOOR + 1.0, z], false).await;
    ring.settle().await;
    let [own, hurt, thrown] = ring.strike().await;
    let expected = [
        "coup recu",
        "son entity.player.hurt",
        "son entity.player.attack.crit",
        "animation 1",
        "son item.mace.smash_ground",
        "particules 14",
    ];
    assert_eq!(blows(&own), expected);
    let amount = (6.0 + 2.0 * 4.0) * 1.5;
    let share = (15.0f32 - amount / 2.0) / 25.0;
    assert_eq!(lowest(&hurt), Some(20.0 - amount * (1.0 - share)));
    let rebound = quantize_velocity([0.0, 0.01f32 as f64, 0.0]);
    assert_eq!(motions(&own, alice)[0], rebound);
    let mut dust = 2013i32.to_be_bytes().to_vec();
    let packed = (3i64 << 12) | (-61i64 & 0xFFF);
    dust.extend(packed.to_be_bytes());
    dust.extend(750i32.to_be_bytes());
    dust.push(0);
    for frames in [&own, &hurt, &thrown] {
        let events = of(frames, fight::LEVEL_EVENT);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].body, dust);
    }
    let lift = 0.7f32 as f64;
    let wave = quantize_velocity([2.5 * lift, lift - 0.0784000015258789, 0.0]);
    assert_eq!(motions(&thrown, carol)[0], wave);
    assert!(!is_struck(&thrown, carol), "l'onde ne blesse pas");
    assert_eq!(of(&own, cb::CONTAINER_SET_SLOT).len(), 1, "masse usée");

    ring.alice.move_to(SPAWN).await;
    let own = ring.alice.calm().await;
    assert_eq!(lowest(&own), None, "la chute repart de zéro");
}

impl Ring {
    async fn stab(&mut self) -> [Vec<Frame>; 3] {
        self.alice.act(STAB).await;
        self.settle().await
    }

    async fn ram(&mut self, from: f64, to: f64) -> [Vec<Frame>; 3] {
        let [x, y, _] = SPAWN;
        self.alice.move_to([x, y, from]).await;
        self.alice.send(CLIENT_TICK_END, &[]).await;
        self.settle().await;
        self.alice.act(RELEASE).await;
        self.alice.raise(0, 0.0).await;
        self.alice.move_to([x, y, to]).await;
        let mut own = self.alice.up_to("evenement 2").await;
        self.alice.send(CLIENT_TICK_END, &[]).await;
        let [rest, hurt, seen] = self.settle().await;
        own.extend(rest);
        [own, hurt, seen]
    }
}

const LANCED: [&str; 3] = ["son item.spear.hit", "son item.spear.attack", "balancement"];

#[tokio::test]
async fn estoc_vu_par_les_trois() {
    let addr = start(&[]).await;
    let mut ring = Ring::new(addr, item("iron_spear", 0, &[]), &[]).await;
    let (alice, bob) = (ring.alice.entity_id, ring.bob.entity_id);
    let [own, hurt, seen] = ring.stab().await;
    let struck = ["coup recu", "son entity.player.hurt", "particules 14"];
    assert_eq!(blows(&own), [&struck[..], &LANCED[..1]].concat());
    assert_eq!(blows(&seen), [&struck[..], &LANCED].concat());
    let felt = ["coup recu", "particules 14"];
    assert_eq!(blows(&hurt), [&felt[..], &LANCED].concat());
    assert_eq!(of(&hurt, life::DAMAGE_EVENT)[0].tail()[0], SPEAR);
    assert_eq!(lowest(&hurt), Some(17.0));
    let thrown = quantize_velocity([0.0, 0.36080000519752503, 0.4000000059604645]);
    assert_eq!(motions(&hurt, bob), [thrown]);
    let swing = of(&seen, cb::SWING_ANIMATION)[0];
    assert_eq!((swing.leading(), swing.tail()), (alice, &[0, 2, 19][..]));
    assert_eq!(of(&own, cb::CONTAINER_SET_SLOT).len(), 1, "lance usée");

    ring.rest().await;
    ring.alice.act(STAB).await;
    ring.alice.act(STAB).await;
    let [own, _, seen] = ring.settle().await;
    let blows_of = |frames| of(frames, life::DAMAGE_EVENT).len();
    assert_eq!((blows_of(&own), blows_of(&seen)), (1, 1), "trop tôt");
}

#[tokio::test]
async fn estoc_sur_deux_cibles_puis_un_mur() {
    let addr = start(&[([4, -59, 2], "stone")]).await;
    let lance = item("iron_spear", 0, &[]);
    let mut ring = Ring::new(addr, lance, &[]).await;
    let (bob, carol) = (ring.bob.entity_id, ring.carol.entity_id);
    ring.carol.move_to([0.5, FLOOR, 4.2]).await;
    ring.settle().await;
    let [own, _, _] = ring.stab().await;
    let struck = of(&own, life::DAMAGE_EVENT);
    let struck: Vec<i32> = struck.iter().map(|frame| frame.leading()).collect();
    assert_eq!(struck, [bob, carol], "la plus proche d'abord");
    let heard = blows(&own);
    assert_eq!(heard.last().unwrap(), LANCED[0], "un seul son de touche");
    assert_eq!(of(&own, cb::CONTAINER_SET_SLOT).len(), 1);

    ring.alice.move_to([4.5, FLOOR, 0.5]).await;
    ring.bob.move_to([4.5, FLOOR, 3.5]).await;
    ring.rest().await;
    let [own, hurt, _] = ring.stab().await;
    assert_eq!(blows(&own), Vec::<String>::new(), "le mur protège");
    assert_eq!(blows(&hurt), LANCED[1..]);
}

#[tokio::test]
async fn estoc_sur_une_cible_intouchable() {
    let addr = start(&[]).await;
    let mut ring = Ring::new(addr, item("iron_spear", 0, &[]), &[]).await;
    let bob = ring.bob.entity_id;
    ring.alice.command("gamemode creative Bob").await;
    ring.rest().await;
    let [own, hurt, seen] = ring.stab().await;
    assert_eq!(blows(&own), LANCED[..1]);
    assert_eq!(blows(&hurt), LANCED);
    assert!(motions(&hurt, bob).is_empty());
    let lifted = quantize_velocity([0.0, 0.36080000519752503, 0.4000000059604645]);
    assert_eq!(motions(&seen, bob)[0], lifted, "poussée malgré le refus");
    assert_eq!(of(&own, cb::CONTAINER_SET_SLOT).len(), 1, "usée quand même");

    ring.alice.command("gamemode spectator Bob").await;
    ring.rest().await;
    let [own, hurt, _] = ring.stab().await;
    assert_eq!(blows(&own), Vec::<String>::new());
    assert_eq!(blows(&hurt), LANCED[1..]);
    ring.alice.hold(1).await;
    ring.rest().await;
    let [own, hurt, _] = ring.stab().await;
    assert_eq!((blows(&own), blows(&hurt)), (Vec::new(), Vec::new()));
}

#[tokio::test]
async fn estoc_interdit_par_la_regle() {
    let addr = start_with(&[], false).await;
    let mut ring = Ring::new(addr, item("iron_spear", 0, &[]), &[]).await;
    let [own, hurt, _] = ring.stab().await;
    assert_eq!(blows(&own), Vec::<String>::new());
    assert_eq!(blows(&hurt), LANCED[1..]);
}

#[tokio::test]
async fn charge_selon_la_vitesse() {
    let addr = start(&[]).await;
    let mut ring = Ring::new(addr, item("iron_spear", 0, &[]), &[]).await;
    let (alice, bob) = (ring.alice.entity_id, ring.bob.entity_id);
    ring.bob.send(CLIENT_TICK_END, &[]).await;
    ring.alice.raise(0, 0.0).await;
    let [own, hurt, _] = ring.settle().await;
    assert_eq!(blows(&own), Vec::<String>::new());
    assert_eq!(blows(&hurt), ["son item.spear.use"]);
    assert_eq!(
        (using(&own, alice), using(&hurt, alice)),
        (Some(1), Some(1))
    );

    ring.alice.move_to([0.5, FLOOR, 0.7]).await;
    let [own, _, _] = ring.settle().await;
    assert_eq!(blows(&own), Vec::<String>::new(), "trop lent");

    let [own, hurt, seen] = ring.ram(-0.8, -0.5).await;
    let struck = [
        "coup recu",
        "son entity.player.hurt",
        "particules 14",
        "evenement 2",
    ];
    assert_eq!(blows(&own)[..4], struck);
    let cry = "son item.spear.use";
    assert_eq!(blows(&seen)[..5], [&[cry], &struck[..]].concat());
    let felt = [cry, struck[0], struck[2], struck[3]];
    assert_eq!(blows(&hurt)[..4], felt);
    let first = of(&hurt, life::SET_HEALTH)[0];
    let left = f32::from_be_bytes(first.body[..4].try_into().unwrap());
    assert_eq!(left, 20.0 - (1.0 + 5.0));
    assert!(!of(&own, cb::CONTAINER_SET_SLOT).is_empty(), "lance usée");

    ring.bob.move_to([0.5, FLOOR, 3.3]).await;
    let [own, _, seen] = ring.ram(-0.8, -0.5).await;
    assert_eq!(blows(&own)[0], struck[3]);
    assert!(!is_struck(&own, bob), "la cible fuit : aucun dégât");
    assert!(!motions(&seen, bob).is_empty(), "mais elle est poussée");

    ring.alice.act(RELEASE).await;
    let [_, hurt, _] = ring.settle().await;
    assert_eq!(using(&hurt, alice), Some(0));
    ring.alice.move_to([0.5, FLOOR, 0.0]).await;
    let [own, _, _] = ring.settle().await;
    assert_eq!(blows(&own), Vec::<String>::new(), "lance baissée");
}

fn says(frame: &Frame, words: &[&str]) -> bool {
    let text = String::from_utf8_lossy(&frame.body).into_owned();
    words.iter().all(|word| text.contains(word))
}

#[tokio::test]
async fn mort_par_une_arme_nommee() {
    let addr = start(&[]).await;
    let sword = item("netherite_sword", 0, &[("sharpness", 60)]);
    let mut ring = Ring::new(addr, renamed(sword, "Lame"), &[]).await;
    let [own, hurt, seen] = ring.strike().await;
    let order: Vec<i32> = hurt.iter().map(|frame| frame.id).collect();
    let expected = [
        fight::PLAYER_COMBAT_ENTER,
        life::DAMAGE_EVENT,
        fight::HURT_ANIMATION,
        life::PLAYER_COMBAT_KILL,
        cb::SYSTEM_CHAT,
        life::ENTITY_EVENT,
        fight::PLAYER_COMBAT_END,
        cb::SET_ENTITY_MOTION,
    ];
    let known = order.into_iter().filter(|id| expected.contains(id));
    let first: Vec<i32> = known.take(expected.len()).collect();
    assert_eq!(first, expected);
    let words = ["death.attack.player.item", "Alice", "Bob", "Lame"];
    assert!(says(of(&hurt, life::PLAYER_COMBAT_KILL)[0], &words));
    for frames in [&own, &hurt, &seen] {
        let said = of(frames, cb::SYSTEM_CHAT);
        assert_eq!(said.len(), 1, "un seul message par joueur");
        assert!(says(said[0], &words));
    }
    let alien = [fight::PLAYER_COMBAT_ENTER, fight::PLAYER_COMBAT_END];
    let alien = |frame: &&Frame| alien.contains(&frame.id);
    assert_eq!(own.iter().chain(&seen).filter(alien).count(), 0);
}

#[tokio::test]
async fn mort_creditee_au_dernier_joueur() {
    let addr = start(&[]).await;
    let mut ring = Ring::new(addr, item("stick", 0, &[]), &[]).await;
    ring.alice.hit(ring.bob.entity_id).await;
    ring.bob.wait_for(life::DAMAGE_EVENT).await;
    ring.alice.command("kill Bob").await;
    let screen = ring.bob.wait_for(life::PLAYER_COMBAT_KILL).await;
    let words = ["death.attack.genericKill.player", "Alice", "Bob"];
    assert!(says(&screen, &words), "{screen:?}");
}

#[tokio::test]
async fn chute_apres_un_coup() {
    let addr = start(&[]).await;
    let stick = renamed(item("stick", 0, &[]), "Baton");
    let mut ring = Ring::new(addr, stick, &[]).await;
    ring.alice.hit(ring.bob.entity_id).await;
    ring.bob.wait_for(life::DAMAGE_EVENT).await;
    let [x, _, z] = FRONT;
    ring.bob.step([x, FLOOR + 40.0, z], false).await;
    ring.bob.step([x, FLOOR, z], true).await;
    let screen = ring.bob.wait_for(life::PLAYER_COMBAT_KILL).await;
    let words = ["death.fell.assist.item", "Alice", "Bob", "Baton"];
    assert!(says(&screen, &words), "{screen:?}");
}
