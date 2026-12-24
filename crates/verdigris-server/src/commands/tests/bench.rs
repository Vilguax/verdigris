use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;
use tokio::time::{Duration, timeout};
use verdigris_protocol::nbtfile::{Compound, Tag, decode_network_nbt};
use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::survival::CLIENT_COMMAND_PERFORM_RESPAWN;
use verdigris_protocol::{
    DISGUISED_CHAT, GameMode, PLAY_PONG_RESPONSE, World, decode_compressed_frame, offline_uuid,
    packet_ids, read_var_int,
};

use crate::access::AccessLists;
use crate::commands::desk::OpenDesk;
use crate::commands::{Being, Caller, Order, Queue, Realm};
use crate::core_link::CoreRequest;
use crate::difficulty::Difficulty;
use crate::persistence;
use crate::player::PlayerState;
use crate::playerdata::{PlayerStore, dashed_uuid};
use crate::registry::{Outbound, PlayerRegistry};
use crate::server_config::OPS_FILE;
use crate::simulation::Simulation;
use crate::transport::ClientStream;
use crate::{
    CREATIVE_DROP_THRESHOLD, Framing, PlayerView, Session, TickThrottler, compression, deliver,
    leave, rcon, respawn,
};

const OFFICIAL_SEED: i64 = 1;
const GLOBAL_LIMIT: Duration = Duration::from_secs(20);
const DOOR: (f64, f64, f64) = (0.5, -60.0, 0.5);
const HIGHEST_LEVEL: u8 = 4;

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

pub(super) type Heard = (i32, Vec<u8>);

pub(super) struct Bench {
    root: PathBuf,
    pub(super) registry: Arc<PlayerRegistry>,
    pub(super) realm: Realm,
    puppets: Vec<Puppet>,
    known: Vec<String>,
    core: JoinHandle<()>,
    _desk: OpenDesk,
}

struct Puppet {
    name: String,
    uuid: u128,
    entity_id: i32,
    queue: Queue,
    heard: UnboundedReceiver<Heard>,
    task: JoinHandle<()>,
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.core.abort();
        for puppet in &self.puppets {
            puppet.task.abort();
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn operators(levels: &[(&str, u8)]) -> String {
    let entries = levels.iter().map(|(name, level)| {
        json!({
            "uuid": dashed_uuid(offline_uuid(name)),
            "name": name,
            "level": level,
            "bypassesPlayerLimit": false,
        })
    });
    Value::from(entries.collect::<Vec<Value>>()).to_string()
}

fn spawn_chunks() -> impl Iterator<Item = (i32, i32)> {
    (-1..=1).flat_map(|x| (-1..=1).map(move |z| (x, z)))
}

async fn turn_core(mut requests: UnboundedReceiver<CoreRequest>) {
    let mut simulation = Simulation::new(4);
    while let Some(request) = requests.recv().await {
        match request {
            CoreRequest::SaveChunks(done) => {
                let _ = done.send(true);
            }
            CoreRequest::Simulate(act) => act(&mut simulation),
            CoreRequest::Stop => {}
        }
    }
}

async fn listen(mut stream: TcpStream, heard: UnboundedSender<Heard>) {
    use tokio::io::AsyncReadExt;
    let mut buf = Vec::new();
    while let Ok(1..) = stream.read_buf(&mut buf).await {
        while let Ok(Some((body, used))) = decode_compressed_frame(&buf, compression::threshold()) {
            buf.drain(..used);
            let (id, header) = read_var_int(&body).unwrap().unwrap();
            if heard.send((id, body[header..].to_vec())).is_err() {
                return;
            }
        }
    }
}

impl Bench {
    pub(super) async fn open(levels: &[(&str, u8)]) -> Bench {
        Bench::with(levels, |registry, access| {
            registry.with_access(access.with_white_list(false))
        })
        .await
    }

    pub(super) async fn with(
        levels: &[(&str, u8)],
        prepare: impl FnOnce(PlayerRegistry, AccessLists) -> PlayerRegistry,
    ) -> Bench {
        let seq = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
        let root = format!("verdigris-commandes-{}-{seq}", std::process::id());
        let root = std::env::temp_dir().join(root);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(OPS_FILE), operators(levels)).unwrap();
        let registry = PlayerRegistry::with_permissions("", 30, Vec::new(), 0)
            .with_op_level(HIGHEST_LEVEL)
            .with_gamemode(GameMode::Survival)
            .with_difficulty(Difficulty::Easy)
            .with_player_store(PlayerStore::new(&root));
        let registry = Arc::new(prepare(registry, AccessLists::load(&root)));
        let core = tokio::spawn(turn_core(registry.core.attach()));
        let world = Arc::new(World::flat().unwrap().with_seed(OFFICIAL_SEED));
        let realm = Realm::new(Arc::clone(&registry), world);
        Bench {
            root,
            _desk: registry.desk.open(realm.clone()),
            registry,
            realm,
            puppets: Vec::new(),
            known: Vec::new(),
            core,
        }
    }

    pub(super) fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.root.join(name)).unwrap()
    }

    pub(super) fn write(&self, name: &str, text: &str) {
        std::fs::write(self.root.join(name), text).unwrap();
    }

    pub(super) async fn answers(&self, script: &[(&str, &str)]) {
        for (input, expected) in script {
            assert_eq!(self.ask(input).await, *expected, "{input:?}");
        }
    }

    pub(super) async fn enter(&mut self, name: &str) {
        self.enter_from(name, "127.0.0.1").await;
    }

    pub(super) async fn enter_from(&mut self, name: &str, address: &str) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap()).await;
        let (stream, _) = listener.accept().await.unwrap();
        let (told, heard) = unbounded_channel();
        tokio::spawn(listen(peer.unwrap(), told));
        let (uuid, entity_id) = (offline_uuid(name), crate::registry::allocate_entity_id());
        let (sender, inbox) = unbounded_channel();
        let mut player = PlayerState::with_mode(name, GameMode::Survival);
        let store = self.registry.player_store();
        persistence::open(store, uuid, &mut player).await.unwrap();
        let saved = player.save.as_ref().and_then(|save| save.position);
        player.pos = saved.unwrap_or(DOOR);
        player.survival.vitals.finish_loading();
        let mode = player.mode.game_type();
        self.registry.register(
            uuid,
            entity_id,
            player.pos,
            name.to_owned(),
            mode,
            0,
            sender,
        );
        if !self.known.iter().any(|known| known == name) {
            self.registry.remember(uuid, name);
            self.known.push(name.to_owned());
        }
        self.registry.set_address(uuid, address.parse().unwrap());
        self.registry.activate(uuid);
        self.registry
            .update_sent_chunks(uuid, &spawn_chunks().collect());
        self.puppets.retain(|puppet| puppet.uuid != uuid);
        self.puppets.push(Puppet {
            name: name.to_owned(),
            uuid,
            entity_id,
            queue: Queue::new(),
            heard,
            task: tokio::spawn(live(
                self.realm.clone(),
                (player, uuid, entity_id),
                ClientStream::new(stream),
                inbox,
            )),
        });
    }

    fn puppet(&mut self, name: &str) -> &mut Puppet {
        let mut puppets = self.puppets.iter_mut();
        puppets.find(|puppet| puppet.name == name).unwrap()
    }

    pub(super) fn quit(&mut self, name: &str) {
        let puppet = self.puppet(name);
        puppet.task.abort();
        let (uuid, entity_id) = (puppet.uuid, puppet.entity_id);
        leave(&self.registry, uuid, entity_id);
        self.puppets.retain(|puppet| puppet.uuid != uuid);
    }

    pub(super) async fn revive(&mut self, name: &str) {
        let uuid = self.puppet(name).uuid;
        let being = Being::of_player(self.registry.sheet_of(uuid).unwrap());
        let revived = self.realm.visit(&being, |host| {
            Box::pin(async move {
                let again = CLIENT_COMMAND_PERFORM_RESPAWN;
                let session = &mut *host.session;
                respawn::handle_client_command(host.stream, host.framing, session, again).await;
                session.awaiting_teleport = None;
                session.player.survival.vitals.finish_loading();
            })
        });
        revived.unwrap().answer().await.unwrap();
    }

    pub(super) async fn ask(&self, input: &str) -> String {
        let answer = rcon::execute(&self.registry, true, input);
        timeout(GLOBAL_LIMIT, answer).await.expect(input)
    }

    pub(super) async fn say_as(&mut self, name: &str, input: &str) {
        let puppet = self.puppet(name);
        let caller = Caller::Player {
            uuid: puppet.uuid,
            entity_id: puppet.entity_id,
            seal: None,
            spams: false,
            ticket: puppet.queue.ticket(),
        };
        let input = input.to_owned();
        self.registry.desk.place(Order { caller, input });
        let settled = self.puppet(name).queue.settled();
        timeout(GLOBAL_LIMIT, settled).await.unwrap();
    }

    pub(super) async fn heard(&mut self, name: &str) -> Vec<Value> {
        let received = self.received(name).await;
        let lines = received
            .iter()
            .filter_map(|(id, payload)| told(*id, payload));
        lines.collect()
    }

    pub(super) async fn received(&mut self, name: &str) -> Vec<Heard> {
        let uuid = offline_uuid(name);
        let sheet = self.registry.sheet_of(uuid);
        if let Some(sheet) = sheet {
            let being = Being::of_player(sheet);
            self.realm.visit(&being, |host| {
                Box::pin(async move { host.send(PLAY_PONG_RESPONSE, &[0; 8]).await })
            });
        }
        let puppet = self.puppet(name);
        let mut packets = Vec::new();
        loop {
            let heard = timeout(GLOBAL_LIMIT, puppet.heard.recv()).await.unwrap();
            match heard {
                None => {
                    let ended = timeout(GLOBAL_LIMIT, &mut puppet.task).await;
                    ended.unwrap().unwrap();
                    self.puppets.retain(|puppet| puppet.uuid != uuid);
                    return packets;
                }
                Some((PLAY_PONG_RESPONSE, _)) => return packets,
                Some(packet) => packets.push(packet),
            }
        }
    }

    pub(super) fn settle_items(&self) {
        for (x, z) in spawn_chunks() {
            self.realm.world.chunk(x, z);
        }
        self.registry.items.tick(&self.registry, &self.realm.world);
    }

    pub(super) async fn heard_by_all(&mut self) -> Value {
        let mut all: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        loop {
            let names = self.puppets.iter().map(|puppet| puppet.name.clone());
            let names: Vec<String> = names.collect();
            for name in &names {
                let lines = self.heard(name).await;
                all.entry(name.clone()).or_default().extend(lines);
            }
            if self.puppets.len() == names.len() {
                all.retain(|_, lines| !lines.is_empty());
                return json!(all);
            }
        }
    }
}

async fn live(
    realm: Realm,
    (player, uuid, entity_id): (PlayerState, u128, i32),
    mut stream: ClientStream,
    mut inbox: UnboundedReceiver<Outbound>,
) {
    let mut session = Session {
        view: PlayerView::new(player.pos.into()),
        world: &realm.world,
        player,
        uuid,
        entity_id,
        registry: Arc::clone(&realm.registry),
        next_teleport_id: 2,
        awaiting_teleport: None,
        drop_throttler: TickThrottler::with_threshold(CREATIVE_DROP_THRESHOLD),
        queue: Queue::new(),
        rng: 7,
    };
    let framing = Framing::Compressed(compression::threshold());
    let mut chats = 0;
    while let Some(outbound) = inbox.recv().await {
        if deliver(&mut stream, &framing, &mut session, &mut chats, outbound).await {
            return;
        }
    }
}

fn title_of(told: &Compound) -> Option<String> {
    let name = told.get("text")?.as_text()?;
    let known = told.get("insertion")?.as_text()? == name && told.len() == 4;
    let shown = told.get("hover_event")?.as_compound()?;
    let offered = told.get("click_event")?.as_compound()?;
    let id = Tag::IntArray(crate::creatures::split(offline_uuid(&name)));
    let usual = known
        && shown.get("id")?.as_text()? == "minecraft:player"
        && shown.get("name")?.as_text()? == name
        && *shown.get("uuid")? == id
        && offered.get("command")?.as_text()? == format!("/tell {name} ");
    usual.then(|| format!("<{name}>"))
}

fn shown(tag: &Tag) -> Value {
    match tag.unwrapped() {
        Tag::Text(text) => Value::from(text.to_text().unwrap()),
        Tag::Compound(fields) => {
            if let Some(title) = title_of(fields) {
                return Value::from(title);
            }
            let fields = fields.iter();
            let mut fields: serde_json::Map<String, Value> = fields
                .map(|(name, value)| (name.to_text().unwrap(), shown(value)))
                .collect();
            if fields.len() == 1 && fields.contains_key("text") {
                return fields.remove("text").unwrap();
            }
            Value::Object(fields)
        }
        Tag::IntArray(numbers) => Value::from(numbers.clone()),
        list @ Tag::List(_) => list.as_list().unwrap().iter().map(shown).collect(),
        Tag::Float(_) | Tag::Double(_) => Value::from(tag.unwrapped().as_f64().unwrap()),
        Tag::Long(number) => Value::from(*number),
        number => Value::from(number.as_i32().unwrap()),
    }
}

fn told(id: i32, mut payload: &[u8]) -> Option<Value> {
    let cursor = &mut payload;
    let line = |cursor: &mut &[u8]| shown(&decode_network_nbt(cursor).unwrap());
    match id {
        play_cb::SYSTEM_CHAT => Some(json!(["system_chat", line(cursor)])),
        packet_ids::play::DISCONNECT => Some(json!(["disconnect", line(cursor)])),
        DISGUISED_CHAT => {
            let words = line(cursor);
            let (kind, used) = read_var_int(cursor).unwrap().unwrap();
            *cursor = &cursor[used..];
            let name = line(cursor);
            let target = (cursor[0] == 1).then(|| line(&mut &cursor[1..]));
            Some(json!(["disguised_chat", kind, name, target, words]))
        }
        _ => None,
    }
}
