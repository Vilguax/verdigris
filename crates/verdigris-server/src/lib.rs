mod access;
mod accounts;
mod admin;
mod arrows;
mod assault;
mod attributes;
mod bow;
mod brandish;
mod buckets;
#[cfg(test)]
mod carrier_tests;
mod chest_loot;
mod chunk_flow;
mod chunk_view;
#[cfg(test)]
mod combat_cases;
mod compression;
mod condition;
mod console;
mod container_menu;
mod craft_menu;
mod creatures;
mod current;
mod dates;
mod death;
mod decoration;
mod dice;
mod difficulty;
mod digging;
mod eating;
mod enchant_effects;
mod enchants;
mod english;
mod experience;
mod fall;
mod feud;
mod fighter;
mod furnaces;
mod gate;
mod generator;
mod give;
mod guard;
mod ignition;
mod interaction;
mod item_entity;
mod item_hazards;
mod item_physics;
mod item_slot;
mod knockback;
mod level;
mod listfile;
mod login;
mod login_control;
mod loot;
mod loot_creature;
mod loot_items;
mod lot;
mod melee;
mod menu;
mod mining;
mod mining_gear;
mod motion;
mod orb_entity;
mod orb_physics;
mod passage;
mod persistence;
mod place_recipe;
mod placement;
mod player;
mod playerdata;
mod portal;
mod presence;
mod properties;
mod quiver;
mod ray;
mod raycast;
mod rcon;
mod recipe_book;
mod registry;
mod respawn;
mod saving;
mod sequences;
mod server_config;
mod simulation;
mod smash;
mod sounds;
mod spear;
mod storage;
mod strike;
mod surroundings;
mod survival;
mod target;
mod teleport;
mod tending;
mod tick_clock;
mod time;
mod tool_wear;
mod touch;
mod transport;
mod vitals;
mod volley;
mod wear;
mod weather;

use std::collections::HashSet;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub use access::{AccessLists, BANNED_IPS_FILE, BANNED_PLAYERS_FILE, USERCACHE_FILE};
use admin::CoreRequest;
pub use chest_loot::{ChestLoot, chest_loot};
use chunk_flow::{ChunkFlow, News};
use chunk_view::follow_player;
pub use dice::{Dice, Luck};
pub use difficulty::{Difficulty, DifficultyState};
pub use enchants::{Enchant, Enchants};
use gate::Place;
pub use generator::{
    DEFAULT_SEED, GENERATOR_ENV, GENERATOR_FLAT, GENERATOR_NOISE, GenMetrics, GeneratorKind,
    GeneratorSetup, NoiseGenerator, SEED_ENV, parse_generator_kind, parse_seed,
    read_generator_kind, read_seed,
};
pub use level::{LEVEL_FILE, LevelConfig, LevelError, ensure as ensure_level, level_path};
use login::{Identity, LoginPolicy, LoginProgress};
pub use loot::{BlockLoot, LootError, block_drops, block_loot};
pub use menu::{ClickOutcome, CloseOutcome};
pub use mining::{Stance, destroy_progress, has_correct_tool, mining_speed};
pub use player::{GAMEMODE_ENV, PlayerState, read_gamemode, resolve_gamemode};
pub use playerdata::{
    FileState, LoadedPlayer, PlayerDataError, PlayerStore, SavedPlayer, dashed_uuid, read_player,
    restore_player, write_player,
};
pub use registry::PlayerRegistry;
use registry::{
    Arrival, ControlMsg, Departure, EntitySpawn, GamemodeDecision, ObserverActions, Outbound,
    OutboundSender, PlayerHandle, allocate_entity_id,
};
pub use server_config::{OPS_FILE, PROPERTIES_FILE, Secret, ServerConfig, WHITELIST_FILE};
use simulation::Simulation;
pub use storage::{
    CHUNKS_SUBDIR, ChunkStore, DEFAULT_WORLD_DIR, DiskLoader, LoadOutcome, REJECTED_SUFFIX,
    WORLD_ENV, world_dir,
};
pub use surroundings::Posture;
use tick_clock::TickClock;
use transport::ClientStream as TcpStream;
pub use vitals::{Attacker, DamageSource};
pub use wear::{Worn, wear};

use tokio::net::TcpListener;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::task::{JoinError, JoinHandle};
use tokio::time::{Duration, Instant, MissedTickBehavior, interval, timeout_at};
use tracing::{Instrument, debug, error, info, info_span, warn};
use tracing_subscriber::EnvFilter;

use verdigris_protocol::combat::packet_ids::clientbound as combat_ids;
use verdigris_protocol::combat::update_attributes_payload;
use verdigris_protocol::component_json::login_refusal_payload;
use verdigris_protocol::level_packets::{EXPLODE_ID, explode_payload};
use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::recipe_display::update_recipes_payload;
use verdigris_protocol::survival::packet_ids::clientbound as survival_ids;
use verdigris_protocol::survival::{RELEASE_USE_ITEM, SpawnInfo, change_difficulty_payload};
use verdigris_protocol::{
    Arg, CHAT_TYPE_CHAT_HOLDER, CHAT_TYPE_MSG_INCOMING_HOLDER, CHAT_TYPE_MSG_OUTGOING_HOLDER,
    CHAT_TYPE_SAY_HOLDER, Chat, Component, EncodeError, FlatGenerator, GAME_EVENT_WAIT_FOR_CHUNKS,
    GameMode, HumanoidArm, Intent, ItemStack, ListedPlayer, MAIN_HAND_LEFT,
    MAX_SUGGESTION_LEN_DEFAULT, MAX_SUGGESTION_LEN_OP, MAX_SUGGESTIONS, MovePlayerPos,
    MovePlayerPosRot, MovePlayerRot, MovePlayerStatus, PLAYER_ENTITY_TYPE, PROTOCOL_VERSION,
    SET_COMPRESSION_ID, Serverbound, State, StatusInfo, TickThrottler, World, add_entity_payload,
    argument_error_component, block_changed_ack_payload, block_update_payload,
    build_compressed_packet, build_packet, bundle_delimiter_payload, chunk_coord, client_has_core,
    command_visible, commands_payload, config_disconnect_payload, container_set_slot_payload,
    decode_client_information, decode_compressed_frame, decode_frame, decode_known_packs,
    decode_serverbound, entity_event_permission_payload, game_event_payload, keep_alive_payload,
    known_packs_payload, login_disconnect_payload, login_payload, login_success_payload,
    max_stack_size, network_data, normalize_chat, packet_ids, parse_gamemode,
    player_abilities_payload, player_chat_tail, player_info_remove_payload,
    player_info_update_gamemode_payload, player_info_update_init_payload,
    player_info_update_latency_payload, player_position_payload, pong_payload, random_session_id,
    read_var_int, registry_data_payload, remove_entities_payload, server_known_pack,
    set_compression_payload, set_equipment_payload, set_held_slot_payload, set_time_full,
    set_time_payload, status_json, status_response_payload, suggest_completions,
    swing_animation_payload, system_chat_payload, tab_list_payload, take_item_entity_payload,
    unknown_command_components, update_tags_payload, validate_chat_content, validate_name,
    write_command_suggestions, write_nbt, write_var_int,
};
use verdigris_protocol::{
    BlockPos, ClickType, ContainerClick, GAME_VERSION, WORLD_MAX_Y, WORLD_MIN_Y,
    container_set_content_payload, is_air, is_fluid, set_cursor_item_payload,
    set_player_inventory_payload,
};

pub const DEFAULT_BIND: &str = "0.0.0.0:25565";
pub const DEFAULT_MOTD: &str = "Verdigris";
pub const DEFAULT_MAX_PLAYERS: i32 = 20;

pub const REASON_VERSION_INCOMPATIBLE: &str =
    "Version incompatible: ce serveur attend Minecraft 26.3 (protocole 777)";
pub const REASON_TRANSFER_UNSUPPORTED: &str = "Transfert non supporté";
pub const REASON_LOGIN_INVALID_NAME: &str = "login nom invalide";
pub const REASON_LOGIN_UNEXPECTED_PACKET: &str = "login paquet inattendu";
pub const REASON_CONFIG_UNEXPECTED: &str = "paquet de configuration inattendu";
pub const REASON_CONFIG_NOT_VANILLA: &str = "un client vanilla 26.3 est requis";
pub const REASON_CONFIG_TIMEOUT: &str = "délai de configuration dépassé";
const LOGIN_SUCCESS_ID: i32 = 0x02;

const PLAY_TELEPORT_ID: i32 = 1;
const PLAY_SPAWN_XZ: f64 = 0.5;
const PLAY_SPAWN_FALLBACK: [f64; 3] = [PLAY_SPAWN_XZ, 0.0, PLAY_SPAWN_XZ];

fn chunk_gen_permits() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().saturating_sub(1))
        .unwrap_or(1)
        .max(1)
}
pub const REASON_PROTOCOL_ERROR_PREFIX: &str = "Paquet invalide: ";
pub const REASON_CONNECTION_LOST: &str = "Connexion interrompue";
pub const REASON_INVALID_SEQUENCE: &str = "séquence d'interaction négative";
pub const REASON_READ_TIMEOUT: &str = "Délai de lecture dépassé";
pub const REASON_KEEP_ALIVE_TIMEOUT: &str = "keep alive délai dépassé";
pub const DISCONNECT_ILLEGAL_CHARACTERS: &str = "multiplayer.disconnect.illegal_characters";
pub const DISCONNECT_SPAM: &str = "disconnect.spam";

pub const CHAT_SPAM_THRESHOLD_ENV: &str = "VERDIGRIS_CHAT_SPAM_THRESHOLD";
pub const COMMAND_SPAM_THRESHOLD_ENV: &str = "VERDIGRIS_COMMAND_SPAM_THRESHOLD";
pub const DEFAULT_SPAM_SECONDS: u32 = 10;
const COMMAND_PERMISSION_EXEMPT: u8 = 2;
const CREATIVE_DROP_THRESHOLD: u32 = 1480;

pub fn resolve_spam_threshold(value: Option<&str>) -> u32 {
    let seconds = match value {
        Some(raw) => match raw.trim().parse::<u32>() {
            Ok(seconds) => seconds,
            Err(_) => {
                warn!(value = raw, "seuil anti-spam invalide, repli sur 10s");
                DEFAULT_SPAM_SECONDS
            }
        },
        None => DEFAULT_SPAM_SECONDS,
    };
    seconds.saturating_mul(TickThrottler::TICKS_PER_SECOND)
}

fn read_spam_threshold(env_name: &str) -> u32 {
    resolve_spam_threshold(std::env::var(env_name).ok().as_deref())
}

const READ_TIMEOUT: Duration = Duration::from_secs(30);
const CONFIG_ACK_TIMEOUT: Duration = Duration::from_secs(30);
const FLUSH_INTERVAL: Duration = Duration::from_secs(30);
const LATENCY_BROADCAST_INTERVAL: Duration = Duration::from_secs(30);
const GEN_METRICS_INTERVAL: Duration = Duration::from_secs(30);
const READ_CHUNK: usize = 4096;
const ABILITY_FLYING: u8 = 0x02;
const DISCONNECT_INVALID_PLAYER_DATA: &str = "multiplayer.disconnect.invalid_player_data";
const QUIET_TARGETS: [&str; 3] = ["ureq", "ureq_proto", "rustls"];
const CLOSE_BUDGET: Duration = Duration::from_secs(1);
const DRAIN_LIMIT: usize = 64 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct KeepAliveConfig {
    pub interval: Duration,
    pub timeout: Duration,
    pub check_period: Duration,
}

impl Default for KeepAliveConfig {
    fn default() -> Self {
        KeepAliveConfig {
            interval: Duration::from_secs(3600),
            timeout: Duration::from_secs(7200),
            check_period: Duration::from_secs(1),
        }
    }
}

pub const PRODUCTION_KEEP_ALIVE: KeepAliveConfig = KeepAliveConfig {
    interval: Duration::from_secs(10),
    timeout: Duration::from_secs(15),
    check_period: Duration::from_secs(1),
};

struct Pending {
    id: i64,
    sent_at: Instant,
}

struct KeepAliveState {
    pending: Option<Pending>,
    last_sent: Instant,
    next_id: i64,
}

impl KeepAliveState {
    fn new(now: Instant) -> Self {
        KeepAliveState {
            pending: None,
            last_sent: now,
            next_id: 1,
        }
    }

    fn take_id(&mut self) -> i64 {
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).unwrap_or(1);
        id
    }
}

enum KeepAliveAction {
    None,
    Send(i64),
    Timeout,
}

fn evaluate_keep_alive(
    state: &mut KeepAliveState,
    config: &KeepAliveConfig,
    now: Instant,
) -> KeepAliveAction {
    if let Some(pending) = &state.pending {
        if now.duration_since(pending.sent_at) >= config.timeout {
            return KeepAliveAction::Timeout;
        }
        return KeepAliveAction::None;
    }
    if now.duration_since(state.last_sent) >= config.interval {
        let id = state.take_id();
        state.pending = Some(Pending { id, sent_at: now });
        state.last_sent = now;
        return KeepAliveAction::Send(id);
    }
    KeepAliveAction::None
}

fn ack_keep_alive(state: &mut KeepAliveState, id: i64, now: Instant) -> Option<Duration> {
    match &state.pending {
        Some(pending) if pending.id == id => {
            let elapsed = now.duration_since(pending.sent_at);
            debug!(
                id,
                response_ms = elapsed.as_millis() as u64,
                "keep alive confirmé"
            );
            state.pending = None;
            Some(elapsed)
        }
        _ => {
            warn!(id, "keep alive inattendu ignoré");
            None
        }
    }
}

fn latency_ms_from(elapsed: Duration) -> i32 {
    elapsed.as_millis().min(i32::MAX as u128) as i32
}

fn frame_arc(id: i32, payload: &[u8]) -> Option<Arc<[u8]>> {
    match build_compressed_packet(id, payload, compression::threshold()) {
        Ok(frame) => Some(Arc::from(frame.into_boxed_slice())),
        Err(err) => {
            warn!("diffusion impossible: {err}");
            None
        }
    }
}

fn push_frame(senders: &[OutboundSender], frame: &Arc<[u8]>) {
    for sender in senders {
        let _ = sender.send(Outbound::Frame(Arc::clone(frame)));
    }
}

pub fn player_joined_message(name: &str) -> Component {
    Component::translate("multiplayer.player.joined")
        .color("yellow")
        .with(Arg::Str(name.to_owned()))
}

pub fn player_left_message(name: &str) -> Component {
    Component::translate("multiplayer.player.left")
        .color("yellow")
        .with(Arg::Str(name.to_owned()))
}

fn system_chat_frame(component: &Component) -> Option<Arc<[u8]>> {
    frame_arc(play_cb::SYSTEM_CHAT, &system_chat_payload(component, false))
}

fn spawn_bundle(spawn: &EntitySpawn) -> Arc<[u8]> {
    let mut frames = Vec::with_capacity(4);
    if let Some(frame) = frame_arc(play_cb::BUNDLE_DELIMITER, &bundle_delimiter_payload()) {
        frames.push(frame);
    }
    let add_entity = add_entity_payload(
        spawn.entity_id,
        spawn.uuid,
        PLAYER_ENTITY_TYPE,
        spawn.x,
        spawn.y,
        spawn.z,
        spawn.pitch_byte,
        spawn.yaw_byte,
        spawn.yaw_byte,
        0,
    );
    if let Some(frame) = frame_arc(play_cb::ADD_ENTITY, &add_entity) {
        frames.push(frame);
    }
    if let Some(frame) = frame_arc(play_cb::SET_ENTITY_DATA, &spawn.meta_payload) {
        frames.push(frame);
    }
    if !spawn.attributes.is_empty()
        && let Some(frame) = frame_arc(
            combat_ids::UPDATE_ATTRIBUTES,
            &update_attributes_payload(spawn.entity_id, &spawn.attributes),
        )
    {
        frames.push(frame);
    }
    let held: Vec<(i8, ItemStack)> = [(0, &spawn.mainhand), (1, &spawn.offhand)]
        .into_iter()
        .chain((2..).zip(&spawn.armor))
        .filter(|(_, item)| matches!(item, ItemStack::Item { count, .. } if *count > 0))
        .map(|(hand, item)| (hand, item.clone()))
        .collect();
    if !held.is_empty()
        && let Some(frame) = frame_arc(
            play_cb::SET_EQUIPMENT,
            &set_equipment_payload(spawn.entity_id, &held),
        )
    {
        frames.push(frame);
    }
    if let Some(frame) = frame_arc(play_cb::BUNDLE_DELIMITER, &bundle_delimiter_payload()) {
        frames.push(frame);
    }
    frames.concat().into()
}

fn gamemode_list_frame(uuid: u128, mode: i32) -> Option<Arc<[u8]>> {
    frame_arc(
        play_cb::PLAYER_INFO_UPDATE,
        &player_info_update_gamemode_payload(uuid, mode),
    )
}

fn emit_observer_actions(actions: &[ObserverActions]) {
    for actions in actions {
        if !actions.removed.is_empty()
            && let Some(frame) = frame_arc(
                play_cb::REMOVE_ENTITIES,
                &remove_entities_payload(&actions.removed),
            )
        {
            let _ = actions.sender.send(Outbound::Frame(frame));
        }
        for spawn in &actions.entered {
            let _ = actions.sender.send(Outbound::Frame(spawn_bundle(spawn)));
        }
    }
}

pub fn broadcast_gamemode_change(
    registry: &Arc<PlayerRegistry>,
    uuid: u128,
    mode: i32,
    exclude: u128,
) {
    let Some(frame) = gamemode_list_frame(uuid, mode) else {
        return;
    };
    for handle in registry.players() {
        if handle.uuid == exclude {
            continue;
        }
        let _ = handle.sender.send(Outbound::Frame(Arc::clone(&frame)));
    }
}

pub fn apply_gamemode_change(registry: &Arc<PlayerRegistry>, uuid: u128, mode: i32) {
    let GamemodeDecision::Changed { mode, actions, .. } = registry.change_gamemode(uuid, mode)
    else {
        return;
    };
    if let Some(frame) = gamemode_list_frame(uuid, mode) {
        for handle in registry.players() {
            let _ = handle.sender.send(Outbound::Frame(Arc::clone(&frame)));
        }
    }
    emit_observer_actions(&actions);
}

pub fn broadcast_permission_change(registry: &Arc<PlayerRegistry>, uuid: u128, level: u8) {
    let Some((entity_id, sender)) = registry.set_permission(uuid, level) else {
        return;
    };
    let _ = sender.send(Outbound::Control(ControlMsg::SetPermission { level }));
    if let Some(frame) = frame_arc(play_cb::COMMANDS, &commands_payload(level)) {
        let _ = sender.send(Outbound::Frame(frame));
    }
    if let Some(frame) = frame_arc(
        play_cb::ENTITY_EVENT,
        &entity_event_permission_payload(entity_id, level),
    ) {
        let _ = sender.send(Outbound::Frame(frame));
    }
}

fn run_entity_tick(registry: &Arc<PlayerRegistry>, threshold: usize) {
    let output = registry.tick(threshold);
    for actions in &output.actions {
        if !actions.removed.is_empty()
            && let Some(frame) = frame_arc(
                play_cb::REMOVE_ENTITIES,
                &remove_entities_payload(&actions.removed),
            )
        {
            let _ = actions.sender.send(Outbound::Frame(frame));
        }
        for spawn in &actions.entered {
            let _ = actions.sender.send(Outbound::Frame(spawn_bundle(spawn)));
        }
        for frame in &actions.moved {
            let _ = actions.sender.send(Outbound::Frame(Arc::clone(frame)));
        }
    }
    for update in &output.meta {
        if let Some(frame) = frame_arc(play_cb::SET_ENTITY_DATA, &update.payload) {
            push_frame(&update.targets, &frame);
        }
    }
}

fn run_time_tick(registry: &Arc<PlayerRegistry>) {
    let (game_time, broadcast) = registry.tick_time();
    if !broadcast {
        return;
    }
    let senders = registry.chat_targets();
    if senders.is_empty() {
        return;
    }
    if let Some(frame) = frame_arc(play_cb::SET_TIME, &set_time_payload(game_time, &[])) {
        push_frame(&senders, &frame);
    }
}

fn broadcast_to_all(registry: &PlayerRegistry, id: i32, payload: &[u8]) {
    let Some(frame) = frame_arc(id, payload) else {
        return;
    };
    for sender in registry.chat_targets() {
        let _ = sender.send(Outbound::Frame(Arc::clone(&frame)));
    }
}

fn broadcast_latency(registry: &Arc<PlayerRegistry>) {
    let (all_entries, senders) = registry.latency_broadcast();
    let entries: Vec<(u128, i32)> = all_entries
        .into_iter()
        .filter(|&(_, latency_ms)| latency_ms > 0)
        .collect();
    if entries.is_empty() || senders.is_empty() {
        return;
    }
    if let Some(frame) = frame_arc(
        play_cb::PLAYER_INFO_UPDATE,
        &player_info_update_latency_payload(&entries),
    ) {
        push_frame(&senders, &frame);
    }
    debug!(joueurs = senders.len(), "latence diffusée");
}

struct PlayGuard {
    registry: Arc<PlayerRegistry>,
    uuid: u128,
    entity_id: i32,
}

impl Drop for PlayGuard {
    fn drop(&mut self) {
        if let Some(departure) = self.registry.depart_entity(self.uuid, self.entity_id) {
            announce_departure(&self.registry, self.uuid, &departure);
        }
    }
}

fn announce_departure(registry: &PlayerRegistry, uuid: u128, departure: &Departure) {
    if !departure.observers.is_empty()
        && let Some(frame) = frame_arc(
            play_cb::REMOVE_ENTITIES,
            &remove_entities_payload(&[departure.entity_id]),
        )
    {
        push_frame(&departure.observers, &frame);
    }
    if let Some(pos) = departure.digging
        && let Some(frame) = digging::erased_frame(departure.entity_id, pos)
    {
        push_frame(&departure.witnesses, &frame);
    }
    if departure.remaining.is_empty() {
        return;
    }
    let remove_frame = frame_arc(
        play_cb::PLAYER_INFO_REMOVE,
        &player_info_remove_payload(&[uuid]),
    );
    let (header, footer) = registry.tab_strings();
    let tab_frame = frame_arc(play_cb::TAB_LIST, &tab_list_payload(&header, &footer));
    if let Some(frame) = &remove_frame {
        push_frame(&departure.remaining, frame);
    }
    if let Some(frame) = &tab_frame {
        push_frame(&departure.remaining, frame);
    }
    if let Some(frame) = system_chat_frame(&player_left_message(&departure.name)) {
        push_frame(&departure.remaining, &frame);
    }
}

enum Next {
    Continue,
    EnterConfiguration,
    Refuse(Box<Component>),
    Close(&'static str),
    Terminate(String),
}

enum ReadOutcome {
    Packet(Vec<u8>),
    Eof,
    Protocol(String),
    Timeout,
}

#[derive(Clone, Copy)]
enum Framing {
    Uncompressed,
    Compressed(usize),
}

enum WriteError {
    Encode(EncodeError),
    Io(std::io::Error),
}

impl core::fmt::Display for WriteError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            WriteError::Encode(err) => write!(f, "encode: {err}"),
            WriteError::Io(err) => write!(f, "io: {err}"),
        }
    }
}

pub fn build_env_filter(value: Option<&str>) -> EnvFilter {
    match value {
        Some(raw) if !raw.trim().is_empty() => {
            EnvFilter::try_new(raw).unwrap_or_else(|_| EnvFilter::new("info"))
        }
        _ => EnvFilter::new("info"),
    }
}

pub fn log_filter(value: Option<&str>) -> EnvFilter {
    QUIET_TARGETS
        .iter()
        .filter_map(|target| format!("{target}=warn").parse().ok())
        .fold(build_env_filter(value), EnvFilter::add_directive)
}

pub fn init_logging() {
    let filter = log_filter(std::env::var("VERDIGRIS_LOG").ok().as_deref());
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

fn peek_id(body: &[u8]) -> i32 {
    match read_var_int(body) {
        Ok(Some((id, _))) => id,
        _ => -1,
    }
}

fn trace_packet(message: &'static str, state: State, id: i32, size: usize) {
    debug!(state = ?state, id = %format!("{id:#x}"), size, "{message}");
}

fn set_state(state: &mut State, next: State) {
    *state = next;
    info!(status = ?next, "transition d'état");
}

pub async fn serve(bind: Option<&str>) -> std::io::Result<()> {
    let config = ServerConfig::load(Path::new(""))?;
    let address = bind.map_or_else(|| config.bind_address(), str::to_owned);
    let listener = TcpListener::bind(&address).await?;
    info!("Verdigris, Minecraft {GAME_VERSION} (protocole {PROTOCOL_VERSION}) sur {address}");
    run_configured(listener, PRODUCTION_KEEP_ALIVE, config, async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
}

pub async fn run_configured<F>(
    listener: TcpListener,
    keep_alive: KeepAliveConfig,
    config: ServerConfig,
    shutdown: F,
) -> std::io::Result<()>
where
    F: Future<Output = ()>,
{
    let store = Arc::new(ChunkStore::new(config.world_dir.clone()));
    let (kind, seed) = (config.generator, config.seed);
    compression::configure(config.network_compression_threshold);
    let access = AccessLists::load(&config.root)
        .with_white_list(config.white_list)
        .with_enforcement(config.enforce_whitelist)
        .with_verified_accounts(config.online_mode);
    server_config::announce_whitelist(&config, access.listed_count(), access.op_count());

    let requested = LevelConfig {
        generator: kind.as_str().to_owned(),
        seed,
        game_version: GAME_VERSION.to_owned(),
    };
    ensure_level(store.base(), &requested).map_err(std::io::Error::other)?;
    let locked = level::read_lock(store.base()).map_err(std::io::Error::other)?;

    let setup = GeneratorSetup::build(kind, seed).map_err(std::io::Error::other)?;
    let metrics = setup.metrics();
    let generator = setup.into_generator().map_err(std::io::Error::other)?;
    let loader = DiskLoader::new(Arc::clone(&store));
    let world = Arc::new(
        World::with_loader(generator, Box::new(loader))
            .with_generation_limit(chunk_gen_permits())
            .with_loot(chest_loot().map_err(std::io::Error::other)?)
            .with_seed(seed),
    );
    info!(
        monde = %store.base().display(),
        generateur = kind.as_str(),
        seed,
        "monde partagé prêt"
    );

    let player_store = PlayerStore::new(&config.world_dir);
    if config.online_mode {
        login::warn_left_behind(&player_store);
    }
    let rcon = rcon::bind(&config).await;
    let players = PlayerRegistry::new(&config.motd, config.max_players)
        .with_gamemode(config.gamemode)
        .with_difficulty(config.difficulty)
        .with_level_dir(store.base(), locked)
        .with_op_level(config.op_permission_level)
        .with_distances(config.view_distance, config.simulation_distance)
        .with_natural_spawning()
        .with_access(access)
        .with_player_store(player_store)
        .with_login(LoginPolicy::from_config(&config)?);
    let players = Arc::new(players);
    let rcon = rcon.map(|rcon| rcon.serve(Arc::clone(&players)));
    let served = run_core(
        listener, keep_alive, world, store, players, metrics, shutdown,
    )
    .await;
    if let Some(rcon) = rcon {
        rcon.close().await;
    }
    served
}

pub async fn run(listener: TcpListener) -> std::io::Result<()> {
    run_with_config(listener, KeepAliveConfig::default()).await
}

pub async fn run_with_config(
    listener: TcpListener,
    keep_alive: KeepAliveConfig,
) -> std::io::Result<()> {
    run_with_shutdown(listener, keep_alive, async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
}

pub async fn run_with_shutdown<F>(
    listener: TcpListener,
    keep_alive: KeepAliveConfig,
    shutdown: F,
) -> std::io::Result<()>
where
    F: Future<Output = ()>,
{
    run_with_store(
        listener,
        keep_alive,
        Arc::new(ChunkStore::from_env()),
        shutdown,
    )
    .await
}

pub async fn run_with_store<F>(
    listener: TcpListener,
    keep_alive: KeepAliveConfig,
    store: Arc<ChunkStore>,
    shutdown: F,
) -> std::io::Result<()>
where
    F: Future<Output = ()>,
{
    let players = Arc::new(PlayerRegistry::new(DEFAULT_MOTD, DEFAULT_MAX_PLAYERS));
    run_with_registry(listener, keep_alive, store, players, shutdown).await
}

pub async fn run_with_registry<F>(
    listener: TcpListener,
    keep_alive: KeepAliveConfig,
    store: Arc<ChunkStore>,
    players: Arc<PlayerRegistry>,
    shutdown: F,
) -> std::io::Result<()>
where
    F: Future<Output = ()>,
{
    let generator = FlatGenerator::new().map_err(std::io::Error::other)?;
    let loader = DiskLoader::new(Arc::clone(&store));
    let world = Arc::new(
        World::with_loader(Box::new(generator), Box::new(loader))
            .with_generation_limit(chunk_gen_permits())
            .with_loot(chest_loot().map_err(std::io::Error::other)?),
    );
    info!(monde = %store.base().display(), "monde plat partagé prêt");
    run_core(listener, keep_alive, world, store, players, None, shutdown).await
}

pub fn flush_dirty(world: &World, store: &ChunkStore) -> usize {
    saving::write_out(world, store, None, creatures::Muster::of_blocks(world)).0
}

async fn run_core<F>(
    listener: TcpListener,
    keep_alive: KeepAliveConfig,
    world: Arc<World>,
    store: Arc<ChunkStore>,
    players: Arc<PlayerRegistry>,
    gen_metrics: Option<Arc<GenMetrics>>,
    shutdown: F,
) -> std::io::Result<()>
where
    F: Future<Output = ()>,
{
    block_loot().map_err(std::io::Error::other)?;
    loot_creature::creature_loot().map_err(std::io::Error::other)?;
    store.finish_lot()?;
    players.sequences.open(store.base(), world.seed())?;
    let mut saver = saving::Saver::new(&world, &store, &players);
    info!(
        recettes = verdigris_protocol::recipe_book().recipes().len(),
        "recettes chargées"
    );
    let counter = AtomicU64::new(0);
    let mut ticker = interval(FLUSH_INTERVAL);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    ticker.tick().await;
    let mut latency_ticker = interval(LATENCY_BROADCAST_INTERVAL);
    latency_ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    latency_ticker.tick().await;
    let mut gen_ticker = interval(GEN_METRICS_INTERVAL);
    gen_ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    gen_ticker.tick().await;
    let mut entity_ticker = TickClock::start();
    entity_ticker.tick().await;
    let mut simulation = Simulation::new(players.distances().simulation);
    tokio::pin!(shutdown);
    let mut requests = players.core.attach();

    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, peer)) => {
                    let Some(place) = players.login.gate.enter(peer.ip()) else {
                        continue;
                    };
                    if let Err(error) = stream.set_nodelay(true) {
                        warn!(%peer, %error, "TCP_NODELAY non applique");
                    }
                    let conn_id = counter.fetch_add(1, Ordering::Relaxed);
                    let span = info_span!("conn", conn_id, peer = %peer);
                    let world = Arc::clone(&world);
                    let players = Arc::clone(&players);
                    let stream = TcpStream::new(stream);
                    tokio::spawn(
                        async move {
                            handle_connection(stream, place, keep_alive, world, players).await;
                        }
                        .instrument(span),
                    );
                }
                Err(err) => {
                    error!("accept error: {err}");
                }
            },
            _ = ticker.tick() => {
                if players.core.autosave() {
                    saver.start();
                }
                tokio::spawn(persistence::request_saves(&players).finish());
            }
            _ = latency_ticker.tick() => {
                broadcast_latency(&players);
            }
            _ = gen_ticker.tick() => {
                log_gen_metrics(gen_metrics.as_deref());
            }
            _ = entity_ticker.tick() => {
                run_time_tick(&players);
                simulation.tick(&players, &world);
                run_entity_tick(&players, compression::threshold());
                players.items.tick(&players, &world);
                furnaces::tick(&players, &world);
                players.orbs.tick(&players, &world);
                players.arrows.tick(&players, &world);
                players.creatures.tick(&players, &world, simulation.sections());
            }
            Some(request) = requests.recv() => match request {
                CoreRequest::SaveChunks(done) => {
                    let _ = done.send(saver.save_all().await);
                }
                CoreRequest::Stop => break,
            },
            _ = &mut shutdown => break,
        }
    }
    drop(requests);

    info!("arrêt demandé, flush final");
    persistence::disconnect_all(&players).await;
    saver.save_all().await;
    Ok(())
}

fn log_gen_metrics(metrics: Option<&GenMetrics>) {
    let Some(metrics) = metrics else {
        return;
    };
    let (count, nanos) = metrics.take();
    if count == 0 {
        info!(
            fenetre_s = GEN_METRICS_INTERVAL.as_secs(),
            "génération: aucun chunk sur l'intervalle"
        );
        return;
    }
    let avg_us = (nanos / count) as f64 / 1000.0;
    info!(
        chunks = count,
        moyenne_ms = avg_us / 1000.0,
        fenetre_s = GEN_METRICS_INTERVAL.as_secs(),
        "génération de chunks"
    );
}

async fn handle_connection(
    stream: TcpStream,
    place: Place,
    keep_alive: KeepAliveConfig,
    world: Arc<World>,
    players: Arc<PlayerRegistry>,
) {
    let started = Instant::now();
    info!("connexion acceptée");
    serve_connection(stream, place, keep_alive, world, players).await;
    info!(
        elapsed_ms = started.elapsed().as_millis() as u64,
        "fin de connexion"
    );
}

async fn serve_connection(
    mut stream: TcpStream,
    place: Place,
    keep_alive: KeepAliveConfig,
    world: Arc<World>,
    players: Arc<PlayerRegistry>,
) {
    let mut buf: Vec<u8> = Vec::new();
    let mut state = State::Handshaking;
    let mut framing = Framing::Uncompressed;
    let mut login = LoginProgress::new(&players.login);
    let deadline = login.deadline;
    let mut chunk = [0u8; READ_CHUNK];

    loop {
        loop {
            let decoded = login::check_frame_length(&buf).and_then(|()| decode_any(&framing, &buf));
            let (body, consumed) = match decoded {
                Ok(Some((body, consumed))) => (body, consumed),
                Ok(None) => break,
                Err(_) if login.expects_key() => {
                    close_silently(&mut stream, &framing, login::PROTOCOL_ERROR).await;
                    return;
                }
                Err(err) => {
                    let reason = format!("{REASON_PROTOCOL_ERROR_PREFIX}{err}");
                    disconnect(&mut stream, &framing, state, &reason).await;
                    return;
                }
            };
            buf.drain(..consumed);
            trace_packet("paquet reçu", state, peek_id(&body), body.len());
            if login.expects_key() && !buf.is_empty() {
                close_silently(&mut stream, &framing, login::PROTOCOL_ERROR).await;
                return;
            }
            let step = dispatch(
                &mut stream,
                &mut state,
                &mut framing,
                &mut login,
                &players,
                &body,
            );
            let Ok(next) = timeout_at(deadline, step).await else {
                expire_login(&mut stream, &framing, state).await;
                return;
            };
            match next {
                Next::Continue => {}
                Next::EnterConfiguration => {
                    let Some(player) = login.player.take() else {
                        disconnect(&mut stream, &framing, state, REASON_LOGIN_UNEXPECTED_PACKET)
                            .await;
                        return;
                    };
                    let handoff = PlayHandoff {
                        place,
                        keep_alive,
                        world: &world,
                        player,
                        registry: &players,
                    };
                    run_configuration(
                        &mut stream,
                        &framing,
                        &mut state,
                        &mut buf,
                        &mut chunk,
                        handoff,
                    )
                    .await;
                    return;
                }
                Next::Refuse(reason) => {
                    refuse_login(&mut stream, &framing, &reason).await;
                    return;
                }
                Next::Close(cause) => {
                    close_silently(&mut stream, &framing, cause).await;
                    return;
                }
                Next::Terminate(reason) => {
                    disconnect(&mut stream, &framing, state, &reason).await;
                    return;
                }
            }
        }

        let read = timeout_at(deadline, stream.read(&mut chunk)).await;
        let n = match read {
            Ok(Ok(0)) => {
                disconnect(&mut stream, &framing, state, REASON_CONNECTION_LOST).await;
                return;
            }
            Ok(Ok(n)) => n,
            Ok(Err(err)) => {
                let reason = format!("{REASON_PROTOCOL_ERROR_PREFIX}{err}");
                disconnect(&mut stream, &framing, state, &reason).await;
                return;
            }
            Err(_) => {
                expire_login(&mut stream, &framing, state).await;
                return;
            }
        };
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn decode_any(
    framing: &Framing,
    buf: &[u8],
) -> Result<Option<(Vec<u8>, usize)>, verdigris_protocol::ProtocolError> {
    match framing {
        Framing::Uncompressed => match decode_frame(buf)? {
            Some((body, consumed)) => Ok(Some((body.to_vec(), consumed))),
            None => Ok(None),
        },
        Framing::Compressed(threshold) => decode_compressed_frame(buf, *threshold),
    }
}

async fn dispatch(
    stream: &mut TcpStream,
    state: &mut State,
    framing: &mut Framing,
    login: &mut LoginProgress,
    registry: &PlayerRegistry,
    body: &[u8],
) -> Next {
    if login.awaiting_ack {
        return finish_login(state, &mut login.awaiting_ack, body);
    }
    if login.expects_key() {
        return match login::receive_key(stream, &registry.login, login, body).await {
            Ok(identity) => welcome(stream, framing, *state, login, registry, identity).await,
            Err(next) => next,
        };
    }

    let packet = match decode_serverbound(*state, body) {
        Ok(packet) => packet,
        Err(err) => return Next::Terminate(format!("{REASON_PROTOCOL_ERROR_PREFIX}{err}")),
    };

    match packet {
        Serverbound::Handshake(handshake) => {
            info!(
                protocol = handshake.protocol_version,
                intent = ?handshake.intent,
                "handshake"
            );
            match handshake.intent {
                Intent::Status => {
                    set_state(state, State::Status);
                    Next::Continue
                }
                Intent::Login => {
                    set_state(state, State::Login);
                    if handshake.protocol_version != PROTOCOL_VERSION {
                        Next::Terminate(REASON_VERSION_INCOMPATIBLE.to_owned())
                    } else {
                        Next::Continue
                    }
                }
                Intent::Transfer => {
                    set_state(state, State::Login);
                    Next::Terminate(REASON_TRANSFER_UNSUPPORTED.to_owned())
                }
                Intent::Unknown(_) => Next::Terminate(String::new()),
            }
        }
        Serverbound::StatusRequest => {
            let info = StatusInfo {
                motd: registry.motd(),
                max_players: registry.max_players(),
                online_players: registry.count() as i32,
                ..StatusInfo::default()
            };
            let json = status_json(&info);
            match status_response_payload(&json) {
                Ok(payload) => match write_packet(stream, framing, *state, 0x00, &payload).await {
                    Ok(()) => Next::Continue,
                    Err(_) => Next::Terminate(String::new()),
                },
                Err(err) => Next::Terminate(format!("{REASON_PROTOCOL_ERROR_PREFIX}{err}")),
            }
        }
        Serverbound::PingRequest { payload } => {
            let _ = write_packet(stream, framing, *state, 0x01, &pong_payload(payload)).await;
            Next::Terminate(String::new())
        }
        Serverbound::LoginStart { name, .. } => {
            begin_login(stream, framing, *state, login, registry, &name).await
        }
        Serverbound::EncryptionResponse(_) => Next::Close(login::PROTOCOL_ERROR),
        Serverbound::LoginAcknowledged => {
            Next::Terminate(REASON_LOGIN_UNEXPECTED_PACKET.to_owned())
        }
        Serverbound::PlayAcceptTeleportation(_)
        | Serverbound::PlayerLoaded
        | Serverbound::PlayChunkBatchReceived(_)
        | Serverbound::PlayKeepAlive(_)
        | Serverbound::PlayMovePlayerPos(_)
        | Serverbound::PlayMovePlayerPosRot(_)
        | Serverbound::PlayMovePlayerRot(_)
        | Serverbound::PlayMovePlayerStatus(_)
        | Serverbound::PlayPlayerAbilities { .. }
        | Serverbound::PlayPlayerAction(_)
        | Serverbound::PlayPlayerCommand(_)
        | Serverbound::PlayPlayerInput(_)
        | Serverbound::PlayUseItemOn(_)
        | Serverbound::PlayUseItem(_)
        | Serverbound::PlaySetCarriedItem(_)
        | Serverbound::PlaySetCreativeModeSlot(_)
        | Serverbound::PlayPickItemFromBlock(_)
        | Serverbound::PlayClientInformation(_)
        | Serverbound::PlayPunch
        | Serverbound::PlayAttack { .. }
        | Serverbound::PlayInteract(_)
        | Serverbound::PlayClientTickEnd
        | Serverbound::PlayChat(_)
        | Serverbound::PlayChatCommand(_)
        | Serverbound::PlayChatCommandSigned(_)
        | Serverbound::PlayChatAck(_)
        | Serverbound::PlayChatSessionUpdate
        | Serverbound::PlayCommandSuggestion { .. }
        | Serverbound::ContainerClick(_)
        | Serverbound::ContainerClose(_)
        | Serverbound::PlayClientCommand(_)
        | Serverbound::PlayChangeDifficulty(_)
        | Serverbound::PlayLockDifficulty(_)
        | Serverbound::PlaceRecipe(_)
        | Serverbound::ChangeBookSettings(_)
        | Serverbound::SeenRecipe(_)
        | Serverbound::PlayIgnored { .. } => {
            Next::Terminate(REASON_LOGIN_UNEXPECTED_PACKET.to_owned())
        }
    }
}

async fn begin_login(
    stream: &mut TcpStream,
    framing: &mut Framing,
    state: State,
    login: &mut LoginProgress,
    registry: &PlayerRegistry,
    name: &str,
) -> Next {
    info!(player = name, "login start");
    if validate_name(name).is_err() {
        return Next::Terminate(REASON_LOGIN_INVALID_NAME.to_owned());
    }
    match login::identify(stream, framing, &registry.login, login, name).await {
        Ok(identity) => welcome(stream, framing, state, login, registry, identity).await,
        Err(next) => next,
    }
}

async fn welcome(
    stream: &mut TcpStream,
    framing: &mut Framing,
    state: State,
    login: &mut LoginProgress,
    registry: &PlayerRegistry,
    identity: Identity,
) -> Next {
    let uuid = identity.uuid;
    let name = identity.name.as_str();
    let Ok(peer) = stream.peer_addr() else {
        return Next::Terminate(REASON_CONNECTION_LOST.to_owned());
    };
    let seat = match login_control::admit(registry, uuid, name, peer.ip()).await {
        Ok(seat) => seat,
        Err(reason) => {
            warn!(player = name, adresse = %peer.ip(), cause = ?reason.content, "entrée refusée");
            return Next::Refuse(reason);
        }
    };
    let mut joining = PlayerState::with_mode(name, registry.default_gamemode());
    joining.uuid = uuid;
    joining.properties = Arc::clone(&identity.properties);
    joining.seat = Some(seat);
    if let Err(err) = persistence::open(registry.player_store(), uuid, &mut joining).await {
        error!(player = name, erreur = %err, "fichier joueur inaccessible, entrée refusée");
        return refuse(Component::translate(DISCONNECT_INVALID_PLAYER_DATA));
    }
    let threshold = compression::threshold();
    let set_compression = set_compression_payload(compression::announced());
    if write_packet(stream, framing, state, SET_COMPRESSION_ID, &set_compression)
        .await
        .is_err()
    {
        return Next::Terminate(String::new());
    }
    *framing = Framing::Compressed(threshold);
    info!(threshold, "compression activée");
    let session_id = random_session_id();
    let payload = login_success_payload(uuid, name, &identity.properties, session_id);
    match write_packet(stream, framing, state, LOGIN_SUCCESS_ID, &payload).await {
        Ok(()) => {
            registry.remember(uuid, name);
            login.player = Some(joining);
            login.awaiting_ack = true;
            Next::Continue
        }
        Err(_) => Next::Terminate(String::new()),
    }
}

fn refuse(reason: Component) -> Next {
    Next::Refuse(Box::new(reason))
}

fn finish_login(state: &mut State, awaiting_ack: &mut bool, body: &[u8]) -> Next {
    match decode_serverbound(State::Login, body) {
        Ok(Serverbound::LoginAcknowledged) => {
            *awaiting_ack = false;
            set_state(state, State::Configuration);
            info!("entrée en configuration");
            Next::EnterConfiguration
        }
        _ => Next::Terminate(REASON_LOGIN_UNEXPECTED_PACKET.to_owned()),
    }
}

fn store_client_information(player: &mut PlayerState, rest: &[u8]) {
    if let Ok(info) = decode_client_information(rest) {
        player.skin = info.model_customisation;
        player.main_hand_left = info.main_hand == MAIN_HAND_LEFT;
        player.view_distance = info.view_distance;
    }
}

fn arm_of(main_hand_left: bool) -> HumanoidArm {
    if main_hand_left {
        HumanoidArm::Left
    } else {
        HumanoidArm::Right
    }
}

fn split_packet(body: &[u8]) -> Option<(i32, &[u8])> {
    match read_var_int(body) {
        Ok(Some((id, header))) => Some((id, &body[header..])),
        _ => None,
    }
}

async fn read_config_packet(
    stream: &mut TcpStream,
    threshold: usize,
    buf: &mut Vec<u8>,
    chunk: &mut [u8],
    deadline: Instant,
) -> ReadOutcome {
    loop {
        match decode_compressed_frame(buf, threshold) {
            Ok(Some((body, consumed))) => {
                buf.drain(..consumed);
                return ReadOutcome::Packet(body);
            }
            Ok(None) => {}
            Err(err) => {
                return ReadOutcome::Protocol(format!("{REASON_PROTOCOL_ERROR_PREFIX}{err}"));
            }
        }
        match timeout_at(deadline, stream.read(chunk)).await {
            Ok(Ok(0)) => return ReadOutcome::Eof,
            Ok(Ok(n)) => buf.extend_from_slice(&chunk[..n]),
            Ok(Err(err)) => {
                return ReadOutcome::Protocol(format!("{REASON_PROTOCOL_ERROR_PREFIX}{err}"));
            }
            Err(_) => return ReadOutcome::Timeout,
        }
    }
}

struct PlayHandoff<'a> {
    place: Place,
    keep_alive: KeepAliveConfig,
    world: &'a Arc<World>,
    player: PlayerState,
    registry: &'a Arc<PlayerRegistry>,
}

async fn run_configuration(
    stream: &mut TcpStream,
    framing: &Framing,
    state: &mut State,
    buf: &mut Vec<u8>,
    chunk: &mut [u8],
    mut handoff: PlayHandoff<'_>,
) {
    let threshold = match framing {
        Framing::Compressed(threshold) => *threshold,
        Framing::Uncompressed => {
            disconnect(stream, framing, *state, REASON_CONFIG_UNEXPECTED).await;
            return;
        }
    };

    let packs = [server_known_pack()];
    let payload = known_packs_payload(&packs);
    if write_packet(
        stream,
        framing,
        *state,
        packet_ids::clientbound::SELECT_KNOWN_PACKS,
        &payload,
    )
    .await
    .is_err()
    {
        return;
    }

    let client_packs = loop {
        let deadline = Instant::now() + READ_TIMEOUT;
        match read_config_packet(stream, threshold, buf, chunk, deadline).await {
            ReadOutcome::Packet(body) => {
                let Some((id, rest)) = split_packet(&body) else {
                    disconnect(stream, framing, *state, REASON_CONFIG_UNEXPECTED).await;
                    return;
                };
                if id == packet_ids::serverbound::CLIENT_INFORMATION {
                    store_client_information(&mut handoff.player, rest);
                    continue;
                }
                if id == packet_ids::serverbound::CUSTOM_PAYLOAD
                    || id == packet_ids::serverbound::KEEP_ALIVE
                {
                    continue;
                }
                if id == packet_ids::serverbound::SELECT_KNOWN_PACKS {
                    match decode_known_packs(rest) {
                        Ok(packs) => break packs,
                        Err(err) => {
                            let reason = format!("{REASON_PROTOCOL_ERROR_PREFIX}{err}");
                            disconnect(stream, framing, *state, &reason).await;
                            return;
                        }
                    }
                }
                disconnect(stream, framing, *state, REASON_CONFIG_UNEXPECTED).await;
                return;
            }
            ReadOutcome::Eof => {
                disconnect(stream, framing, *state, REASON_CONNECTION_LOST).await;
                return;
            }
            ReadOutcome::Protocol(reason) => {
                disconnect(stream, framing, *state, &reason).await;
                return;
            }
            ReadOutcome::Timeout => {
                disconnect(stream, framing, *state, REASON_READ_TIMEOUT).await;
                return;
            }
        }
    };

    info!(packs = ?client_packs, "known packs reçus");
    if !client_has_core(&client_packs) {
        disconnect(stream, framing, *state, REASON_CONFIG_NOT_VANILLA).await;
        return;
    }

    let data = network_data();
    for registry in &data.registries {
        let payload = registry_data_payload(registry);
        if write_packet(
            stream,
            framing,
            *state,
            packet_ids::clientbound::REGISTRY_DATA,
            &payload,
        )
        .await
        .is_err()
        {
            return;
        }
    }
    info!(registres = data.registries.len(), "registry data envoyés");

    let tags_payload = update_tags_payload(&data.tags);
    if write_packet(
        stream,
        framing,
        *state,
        packet_ids::clientbound::UPDATE_TAGS,
        &tags_payload,
    )
    .await
    .is_err()
    {
        return;
    }
    let tag_count: usize = data.tags.iter().map(|registry| registry.tags.len()).sum();
    info!(tags = tag_count, "update tags envoyé");

    if write_packet(
        stream,
        framing,
        *state,
        packet_ids::clientbound::FINISH_CONFIGURATION,
        &[],
    )
    .await
    .is_err()
    {
        return;
    }

    let ack_deadline = Instant::now() + CONFIG_ACK_TIMEOUT;
    loop {
        match read_config_packet(stream, threshold, buf, chunk, ack_deadline).await {
            ReadOutcome::Packet(body) => {
                let Some((id, rest)) = split_packet(&body) else {
                    disconnect(stream, framing, *state, REASON_CONFIG_UNEXPECTED).await;
                    return;
                };
                if id == packet_ids::serverbound::CLIENT_INFORMATION {
                    store_client_information(&mut handoff.player, rest);
                    continue;
                }
                if id == packet_ids::serverbound::CUSTOM_PAYLOAD
                    || id == packet_ids::serverbound::KEEP_ALIVE
                {
                    continue;
                }
                if id == packet_ids::serverbound::FINISH_CONFIGURATION {
                    break;
                }
                disconnect(stream, framing, *state, REASON_CONFIG_UNEXPECTED).await;
                return;
            }
            ReadOutcome::Eof => {
                disconnect(stream, framing, *state, REASON_CONNECTION_LOST).await;
                return;
            }
            ReadOutcome::Protocol(reason) => {
                disconnect(stream, framing, *state, &reason).await;
                return;
            }
            ReadOutcome::Timeout => {
                disconnect(stream, framing, *state, REASON_CONFIG_TIMEOUT).await;
                return;
            }
        }
    }

    set_state(state, State::Play);
    info!("entrée en jeu");
    enter_play(stream, framing, state, buf, chunk, handoff).await;
}

struct PlayerView {
    x: f64,
    y: f64,
    z: f64,
    flags: u8,
    center: (i32, i32),
    distance: i32,
    sent: HashSet<(i32, i32)>,
    flow: ChunkFlow,
}

impl PlayerView {
    fn new(spawn: [f64; 3]) -> Self {
        PlayerView {
            x: spawn[0],
            y: spawn[1],
            z: spawn[2],
            flags: 0,
            center: (chunk_coord(spawn[0]), chunk_coord(spawn[2])),
            distance: verdigris_protocol::MIN_VIEW_DISTANCE,
            sent: HashSet::new(),
            flow: ChunkFlow::new(),
        }
    }

    fn chunk_changed(&self) -> bool {
        (chunk_coord(self.x), chunk_coord(self.z)) != self.center
    }

    fn log_position(&self, kind: &'static str) {
        debug!(
            x = self.x,
            y = self.y,
            z = self.z,
            flags = self.flags,
            "{kind}"
        );
    }

    fn apply_pos(&mut self, m: &MovePlayerPos) {
        self.x = m.x;
        self.y = m.y;
        self.z = m.z;
        self.flags = m.flags;
    }

    fn apply_pos_rot(&mut self, m: &MovePlayerPosRot) {
        self.x = m.x;
        self.y = m.y;
        self.z = m.z;
        self.flags = m.flags;
    }

    fn apply_rot(&mut self, m: &MovePlayerRot) {
        self.flags = m.flags;
    }

    fn apply_status(&mut self, m: &MovePlayerStatus) {
        self.flags = m.flags;
    }
}

struct Session<'a> {
    view: PlayerView,
    world: &'a Arc<World>,
    player: PlayerState,
    uuid: u128,
    entity_id: i32,
    registry: Arc<PlayerRegistry>,
    next_teleport_id: i32,
    awaiting_teleport: Option<(i32, (f64, f64, f64))>,
    drop_throttler: TickThrottler,
    administration: Option<JoinHandle<()>>,
    rng: u64,
}

async fn enter_play(
    stream: &mut TcpStream,
    framing: &Framing,
    state: &mut State,
    buf: &mut Vec<u8>,
    chunk: &mut [u8],
    handoff: PlayHandoff<'_>,
) {
    let PlayHandoff {
        place,
        keep_alive,
        world,
        mut player,
        registry,
    } = handoff;
    let spawn = match player.save.as_ref().and_then(|save| save.position) {
        Some((x, y, z)) => [x, y, z],
        None => {
            let world = Arc::clone(world);
            tokio::task::spawn_blocking(move || spawn_position(&world))
                .await
                .unwrap_or(PLAY_SPAWN_FALLBACK)
        }
    };
    player.pos = (spawn[0], spawn[1], spawn[2]);
    let entity_id = allocate_entity_id();
    player.entity_id = entity_id;
    info!(player = %player.name, entity_id, mode = %player.mode, "entrée en jeu du joueur");
    drop(place);

    let distances = registry.distances();
    let login = match SpawnInfo::overworld(player.mode.game_type()) {
        Ok(mut info) => {
            info.last_death = player.survival.last_death.clone();
            login_payload(
                entity_id,
                distances.view,
                distances.simulation,
                registry.max_players(),
                &info,
                registry.login.is_online(),
            )
        }
        Err(err) => {
            let reason = format!("{REASON_PROTOCOL_ERROR_PREFIX}{err}");
            disconnect(stream, framing, *state, &reason).await;
            return;
        }
    };
    if write_packet(stream, framing, *state, play_cb::LOGIN, &login)
        .await
        .is_err()
    {
        return;
    }

    let difficulty = registry.difficulty();
    if write_packet(
        stream,
        framing,
        *state,
        survival_ids::CHANGE_DIFFICULTY,
        &change_difficulty_payload(difficulty.value.id(), difficulty.locked),
    )
    .await
    .is_err()
    {
        return;
    }

    let flying = if player.flying { ABILITY_FLYING } else { 0 };
    let abilities = player_abilities_payload(player.mode.abilities_flags() | flying);
    if write_packet(
        stream,
        framing,
        *state,
        play_cb::PLAYER_ABILITIES,
        &abilities,
    )
    .await
    .is_err()
    {
        return;
    }

    let recipes = update_recipes_payload();
    if write_packet(stream, framing, *state, play_cb::UPDATE_RECIPES, recipes)
        .await
        .is_err()
    {
        return;
    }

    let uuid = player.uuid;
    player.permission_level = registry.level_of(uuid, &player.name);
    let permission_level = player.permission_level;
    if write_packet(
        stream,
        framing,
        *state,
        play_cb::COMMANDS,
        &commands_payload(permission_level),
    )
    .await
    .is_err()
    {
        return;
    }
    if write_packet(
        stream,
        framing,
        *state,
        play_cb::ENTITY_EVENT,
        &entity_event_permission_payload(entity_id, permission_level),
    )
    .await
    .is_err()
    {
        return;
    }
    if emit_book_frames(stream, framing, *state, &player.book.greeting()).await {
        return;
    }

    let position = player_position_payload(
        PLAY_TELEPORT_ID,
        spawn,
        [0.0; 3],
        player.yaw,
        player.pitch,
        0,
    );
    if write_packet(stream, framing, *state, play_cb::PLAYER_POSITION, &position)
        .await
        .is_err()
    {
        return;
    }
    info!(
        x = spawn[0],
        y = spawn[1],
        z = spawn[2],
        teleport_id = PLAY_TELEPORT_ID,
        "position de spawn"
    );

    let game_event = game_event_payload(GAME_EVENT_WAIT_FOR_CHUNKS, 0.0);
    if write_packet(stream, framing, *state, play_cb::GAME_EVENT, &game_event)
        .await
        .is_err()
    {
        return;
    }

    let (game_time, overworld_total, the_end_total) = registry.time_snapshot();
    if write_packet(
        stream,
        framing,
        *state,
        play_cb::SET_TIME,
        &set_time_full(game_time, overworld_total, the_end_total),
    )
    .await
    .is_err()
    {
        return;
    }
    for (event, param) in weather::weather_on_join(registry.weather()) {
        if write_packet(
            stream,
            framing,
            *state,
            play_cb::GAME_EVENT,
            &game_event_payload(event, param),
        )
        .await
        .is_err()
        {
            return;
        }
    }

    let content_state = player.next_container_state_id();
    let contents = player.window_contents();
    if write_packet(
        stream,
        framing,
        *state,
        play_cb::CONTAINER_SET_CONTENT,
        &container_set_content_payload(0, content_state, &contents, ItemStack::Empty),
    )
    .await
    .is_err()
    {
        return;
    }
    let selected = player.inventory.selected as i32;
    if selected != 0
        && write_packet(
            stream,
            framing,
            *state,
            play_cb::SET_HELD_SLOT,
            &set_held_slot_payload(selected),
        )
        .await
        .is_err()
    {
        return;
    }

    let mut view = PlayerView::new(spawn);
    view.distance = distances.granted(player.view_distance);
    if chunk_view::announce_center(stream, framing, *state, &mut view).await {
        return;
    }
    view.flow.aim(view.center, view.distance, &view.sent);
    view.flow.grow(world);

    let Ok(peer) = stream.peer_addr() else {
        return;
    };
    let (tx, rx) = unbounded_channel::<Outbound>();
    let seat = player.seat.take();
    let register = || {
        registry.welcome(Arrival {
            uuid,
            entity_id,
            spawn: (spawn[0], spawn[1], spawn[2]),
            name: player.name.clone(),
            properties: Arc::clone(&player.properties),
            game_mode: player.mode.game_type(),
            latency_ms: 0,
            sender: tx,
        })
    };
    let entry = match login_control::refusal(registry, uuid, &player.name, peer.ip()) {
        Some(reason) => Err(reason),
        None => match seat {
            None => Ok(register()),
            Some(seat) => seat
                .settle(register)
                .ok_or_else(login_control::duplicate_login),
        },
    };
    let snapshot = match entry {
        Ok(snapshot) => snapshot,
        Err(reason) => {
            let mut payload = Vec::new();
            write_nbt(&mut payload, &reason);
            let packet = Some((packet_ids::play::DISCONNECT, payload));
            close_with(stream, framing, *state, packet).await;
            return;
        }
    };
    if let Some(save) = &player.save {
        registry.with_experience(uuid, |xp| *xp = save.experience.clone());
    }
    registry.set_address(uuid, peer.ip().to_canonical());
    registry.set_appearance(uuid, player.skin, arm_of(player.main_hand_left));
    registry.set_orientation(uuid, player.yaw, player.pitch, false);
    let _guard = PlayGuard {
        registry: Arc::clone(registry),
        uuid,
        entity_id,
    };

    let own = ListedPlayer {
        uuid,
        name: player.name.clone(),
        game_mode: player.mode.game_type(),
        latency_ms: 0,
        listed: true,
        properties: Arc::clone(&player.properties),
    };

    let mut everyone = snapshot.existing;
    everyone.push(own.clone());
    let init_all = match player_info_update_init_payload(&everyone) {
        Ok(payload) => payload,
        Err(err) => {
            let reason = format!("{REASON_PROTOCOL_ERROR_PREFIX}{err}");
            disconnect(stream, framing, *state, &reason).await;
            return;
        }
    };
    if write_packet(
        stream,
        framing,
        *state,
        play_cb::PLAYER_INFO_UPDATE,
        &init_all,
    )
    .await
    .is_err()
    {
        return;
    }

    let (header, footer) = registry.tab_strings();
    let tab = tab_list_payload(&header, &footer);
    if write_packet(stream, framing, *state, play_cb::TAB_LIST, &tab)
        .await
        .is_err()
    {
        return;
    }

    if !snapshot.other_senders.is_empty() {
        let init_self = match player_info_update_init_payload(std::slice::from_ref(&own)) {
            Ok(payload) => payload,
            Err(err) => {
                let reason = format!("{REASON_PROTOCOL_ERROR_PREFIX}{err}");
                disconnect(stream, framing, *state, &reason).await;
                return;
            }
        };
        if let Some(frame) = frame_arc(play_cb::PLAYER_INFO_UPDATE, &init_self) {
            push_frame(&snapshot.other_senders, &frame);
        }
        if let Some(frame) = frame_arc(play_cb::TAB_LIST, &tab) {
            push_frame(&snapshot.other_senders, &frame);
        }
        if let Some(frame) = system_chat_frame(&player_joined_message(&player.name)) {
            push_frame(&snapshot.other_senders, &frame);
        }
    }

    registry.set_permission(uuid, permission_level);
    registry.publish_vitals(uuid, player.survival.introduce());

    registry.activate(uuid);

    let mut session = Session {
        view,
        world,
        player,
        uuid,
        entity_id,
        registry: Arc::clone(registry),
        next_teleport_id: PLAY_TELEPORT_ID + 1,
        awaiting_teleport: None,
        drop_throttler: TickThrottler::with_threshold(CREATIVE_DROP_THRESHOLD),
        administration: None,
        rng: teleport::seed_rng(),
    };
    let closed = death::settle_unfinished(stream, framing, &mut session).await;
    sync_equipment(&session);
    if !closed {
        run_play(
            stream,
            framing,
            state,
            buf,
            chunk,
            keep_alive,
            rx,
            &mut session,
        )
        .await;
    }
    save_on_leave(&mut session).await;
}

async fn save_on_leave(session: &mut Session<'_>) {
    if !session.registry.owns(session.uuid, session.entity_id) {
        return;
    }
    let losses = close_response(&mut session.player).losses;
    throw_losses(&session.registry, &session.player, &losses);
    persistence::persist(&session.registry, &mut session.player).await;
}

fn spawn_position(world: &World) -> [f64; 3] {
    let mut top = WORLD_MIN_Y - 1;
    for y in (WORLD_MIN_Y..=WORLD_MAX_Y).rev() {
        let state = world.state_at(0, y, 0) as i32;
        if !is_air(state) && !is_fluid(state) {
            top = y;
            break;
        }
    }
    [PLAY_SPAWN_XZ, f64::from(top + 1), PLAY_SPAWN_XZ]
}

enum PlayStep {
    Timer,
    Throttle,
    Outbound(Option<Outbound>),
    Chunks(Result<News, JoinError>),
    Read(std::io::Result<usize>),
}

struct ChatState {
    next_chat_index: i32,
    chat_throttler: TickThrottler,
    command_throttler: TickThrottler,
}

struct SuggestState {
    pending: Option<i32>,
    cmd: String,
    resp_buf: Vec<u8>,
}

impl SuggestState {
    fn new() -> Self {
        SuggestState {
            pending: None,
            cmd: String::new(),
            resp_buf: Vec::new(),
        }
    }
}

fn suggestion_len_limit(level: u8) -> usize {
    if level < COMMAND_PERMISSION_EXEMPT {
        MAX_SUGGESTION_LEN_DEFAULT
    } else {
        MAX_SUGGESTION_LEN_OP
    }
}

fn suggestion_utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

fn record_suggestion(suggest: &mut SuggestState, level: u8, id: i32, text: &str) {
    if suggestion_utf16_len(text) > suggestion_len_limit(level) {
        return;
    }
    suggest.cmd.clear();
    suggest.cmd.push_str(text);
    suggest.pending = Some(id);
}

#[allow(clippy::too_many_arguments)]
async fn run_play(
    stream: &mut TcpStream,
    framing: &Framing,
    state: &mut State,
    buf: &mut Vec<u8>,
    chunk: &mut [u8],
    keep_alive: KeepAliveConfig,
    mut rx: UnboundedReceiver<Outbound>,
    session: &mut Session<'_>,
) {
    let threshold = match framing {
        Framing::Compressed(threshold) => *threshold,
        Framing::Uncompressed => {
            disconnect(stream, framing, *state, REASON_CONFIG_UNEXPECTED).await;
            return;
        }
    };

    let mut ka = KeepAliveState::new(Instant::now());
    let mut ticker = interval(keep_alive.check_period);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut throttle_ticker = TickClock::start();
    let mut chat = ChatState {
        next_chat_index: 0,
        chat_throttler: TickThrottler::with_threshold(read_spam_threshold(CHAT_SPAM_THRESHOLD_ENV)),
        command_throttler: TickThrottler::with_threshold(read_spam_threshold(
            COMMAND_SPAM_THRESHOLD_ENV,
        )),
    };
    let mut suggest = SuggestState::new();

    loop {
        if pump_inbound(
            stream,
            framing,
            *state,
            threshold,
            buf,
            &mut ka,
            session,
            &mut chat,
            &mut rx,
            &keep_alive,
            &mut suggest,
        )
        .await
        {
            return;
        }

        let encoding = session.view.flow.is_encoding();
        let step = tokio::select! {
            _ = ticker.tick() => PlayStep::Timer,
            _ = throttle_ticker.tick() => PlayStep::Throttle,
            news = session.view.flow.news() => PlayStep::Chunks(news),
            outbound = rx.recv(), if !encoding => PlayStep::Outbound(outbound),
            read = stream.read(chunk) => PlayStep::Read(read),
        };

        match step {
            PlayStep::Timer => {
                if run_keep_alive_action(stream, framing, *state, &mut ka, &keep_alive).await {
                    return;
                }
            }
            PlayStep::Throttle => {
                chat.chat_throttler.tick();
                chat.command_throttler.tick();
                session.drop_throttler.tick();
                if drain_socket(stream, buf, chunk) {
                    disconnect(stream, framing, *state, REASON_CONNECTION_LOST).await;
                    return;
                }
                if pump_inbound(
                    stream,
                    framing,
                    *state,
                    threshold,
                    buf,
                    &mut ka,
                    session,
                    &mut chat,
                    &mut rx,
                    &keep_alive,
                    &mut suggest,
                )
                .await
                {
                    return;
                }
                let news = session.player.tick_book(session.world);
                let chat_index = &mut chat.next_chat_index;
                if emit_book_frames(stream, framing, *state, &news).await
                    || sync_menu(stream, framing, *state, session).await
                    || deliver_queued(stream, framing, session, chat_index, &mut rx).await
                    || pick_up_items(stream, framing, *state, session).await
                {
                    return;
                }
                if digging::tick(stream, framing, *state, session).await
                    || survival::tick(stream, framing, session).await
                    || fighter::tick(stream, framing, session).await
                {
                    disconnect(stream, framing, *state, REASON_CONNECTION_LOST).await;
                    return;
                }
                if deliver_queued(stream, framing, session, chat_index, &mut rx).await {
                    return;
                }
                if experience::tick(stream, framing, session).await {
                    disconnect(stream, framing, *state, REASON_CONNECTION_LOST).await;
                    return;
                }
                if flush_suggestion(stream, framing, *state, session, &mut suggest).await {
                    disconnect(stream, framing, *state, REASON_CONNECTION_LOST).await;
                    return;
                }
                session.view.flow.refill();
                chunk_view::prepare_chunks(framing, session);
            }
            PlayStep::Outbound(Some(outbound)) => {
                let chat_index = &mut chat.next_chat_index;
                if deliver(stream, framing, session, chat_index, &mut rx, outbound).await {
                    return;
                }
            }
            PlayStep::Outbound(None) => return,
            PlayStep::Chunks(Ok(News::Grown | News::Lane)) => {
                chunk_view::prepare_chunks(framing, session);
            }
            PlayStep::Chunks(Ok(News::Encoded(batch))) => {
                let chat_index = &mut chat.next_chat_index;
                if chunk_view::serve_chunks(stream, framing, *state, session, batch).await {
                    disconnect(stream, framing, *state, REASON_CONNECTION_LOST).await;
                    return;
                }
                if deliver_queued(stream, framing, session, chat_index, &mut rx).await {
                    return;
                }
                chunk_view::prepare_chunks(framing, session);
            }
            PlayStep::Chunks(Err(err)) => {
                error!(erreur = %err, "préparation de chunk interrompue");
                disconnect(stream, framing, *state, REASON_CONNECTION_LOST).await;
                return;
            }
            PlayStep::Read(Ok(0)) => {
                disconnect(stream, framing, *state, REASON_CONNECTION_LOST).await;
                return;
            }
            PlayStep::Read(Ok(n)) => buf.extend_from_slice(&chunk[..n]),
            PlayStep::Read(Err(err)) => {
                let reason = format!("{REASON_PROTOCOL_ERROR_PREFIX}{err}");
                disconnect(stream, framing, *state, &reason).await;
                return;
            }
        }
    }
}

async fn deliver(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    chat_index: &mut i32,
    rx: &mut UnboundedReceiver<Outbound>,
    outbound: Outbound,
) -> bool {
    let threshold = compression::threshold();
    if let Outbound::Control(ControlMsg::Disconnect { reason }) = &outbound {
        close_play(stream, framing, threshold, chat_index, rx, reason).await;
        return true;
    }
    let state = State::Play;
    let lost = apply_outbound(
        stream, framing, state, threshold, session, chat_index, outbound,
    )
    .await;
    if lost {
        disconnect(stream, framing, state, REASON_CONNECTION_LOST).await;
    }
    lost
}

async fn deliver_queued(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    chat_index: &mut i32,
    rx: &mut UnboundedReceiver<Outbound>,
) -> bool {
    for _ in 0..rx.len() {
        if session.view.flow.is_encoding() {
            return false;
        }
        let Ok(outbound) = rx.try_recv() else {
            return false;
        };
        if deliver(stream, framing, session, chat_index, rx, outbound).await {
            return true;
        }
    }
    false
}

fn drain_socket(stream: &mut TcpStream, buf: &mut Vec<u8>, chunk: &mut [u8]) -> bool {
    loop {
        match stream.try_read(chunk) {
            Ok(0) => return true,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(ref err) if err.kind() == std::io::ErrorKind::WouldBlock => return false,
            Err(_) => return true,
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn pump_inbound(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    threshold: usize,
    buf: &mut Vec<u8>,
    ka: &mut KeepAliveState,
    session: &mut Session<'_>,
    chat: &mut ChatState,
    rx: &mut UnboundedReceiver<Outbound>,
    keep_alive: &KeepAliveConfig,
    suggest: &mut SuggestState,
) -> bool {
    loop {
        if session.player.fighter.engagements.is_waiting() {
            return false;
        }
        match decode_compressed_frame(buf, threshold) {
            Ok(Some((body, consumed))) => {
                buf.drain(..consumed);
                match decode_serverbound(State::Play, &body) {
                    Ok(packet) => {
                        if dispatch_play_packet(
                            stream,
                            framing,
                            state,
                            threshold,
                            packet,
                            ka,
                            session,
                            chat,
                            rx,
                            suggest,
                            Instant::now(),
                        )
                        .await
                        {
                            return true;
                        }
                        if !session.player.fighter.is_scuffed() {
                            sync_equipment(session);
                        }
                    }
                    Err(err) => {
                        let reason = format!("{REASON_PROTOCOL_ERROR_PREFIX}{err}");
                        disconnect(stream, framing, state, &reason).await;
                        return true;
                    }
                }
                if run_keep_alive_action(stream, framing, state, ka, keep_alive).await {
                    return true;
                }
            }
            Ok(None) => return false,
            Err(err) => {
                let reason = format!("{REASON_PROTOCOL_ERROR_PREFIX}{err}");
                disconnect(stream, framing, state, &reason).await;
                return true;
            }
        }
    }
}

async fn flush_suggestion(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    session: &Session<'_>,
    suggest: &mut SuggestState,
) -> bool {
    let Some(id) = suggest.pending.take() else {
        return false;
    };
    let players = session.registry.player_names();
    let player_refs: Vec<&str> = players.iter().map(String::as_str).collect();
    let mut candidates: Vec<&str> = Vec::new();
    let completion = suggest_completions(&suggest.cmd, &player_refs, &mut candidates);
    suggest.resp_buf.clear();
    match completion {
        Some(completion) => {
            candidates.sort_unstable();
            candidates.dedup();
            candidates.truncate(MAX_SUGGESTIONS);
            let entries: Vec<(&str, Option<&Component>)> =
                candidates.iter().map(|&name| (name, None)).collect();
            write_command_suggestions(
                &mut suggest.resp_buf,
                id,
                completion.start,
                completion.length,
                &entries,
            );
        }
        None => write_command_suggestions(&mut suggest.resp_buf, id, 0, 0, &[]),
    }
    write_packet(
        stream,
        framing,
        state,
        play_cb::COMMAND_SUGGESTIONS,
        &suggest.resp_buf,
    )
    .await
    .is_err()
}

fn encode_player_chat(next_chat_index: &mut i32, tail: &[u8], threshold: usize) -> Option<Vec<u8>> {
    let mut payload = Vec::with_capacity(tail.len() + 5);
    write_var_int(*next_chat_index, &mut payload);
    payload.extend_from_slice(tail);
    match build_compressed_packet(play_cb::PLAYER_CHAT, &payload, threshold) {
        Ok(frame) => {
            *next_chat_index += 1;
            Some(frame)
        }
        Err(err) => {
            warn!("player_chat non encodable: {err}");
            None
        }
    }
}

async fn write_outbound(
    stream: &mut TcpStream,
    threshold: usize,
    next_chat_index: &mut i32,
    outbound: Outbound,
) -> std::io::Result<()> {
    match outbound {
        Outbound::Frame(bytes) => stream.write_all(&bytes).await,
        Outbound::PlayerChat(tail) => match encode_player_chat(next_chat_index, &tail, threshold) {
            Some(frame) => stream.write_all(&frame).await,
            None => Ok(()),
        },
        Outbound::Control(_) => Ok(()),
    }
}

async fn apply_outbound(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    threshold: usize,
    session: &mut Session<'_>,
    next_chat_index: &mut i32,
    outbound: Outbound,
) -> bool {
    match outbound {
        Outbound::Frame(bytes) => stream.write_all(&bytes).await.is_err(),
        Outbound::PlayerChat(tail) => match encode_player_chat(next_chat_index, &tail, threshold) {
            Some(frame) => stream.write_all(&frame).await.is_err(),
            None => false,
        },
        Outbound::Control(ControlMsg::SetGamemode {
            mode,
            info_update,
            feedback,
        }) => {
            apply_set_gamemode(
                stream,
                framing,
                state,
                &mut session.player,
                mode,
                &info_update,
                feedback.as_deref(),
            )
            .await
        }
        Outbound::Control(ControlMsg::Teleport { x, y, z }) => {
            apply_teleport(stream, framing, state, session, x, y, z).await
        }
        Outbound::Control(ControlMsg::Give { item, count }) => {
            let max_stack = max_stack_size(item);
            let updates = give_or_drop(session, item, count, max_stack);
            emit_slot_updates(stream, framing, state, &mut session.player, updates).await
        }
        Outbound::Control(ControlMsg::SetPermission { level }) => {
            session.player.permission_level = level;
            false
        }
        Outbound::Control(ControlMsg::Save { done }) => {
            let current = session.registry.owns(session.uuid, session.entity_id);
            let _ = done.send(
                !current || persistence::persist(&session.registry, &mut session.player).await,
            );
            false
        }
        Outbound::Control(ControlMsg::Disconnect { .. }) => true,
        Outbound::Control(ControlMsg::Hurt {
            source,
            amount,
            assault: None,
        }) => survival::hurt(stream, framing, session, &source, amount).await,
        Outbound::Control(ControlMsg::Hurt {
            source,
            amount,
            assault: Some(assault),
        }) => survival::withstand(stream, framing, session, &source, amount, &assault).await,
        Outbound::Control(ControlMsg::Shove(wave)) => {
            melee::shoved(stream, framing, session, wave).await
        }
        Outbound::Control(ControlMsg::Outcome { ticket, verdict }) => {
            melee::settle(stream, framing, session, ticket, verdict).await
        }
        Outbound::Control(ControlMsg::Shock { explosion, push }) => {
            let push = push.filter(|_| !session.player.flying);
            let payload = explode_payload(&explosion, push);
            write_packet(stream, framing, state, EXPLODE_ID, &payload)
                .await
                .is_err()
        }
    }
}

async fn apply_teleport(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    session: &mut Session<'_>,
    x: f64,
    y: f64,
    z: f64,
) -> bool {
    let awaiting_id = session.awaiting_teleport.map(|(id, _)| id);
    let id = teleport::alloc(&mut session.next_teleport_id, awaiting_id);
    session.view.x = x;
    session.view.y = y;
    session.view.z = z;
    session.player.pos = (x, y, z);
    let on_ground = on_ground_flag(session.view.flags);
    session
        .registry
        .set_position(session.uuid, x, y, z, on_ground);
    let payload = player_position_payload(id, [x, y, z], [0.0; 3], 0.0, 0.0, 0);
    if write_packet(stream, framing, state, play_cb::PLAYER_POSITION, &payload)
        .await
        .is_err()
    {
        return true;
    }
    session.awaiting_teleport = Some((id, (x, y, z)));
    follow_player(stream, framing, state, session).await
}

async fn apply_set_gamemode(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    player: &mut PlayerState,
    mode: i32,
    info_update: &[u8],
    feedback: Option<&[u8]>,
) -> bool {
    if let Some(game_mode) = GameMode::from_game_type(mode) {
        player.mode = game_mode;
        player.digging.abandon();
        player.flying = (game_mode.abilities_flags() & 0x02) != 0;
    }
    let flags = GameMode::from_game_type(mode)
        .map(GameMode::abilities_flags)
        .unwrap_or(0);
    if write_packet(
        stream,
        framing,
        state,
        play_cb::PLAYER_ABILITIES,
        &player_abilities_payload(flags),
    )
    .await
    .is_err()
    {
        return true;
    }
    if stream.write_all(info_update).await.is_err() {
        return true;
    }
    if write_packet(
        stream,
        framing,
        state,
        play_cb::GAME_EVENT,
        &game_event_payload(3, mode as f32),
    )
    .await
    .is_err()
    {
        return true;
    }
    if let Some(feedback) = feedback
        && stream.write_all(feedback).await.is_err()
    {
        return true;
    }
    false
}

async fn shutdown_play(
    stream: &mut TcpStream,
    framing: &Framing,
    threshold: usize,
    next_chat_index: &mut i32,
    rx: &mut UnboundedReceiver<Outbound>,
    reason_key: &str,
) {
    let reason = Component::translate(reason_key);
    close_play(stream, framing, threshold, next_chat_index, rx, &reason).await;
}

async fn close_play(
    stream: &mut TcpStream,
    framing: &Framing,
    threshold: usize,
    next_chat_index: &mut i32,
    rx: &mut UnboundedReceiver<Outbound>,
    reason: &Component,
) {
    info!(reason = ?reason.content, "déconnexion en jeu");
    while let Ok(outbound) = rx.try_recv() {
        if write_outbound(stream, threshold, next_chat_index, outbound)
            .await
            .is_err()
        {
            return;
        }
    }
    let mut payload = Vec::new();
    write_nbt(&mut payload, reason);
    let deadline = Instant::now() + CLOSE_BUDGET;
    let sent = timeout_at(deadline, async {
        write_packet(
            stream,
            framing,
            State::Play,
            packet_ids::play::DISCONNECT,
            &payload,
        )
        .await?;
        stream.flush().await.map_err(WriteError::Io)?;
        Ok::<(), WriteError>(())
    })
    .await;
    if let Ok(Err(err)) = sent {
        warn!("disconnect en jeu échoué: {err}");
    }
    let _ = timeout_at(deadline, stream.shutdown()).await;
    drain(stream, deadline).await;
}

#[allow(clippy::too_many_arguments)]
async fn dispatch_play_packet(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    threshold: usize,
    packet: Serverbound,
    ka: &mut KeepAliveState,
    session: &mut Session<'_>,
    chat: &mut ChatState,
    rx: &mut UnboundedReceiver<Outbound>,
    suggest: &mut SuggestState,
    now: Instant,
) -> bool {
    match packet {
        Serverbound::PlayChat(message) => {
            handle_chat(stream, framing, threshold, *message, session, chat, rx).await
        }
        Serverbound::PlayChatCommand(command) => {
            handle_command(stream, framing, threshold, &command, session, chat, rx).await
        }
        Serverbound::PlayChatCommandSigned(signed) => {
            handle_command(
                stream,
                framing,
                threshold,
                &signed.command,
                session,
                chat,
                rx,
            )
            .await
        }
        Serverbound::PlayChatAck(_) | Serverbound::PlayChatSessionUpdate => false,
        Serverbound::PlayCommandSuggestion { id, text } => {
            record_suggestion(suggest, session.player.permission_level, id, &text);
            false
        }
        other if survival::ignores(session, &other) => false,
        other => handle_play_packet(stream, framing, state, other, ka, session, now).await,
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_chat(
    stream: &mut TcpStream,
    framing: &Framing,
    threshold: usize,
    message: Chat,
    session: &Session<'_>,
    chat: &mut ChatState,
    rx: &mut UnboundedReceiver<Outbound>,
) -> bool {
    if validate_chat_content(&message.message).is_err() {
        shutdown_play(
            stream,
            framing,
            threshold,
            &mut chat.next_chat_index,
            rx,
            DISCONNECT_ILLEGAL_CHARACTERS,
        )
        .await;
        return true;
    }

    let normalized = normalize_chat(&message.message);
    if normalized.is_empty() {
        return false;
    }

    let over_threshold = if session.player.permission_level >= COMMAND_PERMISSION_EXEMPT {
        false
    } else {
        chat.chat_throttler.increment()
    };

    let name = Component::text(&session.player.name);
    let mut tail = Vec::new();
    player_chat_tail(
        &mut tail,
        session.uuid,
        normalized,
        message.timestamp,
        message.salt,
        CHAT_TYPE_CHAT_HOLDER,
        &name,
        None,
    );
    let tail: Arc<[u8]> = Arc::from(tail.into_boxed_slice());
    for sender in session.registry.chat_targets() {
        let _ = sender.send(Outbound::PlayerChat(Arc::clone(&tail)));
    }

    if over_threshold {
        shutdown_play(
            stream,
            framing,
            threshold,
            &mut chat.next_chat_index,
            rx,
            DISCONNECT_SPAM,
        )
        .await;
        return true;
    }

    false
}

#[allow(clippy::too_many_arguments)]
async fn handle_command(
    stream: &mut TcpStream,
    framing: &Framing,
    threshold: usize,
    command: &str,
    session: &mut Session<'_>,
    chat: &mut ChatState,
    rx: &mut UnboundedReceiver<Outbound>,
) -> bool {
    if validate_chat_content(command).is_err() {
        shutdown_play(
            stream,
            framing,
            threshold,
            &mut chat.next_chat_index,
            rx,
            DISCONNECT_ILLEGAL_CHARACTERS,
        )
        .await;
        return true;
    }

    let over_threshold = if session.player.permission_level >= COMMAND_PERMISSION_EXEMPT {
        false
    } else {
        chat.command_throttler.increment()
    };

    if execute_command(stream, framing, session, command).await {
        return true;
    }

    if over_threshold {
        shutdown_play(
            stream,
            framing,
            threshold,
            &mut chat.next_chat_index,
            rx,
            DISCONNECT_SPAM,
        )
        .await;
        return true;
    }

    false
}

async fn execute_command(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    command: &str,
) -> bool {
    debug!(player = %session.player.name, command, "commande reçue");
    let command = command.trim_start();
    let level = session.player.permission_level;
    let name = command.split_whitespace().next().unwrap_or("");
    if name.is_empty() || !command_visible(level, name) {
        return send_unknown_command(stream, framing, command).await;
    }
    match name {
        "help" => {
            let argument = command.split_whitespace().nth(1);
            send_help(stream, framing, level, argument).await
        }
        "list" => {
            let argument = command.split_whitespace().nth(1);
            send_list(stream, framing, session, argument).await
        }
        "say" => {
            send_say(session, remainder(command, name));
            false
        }
        "msg" | "tell" | "w" => send_message_command(stream, framing, session, command, name).await,
        "gamemode" => handle_gamemode(stream, framing, session, remainder(command, name)).await,
        "give" => handle_give(stream, framing, session, remainder(command, name)).await,
        "teleport" | "tp" => {
            handle_teleport(stream, framing, session, remainder(command, name)).await
        }
        "time" => handle_time(stream, framing, session, remainder(command, name)).await,
        "kill" => death::handle_kill(stream, framing, session, remainder(command, name)).await,
        "difficulty" => {
            difficulty::handle_command(stream, framing, session, remainder(command, name)).await
        }
        "weather" => handle_weather(stream, framing, session, remainder(command, name)).await,
        name if admin::handles(name) => {
            administer(session, name, command).await;
            false
        }
        "experience" | "xp" => experience::handle_command(stream, framing, session, command).await,
        _ => {
            warn!(command = name, "commande sans exécuteur enregistré");
            false
        }
    }
}

async fn administer(session: &mut Session<'_>, name: &str, command: &str) {
    let Some(sender) = session.registry.sender_of(session.uuid) else {
        return;
    };
    let source = admin::Source {
        name: session.player.name.clone(),
        uuid: Some(session.uuid),
        announces: true,
    };
    let registry = Arc::clone(&session.registry);
    let detached = admin::waits_for_sessions(name);
    let (input, name) = (command.to_owned(), name.to_owned());
    let online = registry.login.is_online();
    let previous = session.administration.take();
    let uuid = session.uuid;
    let execution = async move {
        let reply = |line| {
            if let Some(frame) = system_chat_frame(&line) {
                let _ = sender.send(Outbound::Frame(frame));
            }
        };
        if let Some(previous) = previous {
            let _ = previous.await;
            if !command_visible(registry.level_of(uuid, &source.name), &name) {
                let refusal = unknown_command_components(&input, 0);
                return refusal.into_iter().for_each(reply);
            }
        }
        admin::execute(&registry, &source, &input, reply).await;
    };
    if online {
        session.administration = Some(tokio::spawn(execution));
    } else if detached {
        tokio::spawn(execution);
    } else {
        execution.await;
    }
}

fn remainder<'a>(command: &'a str, name: &str) -> &'a str {
    command[name.len()..].trim_start()
}

async fn send_unknown_command(stream: &mut TcpStream, framing: &Framing, command: &str) -> bool {
    send_lines(stream, framing, unknown_command_components(command, 0)).await
}

async fn send_lines(stream: &mut TcpStream, framing: &Framing, lines: Vec<Component>) -> bool {
    for line in &lines {
        if send_system_line(stream, framing, line).await {
            return true;
        }
    }
    false
}

async fn send_system_line(
    stream: &mut TcpStream,
    framing: &Framing,
    component: &Component,
) -> bool {
    write_packet(
        stream,
        framing,
        State::Play,
        play_cb::SYSTEM_CHAT,
        &system_chat_payload(component, false),
    )
    .await
    .is_err()
}

async fn send_help(
    stream: &mut TcpStream,
    framing: &Framing,
    level: u8,
    argument: Option<&str>,
) -> bool {
    let (Ok(lines) | Err(lines)) = console::help(level, argument);
    send_lines(stream, framing, lines).await
}

async fn send_list(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &Session<'_>,
    argument: Option<&str>,
) -> bool {
    let list = console::list(&session.registry, argument == Some("uuids"));
    send_system_line(stream, framing, &list).await
}

fn send_say(session: &Session<'_>, message: &str) {
    if message.is_empty() {
        return;
    }
    let name = Component::text(&session.player.name);
    let mut tail = Vec::new();
    player_chat_tail(
        &mut tail,
        session.uuid,
        message,
        0,
        0,
        CHAT_TYPE_SAY_HOLDER,
        &name,
        None,
    );
    let tail: Arc<[u8]> = Arc::from(tail.into_boxed_slice());
    for handle in session.registry.players() {
        let _ = handle.sender.send(Outbound::PlayerChat(Arc::clone(&tail)));
    }
}

async fn send_message_command(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &Session<'_>,
    command: &str,
    name: &str,
) -> bool {
    let rest = remainder(command, name);
    let (selector, message) = match rest.split_once(char::is_whitespace) {
        Some((selector, message)) => (selector, message.trim_start()),
        None => (rest, ""),
    };
    if selector.is_empty() || message.is_empty() {
        return false;
    }
    let targets = resolve_targets(session, selector);
    if targets.is_empty() {
        let error = argument_error_component("argument.entity.notfound.player", selector);
        return send_system_line(stream, framing, &error).await;
    }

    let sender_name = Component::text(&session.player.name);
    let self_sender = session.registry.sender_of(session.uuid);
    for target in targets {
        let mut incoming = Vec::new();
        player_chat_tail(
            &mut incoming,
            session.uuid,
            message,
            0,
            0,
            CHAT_TYPE_MSG_INCOMING_HOLDER,
            &sender_name,
            None,
        );
        let incoming: Arc<[u8]> = Arc::from(incoming.into_boxed_slice());
        let _ = target.sender.send(Outbound::PlayerChat(incoming));

        if let Some(self_sender) = &self_sender {
            let target_name = Component::text(target.name.clone());
            let mut outgoing = Vec::new();
            player_chat_tail(
                &mut outgoing,
                session.uuid,
                message,
                0,
                0,
                CHAT_TYPE_MSG_OUTGOING_HOLDER,
                &sender_name,
                Some(&target_name),
            );
            let outgoing: Arc<[u8]> = Arc::from(outgoing.into_boxed_slice());
            let _ = self_sender.send(Outbound::PlayerChat(outgoing));
        }
    }
    false
}

fn resolve_targets(session: &Session<'_>, selector: &str) -> Vec<PlayerHandle> {
    select_players(
        session.registry.players(),
        session.uuid,
        session.player.pos,
        selector,
    )
}

fn select_players(
    players: Vec<PlayerHandle>,
    author_uuid: u128,
    author_pos: (f64, f64, f64),
    selector: &str,
) -> Vec<PlayerHandle> {
    match selector {
        "@a" => players,
        "@s" => players
            .into_iter()
            .filter(|handle| handle.uuid == author_uuid)
            .collect(),
        "@p" => {
            let (sx, _, sz) = author_pos;
            players
                .into_iter()
                .min_by(|a, b| {
                    let da = (a.x - sx).powi(2) + (a.z - sz).powi(2);
                    let db = (b.x - sx).powi(2) + (b.z - sz).powi(2);
                    da.total_cmp(&db)
                })
                .into_iter()
                .collect()
        }
        "@r" => players.into_iter().take(1).collect(),
        name => players
            .into_iter()
            .filter(|handle| handle.name == name)
            .collect(),
    }
}

fn mode_component(mode: i32) -> Component {
    let name = GameMode::from_game_type(mode)
        .map(GameMode::name)
        .unwrap_or("survival");
    Component::translate(format!("gameMode.{name}"))
}

async fn handle_gamemode(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    args: &str,
) -> bool {
    let mut parts = args.split_whitespace();
    let mode_token = parts.next().unwrap_or("");
    let target_token = parts.next();
    let mode = match parse_gamemode(mode_token) {
        Ok(mode) => mode,
        Err(_) => {
            let error = argument_error_component("argument.gamemode.invalid", mode_token);
            return send_system_line(stream, framing, &error).await;
        }
    };
    let targets = match target_token {
        Some(selector) => {
            let resolved = resolve_targets(session, selector);
            if resolved.is_empty() {
                let error = argument_error_component("argument.entity.notfound.player", selector);
                return send_system_line(stream, framing, &error).await;
            }
            resolved
        }
        None => match session
            .registry
            .players()
            .into_iter()
            .find(|handle| handle.uuid == session.uuid)
        {
            Some(handle) => vec![handle],
            None => return false,
        },
    };
    for target in targets {
        if apply_gamemode_to_target(stream, framing, session, &target, mode).await {
            return true;
        }
    }
    false
}

fn switch_gamemode(registry: &PlayerRegistry, uuid: u128, mode: i32) -> Option<Arc<[u8]>> {
    let GamemodeDecision::Changed { actions, .. } = registry.change_gamemode(uuid, mode) else {
        return None;
    };
    let frame = gamemode_list_frame(uuid, mode)?;
    for handle in registry.players() {
        if handle.uuid == uuid {
            continue;
        }
        let _ = handle.sender.send(Outbound::Frame(Arc::clone(&frame)));
    }
    emit_observer_actions(&actions);
    Some(frame)
}

fn gamemode_changed_for(target: &PlayerHandle, mode: i32, info_update: Arc<[u8]>) {
    let feedback = system_chat_frame(
        &Component::translate("gameMode.changed").with(Arg::Comp(Box::new(mode_component(mode)))),
    );
    let _ = target
        .sender
        .send(Outbound::Control(ControlMsg::SetGamemode {
            mode,
            info_update,
            feedback,
        }));
}

async fn apply_gamemode_to_target(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    target: &PlayerHandle,
    mode: i32,
) -> bool {
    let Some(frame) = switch_gamemode(&session.registry, target.uuid, mode) else {
        return false;
    };

    if target.uuid == session.uuid {
        if apply_set_gamemode(
            stream,
            framing,
            State::Play,
            &mut session.player,
            mode,
            &frame,
            None,
        )
        .await
        {
            return true;
        }
        let message = Component::translate("commands.gamemode.success.self")
            .with(Arg::Comp(Box::new(mode_component(mode))));
        send_system_line(stream, framing, &message).await
    } else {
        gamemode_changed_for(target, mode, frame);
        let message = Component::translate("commands.gamemode.success.other")
            .with(Arg::Str(target.name.clone()))
            .with(Arg::Comp(Box::new(mode_component(mode))));
        send_system_line(stream, framing, &message).await
    }
}

async fn handle_time(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    args: &str,
) -> bool {
    let (Ok(lines) | Err(lines)) = console::set_time(&session.registry, args);
    send_lines(stream, framing, lines).await
}

async fn handle_weather(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    args: &str,
) -> bool {
    let (Ok(lines) | Err(lines)) = console::set_weather(&session.registry, args);
    send_lines(stream, framing, lines).await
}

async fn handle_give(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    args: &str,
) -> bool {
    let gift = match console::parse_gift(args) {
        Ok(gift) => gift,
        Err(errors) => return send_lines(stream, framing, errors).await,
    };
    let targets = resolve_targets(session, &gift.selector);
    if targets.is_empty() {
        let error = argument_error_component("argument.entity.notfound.player", &gift.selector);
        return send_system_line(stream, framing, &error).await;
    }

    for target in &targets {
        if target.uuid == session.uuid {
            let updates = give_or_drop(session, gift.item.id, gift.count, gift.max_stack);
            if emit_slot_updates(stream, framing, State::Play, &mut session.player, updates).await {
                return true;
            }
        } else {
            let _ = target.sender.send(Outbound::Control(ControlMsg::Give {
                item: gift.item.id,
                count: gift.count,
            }));
        }
    }
    let feedback = console::gift_feedback(&gift, &targets);
    send_system_line(stream, framing, &feedback).await
}

async fn emit_slot_updates(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    player_state: &mut PlayerState,
    updates: Vec<player::SlotUpdate>,
) -> bool {
    let news = player_state.book_news();
    let frames: Vec<_> = updates
        .into_iter()
        .filter_map(|update| container_menu::inventory_frame(player_state, update))
        .collect();
    emit_book_frames(stream, framing, state, &news).await
        || emit_menu_frames(stream, framing, state, &frames).await
}

async fn emit_slot_writes(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    writes: &[SlotWrite],
) -> bool {
    for write in writes {
        if write_packet(
            stream,
            framing,
            state,
            play_cb::CONTAINER_SET_SLOT,
            &container_set_slot_payload(0, write.state, write.case, write.stack.clone()),
        )
        .await
        .is_err()
        {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ClickFrame {
    Slot {
        state_id: i32,
        slot: i16,
        stack: ItemStack,
    },
    Content {
        state_id: i32,
        stacks: Box<[ItemStack; 46]>,
        cursor: ItemStack,
    },
    Cursor {
        stack: ItemStack,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CloseFrame {
    PlayerInventory {
        index: i32,
        stack: ItemStack,
    },
    Slot {
        state_id: i32,
        slot: i16,
        stack: ItemStack,
    },
    Cursor {
        stack: ItemStack,
    },
}

impl CloseFrame {
    fn encode(&self) -> (i32, Vec<u8>) {
        match self {
            CloseFrame::PlayerInventory { index, stack } => (
                play_cb::SET_PLAYER_INVENTORY,
                set_player_inventory_payload(*index, stack.clone()),
            ),
            CloseFrame::Slot {
                state_id,
                slot,
                stack,
            } => (
                play_cb::CONTAINER_SET_SLOT,
                container_set_slot_payload(0, *state_id, *slot, stack.clone()),
            ),
            CloseFrame::Cursor { stack } => (
                play_cb::SET_CURSOR_ITEM,
                set_cursor_item_payload(stack.clone()),
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cause {
    Click(ClickType),
    Close,
    KeyboardDrop,
    CreativeDrop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Loss {
    stack: ItemStack,
    cause: Cause,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SlotWrite {
    state: i32,
    case: i16,
    stack: ItemStack,
}

impl PlayerState {
    fn drop_selected(&mut self, all: bool) -> Vec<Loss> {
        if self.mode == GameMode::Spectator {
            return Vec::new();
        }
        match self.take_from_main(all) {
            ItemStack::Empty => Vec::new(),
            stack => vec![Loss {
                stack,
                cause: Cause::KeyboardDrop,
            }],
        }
    }

    fn swap_offhand(&mut self) -> Vec<SlotWrite> {
        if self.mode == GameMode::Spectator {
            return Vec::new();
        }
        let case_main = 36 + self.inventory.selected as i16;
        if self.window_slot(case_main) == self.window_slot(45) {
            return Vec::new();
        }
        self.swap_main_offhand();
        let state_main = self.next_container_state_id();
        let main = SlotWrite {
            state: state_main,
            case: case_main,
            stack: self.window_slot(case_main),
        };
        let state_offhand = self.next_container_state_id();
        let offhand = SlotWrite {
            state: state_offhand,
            case: 45,
            stack: self.window_slot(45),
        };
        vec![main, offhand]
    }

    fn apply_creative_slot(&mut self, case: i16, stack: ItemStack) -> Vec<Loss> {
        if self.mode != GameMode::Creative {
            return Vec::new();
        }
        let valid = match &stack {
            ItemStack::Empty => true,
            ItemStack::Item {
                item,
                count,
                components,
            } => *count <= components.max_stack_size(*item),
        };
        if !valid {
            return Vec::new();
        }
        if (1..=45).contains(&case) {
            if (9..=44).contains(&case) {
                self.inventory
                    .set_creative_slot(GameMode::Creative, case, stack);
            } else {
                self.set_window_slot(case, stack);
            }
            return Vec::new();
        }
        if case < 0 {
            return match stack {
                ItemStack::Empty => Vec::new(),
                stack => vec![Loss {
                    stack,
                    cause: Cause::CreativeDrop,
                }],
            };
        }
        Vec::new()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ClickResponse {
    frames: Vec<ClickFrame>,
    losses: Vec<Loss>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct CloseResponse {
    frames: Vec<CloseFrame>,
    losses: Vec<Loss>,
}

fn click_response(player: &mut PlayerState, packet: &ContainerClick) -> ClickResponse {
    if packet.container_id != 0 {
        return ClickResponse::default();
    }
    if player.mode == GameMode::Spectator {
        let state_id = player.next_container_state_id();
        let stacks = Box::new(player.window_contents());
        let cursor = player.cursor();
        return ClickResponse {
            frames: vec![ClickFrame::Content {
                state_id,
                stacks,
                cursor,
            }],
            losses: Vec::new(),
        };
    }
    if packet.slot >= 46 {
        return ClickResponse::default();
    }
    let state_match = packet.state_id == player.container_state_id;
    let outcome = player.container_click(packet.slot, packet.button, packet.mode);
    let losses: Vec<Loss> = outcome
        .dropped
        .iter()
        .map(|stack| Loss {
            stack: stack.clone().into(),
            cause: Cause::Click(packet.mode),
        })
        .collect();
    let mut frames = result_frames(player, &outcome.results);
    if state_match {
        frames.extend(plan_applied_click(player, packet, &outcome));
    } else {
        let state_id = player.next_container_state_id();
        frames.push(ClickFrame::Content {
            state_id,
            stacks: Box::new(player.window_contents()),
            cursor: player.cursor(),
        });
    }
    ClickResponse { frames, losses }
}

fn result_frames(player: &mut PlayerState, results: &[ItemStack]) -> Vec<ClickFrame> {
    results
        .iter()
        .map(|stack| ClickFrame::Slot {
            state_id: player.next_container_state_id(),
            slot: craft_menu::RESULT_SLOT,
            stack: stack.clone(),
        })
        .collect()
}

fn plan_applied_click(
    player: &mut PlayerState,
    packet: &ContainerClick,
    outcome: &ClickOutcome,
) -> Vec<ClickFrame> {
    let mut frames = Vec::new();
    for k in 0i16..46 {
        let predicted = packet
            .changed_slots
            .iter()
            .rev()
            .find(|(slot, _)| *slot == k)
            .map(|(_, hashed)| hashed);
        let after = player.window_slot(k);
        let mismatch = match predicted {
            Some(hashed) => !hashed.matches(&after),
            None => outcome.changed.contains(&k),
        };
        if mismatch {
            let state_id = player.next_container_state_id();
            frames.push(ClickFrame::Slot {
                state_id,
                slot: k,
                stack: after,
            });
        }
    }
    if !packet.carried.matches(&player.cursor()) {
        frames.push(ClickFrame::Cursor {
            stack: player.cursor(),
        });
    }
    frames
}

fn close_response(player: &mut PlayerState) -> CloseResponse {
    let mut hidden = match player.menu.open.as_mut() {
        Some(open) => std::mem::take(&mut open.hidden),
        None => Vec::new(),
    };
    hidden.sort_unstable();
    let outcome = player.container_close();
    let mut frames = Vec::new();
    for (index, stack) in outcome.returned {
        frames.push(CloseFrame::PlayerInventory {
            index: index as i32,
            stack: stack.into(),
        });
    }
    for k in 0i16..=4 {
        if outcome.changed.contains(&k) {
            let state_id = player.next_container_state_id();
            frames.push(CloseFrame::Slot {
                state_id,
                slot: k,
                stack: ItemStack::Empty,
            });
        }
    }
    for slot in hidden {
        frames.push(CloseFrame::Slot {
            state_id: player.next_container_state_id(),
            slot,
            stack: player.window_slot(slot),
        });
    }
    if outcome.cursor_changed {
        frames.push(CloseFrame::Cursor {
            stack: ItemStack::Empty,
        });
    }
    let losses = outcome
        .dropped
        .iter()
        .map(|stack| Loss {
            stack: stack.clone().into(),
            cause: Cause::Close,
        })
        .collect();
    CloseResponse { frames, losses }
}

fn throw_losses(registry: &PlayerRegistry, player: &PlayerState, losses: &[Loss]) {
    for loss in losses {
        debug!(player = %player.name, cause = ?loss.cause, "objet jeté");
        registry.items.throw(
            player.bucket_eye(),
            player.yaw,
            player.pitch,
            loss.stack.clone(),
        );
    }
}

fn give_or_drop(
    session: &mut Session<'_>,
    item: i32,
    count: i32,
    max_stack: u8,
) -> Vec<player::SlotUpdate> {
    let before = session.player.inventory.total_of(item);
    let updates = session.player.give_item(item, count, max_stack);
    let mut left = count - (session.player.inventory.total_of(item) - before);
    if session.player.mode == GameMode::Creative || max_stack == 0 {
        return updates;
    }
    while left > 0 {
        let part = left.min(i32::from(max_stack));
        left -= part;
        session.registry.items.throw(
            session.player.bucket_eye(),
            session.player.yaw,
            session.player.pitch,
            ItemStack::new(item, part),
        );
    }
    updates
}

async fn pick_up_items(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    session: &mut Session<'_>,
) -> bool {
    if session.player.mode == GameMode::Spectator || session.player.survival.vitals.is_dead() {
        return false;
    }
    let registry = Arc::clone(&session.registry);
    let area = session.player.reach_box();
    let mut picked = false;
    let collector = session.entity_id;
    let items = registry.items.within_reach(&area, collector);
    let creative = session.player.mode == GameMode::Creative;
    let arrows = registry.arrows.within_reach(&area, collector, creative);
    let found = items.into_iter().map(|id| (id, false));
    for (id, planted) in found.chain(arrows.into_iter().map(|id| (id, true))) {
        let mut updates = Vec::new();
        let player = &mut session.player;
        let keep = |stack| {
            let (left, changed) = player.pick_up(stack);
            updates = changed;
            left
        };
        let taken = if planted {
            registry.arrows.take(id, collector, keep)
        } else {
            registry.items.take(id, collector, keep)
        };
        let Some(taken) = taken else {
            continue;
        };
        picked = true;
        let payload = take_item_entity_payload(id, collector, taken.amount);
        if write_packet(stream, framing, state, play_cb::TAKE_ITEM_ENTITY, &payload)
            .await
            .is_err()
            || emit_slot_updates(stream, framing, state, &mut session.player, updates).await
        {
            return true;
        }
        if let Some(frame) = taken.aftermath
            && stream.write_all(&frame).await.is_err()
        {
            return true;
        }
    }
    if picked {
        sync_equipment(session);
    }
    false
}

async fn emit_click_frames(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    frames: &[ClickFrame],
) -> bool {
    for frame in frames {
        let (id, payload) = match frame {
            ClickFrame::Slot {
                state_id,
                slot,
                stack,
            } => (
                play_cb::CONTAINER_SET_SLOT,
                container_set_slot_payload(0, *state_id, *slot, stack.clone()),
            ),
            ClickFrame::Content {
                state_id,
                stacks,
                cursor,
            } => (
                play_cb::CONTAINER_SET_CONTENT,
                container_set_content_payload(0, *state_id, &stacks[..], cursor.clone()),
            ),
            ClickFrame::Cursor { stack } => (
                play_cb::SET_CURSOR_ITEM,
                set_cursor_item_payload(stack.clone()),
            ),
        };
        if write_packet(stream, framing, state, id, &payload)
            .await
            .is_err()
        {
            return true;
        }
    }
    false
}

async fn emit_close_frames(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    frames: &[CloseFrame],
) -> bool {
    for frame in frames {
        let (id, payload) = frame.encode();
        if write_packet(stream, framing, state, id, &payload)
            .await
            .is_err()
        {
            return true;
        }
    }
    false
}

async fn handle_teleport(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    args: &str,
) -> bool {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    match tokens.len() {
        1 => teleport_self_to_destination(stream, framing, session, tokens[0]).await,
        2 => teleport_targets_to_destination(stream, framing, session, tokens[0], tokens[1]).await,
        3 => {
            teleport_self_to_location(stream, framing, session, [tokens[0], tokens[1], tokens[2]])
                .await
        }
        4 => {
            teleport_targets_to_location(
                stream,
                framing,
                session,
                tokens[0],
                [tokens[1], tokens[2], tokens[3]],
            )
            .await
        }
        _ => send_unknown_command(stream, framing, &format!("tp {args}")).await,
    }
}

async fn teleport_self_to_location(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    tokens: [&str; 3],
) -> bool {
    let base = (session.view.x, session.view.y, session.view.z);
    let pos = match teleport::eval_vec3(tokens, base) {
        Ok(pos) => pos,
        Err(_) => return send_coordinate_error(stream, framing).await,
    };
    if apply_teleport(
        stream,
        framing,
        State::Play,
        session,
        pos[0],
        pos[1],
        pos[2],
    )
    .await
    {
        return true;
    }
    let name = session.player.name.clone();
    send_system_line(stream, framing, &teleport::location_feedback(&name, 1, pos)).await
}

async fn teleport_self_to_destination(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    token: &str,
) -> bool {
    let players = session.registry.players();
    let dest = match teleport::resolve_destination(
        players,
        session.uuid,
        session.player.pos,
        token,
        &mut session.rng,
    ) {
        Ok(dest) => dest,
        Err(err) => return send_selector_error(stream, framing, err, token).await,
    };
    if apply_teleport(
        stream,
        framing,
        State::Play,
        session,
        dest.x,
        dest.y,
        dest.z,
    )
    .await
    {
        return true;
    }
    let name = session.player.name.clone();
    send_system_line(
        stream,
        framing,
        &teleport::entity_feedback(&name, 1, &dest.name),
    )
    .await
}

async fn teleport_targets_to_location(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    targets_token: &str,
    coords: [&str; 3],
) -> bool {
    let players = session.registry.players();
    let targets = match teleport::resolve_targets(
        players,
        session.uuid,
        session.player.pos,
        targets_token,
        &mut session.rng,
    ) {
        Ok(targets) => targets,
        Err(err) => return send_selector_error(stream, framing, err, targets_token).await,
    };
    let base = (session.view.x, session.view.y, session.view.z);
    let pos = match teleport::eval_vec3(coords, base) {
        Ok(pos) => pos,
        Err(_) => return send_coordinate_error(stream, framing).await,
    };
    let count = targets.len();
    let first_name = targets[0].name.clone();
    if apply_teleport_to_each(stream, framing, session, &targets, pos).await {
        return true;
    }
    send_system_line(
        stream,
        framing,
        &teleport::location_feedback(&first_name, count, pos),
    )
    .await
}

async fn teleport_targets_to_destination(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    targets_token: &str,
    dest_token: &str,
) -> bool {
    let targets = match teleport::resolve_targets(
        session.registry.players(),
        session.uuid,
        session.player.pos,
        targets_token,
        &mut session.rng,
    ) {
        Ok(targets) => targets,
        Err(err) => return send_selector_error(stream, framing, err, targets_token).await,
    };
    let dest = match teleport::resolve_destination(
        session.registry.players(),
        session.uuid,
        session.player.pos,
        dest_token,
        &mut session.rng,
    ) {
        Ok(dest) => dest,
        Err(err) => return send_selector_error(stream, framing, err, dest_token).await,
    };
    let pos = [dest.x, dest.y, dest.z];
    let count = targets.len();
    let first_name = targets[0].name.clone();
    if apply_teleport_to_each(stream, framing, session, &targets, pos).await {
        return true;
    }
    send_system_line(
        stream,
        framing,
        &teleport::entity_feedback(&first_name, count, &dest.name),
    )
    .await
}

async fn apply_teleport_to_each(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    targets: &[PlayerHandle],
    pos: [f64; 3],
) -> bool {
    for target in targets {
        if target.uuid == session.uuid {
            if apply_teleport(
                stream,
                framing,
                State::Play,
                session,
                pos[0],
                pos[1],
                pos[2],
            )
            .await
            {
                return true;
            }
        } else {
            let _ = target.sender.send(Outbound::Control(ControlMsg::Teleport {
                x: pos[0],
                y: pos[1],
                z: pos[2],
            }));
        }
    }
    false
}

async fn send_selector_error(
    stream: &mut TcpStream,
    framing: &Framing,
    err: teleport::SelectError,
    token: &str,
) -> bool {
    send_system_line(stream, framing, &selector_error(err, token)).await
}

fn selector_error(err: teleport::SelectError, token: &str) -> Component {
    let key = match err {
        teleport::SelectError::NotFound => "argument.entity.notfound.entity",
        teleport::SelectError::TooMany => "argument.entity.toomany",
        teleport::SelectError::Syntax => "argument.entity.selector.unknown",
    };
    argument_error_component(key, token)
}

async fn send_coordinate_error(stream: &mut TcpStream, framing: &Framing) -> bool {
    let component = argument_error_component("argument.pos.missing.double", "");
    send_system_line(stream, framing, &component).await
}

async fn run_keep_alive_action(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    ka: &mut KeepAliveState,
    config: &KeepAliveConfig,
) -> bool {
    match evaluate_keep_alive(ka, config, Instant::now()) {
        KeepAliveAction::None => false,
        KeepAliveAction::Send(id) => {
            let payload = keep_alive_payload(id);
            write_packet(stream, framing, state, play_cb::KEEP_ALIVE, &payload)
                .await
                .is_err()
        }
        KeepAliveAction::Timeout => {
            disconnect(stream, framing, state, REASON_KEEP_ALIVE_TIMEOUT).await;
            true
        }
    }
}

fn publish_orientation(session: &Session<'_>) {
    let (yaw, pitch, sneaking) = session.player.orientation();
    session
        .registry
        .set_orientation(session.uuid, yaw, pitch, sneaking);
}

fn mainhand_stack(player: &PlayerState) -> ItemStack {
    item_slot::stack_of(player.inventory.selected_item())
}

fn broadcast_swing(session: &Session<'_>) {
    swing(session, eating::Hand::Main);
}

fn swing(session: &Session<'_>, hand: eating::Hand) -> Option<Vec<u8>> {
    let style = fighter::swing_style(&session.player, hand.worn());
    let duration = u64::try_from(style.duration).unwrap_or(0);
    let (entity_id, senders) = session.registry.try_swing(session.uuid, duration)?;
    let payload = swing_animation_payload(entity_id, hand as i32, style.kind, style.duration);
    if !senders.is_empty()
        && let Some(frame) = frame_arc(play_cb::SWING_ANIMATION, &payload)
    {
        push_frame(&senders, &frame);
    }
    Some(payload)
}

fn crouch(session: &mut Session<'_>, sneaking: bool) {
    session.player.sneaking = sneaking;
    publish_orientation(session);
    session
        .registry
        .apply_crouch(session.uuid, sneaking, session.player.flying);
}

fn sync_equipment(session: &Session<'_>) {
    let main = mainhand_stack(&session.player);
    let off = session.player.window_slot(45);
    let registry = &session.registry;
    let shown = [
        registry.update_mainhand(session.uuid, main.clone()),
        registry.update_offhand(session.uuid, off.clone()),
    ];
    let mut pieces = Vec::new();
    let mut observers = Vec::new();
    for (shown, piece) in shown.into_iter().zip([(0, main), (1, off)]) {
        if let Some((_, senders)) = shown {
            pieces.push(piece);
            observers = senders;
        }
    }
    if !observers.is_empty()
        && let Some(frame) = frame_arc(
            play_cb::SET_EQUIPMENT,
            &set_equipment_payload(session.entity_id, &pieces),
        )
    {
        push_frame(&observers, &frame);
    }
}

async fn handle_play_packet(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    packet: Serverbound,
    ka: &mut KeepAliveState,
    session: &mut Session<'_>,
    now: Instant,
) -> bool {
    match packet {
        Serverbound::PlayAcceptTeleportation(accept) => {
            match session.awaiting_teleport {
                Some((expected, _)) if expected == accept.teleport_id => {
                    session.awaiting_teleport = None;
                    info!(teleport_id = accept.teleport_id, "téléportation confirmée");
                }
                _ => {
                    if accept.teleport_id == PLAY_TELEPORT_ID {
                        info!(teleport_id = accept.teleport_id, "apparition confirmée");
                    } else {
                        warn!(recu = accept.teleport_id, "téléportation obsolète ignorée");
                    }
                }
            }
            false
        }
        Serverbound::PlayerLoaded => {
            session.player.survival.vitals.finish_loading();
            info!("joueur chargé");
            false
        }
        Serverbound::PlayChunkBatchReceived(received) => {
            debug!(
                chunks_par_tick = received.desired_chunks_per_tick as f64,
                "lot de chunks reçu"
            );
            session.view.flow.answer(received.desired_chunks_per_tick);
            false
        }
        Serverbound::PlayKeepAlive(keep_alive) => {
            if let Some(elapsed) = ack_keep_alive(ka, keep_alive.id, now) {
                session
                    .registry
                    .set_latency(session.uuid, latency_ms_from(elapsed));
            }
            false
        }
        Serverbound::PlayMovePlayerPos(m) => {
            if session.awaiting_teleport.is_some() {
                return false;
            }
            let step = survival::Step::from_view(&session.view);
            session.view.apply_pos(&m);
            session.player.pos = (m.x, m.y, m.z);
            session
                .registry
                .set_position(session.uuid, m.x, m.y, m.z, on_ground_flag(m.flags));
            session.view.log_position("déplacement");
            if survival::moved(stream, framing, session, &step).await {
                return true;
            }
            follow_player(stream, framing, state, session).await
        }
        Serverbound::PlayMovePlayerPosRot(m) => {
            if session.awaiting_teleport.is_some() {
                return false;
            }
            if !(m.yaw.is_finite() && m.pitch.is_finite()) {
                debug!("rotation non finie ignorée");
                return false;
            }
            let step = survival::Step::from_view(&session.view);
            session.view.apply_pos_rot(&m);
            session.player.pos = (m.x, m.y, m.z);
            session.player.yaw = m.yaw;
            session.player.pitch = m.pitch;
            publish_orientation(session);
            session
                .registry
                .set_position(session.uuid, m.x, m.y, m.z, on_ground_flag(m.flags));
            session.view.log_position("déplacement et rotation");
            if survival::moved(stream, framing, session, &step).await {
                return true;
            }
            follow_player(stream, framing, state, session).await
        }
        Serverbound::PlayMovePlayerRot(m) => {
            if !(m.yaw.is_finite() && m.pitch.is_finite()) {
                debug!("rotation non finie ignorée");
                return false;
            }
            let step = survival::Step::from_view(&session.view);
            session.view.apply_rot(&m);
            session.player.yaw = m.yaw;
            session.player.pitch = m.pitch;
            publish_orientation(session);
            session
                .registry
                .set_ground(session.uuid, on_ground_flag(m.flags));
            session.view.log_position("rotation");
            survival::moved(stream, framing, session, &step).await
        }
        Serverbound::PlayMovePlayerStatus(m) => {
            let step = survival::Step::from_view(&session.view);
            session.view.apply_status(&m);
            session
                .registry
                .set_ground(session.uuid, on_ground_flag(m.flags));
            session.view.log_position("statut au sol");
            survival::moved(stream, framing, session, &step).await
        }
        Serverbound::PlayPlayerAbilities { flying } => {
            if session.player.mode.can_fly() {
                session.player.flying = flying;
                debug!(flying, mode = %session.player.mode, "vol mis à jour");
            } else {
                debug!(
                    flying,
                    mode = %session.player.mode,
                    "vol ignoré pour un mode sans vol"
                );
            }
            false
        }
        Serverbound::PlayPlayerAction(action) => match action.action {
            4 | 5 => {
                let losses = session.player.drop_selected(action.action == 4);
                throw_losses(&session.registry, &session.player, &losses);
                false
            }
            RELEASE_USE_ITEM => brandish::release(stream, framing, session).await,
            spear::STAB => spear::thrust(stream, framing, session).await,
            7 => {
                if session.player.mode != GameMode::Spectator {
                    session.player.survival.let_go();
                }
                let writes = session.player.swap_offhand();
                emit_slot_writes(stream, framing, state, &writes).await
            }
            _ => {
                digging::observe(session);
                let result = session.player.handle_player_action(session.world, action);
                digging::publish(&mut session.player, &session.registry, session.uuid);
                let worn = tool_wear::settle(session);
                scatter_containers(&session.registry, &result);
                emit_interaction(stream, framing, state, result).await
                    || tool_wear::show(stream, framing, session, worn).await
            }
        },
        Serverbound::PlayUseItemOn(use_item_on) => {
            let hand = use_item_on.hand;
            let result = session
                .player
                .handle_use_item_on(session.world, use_item_on);
            let placed = matches!(
                result,
                player::ActionResult::Respond { .. } | player::ActionResult::OpenMenu { .. }
            );
            if let player::ActionResult::OpenMenu { pos, .. } = result
                && open_block_menu(stream, framing, state, session, pos).await
            {
                return true;
            }
            scatter_containers(&session.registry, &result);
            if ignition::publish(stream, framing, state, session).await {
                return true;
            }
            let closed = emit_interaction(stream, framing, state, result).await
                || tending::publish(stream, framing, state, session).await;
            if !closed && hand == 0 && placed {
                broadcast_swing(session);
            }
            closed
        }
        Serverbound::PlayUseItem(use_item) => {
            brandish::face(session, &use_item);
            if eating::start(stream, framing, session, &use_item).await
                || brandish::start(stream, framing, session, &use_item).await
            {
                return true;
            }
            let result = session.player.handle_use_item(session.world, use_item);
            buckets::announce(session, &result);
            emit_use_item(stream, framing, state, &mut session.player, result).await
        }
        Serverbound::PlaySetCarriedItem(set) => {
            let before = session.player.inventory.selected;
            session.player.inventory.set_carried(set.slot);
            debug!(slot = set.slot, "case active mise à jour");
            before != session.player.inventory.selected
                && eating::change_slot(stream, framing, session).await
        }
        Serverbound::PlaySetCreativeModeSlot(set) => {
            if set.slot < 0 {
                if session.drop_throttler.count() >= CREATIVE_DROP_THRESHOLD {
                    debug!("jets créatifs trop rapides ignorés");
                    return false;
                }
                session.drop_throttler.increment();
            }
            let losses = session.player.apply_creative_slot(set.slot, set.stack);
            throw_losses(&session.registry, &session.player, &losses);
            debug!(slot = set.slot, "case créative mise à jour");
            let results = std::mem::take(&mut session.player.menu.results);
            let frames = result_frames(&mut session.player, &results);
            emit_click_frames(stream, framing, state, &frames).await
        }
        Serverbound::PlayPickItemFromBlock(pick) => {
            let result = session
                .player
                .handle_pick_item_from_block(session.world, pick);
            emit_pick(stream, framing, state, &mut session.player, result).await
        }
        Serverbound::PlayPlayerInput(input) => {
            crouch(session, input.sneaking());
            debug!(sneaking = session.player.sneaking, "entrée joueur");
            false
        }
        Serverbound::PlayPlayerCommand(command) => {
            match command.action {
                1 | 2 => melee::set_sprinting(session, command.action == 1),
                _ => debug!(
                    entity = command.entity_id,
                    action = command.action,
                    "commande joueur ignorée"
                ),
            }
            false
        }
        Serverbound::PlayClientInformation(info) => {
            session.player.skin = info.model_customisation;
            session.player.main_hand_left = info.main_hand == MAIN_HAND_LEFT;
            session.registry.apply_appearance_change(
                session.uuid,
                info.model_customisation,
                arm_of(info.main_hand == MAIN_HAND_LEFT),
            );
            let requested = info.view_distance;
            chunk_view::change_distance(stream, framing, state, session, requested).await
        }
        Serverbound::PlayPunch => {
            broadcast_swing(session);
            session.player.fighter.strength = 0;
            false
        }
        Serverbound::PlayAttack { entity_id } => {
            melee::attack(stream, framing, session, entity_id).await
        }
        Serverbound::PlayInteract(packet) => {
            touch::interact(stream, framing, session, packet).await
        }
        Serverbound::PlayClientTickEnd => {
            let motion = &mut session.player.fighter.motion;
            if motion.end_client_tick() {
                session.registry.update_drift(session.uuid, motion.known());
            }
            false
        }
        Serverbound::ContainerClick(click) if session.player.menu.open.is_some() => {
            let response = container_menu::click(&mut session.player, session.world, &click);
            throw_losses(&session.registry, &session.player, &response.losses);
            let (x, y, z) = session.player.pos;
            furnaces::release_experience(&session.registry, [x, y, z], &response.cooked);
            let cooked = response.cooked.keys().copied();
            session.player.book.award_used(cooked);
            let news = session.player.book_news();
            emit_book_frames(stream, framing, state, &news).await
                || emit_menu_frames(stream, framing, state, &response.frames).await
        }
        Serverbound::ContainerClick(click) => {
            let response = click_response(&mut session.player, &click);
            throw_losses(&session.registry, &session.player, &response.losses);
            let news = session.player.book_news();
            emit_book_frames(stream, framing, state, &news).await
                || emit_click_frames(stream, framing, state, &response.frames).await
        }
        Serverbound::ContainerClose(_) => close_menu(stream, framing, state, session).await,
        Serverbound::PlayClientCommand(action) => {
            respawn::handle_client_command(stream, framing, session, action).await
        }
        Serverbound::PlayChangeDifficulty(id) => {
            difficulty::handle_change(stream, framing, session, id).await
        }
        Serverbound::PlayLockDifficulty(locked) => {
            difficulty::handle_lock(stream, framing, session, locked).await
        }
        Serverbound::PlaceRecipe(request) => {
            let frames = container_menu::place(&mut session.player, session.world, &request);
            emit_menu_frames(stream, framing, state, &frames).await
        }
        Serverbound::ChangeBookSettings(change) => {
            session.player.book.configure(change);
            false
        }
        Serverbound::SeenRecipe(display) => {
            session.player.book.see(display);
            false
        }
        Serverbound::PlayIgnored { id } => {
            trace_packet("paquet play ignoré", State::Play, id, 0);
            false
        }
        other => {
            debug!(packet = ?other, "paquet play inattendu ignoré");
            false
        }
    }
}

async fn emit_menu_frames(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    frames: &[container_menu::MenuFrame],
) -> bool {
    for frame in frames {
        let (id, payload) = frame.encode();
        if write_packet(stream, framing, state, id, &payload)
            .await
            .is_err()
        {
            return true;
        }
    }
    false
}

async fn emit_book_frames(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    frames: &[recipe_book::BookFrame],
) -> bool {
    for (id, payload) in frames {
        if write_packet(stream, framing, state, *id, payload)
            .await
            .is_err()
        {
            return true;
        }
    }
    false
}

async fn close_menu(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    session: &mut Session<'_>,
) -> bool {
    let response = close_response(&mut session.player);
    throw_losses(&session.registry, &session.player, &response.losses);
    emit_close_frames(stream, framing, state, &response.frames).await
}

async fn force_close_menu(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    session: &mut Session<'_>,
    window_id: i32,
) -> bool {
    let frame = container_menu::MenuFrame::Close { window_id };
    emit_menu_frames(stream, framing, state, &[frame]).await
        || close_menu(stream, framing, state, session).await
}

async fn open_block_menu(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    session: &mut Session<'_>,
    pos: BlockPos,
) -> bool {
    if let Some(window_id) = session.player.menu.open.as_ref().map(|open| open.window_id)
        && force_close_menu(stream, framing, state, session, window_id).await
    {
        return true;
    }
    let frames = container_menu::open(&mut session.player, session.world, pos);
    emit_menu_frames(stream, framing, state, &frames).await
}

async fn sync_menu(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    session: &mut Session<'_>,
) -> bool {
    match container_menu::sync(&mut session.player, session.world) {
        container_menu::MenuSync::Current(frames) => {
            emit_menu_frames(stream, framing, state, &frames).await
        }
        container_menu::MenuSync::Invalid(window_id) => {
            force_close_menu(stream, framing, state, session, window_id).await
        }
    }
}

fn scatter_containers(registry: &PlayerRegistry, result: &player::ActionResult) {
    if let player::ActionResult::Respond { lost, .. } = result {
        for (pos, stack) in lost {
            registry.items.scatter(*pos, stack.clone());
        }
    }
}

async fn emit_interaction(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    result: player::ActionResult,
) -> bool {
    match result {
        player::ActionResult::ProtocolError => {
            disconnect(stream, framing, state, REASON_INVALID_SEQUENCE).await;
            true
        }
        player::ActionResult::Ignored => false,
        player::ActionResult::OpenMenu { ack, .. } => write_packet(
            stream,
            framing,
            state,
            play_cb::BLOCK_CHANGED_ACK,
            &block_changed_ack_payload(ack),
        )
        .await
        .is_err(),
        player::ActionResult::Respond { updates, ack, .. } => {
            for (pos, block_state) in updates {
                if write_packet(
                    stream,
                    framing,
                    state,
                    play_cb::BLOCK_UPDATE,
                    &block_update_payload(pos, block_state),
                )
                .await
                .is_err()
                {
                    return true;
                }
            }
            write_packet(
                stream,
                framing,
                state,
                play_cb::BLOCK_CHANGED_ACK,
                &block_changed_ack_payload(ack),
            )
            .await
            .is_err()
        }
    }
}

fn diffuse_block_changes(
    registry: &PlayerRegistry,
    world: &World,
    actor: u128,
    changed: &[BlockPos],
) {
    registry.diffuse_block_changes(actor, changed, |pos| {
        let block_state = world.state_at(pos.x, pos.y, pos.z) as i32;
        frame_arc(
            play_cb::BLOCK_UPDATE,
            &block_update_payload(pos, block_state),
        )
    });
}

async fn emit_pick(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    player_state: &mut PlayerState,
    result: player::PickResult,
) -> bool {
    match result {
        player::PickResult::Ignored => false,
        player::PickResult::Respond { slots, selected } => {
            for slot in slots {
                let state_id = player_state.next_container_state_id();
                if write_packet(
                    stream,
                    framing,
                    state,
                    play_cb::CONTAINER_SET_SLOT,
                    &container_set_slot_payload(0, state_id, slot.menu_slot, slot.stack),
                )
                .await
                .is_err()
                {
                    return true;
                }
            }
            write_packet(
                stream,
                framing,
                state,
                play_cb::SET_HELD_SLOT,
                &set_held_slot_payload(selected as i32),
            )
            .await
            .is_err()
        }
    }
}

async fn emit_use_item(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    player_state: &mut PlayerState,
    result: player::UseItemResult,
) -> bool {
    match result {
        player::UseItemResult::ProtocolError => {
            disconnect(stream, framing, state, REASON_INVALID_SEQUENCE).await;
            true
        }
        player::UseItemResult::Respond(response) => {
            for (pos, block_state) in response.updates {
                if write_packet(
                    stream,
                    framing,
                    state,
                    play_cb::BLOCK_UPDATE,
                    &block_update_payload(pos, block_state),
                )
                .await
                .is_err()
                {
                    return true;
                }
            }
            for slot in response.slots {
                let state_id = player_state.next_container_state_id();
                if write_packet(
                    stream,
                    framing,
                    state,
                    play_cb::CONTAINER_SET_SLOT,
                    &container_set_slot_payload(0, state_id, slot.menu_slot, slot.stack),
                )
                .await
                .is_err()
                {
                    return true;
                }
            }
            write_packet(
                stream,
                framing,
                state,
                play_cb::BLOCK_CHANGED_ACK,
                &block_changed_ack_payload(response.ack),
            )
            .await
            .is_err()
        }
    }
}

fn on_ground_flag(flags: u8) -> bool {
    flags & 0x01 != 0
}

fn frame_packet(framing: &Framing, id: i32, payload: &[u8]) -> Result<Vec<u8>, WriteError> {
    match framing {
        Framing::Uncompressed => build_packet(id, payload),
        Framing::Compressed(threshold) => build_compressed_packet(id, payload, *threshold),
    }
    .map_err(WriteError::Encode)
}

async fn write_packet(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    id: i32,
    payload: &[u8],
) -> Result<(), WriteError> {
    trace_packet("paquet émis", state, id, payload.len());
    let framed = frame_packet(framing, id, payload)?;
    stream.write_all(&framed).await.map_err(WriteError::Io)
}

async fn disconnect(stream: &mut TcpStream, framing: &Framing, state: State, reason: &str) {
    info!(reason, "déconnexion");
    let packet = match state {
        State::Login => Some((0x00, login_disconnect_payload(reason))),
        State::Configuration => Some((
            packet_ids::clientbound::DISCONNECT,
            config_disconnect_payload(reason),
        )),
        State::Play => Some((
            packet_ids::play::DISCONNECT,
            config_disconnect_payload(reason),
        )),
        State::Handshaking | State::Status => None,
    };
    close_with(stream, framing, state, packet).await;
}

async fn kick(stream: &mut TcpStream, framing: &Framing, reason: &Component) {
    info!(reason = ?reason.content, "déconnexion en jeu");
    let mut payload = Vec::new();
    write_nbt(&mut payload, reason);
    let packet = Some((packet_ids::play::DISCONNECT, payload));
    close_with(stream, framing, State::Play, packet).await;
}

async fn refuse_login(stream: &mut TcpStream, framing: &Framing, reason: &Component) {
    info!(reason = ?reason.content, "entrée refusée");
    let packet = Some((0x00, login_refusal_payload(reason)));
    close_with(stream, framing, State::Login, packet).await;
}

async fn close_silently(stream: &mut TcpStream, framing: &Framing, cause: &'static str) {
    info!(cause, "connexion fermée sans réponse");
    close_with(stream, framing, State::Login, None).await;
}

async fn expire_login(stream: &mut TcpStream, framing: &Framing, state: State) {
    match state {
        State::Login => refuse_login(stream, framing, &login::slow_login()).await,
        _ => disconnect(stream, framing, state, REASON_READ_TIMEOUT).await,
    }
}

async fn close_with(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    packet: Option<(i32, Vec<u8>)>,
) {
    let deadline = Instant::now() + CLOSE_BUDGET;
    let graceful = match packet {
        Some((id, payload)) => {
            let sent = timeout_at(deadline, async {
                write_packet(stream, framing, state, id, &payload).await?;
                stream.flush().await.map_err(WriteError::Io)?;
                Ok::<(), WriteError>(())
            })
            .await;
            match sent {
                Ok(Ok(())) => true,
                Ok(Err(err)) => {
                    warn!("disconnect write failed: {err}");
                    false
                }
                Err(_) => false,
            }
        }
        None => true,
    };

    if graceful {
        let _ = timeout_at(deadline, stream.shutdown()).await;
        drain(stream, deadline).await;
    }
}

async fn drain(stream: &mut TcpStream, deadline: Instant) {
    let mut scratch = [0u8; READ_CHUNK];
    let mut total = 0usize;
    while total < DRAIN_LIMIT {
        match timeout_at(deadline, stream.read(&mut scratch)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(n)) => total += n,
            Ok(Err(_)) => break,
            Err(_) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Arc, Outbound, PlayerHandle, PlayerRegistry, SuggestState, World, apply_gamemode_change,
        broadcast_gamemode_change, broadcast_latency, build_env_filter, record_suggestion,
        select_players, spawn_position,
    };
    use tokio::sync::mpsc::unbounded_channel;
    use verdigris_protocol::{
        decode_compressed_frame, play::packet_ids::clientbound as play_cb, read_var_int,
    };

    fn frame_bytes(outbound: Outbound) -> Arc<[u8]> {
        match outbound {
            Outbound::Frame(bytes) => bytes,
            other => panic!("attendu une trame, obtenu {other:?}"),
        }
    }

    fn dummy_handle(uuid: u128, name: &str, x: f64, z: f64) -> PlayerHandle {
        let (tx, _rx) = unbounded_channel();
        PlayerHandle {
            uuid,
            name: name.to_owned(),
            x,
            y: 0.0,
            z,
            sender: tx,
        }
    }

    fn action_byte(outbound: Outbound) -> (i32, u8) {
        let frame = frame_bytes(outbound);
        let (body, _) = decode_compressed_frame(&frame[..], super::compression::threshold())
            .unwrap()
            .unwrap();
        let (id, header) = read_var_int(&body).unwrap().unwrap();
        (id, body[header])
    }

    #[test]
    fn suggestion_place_keeps_only_last_request() {
        let mut suggest = SuggestState::new();
        for id in 1..=5 {
            record_suggestion(&mut suggest, 4, id, &format!("gamemode {id}"));
        }
        assert_eq!(suggest.pending, Some(5));
        assert_eq!(suggest.cmd, "gamemode 5");
    }

    #[test]
    fn suggestion_length_limits_depend_on_permission() {
        let mut op = SuggestState::new();
        record_suggestion(&mut op, 4, 1, &"a".repeat(32501));
        assert_eq!(op.pending, None, "niveau 4 refuse au-delà de 32500");

        let mut low_over = SuggestState::new();
        record_suggestion(&mut low_over, 0, 1, &"a".repeat(257));
        assert_eq!(low_over.pending, None, "niveau 0 refuse au-delà de 256");

        let mut low_ok = SuggestState::new();
        record_suggestion(&mut low_ok, 0, 2, &"a".repeat(256));
        assert_eq!(low_ok.pending, Some(2), "niveau 0 accepte 256");
    }

    #[test]
    fn spawn_sits_on_the_flat_ground() {
        let world = World::flat().unwrap();
        assert_eq!(spawn_position(&world), [0.5, -60.0, 0.5]);
    }

    #[test]
    fn spawn_sits_on_solid_not_on_fluid() {
        use verdigris_protocol::{
            ChunkColumn, ChunkGenerator, block_index, default_state_of_name, plains_biome_id,
        };

        struct OceanGenerator {
            stone: u16,
            water: u16,
            biome: u16,
        }

        impl ChunkGenerator for OceanGenerator {
            fn generate(&self, _chunk_x: i32, _chunk_z: i32) -> ChunkColumn {
                let mut column = ChunkColumn::empty(self.biome);
                for lz in 0..16usize {
                    for lx in 0..16usize {
                        for j in 0..=24usize {
                            column.sections[j / 16].states[block_index(lx, j % 16, lz)] =
                                self.stone;
                        }
                        for j in 25..=126usize {
                            column.sections[j / 16].states[block_index(lx, j % 16, lz)] =
                                self.water;
                        }
                    }
                }
                column
            }
        }

        let generator = OceanGenerator {
            stone: default_state_of_name("minecraft:stone").unwrap() as u16,
            water: default_state_of_name("minecraft:water").unwrap() as u16,
            biome: plains_biome_id().unwrap() as u16,
        };
        let world = World::new(Box::new(generator));
        assert_eq!(spawn_position(&world), [0.5, -39.0, 0.5]);
    }

    #[test]
    fn broadcast_gamemode_change_skips_the_excluded_player() {
        let registry = Arc::new(PlayerRegistry::new("Verdigris", 20));
        let (tx_a, mut rx_a) = unbounded_channel::<Outbound>();
        let (tx_b, mut rx_b) = unbounded_channel::<Outbound>();
        registry.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        registry.register(2, 11, (1.5, -60.0, 2.5), "Bob".to_owned(), 0, 0, tx_b);

        broadcast_gamemode_change(&registry, 2, 3, 2);

        let frame_a = rx_a.try_recv().expect("Alice reçoit la diffusion");
        assert_eq!(action_byte(frame_a), (play_cb::PLAYER_INFO_UPDATE, 0x04));
        assert!(
            rx_b.try_recv().is_err(),
            "le joueur exclu ne reçoit pas la diffusion"
        );
    }

    #[test]
    fn apply_gamemode_change_updates_everyone_once_then_is_silent_when_unchanged() {
        let registry = Arc::new(PlayerRegistry::new("Verdigris", 20));
        let (tx_a, mut rx_a) = unbounded_channel::<Outbound>();
        let (tx_b, mut rx_b) = unbounded_channel::<Outbound>();
        registry.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        registry.register(2, 11, (1.5, -60.0, 2.5), "Bob".to_owned(), 1, 0, tx_b);

        apply_gamemode_change(&registry, 2, 3);
        assert_eq!(
            action_byte(rx_a.try_recv().expect("Alice reçoit")),
            (play_cb::PLAYER_INFO_UPDATE, 0x04)
        );
        assert_eq!(
            action_byte(rx_b.try_recv().expect("Bob reçoit")),
            (play_cb::PLAYER_INFO_UPDATE, 0x04)
        );

        apply_gamemode_change(&registry, 2, 3);
        assert!(rx_a.try_recv().is_err(), "mode identique: aucun paquet");
        assert!(rx_b.try_recv().is_err(), "mode identique: aucun paquet");
    }

    #[test]
    fn select_players_resolves_name_self_and_unknown() {
        let players = vec![
            dummy_handle(1, "Alice", 0.0, 0.0),
            dummy_handle(2, "Bob", 10.0, 0.0),
        ];
        let by_name = select_players(players.clone(), 2, (10.0, 0.0, 0.0), "Alice");
        assert_eq!(by_name.len(), 1);
        assert_eq!(by_name[0].uuid, 1);

        let myself = select_players(players.clone(), 2, (10.0, 0.0, 0.0), "@s");
        assert_eq!(myself.len(), 1);
        assert_eq!(myself[0].uuid, 2);

        let unknown = select_players(players, 2, (10.0, 0.0, 0.0), "Zed");
        assert!(unknown.is_empty(), "nom inconnu: aucune cible");
    }

    #[test]
    fn latency_broadcast_uses_the_latency_action() {
        let registry = Arc::new(PlayerRegistry::new("Verdigris", 20));
        let (tx_a, mut rx_a) = unbounded_channel::<Outbound>();
        registry.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        registry.set_latency(1, 42);

        broadcast_latency(&registry);

        let frame = rx_a.try_recv().expect("latence diffusée au joueur");
        assert_eq!(action_byte(frame), (play_cb::PLAYER_INFO_UPDATE, 0x10));
    }

    #[test]
    fn invalid_filter_falls_back_to_info() {
        let invalid = build_env_filter(Some("!!!nope"));
        let default = build_env_filter(None);
        assert_eq!(invalid.to_string(), default.to_string());
    }

    #[test]
    fn gen_permits_are_at_least_one() {
        assert!(super::chunk_gen_permits() >= 1);
    }

    #[test]
    fn valid_filter_is_preserved() {
        assert_eq!(build_env_filter(Some("debug")).to_string(), "debug");
    }

    mod inventory_sync {
        use crate::player::{Inventory, ItemSlot, SPAWN};
        use crate::{
            Cause, ClickFrame, CloseFrame, Loss, PlayerState, SlotWrite, click_response,
            close_response,
        };
        use verdigris_protocol::{
            ClickType, ContainerClick, GameMode, HashedStack, ItemStack, item_id_of_name,
        };

        fn id(name: &str) -> i32 {
            item_id_of_name(name).unwrap()
        }
        fn dirt() -> i32 {
            id("minecraft:dirt")
        }
        fn stone() -> i32 {
            id("minecraft:stone")
        }
        fn helmet() -> i32 {
            id("minecraft:diamond_helmet")
        }
        fn pumpkin() -> i32 {
            id("minecraft:carved_pumpkin")
        }

        fn cell(item: i32, count: i32) -> Option<ItemSlot> {
            Some(ItemSlot::new(item, count))
        }
        fn stack(item: i32, count: i32) -> ItemStack {
            ItemStack::new(item, count)
        }
        fn hashed(item: i32, count: i32) -> HashedStack {
            HashedStack::Item {
                item,
                count,
                added: Vec::new(),
                removed: Vec::new(),
            }
        }
        fn player(mode: GameMode) -> PlayerState {
            PlayerState::with_inventory(mode, SPAWN, Inventory::new())
        }
        fn click(
            state_id: i32,
            slot: i16,
            button: i8,
            mode: ClickType,
            changed: Vec<(i16, HashedStack)>,
            carried: HashedStack,
        ) -> ContainerClick {
            ContainerClick {
                container_id: 0,
                state_id,
                slot,
                button,
                mode,
                changed_slots: changed,
                carried,
            }
        }

        fn pearl() -> i32 {
            id("minecraft:ender_pearl")
        }

        #[test]
        fn u1_keyboard_drop_removes_and_reports() {
            let mut p = player(GameMode::Survival);
            p.inventory.slots[0] = cell(dirt(), 64);
            assert_eq!(
                p.drop_selected(false),
                vec![Loss {
                    stack: stack(dirt(), 1),
                    cause: Cause::KeyboardDrop,
                }]
            );
            assert_eq!(p.inventory.slots[0], cell(dirt(), 63));
            assert_eq!(
                p.drop_selected(true),
                vec![Loss {
                    stack: stack(dirt(), 63),
                    cause: Cause::KeyboardDrop,
                }]
            );
            assert_eq!(p.inventory.slots[0], None);
            p.inventory.slots[0] = cell(dirt(), 1);
            assert_eq!(
                p.drop_selected(false),
                vec![Loss {
                    stack: stack(dirt(), 1),
                    cause: Cause::KeyboardDrop,
                }]
            );
            assert_eq!(p.inventory.slots[0], None);
            assert!(p.drop_selected(false).is_empty());
            assert!(p.drop_selected(true).is_empty());
            assert_eq!(p.container_state_id, 0);

            let mut third = player(GameMode::Survival);
            third.inventory.selected = 3;
            third.inventory.slots[3] = cell(stone(), 5);
            assert_eq!(
                third.drop_selected(true),
                vec![Loss {
                    stack: stack(stone(), 5),
                    cause: Cause::KeyboardDrop,
                }]
            );
            assert_eq!(third.inventory.slots[3], None);
        }

        #[test]
        fn u2_modes_mirror_survival_except_spectator() {
            for mode in [GameMode::Creative, GameMode::Adventure] {
                let mut p = player(mode);
                p.inventory.slots[0] = cell(dirt(), 2);
                assert_eq!(
                    p.drop_selected(false),
                    vec![Loss {
                        stack: stack(dirt(), 1),
                        cause: Cause::KeyboardDrop,
                    }]
                );
                assert_eq!(p.inventory.slots[0], cell(dirt(), 1));

                let mut q = player(mode);
                q.inventory.slots[0] = cell(dirt(), 3);
                assert_eq!(q.swap_offhand().len(), 2);
                assert_eq!(q.menu.offhand, cell(dirt(), 3));
                assert_eq!(q.inventory.slots[0], None);
            }

            let mut spec = player(GameMode::Spectator);
            spec.inventory.slots[0] = cell(dirt(), 5);
            spec.menu.offhand = cell(stone(), 1);
            assert!(spec.drop_selected(false).is_empty());
            assert!(spec.drop_selected(true).is_empty());
            assert!(spec.swap_offhand().is_empty());
            assert_eq!(spec.inventory.slots[0], cell(dirt(), 5));
            assert_eq!(spec.menu.offhand, cell(stone(), 1));
            assert_eq!(spec.container_state_id, 0);
        }

        #[test]
        fn u3_swap_offhand_cases() {
            let mut a = player(GameMode::Survival);
            assert!(a.swap_offhand().is_empty());
            assert_eq!(a.container_state_id, 0);

            let mut b = player(GameMode::Survival);
            b.inventory.selected = 2;
            b.menu.offhand = cell(pearl(), 16);
            b.container_state_id = 45;
            assert_eq!(
                b.swap_offhand(),
                vec![
                    SlotWrite {
                        state: 46,
                        case: 38,
                        stack: stack(pearl(), 16),
                    },
                    SlotWrite {
                        state: 47,
                        case: 45,
                        stack: ItemStack::Empty,
                    },
                ]
            );
            assert_eq!(b.inventory.slots[2], cell(pearl(), 16));
            assert_eq!(b.menu.offhand, None);

            let mut c = player(GameMode::Survival);
            c.inventory.slots[0] = cell(dirt(), 10);
            assert_eq!(
                c.swap_offhand(),
                vec![
                    SlotWrite {
                        state: 1,
                        case: 36,
                        stack: ItemStack::Empty,
                    },
                    SlotWrite {
                        state: 2,
                        case: 45,
                        stack: stack(dirt(), 10),
                    },
                ]
            );

            let mut d = player(GameMode::Survival);
            d.inventory.slots[0] = cell(dirt(), 10);
            d.menu.offhand = cell(stone(), 3);
            assert_eq!(
                d.swap_offhand(),
                vec![
                    SlotWrite {
                        state: 1,
                        case: 36,
                        stack: stack(stone(), 3),
                    },
                    SlotWrite {
                        state: 2,
                        case: 45,
                        stack: stack(dirt(), 10),
                    },
                ]
            );
            assert_eq!(d.inventory.slots[0], cell(stone(), 3));
            assert_eq!(d.menu.offhand, cell(dirt(), 10));

            let mut e = player(GameMode::Survival);
            e.inventory.slots[0] = cell(dirt(), 10);
            e.menu.offhand = cell(dirt(), 10);
            assert!(e.swap_offhand().is_empty());
            assert_eq!(e.container_state_id, 0);

            let mut f = player(GameMode::Survival);
            f.inventory.slots[0] = cell(dirt(), 10);
            f.menu.offhand = cell(dirt(), 5);
            assert_eq!(f.swap_offhand().len(), 2);
            assert_eq!(f.inventory.slots[0], cell(dirt(), 5));
            assert_eq!(f.menu.offhand, cell(dirt(), 10));

            let mut g = player(GameMode::Survival);
            g.inventory.slots[0] = cell(dirt(), 1);
            g.container_state_id = 32767;
            let writes = g.swap_offhand();
            assert_eq!(writes[0].state, 0);
            assert_eq!(writes[1].state, 1);

            let mut cur = player(GameMode::Survival);
            cur.inventory.slots[0] = cell(dirt(), 1);
            cur.menu.cursor = cell(stone(), 7);
            let _ = cur.swap_offhand();
            assert_eq!(cur.menu.cursor, cell(stone(), 7));
        }

        #[test]
        fn u4_well_predicted_click_is_silent_after_shortcuts() {
            let mut p = player(GameMode::Survival);
            p.inventory.slots[0] = cell(dirt(), 10);
            let _ = p.drop_selected(false);
            let packet = click(
                0,
                36,
                0,
                ClickType::Pickup,
                vec![(36, HashedStack::Empty)],
                hashed(dirt(), 9),
            );
            assert!(click_response(&mut p, &packet).frames.is_empty());

            let mut q = player(GameMode::Survival);
            q.inventory.slots[0] = cell(dirt(), 5);
            let _ = q.swap_offhand();
            let current = q.container_state_id;
            let packet = click(
                current,
                45,
                0,
                ClickType::Pickup,
                vec![(45, HashedStack::Empty)],
                hashed(dirt(), 5),
            );
            assert!(click_response(&mut q, &packet).frames.is_empty());
        }

        #[test]
        fn u5_creative_slot_writes_accepted_cases() {
            let mut p = player(GameMode::Creative);
            for case in [1i16, 5, 8, 9, 44, 45, 36] {
                assert!(
                    p.apply_creative_slot(case, stack(dirt(), 1)).is_empty(),
                    "case {case}"
                );
                assert_eq!(p.window_slot(case), stack(dirt(), 1), "case {case}");
            }
            assert!(p.apply_creative_slot(9, ItemStack::Empty).is_empty());
            assert_eq!(p.window_slot(9), ItemStack::Empty);
            assert_eq!(p.container_state_id, 0);
        }

        #[test]
        fn u6_creative_slot_rejections() {
            for mode in [GameMode::Survival, GameMode::Adventure, GameMode::Spectator] {
                let mut p = player(mode);
                assert!(p.apply_creative_slot(9, stack(dirt(), 1)).is_empty());
                assert!(p.apply_creative_slot(-1, stack(dirt(), 1)).is_empty());
                assert_eq!(p.window_slot(9), ItemStack::Empty);
            }
            let mut c = player(GameMode::Creative);
            for case in [0i16, 46, 100] {
                assert!(c.apply_creative_slot(case, stack(dirt(), 1)).is_empty());
            }
            for s in 0i16..46 {
                assert_eq!(c.window_slot(s), ItemStack::Empty, "case {s}");
            }
            assert_eq!(c.container_state_id, 0);
        }

        #[test]
        fn u7_creative_negative_case_drops_valid_stack() {
            let mut p = player(GameMode::Creative);
            assert_eq!(
                p.apply_creative_slot(-1, stack(dirt(), 64)),
                vec![Loss {
                    stack: stack(dirt(), 64),
                    cause: Cause::CreativeDrop,
                }]
            );
            assert_eq!(
                p.apply_creative_slot(-999, stack(dirt(), 1)),
                vec![Loss {
                    stack: stack(dirt(), 1),
                    cause: Cause::CreativeDrop,
                }]
            );
            assert!(p.apply_creative_slot(-1, ItemStack::Empty).is_empty());
            assert!(p.apply_creative_slot(-1, stack(pearl(), 17)).is_empty());
            for s in 0i16..46 {
                assert_eq!(p.window_slot(s), ItemStack::Empty, "case {s}");
            }
            assert_eq!(p.container_state_id, 0);
        }

        #[test]
        fn u2a_perfect_prediction_yields_no_frames() {
            let mut player = player(GameMode::Survival);
            player.inventory.slots[9] = cell(dirt(), 10);
            let packet = click(
                0,
                9,
                0,
                ClickType::Pickup,
                vec![(9, HashedStack::Empty)],
                hashed(dirt(), 10),
            );
            let response = click_response(&mut player, &packet);
            assert!(response.frames.is_empty());
            assert!(response.losses.is_empty());
        }

        #[test]
        fn u2b_missing_prediction_corrects_slot_and_cursor() {
            let mut player = player(GameMode::Survival);
            player.inventory.slots[9] = cell(dirt(), 10);
            let packet = click(0, 9, 0, ClickType::Pickup, Vec::new(), HashedStack::Empty);
            let response = click_response(&mut player, &packet);
            assert_eq!(
                response.frames,
                vec![
                    ClickFrame::Slot {
                        state_id: 1,
                        slot: 9,
                        stack: ItemStack::Empty,
                    },
                    ClickFrame::Cursor {
                        stack: stack(dirt(), 10),
                    },
                ]
            );
            assert_eq!(player.container_state_id, 1);
        }

        #[test]
        fn u2c_client_lie_on_untouched_slot_is_corrected() {
            let mut player = player(GameMode::Survival);
            player.inventory.slots[9] = cell(dirt(), 10);
            player.inventory.slots[10] = cell(stone(), 5);
            let packet = click(
                0,
                9,
                0,
                ClickType::Pickup,
                vec![(9, HashedStack::Empty), (10, hashed(stone(), 99))],
                hashed(dirt(), 10),
            );
            let response = click_response(&mut player, &packet);
            assert_eq!(
                response.frames,
                vec![ClickFrame::Slot {
                    state_id: 1,
                    slot: 10,
                    stack: stack(stone(), 5),
                }]
            );
        }

        #[test]
        fn u2d_duplicate_changed_slots_last_entry_wins() {
            let mut player = player(GameMode::Survival);
            player.inventory.slots[9] = cell(dirt(), 10);
            let packet = click(
                0,
                9,
                0,
                ClickType::Pickup,
                vec![(9, hashed(dirt(), 10)), (9, HashedStack::Empty)],
                hashed(dirt(), 10),
            );
            let response = click_response(&mut player, &packet);
            assert!(response.frames.is_empty());
        }

        #[test]
        fn u2e_out_of_range_changed_slot_is_ignored() {
            let mut player = player(GameMode::Survival);
            player.inventory.slots[9] = cell(dirt(), 10);
            let packet = click(
                0,
                9,
                0,
                ClickType::Pickup,
                vec![(100, hashed(dirt(), 1)), (9, HashedStack::Empty)],
                hashed(dirt(), 10),
            );
            let response = click_response(&mut player, &packet);
            assert!(response.frames.is_empty());
        }

        #[test]
        fn u2f_swap_corrects_both_slots() {
            let mut player = player(GameMode::Survival);
            player.inventory.slots[9] = cell(stone(), 5);
            player.inventory.slots[0] = cell(dirt(), 10);
            let packet = click(0, 9, 0, ClickType::Swap, Vec::new(), HashedStack::Empty);
            let response = click_response(&mut player, &packet);
            assert_eq!(
                response.frames,
                vec![
                    ClickFrame::Slot {
                        state_id: 1,
                        slot: 9,
                        stack: stack(dirt(), 10),
                    },
                    ClickFrame::Slot {
                        state_id: 2,
                        slot: 36,
                        stack: stack(stone(), 5),
                    },
                ]
            );
        }

        #[test]
        fn u2g_quick_move_full_prediction_yields_no_frames() {
            let mut player = player(GameMode::Survival);
            player.inventory.slots[9] = cell(dirt(), 64);
            let packet = click(
                0,
                9,
                0,
                ClickType::QuickMove,
                vec![(9, HashedStack::Empty), (36, hashed(dirt(), 64))],
                HashedStack::Empty,
            );
            let response = click_response(&mut player, &packet);
            assert!(response.frames.is_empty());
        }

        #[test]
        fn u2h_cursor_only_change_has_no_state() {
            let mut player = player(GameMode::Creative);
            player.inventory.slots[9] = cell(dirt(), 3);
            let packet = click(0, 9, 0, ClickType::Clone, Vec::new(), HashedStack::Empty);
            let response = click_response(&mut player, &packet);
            assert_eq!(
                response.frames,
                vec![ClickFrame::Cursor {
                    stack: stack(dirt(), 64),
                }]
            );
            assert_eq!(player.container_state_id, 0);
        }

        #[test]
        fn u3_counter_advances_once_per_corrected_slot() {
            let mut player = player(GameMode::Survival);
            player.inventory.slots[9] = cell(stone(), 5);
            player.inventory.slots[0] = cell(dirt(), 10);
            let packet = click(0, 9, 0, ClickType::Swap, Vec::new(), HashedStack::Empty);
            let _ = click_response(&mut player, &packet);
            assert_eq!(player.container_state_id, 2);
        }

        #[test]
        fn u4a_state_mismatch_resyncs_with_single_content() {
            let mut player = player(GameMode::Survival);
            player.inventory.slots[9] = cell(dirt(), 10);
            player.container_state_id = 5;
            let packet = click(3, 9, 0, ClickType::Pickup, Vec::new(), HashedStack::Empty);
            let response = click_response(&mut player, &packet);
            assert_eq!(
                response.frames,
                vec![ClickFrame::Content {
                    state_id: 6,
                    stacks: Box::new([const { ItemStack::Empty }; 46]),
                    cursor: stack(dirt(), 10),
                }]
            );
        }

        #[test]
        fn u4b_state_mismatch_content_wraps_to_zero() {
            let mut player = player(GameMode::Survival);
            player.inventory.slots[9] = cell(dirt(), 10);
            player.container_state_id = 32767;
            let packet = click(0, 9, 0, ClickType::Pickup, Vec::new(), HashedStack::Empty);
            let response = click_response(&mut player, &packet);
            match &response.frames[..] {
                [ClickFrame::Content { state_id, .. }] => assert_eq!(*state_id, 0),
                other => panic!("attendu un seul CONTENT, obtenu {other:?}"),
            }
        }

        #[test]
        fn u5a_wrong_container_id_is_inert() {
            let mut player = player(GameMode::Survival);
            player.inventory.slots[9] = cell(dirt(), 10);
            player.container_state_id = 7;
            let mut packet = click(7, 9, 0, ClickType::Pickup, Vec::new(), HashedStack::Empty);
            packet.container_id = 5;
            let response = click_response(&mut player, &packet);
            assert!(response.frames.is_empty());
            assert!(response.losses.is_empty());
            assert_eq!(player.container_state_id, 7);
            assert_eq!(player.inventory.slots[9], cell(dirt(), 10));
        }

        #[test]
        fn u5b_slot_past_window_is_inert() {
            for slot in [46i16, 127, i16::MAX] {
                let mut player = player(GameMode::Survival);
                player.menu.cursor = cell(dirt(), 5);
                player.container_state_id = 3;
                let packet = click(
                    3,
                    slot,
                    0,
                    ClickType::Pickup,
                    Vec::new(),
                    HashedStack::Empty,
                );
                let response = click_response(&mut player, &packet);
                assert!(response.frames.is_empty(), "case {slot}");
                assert_eq!(player.container_state_id, 3, "case {slot}");
                assert_eq!(player.menu.cursor, cell(dirt(), 5), "case {slot}");
            }
        }

        #[test]
        fn u5c_negative_slot_reaches_the_engine() {
            let mut player = player(GameMode::Survival);
            player.menu.cursor = cell(dirt(), 5);
            let packet = click(0, -5, 0, ClickType::Pickup, Vec::new(), HashedStack::Empty);
            let response = click_response(&mut player, &packet);
            assert_eq!(
                response.frames,
                vec![ClickFrame::Cursor {
                    stack: stack(dirt(), 5),
                }]
            );
        }

        #[test]
        fn u5d_spectator_resyncs_without_applying() {
            let mut player = player(GameMode::Spectator);
            player.inventory.slots[9] = cell(dirt(), 10);
            player.menu.cursor = cell(stone(), 1);
            let packet = click(0, 9, 0, ClickType::Pickup, Vec::new(), HashedStack::Empty);
            let response = click_response(&mut player, &packet);
            match &response.frames[..] {
                [
                    ClickFrame::Content {
                        state_id,
                        stacks,
                        cursor,
                    },
                ] => {
                    assert_eq!(*state_id, 1);
                    assert_eq!(stacks[9], stack(dirt(), 10));
                    assert_eq!(*cursor, stack(stone(), 1));
                }
                other => panic!("attendu un seul CONTENT, obtenu {other:?}"),
            }
            assert_eq!(player.inventory.slots[9], cell(dirt(), 10));
            assert_eq!(player.menu.cursor, cell(stone(), 1));
            assert_eq!(player.container_state_id, 1);
        }

        #[test]
        fn u6a_throw_drops_in_both_modes() {
            for mode in [GameMode::Survival, GameMode::Creative] {
                let mut player = player(mode);
                player.inventory.slots[9] = cell(dirt(), 10);
                let packet = click(
                    0,
                    9,
                    0,
                    ClickType::Throw,
                    vec![(9, hashed(dirt(), 9))],
                    HashedStack::Empty,
                );
                let response = click_response(&mut player, &packet);
                assert_eq!(
                    response.losses,
                    vec![crate::Loss {
                        stack: stack(dirt(), 1),
                        cause: Cause::Click(ClickType::Throw),
                    }]
                );
                assert!(response.frames.is_empty(), "{mode:?}");
            }
        }

        #[test]
        fn u6b_drop_cursor_outside_is_a_loss() {
            let mut player = player(GameMode::Survival);
            player.menu.cursor = cell(dirt(), 5);
            let packet = click(
                0,
                -999,
                0,
                ClickType::Pickup,
                Vec::new(),
                HashedStack::Empty,
            );
            let response = click_response(&mut player, &packet);
            assert_eq!(
                response.losses,
                vec![crate::Loss {
                    stack: stack(dirt(), 5),
                    cause: Cause::Click(ClickType::Pickup),
                }]
            );
            assert!(response.frames.is_empty());
        }

        #[test]
        fn u6c_swap_overflow_drops_in_survival_only() {
            let build = |mode| {
                let mut player = player(mode);
                player.inventory.slots[0] = cell(pumpkin(), 64);
                for slot in player.inventory.slots.iter_mut().skip(1) {
                    *slot = cell(stone(), 64);
                }
                player.menu.armor[0] = cell(helmet(), 1);
                player
            };

            let mut survival = build(GameMode::Survival);
            let packet = click(0, 5, 0, ClickType::Swap, Vec::new(), HashedStack::Empty);
            let response = click_response(&mut survival, &packet);
            assert_eq!(
                response.losses,
                vec![crate::Loss {
                    stack: stack(helmet(), 1),
                    cause: Cause::Click(ClickType::Swap),
                }]
            );

            let mut creative = build(GameMode::Creative);
            let packet = click(0, 5, 0, ClickType::Swap, Vec::new(), HashedStack::Empty);
            let response = click_response(&mut creative, &packet);
            assert!(response.losses.is_empty());
        }

        #[test]
        fn u7a_close_returns_cursor_and_crafting() {
            let mut player = player(GameMode::Survival);
            player.menu.cursor = cell(dirt(), 5);
            player.menu.crafting[0] = cell(stone(), 3);
            player.menu.crafting[1] = cell(dirt(), 2);
            let response = close_response(&mut player);
            assert_eq!(
                response.frames,
                vec![
                    CloseFrame::PlayerInventory {
                        index: 0,
                        stack: stack(dirt(), 5),
                    },
                    CloseFrame::PlayerInventory {
                        index: 1,
                        stack: stack(stone(), 3),
                    },
                    CloseFrame::PlayerInventory {
                        index: 0,
                        stack: stack(dirt(), 7),
                    },
                    CloseFrame::Slot {
                        state_id: 1,
                        slot: 1,
                        stack: ItemStack::Empty,
                    },
                    CloseFrame::Slot {
                        state_id: 2,
                        slot: 2,
                        stack: ItemStack::Empty,
                    },
                    CloseFrame::Cursor {
                        stack: ItemStack::Empty,
                    },
                ]
            );
            assert!(response.losses.is_empty());
        }

        #[test]
        fn u7b_close_drops_when_inventory_full() {
            let mut player = player(GameMode::Survival);
            for cellule in player.inventory.slots.iter_mut() {
                *cellule = cell(stone(), 64);
            }
            player.menu.cursor = cell(dirt(), 5);
            let response = close_response(&mut player);
            assert_eq!(
                response.frames,
                vec![CloseFrame::Cursor {
                    stack: ItemStack::Empty,
                }]
            );
            assert_eq!(
                response.losses,
                vec![crate::Loss {
                    stack: stack(dirt(), 5),
                    cause: Cause::Close,
                }]
            );
        }

        #[test]
        fn u7c_close_empty_window_is_inert() {
            let mut player = player(GameMode::Survival);
            let response = close_response(&mut player);
            assert!(response.frames.is_empty());
            assert!(response.losses.is_empty());
        }

        #[test]
        fn u7d_close_crafting_without_cursor() {
            let mut player = player(GameMode::Survival);
            player.menu.crafting[0] = cell(dirt(), 3);
            let response = close_response(&mut player);
            assert_eq!(
                response.frames,
                vec![
                    CloseFrame::PlayerInventory {
                        index: 0,
                        stack: stack(dirt(), 3),
                    },
                    CloseFrame::Slot {
                        state_id: 1,
                        slot: 1,
                        stack: ItemStack::Empty,
                    },
                ]
            );
        }

        #[test]
        fn u7e_close_cursor_only() {
            let mut player = player(GameMode::Survival);
            player.menu.cursor = cell(dirt(), 5);
            let response = close_response(&mut player);
            assert_eq!(
                response.frames,
                vec![
                    CloseFrame::PlayerInventory {
                        index: 0,
                        stack: stack(dirt(), 5),
                    },
                    CloseFrame::Cursor {
                        stack: ItemStack::Empty,
                    },
                ]
            );
        }
    }
}
