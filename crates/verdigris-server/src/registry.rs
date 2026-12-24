use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedSender;
use verdigris_protocol::combat::AttributeSnapshot;
use verdigris_protocol::level_packets::Explosion;
use verdigris_protocol::survival::SHARED_FLAG_ON_FIRE;
use verdigris_protocol::{
    BlockPos, Component, EntityDataValue, EntitySnapshot, GameMode, HumanoidArm, ItemStack,
    ListedPlayer, LoginRules, Pose, ProfileProperty, TrackedState, chebyshev, chunk_coord,
    frame_entity_pass, set_entity_data_payload, set_time_payload,
};
use verdigris_worldgen::lcg::Lcg;

use crate::access::AccessLists;
use crate::arrows::Arrows;
use crate::assault::{Assault, Verdict};
use crate::chunk_view::Distances;
use crate::closing::Closing;
use crate::commands::{Desk, Visit};
use crate::core_link::CoreLink;
use crate::creatures::Creatures;
use crate::crossbow::Cues;
use crate::difficulty::{Difficulty, DifficultyState};
use crate::experience::Experience;
use crate::item_entity::ItemEntities;
use crate::login::LoginPolicy;
use crate::login_control::Seats;
use crate::orb_entity::ExperienceOrbs;
use crate::orb_physics::Magnet;
use crate::playerdata::PlayerStore;
use crate::presence::distance_squared;
use crate::rules::{GameRules, Rule};
use crate::sequences::Sequences;
use crate::simulation::explosion::Blast;
use crate::simulation::tnt::Primer;
use crate::smash::Wave;
use crate::surroundings::{Posture, Stance};
use crate::teleport::seed_rng;
use crate::tending::Chores;
use crate::time::{Clock, OVERWORLD_CLOCK, THE_END_CLOCK, move_to_marker};
use crate::vitals::{DamageSource, MAX_AIR, MAX_HEALTH};
use crate::weather::Weather;

mod fighters;
mod heavens;
mod level_data;
mod sheets;

use heavens::Heavens;
use level_data::LevelData;
pub(crate) use sheets::Sheet;

pub const TIME_BROADCAST_INTERVAL: i64 = 20;
const MOST_RANDOM_TICKS: usize = 16_384;

struct ClockState {
    game_time: i64,
    clocks: [Clock; 2],
    weather: Weather,
    dice: Lcg,
}

impl ClockState {
    fn new() -> Self {
        ClockState {
            game_time: 0,
            clocks: [Clock::START; 2],
            weather: Weather::default(),
            dice: Lcg::from_seed(seed_rng() as i64),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Outbound {
    Frame(Arc<[u8]>),
    PlayerChat(Arc<[u8]>),
    Control(ControlMsg),
}

#[derive(Debug, Clone)]
pub enum ControlMsg {
    SetPermission {
        level: u8,
    },
    Save {
        done: UnboundedSender<bool>,
    },
    Disconnect {
        reason: Box<Component>,
    },
    Hurt {
        source: DamageSource,
        amount: f32,
        assault: Option<Arc<Assault>>,
    },
    Shove(Wave),
    Outcome {
        ticket: u64,
        verdict: Verdict,
    },
    Shock {
        explosion: Explosion,
        push: Option<[f64; 3]>,
    },
    Visit(Visit),
}

pub type OutboundSender = UnboundedSender<Outbound>;

pub const TRACK_RANGE_BLOCKS: f64 = 128.0;
const CRACK_RANGE_BLOCKS: f64 = 32.0;
const SPECTATOR_GAME_MODE: i32 = 3;

pub fn accepts_swing(last_start: Option<u64>, now: u64, duration: u64) -> bool {
    match last_start {
        None => true,
        Some(start) => {
            let elapsed = now.saturating_sub(start);
            elapsed == 0 || elapsed > duration / 2
        }
    }
}

const META_FLAGS: u8 = 0;
const META_AIR: u8 = 1;
const META_POSE: u8 = 6;
const META_LIVING_FLAGS: u8 = 8;
const META_HEALTH: u8 = 9;
const META_ARM: u8 = 15;
const META_SKIN: u8 = 16;
const CROUCH_FLAG: u8 = 0x02;
const SPRINT_FLAG: u8 = 0x08;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PublicVitals {
    pub health: f32,
    pub air: i32,
    pub burning: bool,
    pub using_item: u8,
}

impl PublicVitals {
    pub fn healthy() -> Self {
        PublicVitals {
            health: MAX_HEALTH,
            air: MAX_AIR,
            burning: false,
            using_item: 0,
        }
    }

    pub(crate) fn entries(self) -> Vec<(u8, EntityDataValue)> {
        let mut entries = PlayerMeta::new().replace_vitals(self);
        if self.health == MAX_HEALTH {
            entries.push((META_HEALTH, EntityDataValue::Float(self.health)));
        }
        entries
    }
}

#[derive(Debug, Clone, Copy)]
struct PlayerMeta {
    flags: u8,
    pose: Pose,
    vitals: PublicVitals,
    arm: HumanoidArm,
    skin: u8,
    dirty: u32,
}

impl PlayerMeta {
    fn new() -> Self {
        PlayerMeta {
            flags: 0,
            pose: Pose::Standing,
            vitals: PublicVitals::healthy(),
            arm: HumanoidArm::Right,
            skin: 0,
            dirty: 0,
        }
    }

    fn non_default_entries(&self, out: &mut Vec<(u8, EntityDataValue)>) {
        out.clear();
        if self.flags != 0 {
            out.push((META_FLAGS, EntityDataValue::Byte(self.flags as i8)));
        }
        if self.vitals.air != MAX_AIR {
            out.push((META_AIR, EntityDataValue::VarInt(self.vitals.air)));
        }
        if self.pose != Pose::Standing {
            out.push((META_POSE, EntityDataValue::Pose(self.pose)));
        }
        if self.vitals.using_item != 0 {
            let flags = self.vitals.using_item as i8;
            out.push((META_LIVING_FLAGS, EntityDataValue::Byte(flags)));
        }
        out.push((META_HEALTH, EntityDataValue::Float(self.vitals.health)));
        if self.arm != HumanoidArm::Right {
            out.push((META_ARM, EntityDataValue::HumanoidArm(self.arm)));
        }
        out.push((META_SKIN, EntityDataValue::Byte(self.skin as i8)));
    }

    fn replace_vitals(&mut self, next: PublicVitals) -> Vec<(u8, EntityDataValue)> {
        let mut changed = Vec::new();
        if next.burning != self.vitals.burning {
            self.flags ^= SHARED_FLAG_ON_FIRE;
            changed.push((META_FLAGS, EntityDataValue::Byte(self.flags as i8)));
        }
        if next.air != self.vitals.air {
            changed.push((META_AIR, EntityDataValue::VarInt(next.air)));
        }
        if next.using_item != self.vitals.using_item {
            let flags = next.using_item as i8;
            changed.push((META_LIVING_FLAGS, EntityDataValue::Byte(flags)));
        }
        if next.health != self.vitals.health {
            changed.push((META_HEALTH, EntityDataValue::Float(next.health)));
        }
        self.vitals = next;
        changed
    }

    fn dirty_entries(&self, out: &mut Vec<(u8, EntityDataValue)>) {
        out.clear();
        if self.dirty & (1 << META_FLAGS) != 0 {
            out.push((META_FLAGS, EntityDataValue::Byte(self.flags as i8)));
        }
        if self.dirty & (1 << META_POSE) != 0 {
            out.push((META_POSE, EntityDataValue::Pose(self.pose)));
        }
        if self.dirty & (1 << META_ARM) != 0 {
            out.push((META_ARM, EntityDataValue::HumanoidArm(self.arm)));
        }
        if self.dirty & (1 << META_SKIN) != 0 {
            out.push((META_SKIN, EntityDataValue::Byte(self.skin as i8)));
        }
    }
}

static NEXT_ENTITY_ID: AtomicI32 = AtomicI32::new(1);

pub fn allocate_entity_id() -> i32 {
    NEXT_ENTITY_ID.fetch_add(1, Ordering::Relaxed)
}

struct Slot {
    rank: i32,
    name: String,
    properties: Arc<[ProfileProperty]>,
    game_mode: i32,
    latency_ms: i32,
    entity_id: i32,
    x: f64,
    y: f64,
    z: f64,
    drift: [f64; 3],
    yaw: f32,
    pitch: f32,
    sneaking: bool,
    posture: Posture,
    on_ground: bool,
    ready: bool,
    tracked: TrackedState,
    sent_chunks: HashSet<(i32, i32)>,
    coming_chunks: HashSet<(i32, i32)>,
    observers: HashSet<i32>,
    meta: PlayerMeta,
    mainhand: ItemStack,
    offhand: ItemStack,
    experience: Experience,
    armor: [ItemStack; 4],
    attributes: Vec<AttributeSnapshot>,
    last_swing_start_tick: Option<u64>,
    digging: Option<BlockPos>,
    permission_level: u8,
    address: Option<IpAddr>,
    sender: OutboundSender,
}

impl Slot {
    fn snapshot(&self) -> EntitySnapshot {
        EntitySnapshot {
            x: self.x,
            y: self.y,
            z: self.z,
            yaw: self.yaw,
            pitch: self.pitch,
            head_yaw: self.yaw,
            on_ground: self.on_ground,
        }
    }

    fn sees_cracks_at(&self, pos: BlockPos) -> bool {
        let dx = f64::from(pos.x) - self.x;
        let dy = f64::from(pos.y) - self.y;
        let dz = f64::from(pos.z) - self.z;
        dx * dx + dy * dy + dz * dz < CRACK_RANGE_BLOCKS * CRACK_RANGE_BLOCKS
    }
}

pub struct Arrival {
    pub uuid: u128,
    pub entity_id: i32,
    pub spawn: (f64, f64, f64),
    pub name: String,
    pub properties: Arc<[ProfileProperty]>,
    pub game_mode: i32,
    pub latency_ms: i32,
    pub sender: OutboundSender,
}

pub struct RegisterSnapshot {
    pub existing: Vec<ListedPlayer>,
    pub other_senders: Vec<OutboundSender>,
}

#[derive(Clone)]
pub struct PlayerHandle {
    pub uuid: u128,
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub sender: OutboundSender,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EntitySpawn {
    pub entity_id: i32,
    pub uuid: u128,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw_byte: u8,
    pub pitch_byte: u8,
    pub meta_payload: Vec<u8>,
    pub mainhand: ItemStack,
    pub offhand: ItemStack,
    pub armor: [ItemStack; 4],
    pub attributes: Vec<AttributeSnapshot>,
}

pub struct ObserverActions {
    pub sender: OutboundSender,
    pub removed: Vec<i32>,
    pub entered: Vec<EntitySpawn>,
    pub moved: Vec<Arc<[u8]>>,
}

pub struct MetaUpdate {
    pub payload: Vec<u8>,
    pub targets: Vec<OutboundSender>,
}

pub struct TickOutput {
    pub actions: Vec<ObserverActions>,
    pub meta: Vec<MetaUpdate>,
}

pub struct Withdrawal {
    pub observers: Vec<OutboundSender>,
    pub seen: Vec<i32>,
}

pub struct Departure {
    pub entity_id: i32,
    pub digging: Option<BlockPos>,
    pub name: String,
    pub observers: Vec<OutboundSender>,
    pub witnesses: Vec<OutboundSender>,
    pub remaining: Vec<OutboundSender>,
}

pub enum GamemodeDecision {
    Unchanged,
    Changed {
        previous: i32,
        mode: i32,
        actions: Vec<ObserverActions>,
    },
}

struct ReadyInfo {
    uuid: u128,
    entity_id: i32,
    x: f64,
    z: f64,
    game_mode: i32,
}

fn is_vulnerable(game_mode: i32) -> bool {
    let mode = GameMode::from_game_type(game_mode);
    mode.is_some_and(|mode| matches!(mode, GameMode::Survival | GameMode::Adventure))
}

fn is_spectator(game_mode: i32) -> bool {
    game_mode == SPECTATOR_GAME_MODE
}

#[inline]
pub fn broadcast_to(viewer_spectator: bool, target_spectator: bool) -> bool {
    if viewer_spectator {
        true
    } else {
        !target_spectator
    }
}

fn within_range(a: &ReadyInfo, b: &ReadyInfo) -> bool {
    let dx = a.x - b.x;
    let dz = a.z - b.z;
    dx * dx + dz * dz <= TRACK_RANGE_BLOCKS * TRACK_RANGE_BLOCKS
}

fn voit(viewer: &ReadyInfo, viewer_sent: &HashSet<(i32, i32)>, target: &ReadyInfo) -> bool {
    within_range(viewer, target)
        && viewer_sent.contains(&(chunk_coord(target.x), chunk_coord(target.z)))
        && broadcast_to(
            is_spectator(viewer.game_mode),
            is_spectator(target.game_mode),
        )
}

fn entity_spawn_of(
    slot: &Slot,
    uuid: u128,
    scratch: &mut Vec<(u8, EntityDataValue)>,
) -> EntitySpawn {
    let (x, y, z) = slot.tracked.base_position();
    slot.meta.non_default_entries(scratch);
    let meta_payload = set_entity_data_payload(slot.entity_id, scratch);
    EntitySpawn {
        entity_id: slot.entity_id,
        uuid,
        x,
        y,
        z,
        yaw_byte: slot.tracked.base_yaw_byte(),
        pitch_byte: slot.tracked.base_pitch_byte(),
        meta_payload,
        mainhand: slot.mainhand.clone(),
        offhand: slot.offhand.clone(),
        armor: slot.armor.clone(),
        attributes: slot.attributes.clone(),
    }
}

fn observer_senders(slots: &HashMap<u128, Slot>, observers: &HashSet<i32>) -> Vec<OutboundSender> {
    slots
        .values()
        .filter(|slot| observers.contains(&slot.entity_id))
        .map(|slot| slot.sender.clone())
        .collect()
}

pub(crate) struct Bystander {
    pub(crate) uuid: u128,
    pub(crate) stance: Stance,
}

pub struct Watcher<'a> {
    pub entity_id: i32,
    pub uuid: u128,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub posture: Posture,
    pub sneaking: bool,
    pub drift: [f64; 3],
    pub attracts_orbs: bool,
    pub hunted: bool,
    pub alive: bool,
    pub hands: [i32; 2],
    pub simulation_distance: i32,
    pub sent_chunks: &'a HashSet<(i32, i32)>,
    pub coming_chunks: &'a HashSet<(i32, i32)>,
    pub sender: &'a OutboundSender,
}

fn item_in(hand: &ItemStack) -> i32 {
    match hand {
        ItemStack::Item { item, .. } => *item,
        ItemStack::Empty => 0,
    }
}

impl Watcher<'_> {
    pub fn simulates(&self, chunk: (i32, i32)) -> bool {
        let center = (chunk_coord(self.x), chunk_coord(self.z));
        chebyshev(center, chunk) <= self.simulation_distance
    }

    pub fn magnet(&self) -> Option<Magnet> {
        self.attracts_orbs.then_some(Magnet {
            id: self.entity_id,
            feet: [self.x, self.y, self.z],
            eye_height: self.posture.eye_height() as f32,
            alive: self.alive,
        })
    }
}

pub struct PlayerRegistry {
    pub(crate) items: ItemEntities,
    pub(crate) seats: Seats,
    pub(crate) core: CoreLink,
    pub(crate) desk: Desk,
    pub(crate) orbs: ExperienceOrbs,
    pub(crate) creatures: Creatures,
    pub(crate) arrows: Arrows,
    pub(crate) cues: Cues,
    pub(crate) login: LoginPolicy,
    pub(crate) primers: Mutex<Vec<Primer>>,
    pub(crate) blasts: Mutex<Vec<Blast>>,
    pub(crate) chores: Chores,
    pub(crate) sequences: Sequences,
    pub(crate) rules: Arc<GameRules>,
    heavens: Heavens,
    level: LevelData,
    slots: Mutex<HashMap<u128, Slot>>,
    motd: String,
    max_players: i32,
    ops: Vec<String>,
    default_permission: u8,
    op_level: u8,
    default_gamemode: Mutex<GameMode>,
    pub(crate) forces_gamemode: bool,
    player_store: Option<Arc<PlayerStore>>,
    level_dir: Option<PathBuf>,
    access: Option<Arc<AccessLists>>,
    departed: Arc<Notify>,
    pub(crate) closing: Closing,
    tick_counter: AtomicU64,
    clock: Mutex<ClockState>,
    difficulty: Mutex<DifficultyState>,
    distances: Distances,
}

impl PlayerRegistry {
    pub fn new(motd: &str, max_players: i32) -> Self {
        let ops = std::env::var(crate::player::OPS_ENV)
            .ok()
            .map(|raw| {
                raw.split(',')
                    .map(|entry| entry.trim().to_owned())
                    .filter(|entry| !entry.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let default_permission = crate::player::resolve_permission(
            "",
            None,
            std::env::var(crate::player::DEFAULT_PERMISSION_ENV)
                .ok()
                .as_deref(),
        );
        PlayerRegistry::with_permissions(motd, max_players, ops, default_permission)
    }

    pub fn with_permissions(
        motd: &str,
        max_players: i32,
        ops: Vec<String>,
        default_permission: u8,
    ) -> Self {
        let departed = Arc::default();
        PlayerRegistry {
            items: ItemEntities::new(),
            seats: Seats::default(),
            core: CoreLink::new(),
            desk: Desk::new(),
            orbs: ExperienceOrbs::new(),
            creatures: Creatures::new(),
            arrows: Arrows::new(),
            cues: Cues::default(),
            login: LoginPolicy::default(),
            primers: Mutex::default(),
            blasts: Mutex::default(),
            chores: Chores::default(),
            sequences: Sequences::default(),
            rules: Arc::default(),
            heavens: Heavens::default(),
            level: LevelData::default(),
            slots: Mutex::new(HashMap::new()),
            motd: motd.to_owned(),
            max_players,
            ops,
            default_permission,
            op_level: crate::player::OP_PERMISSION_LEVEL,
            default_gamemode: Mutex::new(crate::player::read_gamemode()),
            forces_gamemode: false,
            player_store: None,
            level_dir: None,
            access: None,
            closing: Closing::watched_by(&departed),
            departed,
            tick_counter: AtomicU64::new(0),
            clock: Mutex::new(ClockState::new()),
            difficulty: Mutex::new(DifficultyState::default()),
            distances: Distances::default(),
        }
    }

    pub fn with_gamemode(self, mode: GameMode) -> Self {
        self.set_default_gamemode(mode);
        self
    }

    pub fn with_forced_gamemode(mut self, forced: bool) -> Self {
        self.forces_gamemode = forced;
        self
    }

    pub fn with_difficulty(self, value: Difficulty) -> Self {
        self.difficulty.lock().unwrap().value = value;
        self
    }

    pub fn with_distances(mut self, view: i32, simulation: i32) -> Self {
        self.distances = Distances::new(view, simulation);
        self
    }

    pub(crate) fn distances(&self) -> Distances {
        self.distances
    }

    pub fn with_rule(self, rule: Rule, value: i32) -> Self {
        self.rules.set(rule, value);
        self
    }

    pub(crate) fn with_rules(mut self, rules: Arc<GameRules>) -> Self {
        self.rules = rules;
        self
    }

    pub fn with_random_tick_speed(self, speed: usize) -> Self {
        let speed = i32::try_from(speed).unwrap_or(i32::MAX);
        self.with_rule(Rule::RandomTickSpeed, speed)
    }

    pub(crate) fn random_tick_speed(&self) -> usize {
        let speed = self.rules.number(Rule::RandomTickSpeed);
        usize::try_from(speed).map_or(0, |speed| speed.min(MOST_RANDOM_TICKS))
    }

    pub(crate) fn login_rules(&self) -> LoginRules {
        LoginRules {
            reduced_debug: self.rules.allows(Rule::ReducedDebugInfo),
            death_screen: !self.rules.allows(Rule::ImmediateRespawn),
            limited_crafting: self.rules.allows(Rule::LimitedCrafting),
        }
    }

    pub fn with_natural_spawning(mut self) -> Self {
        self.creatures.go_wild();
        self
    }

    pub fn with_level_dir(mut self, world: &Path, locked: bool) -> Self {
        self.level_dir = Some(world.to_owned());
        self.difficulty.lock().unwrap().locked = locked;
        self
    }

    pub(crate) fn level_dir(&self) -> Option<PathBuf> {
        self.level_dir.clone()
    }

    pub fn with_op_level(mut self, level: u8) -> Self {
        self.op_level = level;
        self
    }

    pub fn with_player_store(mut self, store: PlayerStore) -> Self {
        self.player_store = Some(Arc::new(store));
        self
    }

    pub(crate) fn with_login(mut self, login: LoginPolicy) -> Self {
        self.login = login;
        self
    }

    pub fn player_store(&self) -> Option<Arc<PlayerStore>> {
        self.player_store.clone()
    }

    pub fn with_access(mut self, access: AccessLists) -> Self {
        self.access = Some(Arc::new(access));
        self
    }

    pub fn level_of(&self, uuid: u128, name: &str) -> u8 {
        self.access
            .as_ref()
            .and_then(|access| access.op(uuid))
            .map_or_else(|| self.permission_for(name), |op| op.level)
    }

    pub fn remember(&self, uuid: u128, name: &str) {
        if let Some(access) = &self.access {
            access.remember(uuid, name);
        }
    }

    pub fn owns(&self, uuid: u128, entity_id: i32) -> bool {
        self.slots
            .lock()
            .unwrap()
            .get(&uuid)
            .is_some_and(|slot| slot.entity_id == entity_id)
    }

    pub(crate) fn access(&self) -> Option<&Arc<AccessLists>> {
        self.access.as_ref()
    }

    pub(crate) fn uuids(&self) -> Vec<u128> {
        self.slots.lock().unwrap().keys().copied().collect()
    }

    pub(crate) fn session_of(&self, uuid: u128) -> Option<(i32, OutboundSender)> {
        self.slots
            .lock()
            .unwrap()
            .get(&uuid)
            .map(|slot| (slot.entity_id, slot.sender.clone()))
    }

    pub async fn wait_empty(&self) {
        self.wait_until(|| self.count() == 0 && self.closing.is_over())
            .await;
    }

    pub(crate) async fn wait_until(&self, reached: impl Fn() -> bool) {
        let mut departed = std::pin::pin!(self.departed.notified());
        loop {
            departed.as_mut().enable();
            if reached() {
                return;
            }
            departed.as_mut().await;
            departed.set(self.departed.notified());
        }
    }

    pub fn default_gamemode(&self) -> GameMode {
        *self.default_gamemode.lock().unwrap()
    }

    pub(crate) fn set_default_gamemode(&self, mode: GameMode) {
        *self.default_gamemode.lock().unwrap() = mode;
    }

    pub fn difficulty(&self) -> DifficultyState {
        *self.difficulty.lock().unwrap()
    }

    pub fn update_difficulty(
        &self,
        change: impl FnOnce(&mut DifficultyState) -> bool,
    ) -> Option<DifficultyState> {
        let mut state = self.difficulty.lock().unwrap();
        change(&mut state).then_some(*state)
    }

    pub(crate) fn is_named_op(&self, name: &str) -> bool {
        self.ops
            .iter()
            .any(|entry| entry.eq_ignore_ascii_case(name))
    }

    pub(crate) fn is_op(&self, uuid: u128, name: &str) -> bool {
        self.is_named_op(name)
            || self
                .access
                .as_ref()
                .is_some_and(|access| access.op(uuid).is_some())
    }

    pub(crate) fn op_level(&self) -> u8 {
        self.op_level
    }

    pub fn permission_for(&self, name: &str) -> u8 {
        if self.is_named_op(name) {
            self.op_level
        } else {
            self.default_permission
        }
    }

    pub fn current_tick(&self) -> u64 {
        self.tick_counter.load(Ordering::Relaxed)
    }

    pub fn tick_time(&self) -> (i64, bool) {
        let mut clock = self.clock.lock().unwrap();
        clock.game_time = clock.game_time.wrapping_add(1);
        if self.rules.allows(Rule::AdvanceTime) {
            clock.clocks.iter_mut().for_each(Clock::advance);
        }
        let broadcast = clock.game_time % TIME_BROADCAST_INTERVAL == 0;
        (clock.game_time, broadcast)
    }

    pub fn time_snapshot(&self) -> (i64, i64, i64) {
        let clock = self.clock.lock().unwrap();
        let [overworld, the_end] = clock.clocks.map(|clock| clock.total);
        (clock.game_time, overworld, the_end)
    }

    pub(crate) fn clocks_payload(&self) -> Vec<u8> {
        let clock = self.clock.lock().unwrap();
        let clocks = [OVERWORLD_CLOCK, THE_END_CLOCK];
        let advances = self.rules.allows(Rule::AdvanceTime);
        let told = clocks.map(|index| clock.clocks[index].told(index, advances));
        set_time_payload(clock.game_time, &told)
    }

    pub(crate) fn with_clock<T>(
        &self,
        index: usize,
        change: impl FnOnce(&mut Clock) -> T,
    ) -> (T, Vec<u8>) {
        let mut clock = self.clock.lock().unwrap();
        let done = change(&mut clock.clocks[index]);
        let advances = self.rules.allows(Rule::AdvanceTime);
        let told = clock.clocks[index].told(index, advances);
        (done, set_time_payload(clock.game_time, &[told]))
    }

    pub fn overworld_total(&self) -> i64 {
        self.time_snapshot().1
    }

    pub fn set_overworld_time(&self, total: i64) -> i64 {
        let mut clock = self.clock.lock().unwrap();
        clock.clocks[OVERWORLD_CLOCK].move_to(total);
        clock.game_time
    }

    pub fn advance_overworld_to_marker(&self, marker: i64) -> Option<(i64, i64)> {
        let mut clock = self.clock.lock().unwrap();
        let overworld = &mut clock.clocks[OVERWORLD_CLOCK];
        let target = move_to_marker(overworld.total, marker)?;
        overworld.move_to(target);
        Some((clock.game_time, target))
    }

    pub fn player_names(&self) -> Vec<String> {
        let slots = self.slots.lock().unwrap();
        let mut names: Vec<String> = slots.values().map(|slot| slot.name.clone()).collect();
        names.sort();
        names
    }

    pub fn observers_of(&self, uuid: u128) -> Vec<OutboundSender> {
        let slots = self.slots.lock().unwrap();
        let Some(slot) = slots.get(&uuid) else {
            return Vec::new();
        };
        observer_senders(&slots, &slot.observers)
    }

    pub fn with_experience<R>(
        &self,
        uuid: u128,
        act: impl FnOnce(&mut Experience) -> R,
    ) -> Option<R> {
        let mut slots = self.slots.lock().unwrap();
        slots.get_mut(&uuid).map(|slot| act(&mut slot.experience))
    }

    pub fn drop_experience(&self, pos: [f64; 3], points: i32) {
        self.orbs.award(pos, points);
    }

    pub fn players_within(
        &self,
        center: (f64, f64, f64),
        radius: f64,
        except: u128,
    ) -> Vec<OutboundSender> {
        self.audience(center.into(), radius)
            .into_iter()
            .filter(|&(uuid, _)| uuid != except)
            .map(|(_, sender)| sender)
            .collect()
    }

    pub(crate) fn audience(&self, center: [f64; 3], radius: f64) -> Vec<(u128, OutboundSender)> {
        self.slots
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, slot)| {
                distance_squared([slot.x, slot.y, slot.z], center) < radius * radius
            })
            .map(|(&uuid, slot)| (uuid, slot.sender.clone()))
            .collect()
    }

    pub fn publish_vitals(
        &self,
        uuid: u128,
        vitals: PublicVitals,
    ) -> Option<(Vec<u8>, Vec<OutboundSender>)> {
        let mut slots = self.slots.lock().unwrap();
        let slot = slots.get_mut(&uuid)?;
        let changed = slot.meta.replace_vitals(vitals);
        if changed.is_empty() {
            return None;
        }
        let payload = set_entity_data_payload(slot.entity_id, &changed);
        let observers = slot.observers.clone();
        Some((payload, observer_senders(&slots, &observers)))
    }

    pub fn try_swing(&self, uuid: u128, duration: u64) -> Option<(i32, Vec<OutboundSender>)> {
        let now = self.tick_counter.load(Ordering::Relaxed);
        let mut slots = self.slots.lock().unwrap();
        let slot = slots.get(&uuid)?;
        if !accepts_swing(slot.last_swing_start_tick, now, duration) {
            return None;
        }
        let entity_id = slot.entity_id;
        let observers = slot.observers.clone();
        slots.get_mut(&uuid).unwrap().last_swing_start_tick = Some(now);
        let senders = slots
            .values()
            .filter(|slot| observers.contains(&slot.entity_id))
            .map(|slot| slot.sender.clone())
            .collect();
        Some((entity_id, senders))
    }

    pub fn update_mainhand(
        &self,
        uuid: u128,
        item: ItemStack,
    ) -> Option<(i32, Vec<OutboundSender>)> {
        self.update_held(uuid, item, |slot| &mut slot.mainhand)
    }

    pub fn update_offhand(
        &self,
        uuid: u128,
        item: ItemStack,
    ) -> Option<(i32, Vec<OutboundSender>)> {
        self.update_held(uuid, item, |slot| &mut slot.offhand)
    }

    fn update_held(
        &self,
        uuid: u128,
        item: ItemStack,
        hand: impl Fn(&mut Slot) -> &mut ItemStack,
    ) -> Option<(i32, Vec<OutboundSender>)> {
        let mut slots = self.slots.lock().unwrap();
        let slot = slots.get_mut(&uuid)?;
        if *hand(slot) == item {
            return None;
        }
        *hand(slot) = item;
        let entity_id = slot.entity_id;
        let observers = slot.observers.clone();
        Some((entity_id, observer_senders(&slots, &observers)))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register(
        &self,
        uuid: u128,
        entity_id: i32,
        spawn: (f64, f64, f64),
        name: String,
        game_mode: i32,
        latency_ms: i32,
        sender: OutboundSender,
    ) -> RegisterSnapshot {
        self.welcome(Arrival {
            uuid,
            entity_id,
            spawn,
            name,
            properties: Arc::default(),
            game_mode,
            latency_ms,
            sender,
        })
    }

    pub fn welcome(&self, arrival: Arrival) -> RegisterSnapshot {
        let Arrival {
            uuid,
            entity_id,
            spawn,
            name,
            properties,
            game_mode,
            latency_ms,
            sender,
        } = arrival;
        let mut slots = self.slots.lock().unwrap();
        let existing = slots
            .iter()
            .map(|(&uuid, slot)| ListedPlayer {
                uuid,
                name: slot.name.clone(),
                game_mode: slot.game_mode,
                latency_ms: slot.latency_ms,
                listed: true,
                properties: Arc::clone(&slot.properties),
            })
            .collect();
        let other_senders = slots.values().map(|slot| slot.sender.clone()).collect();
        let snapshot = EntitySnapshot {
            x: spawn.0,
            y: spawn.1,
            z: spawn.2,
            yaw: 0.0,
            pitch: 0.0,
            head_yaw: 0.0,
            on_ground: true,
        };
        slots.insert(
            uuid,
            Slot {
                rank: entity_id,
                name,
                properties,
                game_mode,
                latency_ms,
                entity_id,
                x: spawn.0,
                y: spawn.1,
                z: spawn.2,
                drift: [0.0; 3],
                yaw: 0.0,
                pitch: 0.0,
                sneaking: false,
                posture: Posture::default(),
                on_ground: true,
                ready: false,
                tracked: TrackedState::new(entity_id, &snapshot),
                sent_chunks: HashSet::new(),
                coming_chunks: HashSet::new(),
                observers: HashSet::new(),
                meta: PlayerMeta::new(),
                mainhand: ItemStack::Empty,
                offhand: ItemStack::Empty,
                experience: Experience::default(),
                armor: [const { ItemStack::Empty }; 4],
                attributes: Vec::new(),
                last_swing_start_tick: None,
                digging: None,
                permission_level: 0,
                address: None,
                sender,
            },
        );
        RegisterSnapshot {
            existing,
            other_senders,
        }
    }

    pub fn activate(&self, uuid: u128) -> bool {
        let mut slots = self.slots.lock().unwrap();
        match slots.get_mut(&uuid) {
            Some(slot) => {
                slot.ready = true;
                true
            }
            None => false,
        }
    }

    pub fn depart_entity(&self, uuid: u128, entity_id: i32) -> Option<Departure> {
        let mut slots = self.slots.lock().unwrap();
        slots
            .get(&uuid)
            .is_some_and(|slot| slot.entity_id == entity_id)
            .then(|| self.remove_slot(&mut slots, uuid))
    }

    pub fn depart(&self, uuid: u128) -> Departure {
        self.remove_slot(&mut self.slots.lock().unwrap(), uuid)
    }

    fn remove_slot(&self, slots: &mut HashMap<u128, Slot>, uuid: u128) -> Departure {
        let (entity_id, digging, name, observer_ids) = match slots.remove(&uuid) {
            Some(slot) => (slot.entity_id, slot.digging, slot.name, slot.observers),
            None => (0, None, String::new(), HashSet::new()),
        };
        let observers = slots
            .values()
            .filter(|slot| observer_ids.contains(&slot.entity_id))
            .map(|slot| slot.sender.clone())
            .collect();
        let witnesses = slots
            .values()
            .filter(|slot| digging.is_some_and(|pos| slot.sees_cracks_at(pos)))
            .map(|slot| slot.sender.clone())
            .collect();
        for slot in slots.values_mut() {
            slot.observers.remove(&entity_id);
        }
        let remaining = slots.values().map(|slot| slot.sender.clone()).collect();
        self.departed.notify_waiters();
        Departure {
            entity_id,
            digging,
            name,
            observers,
            witnesses,
            remaining,
        }
    }

    pub fn withdraw(&self, uuid: u128) -> Withdrawal {
        let mut slots = self.slots.lock().unwrap();
        let Some(slot) = slots.get_mut(&uuid) else {
            return Withdrawal {
                observers: Vec::new(),
                seen: Vec::new(),
            };
        };
        slot.ready = false;
        let entity_id = slot.entity_id;
        let watching = std::mem::take(&mut slot.observers);
        let mut seen = Vec::new();
        for other in slots.values_mut() {
            if other.observers.remove(&entity_id) {
                seen.push(other.entity_id);
            }
        }
        Withdrawal {
            observers: observer_senders(&slots, &watching),
            seen,
        }
    }

    pub fn reenter(&self, uuid: u128, pos: (f64, f64, f64)) {
        let mut slots = self.slots.lock().unwrap();
        let Some(slot) = slots.get_mut(&uuid) else {
            return;
        };
        slot.rank = allocate_entity_id();
        (slot.x, slot.y, slot.z) = pos;
        slot.yaw = 0.0;
        slot.pitch = 0.0;
        slot.on_ground = false;
        slot.sneaking = false;
        slot.posture = Posture::default();
        slot.meta.flags = 0;
        slot.meta.pose = Pose::Standing;
        slot.meta.vitals = PublicVitals::healthy();
        slot.meta.dirty &= !(1 << META_FLAGS | 1 << META_POSE);
        slot.tracked = TrackedState::new(slot.entity_id, &slot.snapshot());
        slot.ready = true;
    }

    pub fn is_alive(&self, uuid: u128) -> bool {
        let slots = self.slots.lock().unwrap();
        slots
            .get(&uuid)
            .is_some_and(|slot| slot.meta.vitals.health > 0.0)
    }

    pub fn hurt(&self, uuid: u128, source: DamageSource, amount: f32) -> bool {
        self.sender_of(uuid).is_some_and(|sender| {
            sender
                .send(Outbound::Control(ControlMsg::Hurt {
                    source,
                    amount,
                    assault: None,
                }))
                .is_ok()
        })
    }

    pub fn set_latency(&self, uuid: u128, latency_ms: i32) {
        let mut slots = self.slots.lock().unwrap();
        if let Some(slot) = slots.get_mut(&uuid) {
            slot.latency_ms = latency_ms;
        }
    }

    pub fn set_position(&self, uuid: u128, x: f64, y: f64, z: f64, on_ground: bool) {
        let mut slots = self.slots.lock().unwrap();
        if let Some(slot) = slots.get_mut(&uuid) {
            slot.x = x;
            slot.y = y;
            slot.z = z;
            slot.on_ground = on_ground;
        }
    }

    pub fn set_ground(&self, uuid: u128, on_ground: bool) {
        let mut slots = self.slots.lock().unwrap();
        if let Some(slot) = slots.get_mut(&uuid) {
            slot.on_ground = on_ground;
        }
    }

    pub(crate) fn set_posture(&self, uuid: u128, posture: Posture) {
        let mut slots = self.slots.lock().unwrap();
        if let Some(slot) = slots.get_mut(&uuid) {
            slot.posture = posture;
        }
    }

    pub fn set_orientation(&self, uuid: u128, yaw: f32, pitch: f32, sneaking: bool) {
        let mut slots = self.slots.lock().unwrap();
        if let Some(slot) = slots.get_mut(&uuid) {
            slot.yaw = yaw;
            slot.pitch = pitch;
            slot.sneaking = sneaking;
        }
    }

    pub fn set_appearance(&self, uuid: u128, skin: u8, arm: HumanoidArm) {
        let mut slots = self.slots.lock().unwrap();
        if let Some(slot) = slots.get_mut(&uuid) {
            slot.meta.skin = skin;
            slot.meta.arm = arm;
        }
    }

    pub fn apply_crouch(&self, uuid: u128, shift: bool, flying: bool) {
        let mut slots = self.slots.lock().unwrap();
        if let Some(slot) = slots.get_mut(&uuid) {
            let new_flags = if shift {
                slot.meta.flags | CROUCH_FLAG
            } else {
                slot.meta.flags & !CROUCH_FLAG
            };
            if new_flags != slot.meta.flags {
                slot.meta.flags = new_flags;
                slot.meta.dirty |= 1 << META_FLAGS;
            }
            let new_pose = if shift && !flying {
                Pose::Crouching
            } else {
                Pose::Standing
            };
            if new_pose != slot.meta.pose {
                slot.meta.pose = new_pose;
                slot.meta.dirty |= 1 << META_POSE;
            }
        }
    }

    pub fn apply_sprint(&self, uuid: u128, sprinting: bool) {
        let mut slots = self.slots.lock().unwrap();
        if let Some(slot) = slots.get_mut(&uuid) {
            let new_flags = if sprinting {
                slot.meta.flags | SPRINT_FLAG
            } else {
                slot.meta.flags & !SPRINT_FLAG
            };
            if new_flags != slot.meta.flags {
                slot.meta.flags = new_flags;
                slot.meta.dirty |= 1 << META_FLAGS;
            }
        }
    }

    pub fn apply_appearance_change(&self, uuid: u128, skin: u8, arm: HumanoidArm) {
        let mut slots = self.slots.lock().unwrap();
        if let Some(slot) = slots.get_mut(&uuid) {
            if slot.meta.skin != skin {
                slot.meta.skin = skin;
                slot.meta.dirty |= 1 << META_SKIN;
            }
            if slot.meta.arm != arm {
                slot.meta.arm = arm;
                slot.meta.dirty |= 1 << META_ARM;
            }
        }
    }

    pub fn update_sent_chunks(&self, uuid: u128, sent: &HashSet<(i32, i32)>) {
        let mut slots = self.slots.lock().unwrap();
        if let Some(slot) = slots.get_mut(&uuid) {
            slot.sent_chunks.clear();
            slot.sent_chunks.extend(sent.iter().copied());
        }
    }

    pub fn expect_chunks(&self, uuid: u128, places: &[(i32, i32)]) {
        if let Some(slot) = self.slots.lock().unwrap().get_mut(&uuid) {
            slot.coming_chunks.extend(places);
        }
    }

    pub fn settle_chunks(&self, uuid: u128, served: &[(i32, i32)], late: &[(i32, i32)]) {
        if let Some(slot) = self.slots.lock().unwrap().get_mut(&uuid) {
            for place in served.iter().chain(late) {
                slot.coming_chunks.remove(place);
            }
            slot.sent_chunks.extend(served);
        }
    }

    pub fn forget_chunks(&self, uuid: u128, places: &[(i32, i32)]) {
        if let Some(slot) = self.slots.lock().unwrap().get_mut(&uuid) {
            for place in places {
                slot.sent_chunks.remove(place);
            }
        }
    }

    pub fn diffuse_block_changes<F>(&self, actor: u128, changed: &[BlockPos], mut make_frame: F)
    where
        F: FnMut(BlockPos) -> Option<Arc<[u8]>>,
    {
        if changed.is_empty() {
            return;
        }
        let slots = self.slots.lock().unwrap();
        for &pos in changed {
            let chunk = (pos.x.div_euclid(16), pos.z.div_euclid(16));
            let Some(frame) = make_frame(pos) else {
                continue;
            };
            for (&uuid, slot) in slots.iter() {
                let coming = slot.coming_chunks.contains(&chunk);
                if coming || uuid != actor && slot.sent_chunks.contains(&chunk) {
                    let _ = slot.sender.send(Outbound::Frame(Arc::clone(&frame)));
                }
            }
        }
    }

    pub fn diffuse_block_destruction<F>(&self, actor: u128, pos: BlockPos, stage: i8, make_frame: F)
    where
        F: FnOnce(i32) -> Option<Arc<[u8]>>,
    {
        let mut slots = self.slots.lock().unwrap();
        let Some(slot) = slots.get_mut(&actor) else {
            return;
        };
        slot.digging = (stage >= 0).then_some(pos);
        let entity_id = slot.entity_id;
        let watchers: Vec<&Slot> = slots
            .iter()
            .filter(|(uuid, slot)| **uuid != actor && slot.sees_cracks_at(pos))
            .map(|(_, slot)| slot)
            .collect();
        if watchers.is_empty() {
            return;
        }
        let Some(frame) = make_frame(entity_id) else {
            return;
        };
        for slot in watchers {
            let _ = slot.sender.send(Outbound::Frame(Arc::clone(&frame)));
        }
    }

    pub fn orientation(&self, uuid: u128) -> Option<(f32, f32, bool)> {
        let slots = self.slots.lock().unwrap();
        slots
            .get(&uuid)
            .map(|slot| (slot.yaw, slot.pitch, slot.sneaking))
    }

    pub fn set_gamemode(&self, uuid: u128, game_mode: i32) -> Vec<OutboundSender> {
        let mut slots = self.slots.lock().unwrap();
        if let Some(slot) = slots.get_mut(&uuid) {
            slot.game_mode = game_mode;
        }
        slots.values().map(|slot| slot.sender.clone()).collect()
    }

    pub fn change_gamemode(&self, uuid: u128, game_mode: i32) -> GamemodeDecision {
        let mut slots = self.slots.lock().unwrap();
        let previous = match slots.get(&uuid) {
            Some(slot) => slot.game_mode,
            None => return GamemodeDecision::Unchanged,
        };
        if previous == game_mode {
            return GamemodeDecision::Unchanged;
        }
        slots.get_mut(&uuid).unwrap().game_mode = game_mode;

        let p = match slots.get(&uuid) {
            Some(slot) if slot.ready => ReadyInfo {
                uuid,
                entity_id: slot.entity_id,
                x: slot.x,
                z: slot.z,
                game_mode: slot.game_mode,
            },
            _ => {
                return GamemodeDecision::Changed {
                    previous,
                    mode: game_mode,
                    actions: Vec::new(),
                };
            }
        };

        let others: Vec<ReadyInfo> = slots
            .iter()
            .filter(|&(&o_uuid, slot)| slot.ready && o_uuid != uuid)
            .map(|(&o_uuid, slot)| ReadyInfo {
                uuid: o_uuid,
                entity_id: slot.entity_id,
                x: slot.x,
                z: slot.z,
                game_mode: slot.game_mode,
            })
            .collect();

        let mut scratch: Vec<(u8, EntityDataValue)> = Vec::new();
        let mut actions: Vec<ObserverActions> = Vec::new();
        let mut p_removed: Vec<i32> = Vec::new();
        let mut p_entered: Vec<EntitySpawn> = Vec::new();
        let mut inserts: Vec<(u128, i32)> = Vec::new();
        let mut removes: Vec<(u128, i32)> = Vec::new();

        for o in &others {
            let mut o_removed: Vec<i32> = Vec::new();
            let mut o_entered: Vec<EntitySpawn> = Vec::new();

            let was_o_sees_p = slots.get(&p.uuid).unwrap().observers.contains(&o.entity_id);
            let now_o_sees_p = voit(o, &slots.get(&o.uuid).unwrap().sent_chunks, &p);
            if was_o_sees_p && !now_o_sees_p {
                o_removed.push(p.entity_id);
                removes.push((p.uuid, o.entity_id));
            } else if !was_o_sees_p && now_o_sees_p {
                o_entered.push(entity_spawn_of(
                    slots.get(&p.uuid).unwrap(),
                    p.uuid,
                    &mut scratch,
                ));
                inserts.push((p.uuid, o.entity_id));
            }

            let was_p_sees_o = slots.get(&o.uuid).unwrap().observers.contains(&p.entity_id);
            let now_p_sees_o = voit(&p, &slots.get(&p.uuid).unwrap().sent_chunks, o);
            if was_p_sees_o && !now_p_sees_o {
                p_removed.push(o.entity_id);
                removes.push((o.uuid, p.entity_id));
            } else if !was_p_sees_o && now_p_sees_o {
                p_entered.push(entity_spawn_of(
                    slots.get(&o.uuid).unwrap(),
                    o.uuid,
                    &mut scratch,
                ));
                inserts.push((o.uuid, p.entity_id));
            }

            if !o_removed.is_empty() || !o_entered.is_empty() {
                actions.push(ObserverActions {
                    sender: slots.get(&o.uuid).unwrap().sender.clone(),
                    removed: o_removed,
                    entered: o_entered,
                    moved: Vec::new(),
                });
            }
        }

        if !p_removed.is_empty() || !p_entered.is_empty() {
            actions.push(ObserverActions {
                sender: slots.get(&p.uuid).unwrap().sender.clone(),
                removed: p_removed,
                entered: p_entered,
                moved: Vec::new(),
            });
        }

        for (target, observer_entity) in inserts {
            if let Some(slot) = slots.get_mut(&target) {
                slot.observers.insert(observer_entity);
            }
        }
        for (target, observer_entity) in removes {
            if let Some(slot) = slots.get_mut(&target) {
                slot.observers.remove(&observer_entity);
            }
        }

        GamemodeDecision::Changed {
            previous,
            mode: game_mode,
            actions,
        }
    }

    pub fn latency_broadcast(&self) -> (Vec<(u128, i32)>, Vec<OutboundSender>) {
        let slots = self.slots.lock().unwrap();
        let entries = slots
            .iter()
            .map(|(&uuid, slot)| (uuid, slot.latency_ms))
            .collect();
        let senders = slots.values().map(|slot| slot.sender.clone()).collect();
        (entries, senders)
    }

    pub fn tick(&self, threshold: usize) -> TickOutput {
        self.tick_counter.fetch_add(1, Ordering::Relaxed);
        let mut slots = self.slots.lock().unwrap();

        let ready: Vec<ReadyInfo> = slots
            .iter()
            .filter(|(_, slot)| slot.ready)
            .map(|(&uuid, slot)| ReadyInfo {
                uuid,
                entity_id: slot.entity_id,
                x: slot.x,
                z: slot.z,
                game_mode: slot.game_mode,
            })
            .collect();

        let mut new_obs: HashMap<i32, HashSet<i32>> = ready
            .iter()
            .map(|r| (r.entity_id, HashSet::new()))
            .collect();
        for a in &ready {
            let a_sent = &slots.get(&a.uuid).unwrap().sent_chunks;
            for b in &ready {
                if a.entity_id == b.entity_id {
                    continue;
                }
                if voit(a, a_sent, b) {
                    new_obs.get_mut(&b.entity_id).unwrap().insert(a.entity_id);
                }
            }
        }

        let before: HashMap<i32, HashSet<i32>> = ready
            .iter()
            .map(|r| (r.entity_id, slots.get(&r.uuid).unwrap().observers.clone()))
            .collect();
        for r in &ready {
            let next = new_obs.get(&r.entity_id).cloned().unwrap_or_default();
            slots.get_mut(&r.uuid).unwrap().observers = next;
        }

        let mut move_frames: HashMap<i32, Arc<[u8]>> = HashMap::new();
        let mut scratch = Vec::new();
        for r in &ready {
            scratch.clear();
            let slot = slots.get_mut(&r.uuid).unwrap();
            let snapshot = slot.snapshot();
            slot.tracked.on_tick(&snapshot, &mut scratch);
            if !scratch.is_empty() {
                let framed = frame_entity_pass(&scratch, threshold);
                move_frames.insert(r.entity_id, Arc::from(framed.into_boxed_slice()));
            }
        }

        let mut actions = Vec::new();
        let mut meta_scratch: Vec<(u8, EntityDataValue)> = Vec::new();
        for a in &ready {
            let mut removed = Vec::new();
            let mut entered = Vec::new();
            let mut moved = Vec::new();
            for b in &ready {
                if a.entity_id == b.entity_id {
                    continue;
                }
                let was = before
                    .get(&b.entity_id)
                    .is_some_and(|s| s.contains(&a.entity_id));
                let now = new_obs
                    .get(&b.entity_id)
                    .is_some_and(|s| s.contains(&a.entity_id));
                if was && !now {
                    removed.push(b.entity_id);
                } else if !was && now {
                    entered.push(entity_spawn_of(
                        slots.get(&b.uuid).unwrap(),
                        b.uuid,
                        &mut meta_scratch,
                    ));
                } else if was
                    && now
                    && let Some(frame) = move_frames.get(&b.entity_id)
                {
                    moved.push(Arc::clone(frame));
                }
            }
            if removed.is_empty() && entered.is_empty() && moved.is_empty() {
                continue;
            }
            let sender = slots.get(&a.uuid).unwrap().sender.clone();
            actions.push(ObserverActions {
                sender,
                removed,
                entered,
                moved,
            });
        }

        let uuid_of: HashMap<i32, u128> = ready.iter().map(|r| (r.entity_id, r.uuid)).collect();
        let mut meta = Vec::new();
        for b in &ready {
            let slot = slots.get(&b.uuid).unwrap();
            if slot.meta.dirty == 0 {
                continue;
            }
            slot.meta.dirty_entries(&mut meta_scratch);
            let payload = set_entity_data_payload(b.entity_id, &meta_scratch);
            let mut targets = vec![slot.sender.clone()];
            let continuing = before
                .get(&b.entity_id)
                .zip(new_obs.get(&b.entity_id))
                .map(|(was, now)| was.intersection(now).copied().collect::<Vec<_>>())
                .unwrap_or_default();
            for observer_id in continuing {
                if let Some(obs_uuid) = uuid_of.get(&observer_id)
                    && let Some(obs_slot) = slots.get(obs_uuid)
                {
                    targets.push(obs_slot.sender.clone());
                }
            }
            meta.push(MetaUpdate { payload, targets });
            slots.get_mut(&b.uuid).unwrap().meta.dirty = 0;
        }

        TickOutput { actions, meta }
    }

    pub fn with_watchers<R>(&self, act: impl FnOnce(&[Watcher<'_>]) -> R) -> R {
        let slots = self.slots.lock().unwrap();
        let watchers: Vec<Watcher<'_>> = slots
            .iter()
            .filter(|(_, slot)| slot.ready)
            .map(|(&uuid, slot)| Watcher {
                entity_id: slot.entity_id,
                uuid,
                x: slot.x,
                y: slot.y,
                z: slot.z,
                posture: slot.posture,
                sneaking: slot.sneaking,
                drift: slot.drift,
                attracts_orbs: !is_spectator(slot.game_mode),
                hunted: is_vulnerable(slot.game_mode),
                alive: slot.meta.vitals.health > 0.0,
                hands: [&slot.mainhand, &slot.offhand].map(item_in),
                simulation_distance: self.distances.simulation,
                sent_chunks: &slot.sent_chunks,
                coming_chunks: &slot.coming_chunks,
                sender: &slot.sender,
            })
            .collect();
        act(&watchers)
    }

    pub(crate) fn bystanders(&self) -> Vec<Bystander> {
        self.slots
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, slot)| {
                slot.ready && !is_spectator(slot.game_mode) && slot.meta.vitals.health > 0.0
            })
            .map(|(&uuid, slot)| Bystander {
                uuid,
                stance: Stance {
                    feet: [slot.x, slot.y, slot.z],
                    posture: slot.posture,
                },
            })
            .collect()
    }

    pub fn spawn_creature(&self, name: &str, pos: [f64; 3]) -> Option<i32> {
        self.creatures.spawn(name, pos)
    }

    pub fn detonate(&self, creature: i32, charged: bool) -> bool {
        let blast = self.creatures.detonate(creature, charged);
        let mut blasts = self.blasts.lock().unwrap();
        blasts.extend(blast);
        blast.is_some()
    }

    pub fn chat_targets(&self) -> Vec<OutboundSender> {
        self.slots
            .lock()
            .unwrap()
            .values()
            .map(|slot| slot.sender.clone())
            .collect()
    }

    pub fn sender_of(&self, uuid: u128) -> Option<OutboundSender> {
        self.slots
            .lock()
            .unwrap()
            .get(&uuid)
            .map(|slot| slot.sender.clone())
    }

    pub fn set_permission(&self, uuid: u128, level: u8) -> Option<(i32, OutboundSender)> {
        let mut slots = self.slots.lock().unwrap();
        slots.get_mut(&uuid).map(|slot| {
            slot.permission_level = level;
            (slot.entity_id, slot.sender.clone())
        })
    }

    pub(crate) fn set_address(&self, uuid: u128, address: IpAddr) {
        if let Some(slot) = self.slots.lock().unwrap().get_mut(&uuid) {
            slot.address = Some(address);
        }
    }

    pub(crate) fn address_of(&self, uuid: u128) -> Option<IpAddr> {
        self.slots.lock().unwrap().get(&uuid)?.address
    }

    pub fn players(&self) -> Vec<PlayerHandle> {
        self.slots
            .lock()
            .unwrap()
            .iter()
            .map(|(&uuid, slot)| PlayerHandle {
                uuid,
                name: slot.name.clone(),
                x: slot.x,
                y: slot.y,
                z: slot.z,
                sender: slot.sender.clone(),
            })
            .collect()
    }

    pub fn listed_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .slots
            .lock()
            .unwrap()
            .values()
            .map(|slot| slot.name.clone())
            .collect();
        names.sort();
        names
    }

    pub fn motd(&self) -> &str {
        &self.motd
    }

    pub fn max_players(&self) -> i32 {
        self.max_players
    }

    pub fn count(&self) -> usize {
        self.slots.lock().unwrap().len()
    }

    pub fn tab_strings(&self) -> (String, String) {
        let footer = format!("{}/{}", self.count(), self.max_players);
        (self.motd.clone(), footer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::unbounded_channel;

    fn registry() -> PlayerRegistry {
        PlayerRegistry::new("Verdigris", 20)
    }

    fn changed_actions(decision: GamemodeDecision) -> Vec<ObserverActions> {
        match decision {
            GamemodeDecision::Changed { actions, .. } => actions,
            GamemodeDecision::Unchanged => panic!("changement de mode attendu"),
        }
    }

    fn full_square(center: (i32, i32)) -> HashSet<(i32, i32)> {
        let mut set = HashSet::new();
        for x in (center.0 - 8)..=(center.0 + 8) {
            for z in (center.1 - 8)..=(center.1 + 8) {
                set.insert((x, z));
            }
        }
        set
    }

    #[test]
    fn the_rule_sets_the_random_ticks_up_to_a_ceiling() {
        for (speed, expected) in [(0, 0), (7, 7), (i32::MAX, MOST_RANDOM_TICKS)] {
            let registry = registry().with_rule(Rule::RandomTickSpeed, speed);
            assert_eq!(registry.random_tick_speed(), expected);
        }
    }

    #[test]
    fn diffuse_targets_others_holding_the_chunk_only() {
        let reg = registry();
        let (tx_a, mut rx_a) = unbounded_channel();
        let (tx_b, mut rx_b) = unbounded_channel();
        let (tx_c, mut rx_c) = unbounded_channel();
        let (tx_d, mut rx_d) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        reg.register(2, 11, (0.5, -60.0, 0.5), "Bob".to_owned(), 1, 0, tx_b);
        reg.register(3, 12, (0.5, -60.0, 0.5), "Carol".to_owned(), 1, 0, tx_c);
        reg.register(4, 13, (0.5, -60.0, 0.5), "Ghost".to_owned(), 3, 0, tx_d);
        reg.update_sent_chunks(1, &full_square((0, 0)));
        reg.update_sent_chunks(2, &full_square((0, 0)));
        reg.update_sent_chunks(4, &full_square((0, 0)));

        let pos = BlockPos { x: 1, y: -60, z: 1 };
        let frame: Arc<[u8]> = Arc::from([0xAA_u8].as_slice());
        let mut built = 0;
        reg.diffuse_block_changes(1, &[pos], |p| {
            assert_eq!(p, pos);
            built += 1;
            Some(Arc::clone(&frame))
        });

        assert_eq!(built, 1, "une seule trame construite et clonee");
        assert!(
            rx_a.try_recv().is_err(),
            "l'acteur n'est jamais destinataire"
        );
        assert!(rx_b.try_recv().is_ok(), "Bob possede le chunk");
        assert!(
            rx_c.try_recv().is_err(),
            "Carol sans le chunk ne recoit rien"
        );
        assert!(rx_d.try_recv().is_ok(), "le spectateur possede le chunk");
    }

    #[test]
    fn a_chunk_on_its_way_counts_even_for_the_one_who_acts() {
        let reg = registry();
        let (tx, mut rx) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx);
        let pos = BlockPos { x: 1, y: -60, z: 1 };
        let mut told = || {
            reg.diffuse_block_changes(1, &[pos], |_| Some(Arc::from([0xAA_u8].as_slice())));
            rx.try_recv().is_ok()
        };
        assert!(!told(), "chunk inconnu");
        reg.expect_chunks(1, &[(0, 0), (0, 1)]);
        assert!(told(), "chunk en route");
        reg.settle_chunks(1, &[(0, 0)], &[(0, 1)]);
        assert!(!told(), "chunk reçu");
        let slots = reg.slots.lock().unwrap();
        assert!(slots[&1].coming_chunks.is_empty());
        assert_eq!(slots[&1].sent_chunks, HashSet::from([(0, 0)]));
    }

    #[test]
    fn whoever_saw_the_cracks_sees_them_vanish_when_the_digger_leaves() {
        let reg = registry();
        let (tx_a, _rx_a) = unbounded_channel();
        let (tx_b, _rx_b) = unbounded_channel();
        let (tx_c, _rx_c) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 0, 0, tx_a);
        reg.register(2, 11, (9.5, -60.0, 0.5), "Bob".to_owned(), 0, 0, tx_b);
        reg.register(3, 12, (90.5, -60.0, 0.5), "Carol".to_owned(), 0, 0, tx_c);
        let pos = BlockPos { x: 1, y: -61, z: 1 };
        reg.diffuse_block_destruction(1, pos, 0, |_| None);
        let departure = reg.depart(1);
        assert_eq!(departure.digging, Some(pos));
        assert!(departure.observers.is_empty());
        assert_eq!(departure.witnesses.len(), 1);
        assert!(reg.depart(2).witnesses.is_empty());
    }

    #[test]
    fn register_returns_existing_and_other_senders() {
        let reg = registry();
        let (tx_a, _rx_a) = unbounded_channel();
        let snapshot_a = reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        assert!(snapshot_a.existing.is_empty());
        assert!(snapshot_a.other_senders.is_empty());

        let (tx_b, _rx_b) = unbounded_channel();
        let snapshot_b = reg.register(2, 11, (1.5, -60.0, 2.5), "Bob".to_owned(), 0, 25, tx_b);
        assert_eq!(snapshot_b.existing.len(), 1);
        assert_eq!(snapshot_b.existing[0].uuid, 1);
        assert_eq!(snapshot_b.existing[0].name, "Alice");
        assert!(snapshot_b.existing[0].listed);
        assert_eq!(snapshot_b.other_senders.len(), 1);
        assert_eq!(reg.count(), 2);
    }

    #[test]
    fn allocate_entity_id_yields_distinct_values() {
        assert_ne!(allocate_entity_id(), allocate_entity_id());
    }

    #[test]
    fn register_starts_without_observers_and_tracks_spawn() {
        let reg = registry();
        let (tx, _rx) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx);
        let slots = reg.slots.lock().unwrap();
        let slot = slots.get(&1).unwrap();
        assert!(slot.observers.is_empty());
        assert!(!slot.ready);
        assert_eq!(slot.tracked.base_position(), (0.5, -60.0, 0.5));
    }

    #[test]
    fn withdraw_breaks_sight_both_ways_until_reentry() {
        let reg = registry();
        let (tx_a, _rx_a) = unbounded_channel();
        let (tx_b, _rx_b) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 0, 0, tx_a);
        reg.register(2, 11, (0.5, -60.0, 0.5), "Bob".to_owned(), 0, 0, tx_b);
        for uuid in [1, 2] {
            reg.update_sent_chunks(uuid, &full_square((0, 0)));
            reg.activate(uuid);
        }
        reg.tick(256);
        let withdrawal = reg.withdraw(1);
        assert_eq!(withdrawal.observers.len(), 1);
        assert_eq!(withdrawal.seen, [11]);
        assert!(reg.tick(256).actions.is_empty());
        assert!(reg.withdraw(1).observers.is_empty());
        assert!(reg.withdraw(99).seen.is_empty());
        reg.publish_vitals(
            1,
            PublicVitals {
                health: 0.0,
                ..PublicVitals::healthy()
            },
        );
        reg.apply_sprint(1, true);
        reg.reenter(1, (4.5, -60.0, 4.5));
        assert!(reg.is_alive(1));
        let output = reg.tick(256);
        assert!(output.meta.is_empty());
        assert_eq!(output.actions.len(), 2);
        assert!(
            output
                .actions
                .iter()
                .all(|action| action.entered.len() == 1 && action.moved.is_empty())
        );
    }

    #[test]
    fn hurt_reaches_the_target_task_and_health_marks_the_dead() {
        let reg = registry();
        let (tx, mut rx) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 0, 0, tx);
        let source = DamageSource::environment(19);
        assert!(reg.hurt(1, source, 3.0));
        assert!(!reg.hurt(2, source, 3.0));
        assert!(matches!(
            rx.try_recv(),
            Ok(Outbound::Control(ControlMsg::Hurt { source: received, amount, .. }))
                if received == source && amount == 3.0
        ));
        assert!(reg.is_alive(1));
        reg.publish_vitals(
            1,
            PublicVitals {
                health: 0.0,
                ..PublicVitals::healthy()
            },
        );
        assert!(!reg.is_alive(1));
        assert!(!reg.is_alive(2));
    }

    #[test]
    fn activate_sets_ready() {
        let reg = registry();
        let (tx, _rx) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx);
        assert!(reg.activate(1));
        assert!(!reg.activate(99));
        assert!(reg.slots.lock().unwrap().get(&1).unwrap().ready);
    }

    #[test]
    fn tick_spawns_entering_pair_once() {
        let reg = registry();
        let (tx_a, _rx_a) = unbounded_channel();
        let (tx_b, _rx_b) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        reg.register(2, 11, (0.5, -60.0, 0.5), "Bob".to_owned(), 1, 0, tx_b);
        reg.update_sent_chunks(1, &full_square((0, 0)));
        reg.update_sent_chunks(2, &full_square((0, 0)));
        reg.activate(1);
        reg.activate(2);

        let actions = reg.tick(256).actions;
        assert_eq!(actions.len(), 2, "les deux joueurs voient l'autre entrer");
        for action in &actions {
            assert_eq!(action.entered.len(), 1);
            assert!(action.removed.is_empty());
            assert!(action.moved.is_empty());
            let spawn = &action.entered[0];
            assert_eq!((spawn.x, spawn.y, spawn.z), (0.5, -60.0, 0.5));
        }

        let again = reg.tick(256).actions;
        assert!(
            again.iter().all(|a| a.entered.is_empty()),
            "pas de ré-apparition une fois déjà observé"
        );
    }

    #[test]
    fn tick_removes_when_out_of_range() {
        let reg = registry();
        let (tx_a, _rx_a) = unbounded_channel();
        let (tx_b, _rx_b) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        reg.register(2, 11, (0.5, -60.0, 0.5), "Bob".to_owned(), 1, 0, tx_b);
        reg.update_sent_chunks(1, &full_square((0, 0)));
        reg.update_sent_chunks(2, &full_square((0, 0)));
        reg.activate(1);
        reg.activate(2);
        reg.tick(256);

        reg.set_position(2, 400.0, -60.0, 0.5, true);
        let actions = reg.tick(256).actions;
        let alice = actions
            .iter()
            .find(|a| a.removed == vec![11])
            .expect("Alice perd Bob hors de portée");
        assert!(alice.entered.is_empty());
    }

    #[test]
    fn broadcast_to_survival_sees_survival() {
        assert!(broadcast_to(false, false));
    }

    #[test]
    fn broadcast_to_survival_does_not_see_spectator() {
        assert!(!broadcast_to(false, true));
    }

    #[test]
    fn broadcast_to_spectator_sees_survival() {
        assert!(broadcast_to(true, false));
    }

    #[test]
    fn broadcast_to_spectator_sees_spectator() {
        assert!(broadcast_to(true, true));
    }

    #[test]
    fn change_gamemode_spectator_removes_from_non_spectator_only() {
        let reg = registry();
        let (tx_a, _rx_a) = unbounded_channel();
        let (tx_b, _rx_b) = unbounded_channel();
        let (tx_c, _rx_c) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        reg.register(2, 11, (0.5, -60.0, 0.5), "Bob".to_owned(), 1, 0, tx_b);
        reg.register(3, 12, (0.5, -60.0, 0.5), "Ghost".to_owned(), 3, 0, tx_c);
        reg.update_sent_chunks(1, &full_square((0, 0)));
        reg.update_sent_chunks(2, &full_square((0, 0)));
        reg.update_sent_chunks(3, &full_square((0, 0)));
        reg.activate(1);
        reg.activate(2);
        reg.activate(3);
        reg.tick(256);

        let actions = changed_actions(reg.change_gamemode(2, 3));
        let bob_removed: Vec<i32> = actions
            .iter()
            .flat_map(|a| a.removed.iter().copied())
            .collect();
        assert_eq!(
            bob_removed,
            vec![11],
            "Bob devenu spectateur disparaît des observateurs non-spectateurs"
        );
        assert!(
            actions
                .iter()
                .all(|a| a.entered.iter().all(|e| e.entity_id != 11)),
            "Bob ne réapparaît chez personne en entrant spectateur"
        );

        let slots = reg.slots.lock().unwrap();
        assert!(
            slots.get(&2).unwrap().observers.contains(&12),
            "le spectateur Ghost continue de voir Bob"
        );
        assert!(
            !slots.get(&2).unwrap().observers.contains(&10),
            "Alice ne voit plus Bob"
        );
    }

    #[test]
    fn change_gamemode_same_mode_is_unchanged_and_different_is_changed() {
        let reg = registry();
        let (tx, _rx) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx);
        reg.activate(1);
        assert!(matches!(
            reg.change_gamemode(1, 1),
            GamemodeDecision::Unchanged
        ));
        assert!(matches!(
            reg.change_gamemode(1, 0),
            GamemodeDecision::Changed {
                previous: 1,
                mode: 0,
                ..
            }
        ));
        assert!(
            matches!(reg.change_gamemode(99, 3), GamemodeDecision::Unchanged),
            "un joueur absent ne décide rien"
        );
    }

    #[test]
    fn change_gamemode_back_to_survival_respawns_to_observers() {
        let reg = registry();
        let (tx_a, _rx_a) = unbounded_channel();
        let (tx_b, _rx_b) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        reg.register(2, 11, (0.5, -60.0, 0.5), "Bob".to_owned(), 1, 0, tx_b);
        reg.update_sent_chunks(1, &full_square((0, 0)));
        reg.update_sent_chunks(2, &full_square((0, 0)));
        reg.activate(1);
        reg.activate(2);
        reg.tick(256);

        let _ = reg.change_gamemode(2, 3);
        let actions = changed_actions(reg.change_gamemode(2, 1));
        let spawned: Vec<i32> = actions
            .iter()
            .flat_map(|a| a.entered.iter().map(|e| e.entity_id))
            .collect();
        assert_eq!(
            spawned,
            vec![11],
            "le retour en survie réapparaît chez Alice"
        );
        assert!(
            actions.iter().all(|a| a.removed.is_empty()),
            "aucun retrait au retour en survie"
        );
    }

    #[test]
    fn change_gamemode_two_spectators_see_each_other() {
        let reg = registry();
        let (tx_a, _rx_a) = unbounded_channel();
        let (tx_b, _rx_b) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        reg.register(2, 11, (0.5, -60.0, 0.5), "Bob".to_owned(), 1, 0, tx_b);
        reg.update_sent_chunks(1, &full_square((0, 0)));
        reg.update_sent_chunks(2, &full_square((0, 0)));
        reg.activate(1);
        reg.activate(2);
        reg.tick(256);

        let _ = reg.change_gamemode(1, 3);
        let _ = reg.change_gamemode(2, 3);

        let slots = reg.slots.lock().unwrap();
        assert!(
            slots.get(&1).unwrap().observers.contains(&11),
            "Bob spectateur voit Alice spectatrice"
        );
        assert!(
            slots.get(&2).unwrap().observers.contains(&10),
            "Alice spectatrice voit Bob spectateur"
        );
    }

    #[test]
    fn tick_spectator_is_not_seen_by_others_but_sees_them() {
        let reg = registry();
        let (tx_a, _rx_a) = unbounded_channel();
        let (tx_b, _rx_b) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        reg.register(2, 11, (0.5, -60.0, 0.5), "Ghost".to_owned(), 3, 0, tx_b);
        reg.update_sent_chunks(1, &full_square((0, 0)));
        reg.update_sent_chunks(2, &full_square((0, 0)));
        reg.activate(1);
        reg.activate(2);

        reg.tick(256);

        let slots = reg.slots.lock().unwrap();
        let alice = slots.get(&1).unwrap();
        let spectator = slots.get(&2).unwrap();
        assert!(
            spectator.observers.is_empty(),
            "le spectateur n'est vu par personne"
        );
        assert_eq!(
            alice.observers.iter().copied().collect::<Vec<_>>(),
            vec![11],
            "le spectateur voit Alice, donc Alice est observée par lui"
        );
    }

    #[test]
    fn depart_reports_entity_and_current_observers() {
        let reg = registry();
        let (tx_a, _rx_a) = unbounded_channel();
        let (tx_b, _rx_b) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        reg.register(2, 11, (0.5, -60.0, 0.5), "Bob".to_owned(), 1, 0, tx_b);
        reg.update_sent_chunks(1, &full_square((0, 0)));
        reg.update_sent_chunks(2, &full_square((0, 0)));
        reg.activate(1);
        reg.activate(2);
        reg.tick(256);

        let departure = reg.depart(2);
        assert_eq!(departure.entity_id, 11);
        assert_eq!(departure.observers.len(), 1, "Alice observait Bob");
        assert_eq!(departure.remaining.len(), 1);
        assert!(
            !reg.slots
                .lock()
                .unwrap()
                .get(&1)
                .unwrap()
                .observers
                .contains(&11),
            "l'identifiant de Bob est retiré des observers d'Alice"
        );
        assert_eq!(reg.count(), 1);
    }

    #[test]
    fn set_latency_and_gamemode_update_slots() {
        let reg = registry();
        let (tx_a, _rx_a) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        reg.set_latency(1, 123);
        let senders = reg.set_gamemode(1, 3);
        assert_eq!(senders.len(), 1);
        let (entries, broadcast) = reg.latency_broadcast();
        assert_eq!(entries, vec![(1, 123)]);
        assert_eq!(broadcast.len(), 1);
    }

    #[test]
    fn tab_strings_report_motd_and_counts() {
        let reg = registry();
        let (tx_a, _rx_a) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        let (header, footer) = reg.tab_strings();
        assert_eq!(header, "Verdigris");
        assert_eq!(footer, "1/20");
    }

    #[test]
    fn crouch_while_flying_sets_flag_but_keeps_standing_pose() {
        let reg = registry();
        let (tx, _rx) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Verdi".to_owned(), 1, 0, tx);
        reg.apply_crouch(1, true, true);
        let slots = reg.slots.lock().unwrap();
        let meta = slots.get(&1).unwrap().meta;
        assert_eq!(meta.flags & CROUCH_FLAG, CROUCH_FLAG);
        assert_eq!(meta.pose, Pose::Standing);
        assert_ne!(meta.dirty & (1 << META_FLAGS), 0);
        assert_eq!(meta.dirty & (1 << META_POSE), 0);
    }

    #[test]
    fn crouch_on_ground_sets_crouching_pose() {
        let reg = registry();
        let (tx, _rx) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Verdi".to_owned(), 1, 0, tx);
        reg.apply_crouch(1, true, false);
        let slots = reg.slots.lock().unwrap();
        let meta = slots.get(&1).unwrap().meta;
        assert_eq!(meta.pose, Pose::Crouching);
        assert_ne!(meta.dirty & (1 << META_POSE), 0);
    }

    #[test]
    fn sprint_toggles_flag_and_marks_dirty() {
        let reg = registry();
        let (tx, _rx) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Verdi".to_owned(), 1, 0, tx);
        reg.apply_sprint(1, true);
        {
            let slots = reg.slots.lock().unwrap();
            assert_eq!(slots.get(&1).unwrap().meta.flags & SPRINT_FLAG, SPRINT_FLAG);
        }
        reg.apply_sprint(1, false);
        let slots = reg.slots.lock().unwrap();
        assert_eq!(slots.get(&1).unwrap().meta.flags & SPRINT_FLAG, 0);
    }

    #[test]
    fn spawn_meta_defaults_to_health_and_skin() {
        let reg = registry();
        let (tx_a, _rx_a) = unbounded_channel();
        let (tx_b, _rx_b) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        reg.register(2, 11, (0.5, -60.0, 0.5), "Bob".to_owned(), 1, 0, tx_b);
        reg.update_sent_chunks(1, &full_square((0, 0)));
        reg.update_sent_chunks(2, &full_square((0, 0)));
        reg.activate(1);
        reg.activate(2);
        let actions = reg.tick(256).actions;
        let spawn = &actions
            .iter()
            .find(|a| a.entered.iter().any(|e| e.entity_id == 11))
            .unwrap()
            .entered[0];
        assert_eq!(
            spawn.meta_payload,
            vec![
                0x0B, 0x09, 0x03, 0x41, 0xA0, 0x00, 0x00, 0x10, 0x00, 0x00, 0xFF
            ]
        );
    }

    #[test]
    fn tick_emits_dirty_meta_to_self_and_observers_then_clears() {
        let reg = registry();
        let (tx_a, _rx_a) = unbounded_channel();
        let (tx_b, _rx_b) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        reg.register(2, 11, (0.5, -60.0, 0.5), "Bob".to_owned(), 1, 0, tx_b);
        reg.update_sent_chunks(1, &full_square((0, 0)));
        reg.update_sent_chunks(2, &full_square((0, 0)));
        reg.activate(1);
        reg.activate(2);
        reg.tick(256);

        reg.apply_sprint(2, true);
        let output = reg.tick(256);
        assert_eq!(output.meta.len(), 1, "une seule entité a changé");
        let update = &output.meta[0];
        assert_eq!(
            update.targets.len(),
            2,
            "Bob lui-même et Alice observatrice"
        );
        assert_eq!(update.payload, vec![0x0B, 0x00, 0x00, 0x08, 0xFF]);
        assert_eq!(reg.slots.lock().unwrap().get(&2).unwrap().meta.dirty, 0);

        let again = reg.tick(256);
        assert!(again.meta.is_empty(), "plus rien de sale au tick suivant");
    }

    #[test]
    fn swing_refused_inside_half_duration_accepted_after() {
        assert!(accepts_swing(None, 100, 6), "premier balancement accepté");
        assert!(
            !accepts_swing(Some(100), 102, 6),
            "second balancement à 2 ticks refusé"
        );
        assert!(
            accepts_swing(Some(100), 104, 6),
            "balancement à 4 ticks accepté"
        );
        assert!(
            accepts_swing(Some(100), 100, 6),
            "même tick (elapsed 0) accepté"
        );
    }

    #[test]
    fn try_swing_targets_observers_and_enforces_delay() {
        let reg = registry();
        let (tx_a, _rx_a) = unbounded_channel();
        let (tx_b, _rx_b) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        reg.register(2, 11, (0.5, -60.0, 0.5), "Bob".to_owned(), 1, 0, tx_b);
        reg.update_sent_chunks(1, &full_square((0, 0)));
        reg.update_sent_chunks(2, &full_square((0, 0)));
        reg.activate(1);
        reg.activate(2);
        reg.tick(256);

        let (entity_id, senders) = reg.try_swing(2, 6).expect("premier balancement accepté");
        assert_eq!(entity_id, 11);
        assert_eq!(senders.len(), 1, "seul l'observateur Alice est visé");
        reg.tick(256);
        assert!(
            reg.try_swing(2, 6).is_none(),
            "balancement un tick après le précédent refusé"
        );
    }

    #[test]
    fn update_mainhand_detects_change_and_targets_observers() {
        let reg = registry();
        let (tx_a, _rx_a) = unbounded_channel();
        let (tx_b, _rx_b) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Alice".to_owned(), 1, 0, tx_a);
        reg.register(2, 11, (0.5, -60.0, 0.5), "Bob".to_owned(), 1, 0, tx_b);
        reg.update_sent_chunks(1, &full_square((0, 0)));
        reg.update_sent_chunks(2, &full_square((0, 0)));
        reg.activate(1);
        reg.activate(2);
        reg.tick(256);

        let item = ItemStack::new(55, 1);
        let (entity_id, senders) = reg
            .update_mainhand(2, item.clone())
            .expect("changement détecté");
        assert_eq!(entity_id, 11);
        assert_eq!(senders.len(), 1);
        assert!(
            reg.update_mainhand(2, item).is_none(),
            "aucun changement: pas de rediffusion"
        );
        let (_eid, _senders) = reg
            .update_mainhand(2, ItemStack::Empty)
            .expect("passage plein->vide détecté");
    }

    #[test]
    fn clock_starts_at_zero_and_clear() {
        let reg = registry();
        assert_eq!(reg.time_snapshot(), (0, 0, 0));
        assert_eq!(reg.overworld_total(), 0);
        assert_eq!(reg.weather(), Weather::default());
    }

    #[test]
    fn tick_time_increments_all_clocks_and_flags_each_twentieth() {
        let reg = registry();
        for expected in 1..=19 {
            let (game_time, broadcast) = reg.tick_time();
            assert_eq!(game_time, expected);
            assert!(!broadcast);
        }
        let (game_time, broadcast) = reg.tick_time();
        assert_eq!(game_time, 20);
        assert!(broadcast, "diffusion tous les 20 ticks");
        assert_eq!(reg.time_snapshot(), (20, 20, 20));
    }

    #[test]
    fn set_overworld_time_diverges_from_game_time() {
        let reg = registry();
        reg.tick_time();
        reg.tick_time();
        let game_time = reg.set_overworld_time(13_000);
        assert_eq!(game_time, 2);
        assert_eq!(reg.overworld_total(), 13_000);
        assert_eq!(reg.time_snapshot(), (2, 13_000, 2));
    }

    #[test]
    fn advance_overworld_to_marker_moves_or_reports_already_there() {
        let reg = registry();
        reg.set_overworld_time(13_000);
        let (_game_time, target) = reg.advance_overworld_to_marker(1_000).unwrap();
        assert_eq!(target, 25_000);
        assert_eq!(reg.overworld_total(), 25_000);
        assert!(reg.advance_overworld_to_marker(1_000).is_none());
        assert_eq!(reg.overworld_total(), 25_000);
    }

    #[test]
    fn set_appearance_does_not_mark_dirty() {
        let reg = registry();
        let (tx, _rx) = unbounded_channel();
        reg.register(1, 10, (0.5, -60.0, 0.5), "Verdi".to_owned(), 1, 0, tx);
        reg.set_appearance(1, 0x7F, HumanoidArm::Left);
        let slots = reg.slots.lock().unwrap();
        let meta = slots.get(&1).unwrap().meta;
        assert_eq!(meta.skin, 0x7F);
        assert_eq!(meta.arm, HumanoidArm::Left);
        assert_eq!(meta.dirty, 0);
    }
}
