use std::sync::Arc;

use tokio::time::{Duration, Instant};
use verdigris_protocol::physics_tables::{FluidState, fluid_state};
use verdigris_protocol::play::block_destruction_payload;
use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::{
    ABORT_DESTROY_BLOCK, AIR_STATE, BlockPos, GameMode, ItemStack, PlayerAction,
    START_DESTROY_BLOCK, STOP_DESTROY_BLOCK, State, World, block_experience, block_update_payload,
    destroy_speed, is_air, tool_of, water_amount,
};
use verdigris_worldgen::xoroshiro::Xoroshiro;

use crate::loot::{block_drops, block_loot};
use crate::mining::{Stance, destroy_progress, has_correct_tool};
use crate::mining_gear::{self, Boosts, Tool};
use crate::placement::twin_to_break;
use crate::player::{ActionResult, CREATIVE_REACH, PlayerState, SURVIVAL_REACH, write_tracked};
use crate::registry::PlayerRegistry;
use crate::rules::Rule;
use crate::teleport::seed_rng;
use crate::tool_wear::{self, cost_of_breaking};
use crate::transport::ClientStream as TcpStream;
use crate::{Framing, Session, frame_arc, on_ground_flag, write_packet};

const TICK: Duration = Duration::from_millis(50);
const STOP_THRESHOLD: f32 = 0.7;
const REACH_MARGIN: f64 = 1.0;
const FULL_WATER: f64 = 9.0;
const STAGES: f32 = 10.0;
const NO_STAGE: i8 = -1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrackStage {
    pub pos: BlockPos,
    pub stage: i8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Dig {
    pos: BlockPos,
    started: u64,
    stage: i8,
    stopped_early: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Started {
    broken: bool,
    replaced: Option<BlockPos>,
}

pub struct Digging {
    opened: Instant,
    now: u64,
    on_ground: bool,
    dig: Option<Dig>,
    stages: Vec<CrackStage>,
    drops: Vec<(BlockPos, ItemStack)>,
    kept_whole: Vec<(BlockPos, ItemStack)>,
    mined: u32,
    strain: i32,
    pub(crate) shown_boosts: Boosts,
    points: Vec<(BlockPos, i32)>,
    rng: Xoroshiro,
}

impl Default for Digging {
    fn default() -> Self {
        Digging {
            opened: Instant::now(),
            now: 0,
            on_ground: true,
            dig: None,
            stages: Vec::new(),
            drops: Vec::new(),
            kept_whole: Vec::new(),
            mined: 0,
            strain: 0,
            shown_boosts: Boosts::default(),
            points: Vec::new(),
            rng: Xoroshiro::from_seed(seed_rng() as i64),
        }
    }
}

fn crack_stage(progress: f32) -> i8 {
    (progress * STAGES).clamp(0.0, STAGES) as i8
}

impl Digging {
    pub fn clock(&self) -> u64 {
        (self.opened.elapsed().as_millis() / TICK.as_millis()) as u64
    }

    pub fn observe(&mut self, now: u64, on_ground: bool) {
        self.now = now;
        self.on_ground = on_ground;
    }

    pub fn take_mined(&mut self) -> u32 {
        std::mem::take(&mut self.mined)
    }

    pub fn take_strain(&mut self) -> i32 {
        std::mem::take(&mut self.strain)
    }

    pub fn abandon(&mut self) {
        if let Some(dig) = self.dig.take() {
            self.show(dig.pos, NO_STAGE);
        }
    }

    fn show(&mut self, pos: BlockPos, stage: i8) {
        self.stages.push(CrackStage { pos, stage });
    }

    fn accumulated(&self, dig: Dig, per_tick: f32) -> f32 {
        per_tick * (self.now.saturating_sub(dig.started) + 1) as f32
    }

    fn start(&mut self, pos: BlockPos, per_tick: f32) -> Started {
        let replaced = self.dig.map(|dig| dig.pos);
        if per_tick >= 1.0 {
            self.abandon();
            return Started {
                broken: true,
                replaced,
            };
        }
        let stage = crack_stage(per_tick);
        self.dig = Some(Dig {
            pos,
            started: self.now,
            stage,
            stopped_early: false,
        });
        self.show(pos, stage);
        Started {
            broken: false,
            replaced,
        }
    }

    fn stop(&mut self, pos: BlockPos, per_tick: f32) -> bool {
        let Some(dig) = self.dig.filter(|dig| dig.pos == pos) else {
            return false;
        };
        if self.accumulated(dig, per_tick) >= STOP_THRESHOLD {
            self.abandon();
            return true;
        }
        self.dig = Some(Dig {
            stopped_early: true,
            ..dig
        });
        false
    }

    fn tick(&mut self, per_tick: Option<f32>) -> Option<BlockPos> {
        let dig = self.dig?;
        let Some(per_tick) = per_tick else {
            self.abandon();
            return None;
        };
        let progress = self.accumulated(dig, per_tick);
        if dig.stopped_early && progress >= 1.0 {
            self.abandon();
            return Some(dig.pos);
        }
        let stage = crack_stage(progress);
        if stage != dig.stage {
            self.dig = Some(Dig { stage, ..dig });
            self.show(dig.pos, stage);
        }
        None
    }

    fn harvest(&mut self, world: &World, pos: BlockPos, tool: &Tool) {
        let Ok(loot) = block_loot() else {
            return;
        };
        let state = state_at(world, pos);
        let above = |dy| state_at(world, pos.offset(0, dy, 0));
        let carried = world.pack(pos).map(|entity| entity.components());
        for stack in block_drops(loot, state, tool, &above, carried.as_ref(), &mut self.rng) {
            self.drops.push((pos, stack));
        }
        if has_correct_tool(state, tool.item) {
            let rng = &mut self.rng;
            let draw = |&(least, most)| least + rng.next_int_bounded(most - least + 1);
            let drawn = block_experience(state).iter().map(draw).sum();
            let points = tool.block_experience(state, drawn);
            self.points.push((pos, points));
        }
        let Some(twin) = twin_to_break(world, pos, state as u16) else {
            return;
        };
        let alone = |_| i32::from(AIR_STATE);
        let bare = Tool::default();
        let twin_state = state_at(world, twin);
        for stack in block_drops(loot, twin_state, &bare, &alone, None, &mut self.rng) {
            self.drops.push((twin, stack));
        }
    }
}

#[derive(Debug, Default)]
struct Outcome {
    updates: Vec<(BlockPos, i32)>,
    changed: Vec<BlockPos>,
    lost: Vec<(BlockPos, ItemStack)>,
}

impl Outcome {
    fn resync(&mut self, world: &World, pos: BlockPos) {
        self.updates.push((pos, state_at(world, pos)));
    }

    fn break_block(&mut self, world: &World, author: i32, pos: BlockPos) {
        let state = world.state_at(pos.x, pos.y, pos.z);
        let twin = twin_to_break(world, pos, state);
        for target in [Some(pos), twin].into_iter().flatten() {
            let left = fluid_state(state_at(world, target));
            let after = write_tracked(
                world,
                author,
                target,
                left.map_or(AIR_STATE, FluidState::block_state),
                &mut self.changed,
                &mut self.lost,
            );
            self.updates.push((target, after));
        }
    }
}

fn state_at(world: &World, pos: BlockPos) -> i32 {
    world.state_at(pos.x, pos.y, pos.z) as i32
}

fn distance_to_cell(coordinate: f64, cell: i32) -> f64 {
    let low = cell as f64;
    (low - coordinate).max(coordinate - (low + 1.0)).max(0.0)
}

impl PlayerState {
    fn held_item(&self) -> Option<i32> {
        self.inventory.selected_item().map(|slot| slot.item)
    }

    fn within_break_reach(&self, pos: BlockPos, reach: f64) -> bool {
        let [x, y, z] = self.bucket_eye();
        let (dx, dy, dz) = (
            distance_to_cell(x, pos.x),
            distance_to_cell(y, pos.y),
            distance_to_cell(z, pos.z),
        );
        let limit = reach + REACH_MARGIN;
        dx * dx + dy * dy + dz * dz < limit * limit
    }

    fn eye_in_water(&self, world: &World) -> bool {
        let [x, y, z] = self.bucket_eye();
        let cell = BlockPos {
            x: x.floor() as i32,
            y: y.floor() as i32,
            z: z.floor() as i32,
        };
        let height = match water_amount(state_at(world, cell)) {
            0 => return false,
            _ if water_amount(state_at(world, cell.offset(0, 1, 0))) > 0 => 1.0,
            amount => f64::from(amount) / FULL_WATER,
        };
        y < f64::from(cell.y) + height
    }

    fn progress_per_tick(&self, world: &World, state: i32) -> f32 {
        let stance = Stance {
            on_ground: self.digging.on_ground,
            eye_in_water: self.eye_in_water(world),
        };
        destroy_progress(state, &self.mining_gear(), stance)
    }

    pub(crate) fn dig(&mut self, world: &World, action: PlayerAction) -> ActionResult {
        let mut outcome = Outcome::default();
        match self.mode {
            GameMode::Creative => self.dig_in_creative(world, action, &mut outcome),
            GameMode::Survival => self.dig_in_survival(world, action, &mut outcome),
            GameMode::Adventure | GameMode::Spectator => {}
        }
        ActionResult::Respond {
            updates: outcome.updates,
            changed: outcome.changed,
            lost: outcome.lost,
            ack: action.sequence,
        }
    }

    fn dig_in_creative(&mut self, world: &World, action: PlayerAction, outcome: &mut Outcome) {
        if action.action != START_DESTROY_BLOCK
            || !self.within_break_reach(action.pos, CREATIVE_REACH)
        {
            return;
        }
        let harmless = self
            .held_item()
            .and_then(tool_of)
            .is_some_and(|tool| !tool.can_destroy_blocks_in_creative);
        if harmless {
            outcome.resync(world, action.pos);
        } else {
            let state = state_at(world, action.pos);
            let entity = world.pack(action.pos);
            if let Some(item) = entity.and_then(|entity| entity.creative_item(state)) {
                self.digging.kept_whole.push((action.pos, item));
            }
            outcome.break_block(world, self.entity_id, action.pos);
        }
    }

    fn dig_in_survival(&mut self, world: &World, action: PlayerAction, outcome: &mut Outcome) {
        if action.action == ABORT_DESTROY_BLOCK {
            self.digging.abandon();
            return;
        }
        let state = state_at(world, action.pos);
        if is_air(state) || !self.within_break_reach(action.pos, SURVIVAL_REACH) {
            return;
        }
        match action.action {
            START_DESTROY_BLOCK => {
                let per_tick = self.progress_per_tick(world, state);
                let started = self.digging.start(action.pos, per_tick);
                if let Some(replaced) = started.replaced {
                    outcome.resync(world, replaced);
                }
                if started.broken {
                    self.mine(world, action.pos, outcome);
                }
            }
            STOP_DESTROY_BLOCK if destroy_speed(state) < 0.0 => {
                self.digging.abandon();
                outcome.resync(world, action.pos);
            }
            STOP_DESTROY_BLOCK => {
                let per_tick = self.progress_per_tick(world, state);
                if self.digging.stop(action.pos, per_tick) {
                    self.mine(world, action.pos, outcome);
                }
            }
            _ => {}
        }
    }

    fn continue_digging(&mut self, world: &World) -> Option<Outcome> {
        let dig = self.digging.dig?;
        let state = state_at(world, dig.pos);
        let per_tick = (!is_air(state)).then(|| self.progress_per_tick(world, state));
        let pos = self.digging.tick(per_tick)?;
        let mut outcome = Outcome::default();
        self.mine(world, pos, &mut outcome);
        Some(outcome)
    }

    fn mine(&mut self, world: &World, pos: BlockPos, outcome: &mut Outcome) {
        let tool = self.mining_gear().tool;
        self.digging.harvest(world, pos, &tool);
        self.digging.mined += 1;
        self.digging.strain += cost_of_breaking(state_at(world, pos), tool.item);
        outcome.break_block(world, self.entity_id, pos);
    }
}

pub(crate) fn observe(session: &mut Session<'_>) {
    let now = session.player.digging.clock();
    let on_ground = on_ground_flag(session.view.flags);
    session.player.digging.observe(now, on_ground);
}

fn stage_frame(entity_id: i32, pos: BlockPos, stage: i8) -> Option<Arc<[u8]>> {
    frame_arc(
        play_cb::BLOCK_DESTRUCTION,
        &block_destruction_payload(entity_id, pos, stage),
    )
}

pub(crate) fn erased_frame(entity_id: i32, pos: BlockPos) -> Option<Arc<[u8]>> {
    stage_frame(entity_id, pos, NO_STAGE)
}

pub(crate) fn publish(player: &mut PlayerState, registry: &PlayerRegistry, uuid: u128) {
    for CrackStage { pos, stage } in player.digging.stages.drain(..) {
        registry.diffuse_block_destruction(uuid, pos, stage, |entity_id| {
            stage_frame(entity_id, pos, stage)
        });
    }
    if !registry.rules.allows(Rule::BlockDrops) {
        player.digging.drops.clear();
        player.digging.points.clear();
    }
    for (pos, stack) in player.digging.drops.drain(..) {
        registry.items.drop_from_block(pos, stack);
    }
    let center = |pos: BlockPos| [pos.x, pos.y, pos.z].map(|cell| f64::from(cell) + 0.5);
    for (pos, stack) in player.digging.kept_whole.drain(..) {
        registry.items.pop(center(pos), stack);
    }
    for (pos, points) in player.digging.points.drain(..) {
        registry.drop_experience(center(pos), points);
    }
}

pub(crate) async fn tick(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    session: &mut Session<'_>,
) -> bool {
    if mining_gear::show(stream, framing, session).await {
        return true;
    }
    observe(session);
    let broken = session.player.continue_digging(session.world);
    publish(&mut session.player, &session.registry, session.uuid);
    let Some(outcome) = broken else {
        return false;
    };
    let worn = tool_wear::settle(session);
    for (pos, stack) in outcome.lost {
        session.registry.items.scatter(pos, stack);
    }
    for (pos, block_state) in outcome.updates {
        let payload = block_update_payload(pos, block_state);
        if write_packet(stream, framing, state, play_cb::BLOCK_UPDATE, &payload)
            .await
            .is_err()
        {
            return true;
        }
    }
    tool_wear::show(stream, framing, session, worn).await
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::enchants::tests::enchanted;
    use crate::player::{Inventory, ItemSlot};
    use verdigris_protocol::{
        CHANGE_DESTROY_DIRECTION, default_state_of_name, item_id_of_name, state_with,
        water_source_state,
    };

    const HERE: BlockPos = BlockPos { x: 0, y: -60, z: 1 };
    const NEXT: BlockPos = BlockPos { x: 1, y: -60, z: 1 };
    const FEET: (f64, f64, f64) = (0.5, -60.0, 0.5);
    const WOODEN_PICKAXE_ON_STONE: f32 = 2.0 / 1.5 / 30.0;

    fn state(name: &str) -> i32 {
        default_state_of_name(&format!("minecraft:{name}")).unwrap()
    }

    fn put(world: &World, pos: BlockPos, state: i32) {
        world.set_state(pos.x, pos.y, pos.z, state as u16);
    }

    fn holding(mode: GameMode, item: Option<&str>) -> PlayerState {
        let mut inventory = Inventory::new();
        inventory.slots[0] = item
            .map(|name| ItemSlot::new(item_id_of_name(&format!("minecraft:{name}")).unwrap(), 1));
        PlayerState::with_inventory(mode, FEET, inventory)
    }

    fn stone_world() -> World {
        let world = World::flat().unwrap();
        put(&world, HERE, state("stone"));
        put(&world, NEXT, state("stone"));
        world
    }

    fn act(
        player: &mut PlayerState,
        world: &World,
        now: u64,
        action: i32,
        pos: BlockPos,
    ) -> Vec<(BlockPos, i32)> {
        player.digging.observe(now, true);
        let packet = PlayerAction {
            action,
            pos,
            face: 1,
            sequence: 9,
        };
        match player.handle_player_action(world, packet) {
            ActionResult::Respond { updates, ack, .. } => {
                assert_eq!(ack, 9);
                updates
            }
            other => panic!("{other:?}"),
        }
    }

    fn wait(player: &mut PlayerState, world: &World, now: u64) -> Option<Vec<(BlockPos, i32)>> {
        player.digging.observe(now, true);
        player
            .continue_digging(world)
            .map(|outcome| outcome.updates)
    }

    fn shown(player: &mut PlayerState) -> Vec<(BlockPos, i8)> {
        player
            .digging
            .stages
            .drain(..)
            .map(|crack| (crack.pos, crack.stage))
            .collect()
    }

    fn at(digging: &mut Digging, now: u64) -> &mut Digging {
        digging.observe(now, true);
        digging
    }

    #[test]
    fn stages_follow_vanilla_tick_by_tick() {
        let mut digging = Digging::default();
        assert_eq!(
            at(&mut digging, 100).start(HERE, WOODEN_PICKAXE_ON_STONE),
            Started {
                broken: false,
                replaced: None
            }
        );
        let mut seen = vec![(0, 0)];
        digging.stages.clear();
        for tick in 1..=40 {
            let broken = at(&mut digging, 100 + tick).tick(Some(WOODEN_PICKAXE_ON_STONE));
            assert_eq!(broken, None, "sans STOP le serveur ne casse rien");
            seen.extend(digging.stages.drain(..).map(|crack| (tick, crack.stage)));
        }
        assert_eq!(
            seen,
            [
                (0, 0),
                (2, 1),
                (4, 2),
                (6, 3),
                (8, 4),
                (11, 5),
                (13, 6),
                (15, 7),
                (17, 8),
                (20, 9),
                (22, 10)
            ]
        );
    }

    #[test]
    fn stop_breaks_from_seven_tenths() {
        for (elapsed, broken) in [(0, false), (14, false), (15, true), (22, true)] {
            let mut digging = Digging::default();
            digging.start(HERE, WOODEN_PICKAXE_ON_STONE);
            let stopped = at(&mut digging, elapsed).stop(HERE, WOODEN_PICKAXE_ON_STONE);
            assert_eq!(stopped, broken, "{elapsed} ticks");
            assert_eq!(digging.dig.is_none(), broken, "{elapsed} ticks");
        }
    }

    #[test]
    fn early_stop_breaks_when_the_time_is_up() {
        let mut digging = Digging::default();
        digging.start(HERE, WOODEN_PICKAXE_ON_STONE);
        assert!(!at(&mut digging, 10).stop(HERE, WOODEN_PICKAXE_ON_STONE));
        for tick in 11..22 {
            let broken = at(&mut digging, tick).tick(Some(WOODEN_PICKAXE_ON_STONE));
            assert_eq!(broken, None, "{tick} ticks");
        }
        digging.stages.clear();
        let broken = at(&mut digging, 22).tick(Some(WOODEN_PICKAXE_ON_STONE));
        assert_eq!(broken, Some(HERE));
        assert_eq!(
            digging.stages,
            [CrackStage {
                pos: HERE,
                stage: NO_STAGE
            }]
        );
        assert_eq!(at(&mut digging, 23).tick(Some(1.0)), None);
    }

    #[test]
    fn vanished_block_ends_the_dig() {
        let mut digging = Digging::default();
        digging.start(HERE, 0.1);
        digging.stages.clear();
        assert_eq!(at(&mut digging, 3).tick(None), None);
        assert_eq!(digging.stages.len(), 1);
        assert_eq!(digging.stages[0].stage, NO_STAGE);
        assert!(digging.dig.is_none());
    }

    #[test]
    fn wooden_pickaxe_breaks_stone_after_stop() {
        let world = stone_world();
        let mut player = holding(GameMode::Survival, Some("wooden_pickaxe"));
        assert!(act(&mut player, &world, 0, START_DESTROY_BLOCK, HERE).is_empty());
        assert_eq!(wait(&mut player, &world, 12), None);
        assert_eq!(
            act(&mut player, &world, 22, STOP_DESTROY_BLOCK, HERE),
            [(HERE, 0)]
        );
        assert_eq!(shown(&mut player), [(HERE, 0), (HERE, 5), (HERE, -1)]);
        assert_eq!(state_at(&world, HERE), 0);
    }

    #[test]
    fn early_stop_leaves_the_block_until_the_tick_breaks_it() {
        let world = stone_world();
        let mut player = holding(GameMode::Survival, Some("wooden_pickaxe"));
        act(&mut player, &world, 0, START_DESTROY_BLOCK, HERE);
        assert!(act(&mut player, &world, 10, STOP_DESTROY_BLOCK, HERE).is_empty());
        assert_eq!(wait(&mut player, &world, 21), None);
        assert_eq!(state_at(&world, HERE), state("stone"));
        assert_eq!(wait(&mut player, &world, 22), Some(vec![(HERE, 0)]));
        assert_eq!(state_at(&world, HERE), 0);
    }

    fn enchant(player: &mut PlayerState, levels: &[(&str, i32)]) {
        let held = player.inventory.slots[0].as_mut().unwrap();
        *held = enchanted(held.item, levels);
    }

    #[test]
    fn early_stop_waits_for_the_enchanted_time_too() {
        let world = stone_world();
        let mut player = holding(GameMode::Survival, Some("wooden_pickaxe"));
        enchant(&mut player, &[("efficiency", 3)]);
        act(&mut player, &world, 0, START_DESTROY_BLOCK, HERE);
        assert!(act(&mut player, &world, 1, STOP_DESTROY_BLOCK, HERE).is_empty());
        assert_eq!(wait(&mut player, &world, 2), None);
        assert_eq!(wait(&mut player, &world, 3), Some(vec![(HERE, 0)]));
    }

    #[test]
    fn silk_touch_keeps_the_ore_and_fortune_multiplies_it() {
        let mine = |levels: &[(&str, i32)]| {
            let world = World::flat().unwrap();
            put(&world, HERE, state("diamond_ore"));
            let mut player = holding(GameMode::Survival, Some("iron_pickaxe"));
            enchant(&mut player, levels);
            act(&mut player, &world, 0, START_DESTROY_BLOCK, HERE);
            act(&mut player, &world, 500, STOP_DESTROY_BLOCK, HERE);
            let [(_, ItemStack::Item { item, count, .. })] = dropped(&mut player)[..] else {
                panic!("une seule pile attendue");
            };
            (item, count, player.digging.points[0].1)
        };
        let id = |name| item_id_of_name(name).unwrap();
        let ore = id("minecraft:diamond_ore");
        assert_eq!(mine(&[("silk_touch", 1)]), (ore, 1, 0));
        let lucky: Vec<_> = (0..200).map(|_| mine(&[("fortune", 3)])).collect();
        let diamond = id("minecraft:diamond");
        assert!(lucky.iter().all(|drop| drop.0 == diamond && drop.2 >= 3));
        let counts: BTreeSet<i32> = lucky.iter().map(|drop| drop.1).collect();
        assert_eq!(counts, BTreeSet::from([1, 2, 3, 4]));
    }

    #[test]
    fn each_block_mined_in_survival_is_counted_once() {
        let tool = Some("wooden_pickaxe");
        for (mode, stop, mined) in [
            (GameMode::Survival, 22, 1),
            (GameMode::Survival, 10, 1),
            (GameMode::Creative, 22, 0),
        ] {
            let world = stone_world();
            let mut player = holding(mode, tool);
            act(&mut player, &world, 0, START_DESTROY_BLOCK, HERE);
            act(&mut player, &world, stop, STOP_DESTROY_BLOCK, HERE);
            wait(&mut player, &world, 23);
            assert_eq!(state_at(&world, HERE), 0);
            assert_eq!(player.digging.take_mined(), mined, "{mode:?} {stop}");
            assert_eq!(player.digging.take_mined(), 0);
        }
    }

    #[test]
    fn only_hard_blocks_mined_in_survival_strain_the_tool() {
        for (mode, block, tool, strain) in [
            (GameMode::Survival, "stone", Some("wooden_pickaxe"), 1),
            (GameMode::Survival, "stone", Some("iron_sword"), 2),
            (GameMode::Survival, "stone", None, 0),
            (GameMode::Survival, "short_grass", Some("shears"), 0),
            (GameMode::Creative, "stone", Some("wooden_pickaxe"), 0),
        ] {
            let mut player = miner(mode, block, tool);
            assert_eq!(player.digging.take_strain(), strain, "{block} {tool:?}");
            assert_eq!(player.digging.take_strain(), 0);
        }
    }

    #[test]
    fn packets_alone_never_break_stone_by_hand() {
        let world = stone_world();
        let mut player = holding(GameMode::Survival, None);
        for _ in 0..50 {
            act(&mut player, &world, 500, START_DESTROY_BLOCK, HERE);
            act(&mut player, &world, 500, STOP_DESTROY_BLOCK, HERE);
        }
        assert_eq!(wait(&mut player, &world, 501), None);
        assert_eq!(state_at(&world, HERE), state("stone"));
    }

    #[test]
    fn abort_ends_the_dig_and_stop_alone_does_nothing() {
        let world = stone_world();
        for aborted in [HERE, NEXT] {
            let mut player = holding(GameMode::Survival, Some("wooden_pickaxe"));
            act(&mut player, &world, 0, START_DESTROY_BLOCK, HERE);
            assert!(act(&mut player, &world, 5, ABORT_DESTROY_BLOCK, aborted).is_empty());
            assert!(act(&mut player, &world, 60, STOP_DESTROY_BLOCK, HERE).is_empty());
            assert_eq!(wait(&mut player, &world, 90), None);
            assert_eq!(shown(&mut player), [(HERE, 0), (HERE, -1)]);
            assert_eq!(state_at(&world, HERE), state("stone"));
        }
    }

    #[test]
    fn stop_elsewhere_and_direction_changes_keep_the_dig() {
        let world = stone_world();
        let mut player = holding(GameMode::Survival, Some("wooden_pickaxe"));
        act(&mut player, &world, 0, START_DESTROY_BLOCK, HERE);
        assert!(act(&mut player, &world, 5, STOP_DESTROY_BLOCK, NEXT).is_empty());
        assert!(act(&mut player, &world, 6, CHANGE_DESTROY_DIRECTION, HERE).is_empty());
        assert!(act(&mut player, &world, 7, CHANGE_DESTROY_DIRECTION, NEXT).is_empty());
        assert_eq!(shown(&mut player), [(HERE, 0)]);
        assert_eq!(
            act(&mut player, &world, 22, STOP_DESTROY_BLOCK, HERE),
            [(HERE, 0)]
        );
        assert_eq!(state_at(&world, NEXT), state("stone"));
    }

    #[test]
    fn second_start_resyncs_the_first_block() {
        let world = stone_world();
        let mut player = holding(GameMode::Survival, Some("wooden_pickaxe"));
        act(&mut player, &world, 0, START_DESTROY_BLOCK, HERE);
        assert_eq!(
            act(&mut player, &world, 5, START_DESTROY_BLOCK, NEXT),
            [(HERE, state("stone"))]
        );
        assert_eq!(shown(&mut player), [(HERE, 0), (NEXT, 0)]);
        assert!(act(&mut player, &world, 20, STOP_DESTROY_BLOCK, HERE).is_empty());
        assert_eq!(
            act(&mut player, &world, 27, STOP_DESTROY_BLOCK, NEXT),
            [(NEXT, 0)]
        );
        assert_eq!(state_at(&world, HERE), state("stone"));
    }

    #[test]
    fn instant_blocks_break_on_start_without_cracks() {
        let world = stone_world();
        put(&world, NEXT, state("short_grass"));
        let mut player = holding(GameMode::Survival, None);
        assert_eq!(
            act(&mut player, &world, 0, START_DESTROY_BLOCK, NEXT),
            [(NEXT, 0)]
        );
        assert!(shown(&mut player).is_empty());
        act(&mut player, &world, 1, START_DESTROY_BLOCK, HERE);
        put(&world, NEXT, state("short_grass"));
        assert_eq!(
            act(&mut player, &world, 2, START_DESTROY_BLOCK, NEXT),
            [(HERE, state("stone")), (NEXT, 0)]
        );
        assert_eq!(shown(&mut player), [(HERE, 0), (HERE, -1)]);
    }

    #[test]
    fn unbreakable_block_is_resynced_on_stop() {
        let world = stone_world();
        put(&world, HERE, state("bedrock"));
        let mut player = holding(GameMode::Survival, Some("netherite_pickaxe"));
        assert!(act(&mut player, &world, 0, START_DESTROY_BLOCK, HERE).is_empty());
        assert_eq!(wait(&mut player, &world, 1_000_000), None);
        assert_eq!(
            act(&mut player, &world, 1_000_000, STOP_DESTROY_BLOCK, HERE),
            [(HERE, state("bedrock"))]
        );
        assert_eq!(shown(&mut player), [(HERE, 0), (HERE, -1)]);
        assert_eq!(state_at(&world, HERE), state("bedrock"));
    }

    #[test]
    fn both_halves_fall_in_a_delayed_break() {
        let world = World::flat().unwrap();
        let door = state("oak_door");
        let id = verdigris_protocol::state_to_block(door).id;
        let above = HERE.offset(0, 1, 0);
        put(&world, HERE, state_with(id, &[("half", "lower")]).unwrap());
        put(&world, above, state_with(id, &[("half", "upper")]).unwrap());
        let mut player = holding(GameMode::Survival, Some("diamond_axe"));
        act(&mut player, &world, 0, START_DESTROY_BLOCK, above);
        act(&mut player, &world, 0, STOP_DESTROY_BLOCK, above);
        assert_eq!(
            wait(&mut player, &world, 40),
            Some(vec![(above, 0), (HERE, 0)])
        );
    }

    #[test]
    fn a_soaked_block_leaves_its_water_behind() {
        let world = World::flat().unwrap();
        let water = state("water");
        let slab = verdigris_protocol::state_to_block(state("oak_slab")).id;
        let soaked = state_with(slab, &[("waterlogged", "true")]).unwrap();
        for block in [soaked, state("seagrass")] {
            put(&world, HERE, block);
            let mut player = holding(GameMode::Creative, None);
            act(&mut player, &world, 0, START_DESTROY_BLOCK, HERE);
            assert_eq!(state_at(&world, HERE), water);
        }
    }

    fn dropped(player: &mut PlayerState) -> Vec<(BlockPos, ItemStack)> {
        std::mem::take(&mut player.digging.drops)
    }

    fn one(name: &str) -> ItemStack {
        ItemStack::new(item_id_of_name(&format!("minecraft:{name}")).unwrap(), 1)
    }

    fn miner(mode: GameMode, block: &str, tool: Option<&str>) -> PlayerState {
        let world = World::flat().unwrap();
        put(&world, HERE, state(block));
        let mut player = holding(mode, tool);
        act(&mut player, &world, 0, START_DESTROY_BLOCK, HERE);
        act(&mut player, &world, 1_000_000, STOP_DESTROY_BLOCK, HERE);
        player
    }

    fn mined(mode: GameMode, block: &str, tool: Option<&str>) -> Vec<(BlockPos, ItemStack)> {
        dropped(&mut miner(mode, block, tool))
    }

    fn earned(mode: GameMode, block: &str, tool: Option<&str>) -> i32 {
        let points = miner(mode, block, tool).digging.points;
        assert!(points.iter().all(|(pos, _)| *pos == HERE));
        points.iter().map(|(_, points)| points).sum()
    }

    #[test]
    fn the_tool_decides_what_falls() {
        for (block, tool, item) in [
            ("stone", Some("wooden_pickaxe"), Some("cobblestone")),
            ("stone", None, None),
            ("iron_ore", Some("wooden_pickaxe"), None),
            ("iron_ore", Some("stone_pickaxe"), Some("raw_iron")),
            ("oak_log", None, Some("oak_log")),
            ("cobweb", Some("shears"), Some("cobweb")),
            ("glass", None, None),
        ] {
            let expected: Vec<_> = item.map(|name| (HERE, one(name))).into_iter().collect();
            assert_eq!(
                mined(GameMode::Survival, block, tool),
                expected,
                "{block} avec {tool:?}"
            );
        }
    }

    #[test]
    fn nothing_falls_outside_survival() {
        for mode in [GameMode::Creative, GameMode::Adventure, GameMode::Spectator] {
            assert_eq!(mined(mode, "stone", Some("iron_pickaxe")), []);
        }
    }

    #[test]
    fn ores_give_experience_to_the_right_tool_in_survival() {
        let pickaxe = Some("iron_pickaxe");
        let drawn = |block| -> BTreeSet<i32> {
            let draws = 0..200;
            draws
                .map(|_| earned(GameMode::Survival, block, pickaxe))
                .collect()
        };
        assert_eq!(drawn("coal_ore"), BTreeSet::from([0, 1, 2]));
        assert_eq!(drawn("deepslate_diamond_ore"), (3..=7).collect());
        assert_eq!(drawn("iron_ore"), BTreeSet::from([0]));
        let spawner = drawn("spawner");
        assert!(spawner.len() > 15 && spawner.iter().all(|points| (15..=43).contains(points)));
        assert_eq!(earned(GameMode::Survival, "sculk_catalyst", None), 5);
        assert_eq!(
            earned(GameMode::Survival, "diamond_ore", Some("stone_pickaxe")),
            0
        );
        assert_eq!(earned(GameMode::Survival, "lapis_ore", None), 0);
        assert_eq!(earned(GameMode::Creative, "diamond_ore", pickaxe), 0);
    }

    #[test]
    fn a_filled_chest_gives_its_content_and_itself_once() {
        let world = World::flat().unwrap();
        put(&world, HERE, state("chest"));
        world.set_block_entity_slot(HERE.x, HERE.y, HERE.z, 4, one("diamond"));
        let mut player = holding(GameMode::Survival, None);
        act(&mut player, &world, 0, START_DESTROY_BLOCK, HERE);
        act(&mut player, &world, 1, STOP_DESTROY_BLOCK, HERE);
        assert_eq!(dropped(&mut player), []);
        player.digging.observe(74, true);
        let outcome = player.continue_digging(&world).unwrap();
        assert_eq!(outcome.lost, [(HERE, one("diamond"))]);
        assert_eq!(dropped(&mut player), [(HERE, one("chest"))]);
    }

    #[test]
    fn a_door_falls_once_from_its_lower_half() {
        let door = state("oak_door");
        let id = verdigris_protocol::state_to_block(door).id;
        let above = HERE.offset(0, 1, 0);
        for target in [HERE, above] {
            let world = World::flat().unwrap();
            put(&world, HERE, state_with(id, &[("half", "lower")]).unwrap());
            put(&world, above, state_with(id, &[("half", "upper")]).unwrap());
            let mut player = holding(GameMode::Survival, Some("diamond_axe"));
            act(&mut player, &world, 0, START_DESTROY_BLOCK, target);
            act(&mut player, &world, 500, STOP_DESTROY_BLOCK, target);
            assert_eq!(dropped(&mut player), [(HERE, one("oak_door"))]);
        }
    }

    #[test]
    fn tall_grass_is_read_before_it_disappears() {
        let grass = state("tall_grass");
        let id = verdigris_protocol::state_to_block(grass).id;
        let above = HERE.offset(0, 1, 0);
        for target in [HERE, above] {
            let world = World::flat().unwrap();
            put(&world, HERE, state_with(id, &[("half", "lower")]).unwrap());
            put(&world, above, state_with(id, &[("half", "upper")]).unwrap());
            let mut player = holding(GameMode::Survival, Some("shears"));
            act(&mut player, &world, 0, START_DESTROY_BLOCK, target);
            let short_grass = item_id_of_name("minecraft:short_grass").unwrap();
            assert_eq!(
                dropped(&mut player),
                [(target, ItemStack::new(short_grass, 2))]
            );
            assert_eq!(state_at(&world, HERE), 0);
            assert_eq!(state_at(&world, above), 0);
        }
    }

    #[test]
    fn swords_break_nothing_in_creative() {
        for (item, broken) in [
            (Some("iron_sword"), false),
            (Some("trident"), false),
            (Some("mace"), false),
            (Some("iron_pickaxe"), true),
            (None, true),
        ] {
            let world = stone_world();
            let mut player = holding(GameMode::Creative, item);
            let after = if broken { 0 } else { state("stone") };
            assert_eq!(
                act(&mut player, &world, 0, START_DESTROY_BLOCK, HERE),
                [(HERE, after)],
                "{item:?}"
            );
            assert_eq!(state_at(&world, HERE), after, "{item:?}");
            assert!(shown(&mut player).is_empty());
        }
    }

    #[test]
    fn reach_is_measured_to_the_nearest_face() {
        let player = holding(GameMode::Survival, None);
        let reaches = |x: i32, reach: f64| {
            let y = player.bucket_eye()[1].floor() as i32;
            player.within_break_reach(BlockPos { x, y, z: 0 }, reach)
        };
        assert!(reaches(5, SURVIVAL_REACH));
        assert!(!reaches(6, SURVIVAL_REACH));
        assert!(reaches(-5, SURVIVAL_REACH));
        assert!(!reaches(-6, SURVIVAL_REACH));
        assert!(reaches(6, CREATIVE_REACH));
        assert!(!reaches(7, CREATIVE_REACH));
        assert!(!reaches(i32::MAX, CREATIVE_REACH));
        assert!(!reaches(i32::MIN, CREATIVE_REACH));
    }

    #[test]
    fn out_of_reach_actions_only_ack() {
        let world = stone_world();
        let far = BlockPos { x: 7, ..HERE };
        put(&world, far, state("stone"));
        let mut player = holding(GameMode::Survival, Some("wooden_pickaxe"));
        assert!(act(&mut player, &world, 0, START_DESTROY_BLOCK, far).is_empty());
        assert!(act(&mut player, &world, 30, STOP_DESTROY_BLOCK, far).is_empty());
        assert!(shown(&mut player).is_empty());
        assert_eq!(state_at(&world, far), state("stone"));
    }

    #[test]
    fn water_at_the_eyes_slows_the_dig() {
        let world = stone_world();
        let player = holding(GameMode::Survival, Some("wooden_pickaxe"));
        let dry = player.progress_per_tick(&world, state("stone"));
        let eyes = BlockPos { x: 0, y: -59, z: 0 };
        put(&world, eyes, water_source_state());
        assert!(player.eye_in_water(&world), "0,62 sous la surface a 8/9");
        let wet = player.progress_per_tick(&world, state("stone"));
        assert!((dry / wet - 5.0).abs() < 1e-4);

        let shallow = state_with(
            verdigris_protocol::state_to_block(water_source_state()).id,
            &[("level", "4")],
        )
        .unwrap();
        put(&world, eyes, shallow);
        assert!(!player.eye_in_water(&world), "surface a 4/9");
        put(&world, eyes.offset(0, 1, 0), water_source_state());
        assert!(player.eye_in_water(&world), "colonne pleine");
    }

    #[test]
    fn airborne_player_digs_five_times_slower() {
        let world = stone_world();
        let mut player = holding(GameMode::Survival, Some("wooden_pickaxe"));
        act(&mut player, &world, 0, START_DESTROY_BLOCK, HERE);
        player.digging.observe(22, false);
        assert!(player.continue_digging(&world).is_none());
        assert_eq!(shown(&mut player), [(HERE, 0), (HERE, 2)]);
    }

    #[test]
    fn abandoned_dig_is_erased_once() {
        let world = stone_world();
        let mut player = holding(GameMode::Survival, Some("wooden_pickaxe"));
        act(&mut player, &world, 0, START_DESTROY_BLOCK, HERE);
        player.digging.abandon();
        player.digging.abandon();
        assert_eq!(shown(&mut player), [(HERE, 0), (HERE, -1)]);
    }

    #[test]
    fn a_dug_block_leaves_loot_and_points_only_with_block_drops() {
        for allowed in [true, false] {
            let world = World::flat().unwrap();
            put(&world, HERE, state("coal_ore"));
            let registry = PlayerRegistry::with_permissions("", 20, Vec::new(), 0);
            registry.rules.set(Rule::BlockDrops, allowed.into());
            let mut player = holding(GameMode::Survival, Some("netherite_pickaxe"));
            let mut points = 0;
            for turn in 0..20 {
                put(&world, HERE, state("coal_ore"));
                let start = turn * 100;
                act(&mut player, &world, start, START_DESTROY_BLOCK, HERE);
                act(&mut player, &world, start + 60, STOP_DESTROY_BLOCK, HERE);
                assert_eq!(state_at(&world, HERE), 0);
                points += player
                    .digging
                    .points
                    .iter()
                    .map(|(_, points)| points)
                    .sum::<i32>();
                publish(&mut player, &registry, 1);
            }
            assert!(points > 0);
            assert_eq!(registry.items.stacks().is_empty(), !allowed);
            assert_eq!(registry.orbs.points(), if allowed { points } else { 0 });
        }
    }
}
