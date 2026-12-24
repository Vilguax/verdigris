mod bodies;
mod bubbles;
mod census;
mod conditions;
pub(crate) mod explosion;
#[cfg(test)]
mod explosion_tests;
mod falling;
#[cfg(test)]
mod falling_tests;
pub(crate) mod fire;
#[cfg(test)]
mod fire_tests;
mod fluids;
pub(crate) mod growth;
pub(crate) mod level;
pub(crate) mod light;
mod reactions;
#[cfg(test)]
mod rule_tests;
pub(crate) mod sky;
#[cfg(test)]
mod tests;
mod ticking;
pub(crate) mod tnt;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use verdigris_protocol::chunk::SECTION_COUNT;
use verdigris_protocol::level_packets::{
    BLOCK_ENTITY_DATA_ID, LEVEL_EVENT_ID, SECTION_BLOCKS_UPDATE_ID, block_entity_data_payload,
    level_event_payload, section_blocks_update_payload,
};
use verdigris_protocol::physics_tables::ticks_randomly;
use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::{
    BlockPos, ChunkColumn, MIN_Y, World, block_of_state, block_update_payload, chebyshev,
    chunk_coord,
};
use verdigris_worldgen::lcg::Lcg;
use verdigris_worldgen::xoroshiro::Xoroshiro;

use self::bodies::Bodies;
use self::conditions::Conditions;
use self::explosion::Target;
pub(crate) use self::level::{BREAK_EVENT, Effect};
use self::level::{Level, Place, SectionChanges};
use self::sky::Sky;
pub(crate) use self::ticking::TickingSections;
use self::ticking::Walk;
use crate::chunk_view::DEFAULT_SIMULATION_DISTANCE;
use crate::registry::{Outbound, PlayerRegistry};
use crate::sounds::{self, SOUND_RANGE};
use crate::teleport::seed_rng;
use crate::tending::Chore;
use crate::vitals::DamageSource;
use crate::{frame_arc, push_frame};

pub(crate) const PLANNED_MARGIN: i32 = 1;
pub(crate) const RANDOM_TICK_SPEED: usize = 3;
const SURVEYS_PER_TICK: usize = 32;
const EVENT_RANGE: f64 = 64.0;
const NOBODY: u128 = 0;
const RECENT_TICKS: i64 = 20;

struct Outcome {
    changes: SectionChanges,
    reshaped: Vec<[i32; 3]>,
    effects: Vec<Effect>,
}

pub(crate) struct Simulation {
    rng: Lcg,
    loot: Xoroshiro,
    walk: Walk,
    sections: TickingSections,
    recent: [HashSet<Place>; 2],
    bodies: Bodies,
    random_tick_speed: usize,
    distance: i32,
    sky: Sky,
    chores: Vec<Chore>,
}

pub(crate) fn probe<T>(world: &World, look: impl FnOnce(&mut Level<'_>) -> T) -> T {
    probe_with(world, &mut TickingSections::default(), look)
}

pub(crate) fn probe_with<T>(
    world: &World,
    sections: &mut TickingSections,
    look: impl FnOnce(&mut Level<'_>) -> T,
) -> T {
    let (mut rng, mut loot) = (Lcg::from_seed(0), Xoroshiro::from_seed(0));
    let conditions = Conditions::default();
    look(&mut Level::new(
        world,
        &conditions,
        sections,
        &mut rng,
        &mut loot,
    ))
}

pub(crate) fn under<T>(world: &World, sky: Sky, look: impl FnOnce(&mut Level<'_>) -> T) -> T {
    probe(world, |level| {
        level.sky = sky;
        look(level)
    })
}

#[cfg(test)]
pub(crate) fn rehearse(
    world: &World,
    targets: Vec<Target>,
    rng: &mut Lcg,
    loot: &mut Xoroshiro,
    act: impl FnOnce(&mut Level<'_>),
) -> Vec<Effect> {
    let conditions = Conditions {
        targets,
        ..Conditions::default()
    };
    let sections = &mut TickingSections::default();
    let mut level = Level::new(world, &conditions, sections, rng, loot);
    act(&mut level);
    level.effects
}

impl Simulation {
    pub(crate) fn new(distance: i32) -> Self {
        tokio::task::spawn_blocking(growth::prepare);
        Simulation {
            distance,
            ..Simulation::seeded(seed_rng() as i64)
        }
    }

    fn seeded(seed: i64) -> Self {
        let mut rng = Lcg::from_seed(seed);
        Simulation {
            walk: Walk(rng.fork().next_int()),
            loot: Xoroshiro::from_seed(rng.fork().next_long()),
            rng,
            sections: TickingSections::default(),
            recent: Default::default(),
            bodies: Bodies::default(),
            random_tick_speed: RANDOM_TICK_SPEED,
            distance: DEFAULT_SIMULATION_DISTANCE,
            sky: Sky::default(),
            chores: Vec::new(),
        }
    }

    pub(crate) fn sections(&mut self) -> &mut TickingSections {
        &mut self.sections
    }

    pub(crate) fn tick(&mut self, registry: &PlayerRegistry, world: &World) {
        let players: Vec<(i32, i32)> = registry.with_watchers(|watchers| {
            watchers
                .iter()
                .map(|watcher| (chunk_coord(watcher.x), chunk_coord(watcher.z)))
                .collect()
        });
        let mut conditions = Conditions::of(registry);
        if self.bodies.about_to_blow() || !conditions.blasts.is_empty() {
            conditions.targets = Target::all(registry);
        }
        let (now, clock, _) = registry.time_snapshot();
        self.sky = Sky::at(clock - 1, &registry.weather());
        self.chores = registry.chores.take();
        self.random_tick_speed = registry.random_tick_speed();
        let outcome = self.advance(world, now, &players, &conditions);
        broadcast_changes(registry, world, &outcome.changes);
        registry.creatures.disturb(outcome.reshaped);
        self.bodies.show(registry);
        for effect in outcome.effects {
            deliver(registry, effect);
        }
    }

    fn advance(
        &mut self,
        world: &World,
        now: i64,
        players: &[(i32, i32)],
        conditions: &Conditions,
    ) -> Outcome {
        let mut edits = world.edits();
        let mut level = Level::new(
            world,
            conditions,
            &mut self.sections,
            &mut self.rng,
            &mut self.loot,
        );
        world.ticks().now = now - 1;
        for edit in edits.drain(..) {
            level.follow_edit(&edit);
        }
        level.sky = self.sky;
        for chore in self.chores.drain(..) {
            growth::perform(&mut level, chore);
        }
        for blast in &conditions.blasts {
            self.bodies.blow(&mut level, blast);
        }
        world.ticks().now = now;
        for primer in &conditions.primers {
            tnt::prime(&mut level, primer.at, Some(primer.by));
        }
        let within = |radius| {
            move |chunk| {
                players
                    .iter()
                    .any(|&player| chebyshev(player, chunk) <= radius)
            }
        };
        let near = within(self.distance + PLANNED_MARGIN);
        run_block_ticks(&mut level, &near);
        run_fluid_ticks(&mut level, &near);
        if self.random_tick_speed > 0 {
            run_random_ticks(
                &mut level,
                &mut self.walk,
                &simulated_chunks(players, self.distance),
                self.random_tick_speed,
            );
        }
        self.bodies.advance(&mut level, &within(self.distance));
        let (mut changes, reshaped, effects) = (level.changes, level.reshaped, level.effects);
        self.include_shaken_authors(&mut changes, now);
        Outcome {
            changes,
            reshaped,
            effects,
        }
    }

    fn include_shaken_authors(&mut self, changes: &mut SectionChanges, now: i64) {
        if now % RECENT_TICKS == 0 {
            self.recent.swap(0, 1);
            self.recent[0].clear();
        }
        for (&section, blocks) in changes {
            for (&local, author) in blocks {
                let place = (section, local);
                if author.is_none() {
                    self.recent[0].insert(place);
                } else if self.recent.iter().any(|recent| recent.contains(&place)) {
                    *author = None;
                }
            }
        }
    }
}

fn run_block_ticks(level: &mut Level<'_>, near: &dyn Fn((i32, i32)) -> bool) {
    for tick in level.due(|ticks| &mut ticks.blocks, near) {
        level.ticks().blocks.started(tick);
        let state = level.state(tick.pos);
        if block_of_state(i32::from(state)) == i32::from(tick.kind) {
            reactions::block_tick(level, tick.pos, state);
        }
    }
}

fn run_fluid_ticks(level: &mut Level<'_>, near: &dyn Fn((i32, i32)) -> bool) {
    for tick in level.due(|ticks| &mut ticks.fluids, near) {
        level.ticks().fluids.started(tick);
        if let Some(fluid) = level.fluid(tick.pos)
            && fluid.type_id() == tick.kind
        {
            fluids::tick(level, tick.pos, fluid);
        }
    }
}

fn simulated_chunks(players: &[(i32, i32)], distance: i32) -> BTreeSet<(i32, i32)> {
    let around = |(x, z)| {
        (-distance..=distance)
            .flat_map(move |dx| (-distance..=distance).map(move |dz| (x + dx, z + dz)))
    };
    players.iter().copied().flat_map(around).collect()
}

fn run_random_ticks(
    level: &mut Level<'_>,
    walk: &mut Walk,
    chunks: &BTreeSet<(i32, i32)>,
    speed: usize,
) {
    let mut surveys = SURVEYS_PER_TICK;
    for &chunk in chunks {
        if !level.knows_ticking(chunk) {
            if surveys == 0 || !level.surrounded(chunk) {
                continue;
            }
            surveys -= 1;
            level.survey_ticking(chunk);
        }
        for section in 0..SECTION_COUNT {
            if level.ticking_blocks(chunk, section) == 0 {
                continue;
            }
            for _ in 0..speed {
                let pos = walk.next(chunk, section);
                let state = level.state(pos);
                if ticks_randomly(i32::from(state)) {
                    reactions::random_tick(level, pos, state);
                }
            }
        }
    }
}

fn section_frame(
    column: &ChunkColumn,
    section: (i32, i32, i32),
    blocks: impl Iterator<Item = u16>,
) -> Option<Arc<[u8]>> {
    let corner = BlockPos {
        x: section.0 * 16,
        y: section.1 * 16,
        z: section.2 * 16,
    };
    let within = |local: u16| [local >> 8, local & 15, local >> 4 & 15].map(i32::from);
    let blocks: Vec<(u16, u16)> = blocks
        .map(|local| {
            let [x, y, z] = within(local);
            let height = (corner.y - MIN_Y + y) as usize;
            (local, column.state_at(x as usize, height, z as usize))
        })
        .collect();
    match blocks[..] {
        [] => None,
        [(local, state)] => {
            let [x, y, z] = within(local);
            let payload = block_update_payload(corner.offset(x, y, z), i32::from(state));
            frame_arc(play_cb::BLOCK_UPDATE, &payload)
        }
        _ => {
            let payload = section_blocks_update_payload(section, &blocks);
            frame_arc(SECTION_BLOCKS_UPDATE_ID, &payload)
        }
    }
}

struct SectionFrames {
    chunk: (i32, i32),
    whole: Option<Arc<[u8]>>,
    without_own: BTreeMap<i32, Option<Arc<[u8]>>>,
    entities: Vec<Arc<[u8]>>,
}

fn entity_frames(
    column: &ChunkColumn,
    section: (i32, i32, i32),
    blocks: impl Iterator<Item = u16>,
) -> Vec<Arc<[u8]>> {
    let frames = blocks.filter_map(|local| {
        let [x, y, z] = [local >> 8, local & 15, local >> 4 & 15].map(i32::from);
        let pos = BlockPos {
            x: section.0 * 16 + x,
            y: section.1 * 16 + y,
            z: section.2 * 16 + z,
        };
        let entity = column.block_entity(x as u8, pos.y, z as u8)?;
        let payload = block_entity_data_payload(pos, entity.kind(), &entity.network_tag()?);
        frame_arc(BLOCK_ENTITY_DATA_ID, &payload)
    });
    frames.collect()
}

fn section_frames(world: &World, changes: &SectionChanges) -> Vec<SectionFrames> {
    let frames = changes.iter().filter_map(|(&section, blocks)| {
        let chunk = world.loaded_chunk(section.0, section.2)?;
        let column = chunk.lock().unwrap();
        let without = |own: i32| {
            let others = blocks.iter().filter(|&(_, author)| *author != Some(own));
            section_frame(&column, section, others.map(|(&local, _)| local))
        };
        let authors: BTreeSet<i32> = blocks.values().copied().flatten().collect();
        Some(SectionFrames {
            chunk: (section.0, section.2),
            whole: section_frame(&column, section, blocks.keys().copied()),
            without_own: authors.into_iter().map(|own| (own, without(own))).collect(),
            entities: entity_frames(&column, section, blocks.keys().copied()),
        })
    });
    frames.collect()
}

fn broadcast_changes(registry: &PlayerRegistry, world: &World, changes: &SectionChanges) {
    if changes.is_empty() {
        return;
    }
    let sections = section_frames(world, changes);
    registry.with_watchers(|watchers| {
        for watcher in watchers {
            for section in &sections {
                let coming = watcher.coming_chunks.contains(&section.chunk);
                if !coming && !watcher.sent_chunks.contains(&section.chunk) {
                    continue;
                }
                let own = section.without_own.get(&watcher.entity_id);
                let frame = own.filter(|_| !coming).unwrap_or(&section.whole);
                for frame in frame.iter().chain(&section.entities) {
                    let _ = watcher.sender.send(Outbound::Frame(Arc::clone(frame)));
                }
            }
        }
    });
}

pub(crate) fn deliver(registry: &PlayerRegistry, effect: Effect) {
    match effect {
        Effect::Event { kind, pos, data } => {
            let corner = (f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
            let near = registry.players_within(corner, EVENT_RANGE, NOBODY);
            if near.is_empty() {
                return;
            }
            if let Some(frame) = frame_arc(LEVEL_EVENT_ID, &level_event_payload(kind, pos, data)) {
                push_frame(&near, &frame);
            }
        }
        Effect::Drop { at, stack } => registry.items.pop(at, stack),
        Effect::Spill { from, stack } => registry.items.scatter(from, stack),
        Effect::Shock(shock) => shock.deliver(registry),
        Effect::Sound(noise) => {
            let near = registry.players_within(noise.at.into(), SOUND_RANGE, NOBODY);
            if let Some(frame) = sounds::frame(&noise, seed_rng() as i64) {
                push_frame(&near, &frame);
            }
        }
        Effect::Crush(crush) => {
            let source = DamageSource {
                direct: Some(crush.by),
                ..DamageSource::environment(crush.kind)
            };
            for victim in registry.bystanders() {
                if victim.stance.bounds().intersects(&crush.area) {
                    registry.hurt(victim.uuid, source, crush.amount);
                }
            }
        }
    }
}
