use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Duration, Instant, timeout, timeout_at};

use verdigris_protocol::combat::packet_ids::clientbound as fight;
use verdigris_protocol::play::packet_ids::{clientbound as cb, serverbound as sb};
use verdigris_protocol::survival::packet_ids::clientbound as life;
use verdigris_protocol::{
    GameMode, ItemComponents, ItemStack, SOUND_EVENT_REGISTRY, World, component_type_id,
    decode_compressed_frame, decode_frame, default_state_of_name, encode_compressed_frame,
    encode_frame, item_id_of_name, network_data, read_var_int, static_registry_name, write_f64,
    write_string, write_u16, write_var_int,
};
use verdigris_server::{
    ChunkStore, KeepAliveConfig, PlayerRegistry, flush_dirty, run_with_registry,
};

const THRESHOLD: usize = 256;
const CLIENT_TICK_END: i32 = 0x0D;
const DEADLINE: Duration = Duration::from_secs(30);
const QUIET: Duration = Duration::from_millis(400);
const FLOOR: f64 = -60.0;
const SPAWN: [f64; 3] = [0.5, FLOOR, 0.5];
const FEET: i16 = 8;
const LEGS: i16 = 7;
const CHEST: i16 = 6;
const HEAD: i16 = 5;
const HOTBAR: i16 = 36;

static WORLDS: AtomicU32 = AtomicU32::new(0);

async fn start(blocks: &[([i32; 3], &str)]) -> SocketAddr {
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
        .with_gamemode(GameMode::Survival);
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
    entity_id: i32,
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
            entity_id: 0,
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
        client.wait_for(fight::UPDATE_ATTRIBUTES).await;
        client.move_to(at).await;
        client
    }

    async fn send(&mut self, id: i32, body: &[u8]) {
        let mut packet = var_int(id);
        packet.extend_from_slice(body);
        let frame = encode_compressed_frame(&packet, THRESHOLD);
        self.stream.write_all(&frame).await.unwrap();
    }

    async fn next(&mut self) -> Frame {
        timeout(DEADLINE, self.frames.recv())
            .await
            .expect("trame attendue")
            .expect("connexion ouverte")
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

    async fn calm(&mut self) -> Vec<Frame> {
        let deadline = Instant::now() + DEADLINE;
        let mut frames = Vec::new();
        let mut quiet = Instant::now() + QUIET;
        while Instant::now() < deadline {
            match timeout_at(quiet, self.frames.recv()).await {
                Err(_) => return frames,
                Ok(None) => panic!("connexion fermée"),
                Ok(Some(frame)) if frame.is_background() => {}
                Ok(Some(frame)) => {
                    frames.push(frame);
                    quiet = Instant::now() + QUIET;
                }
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
        let mut body = Vec::new();
        for value in pos {
            write_f64(value, &mut body);
        }
        body.push(1);
        self.send(sb::MOVE_PLAYER_POS, &body).await;
        self.send(CLIENT_TICK_END, &[]).await;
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
