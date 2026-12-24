use std::collections::{BTreeMap, HashMap};
use std::sync::{MutexGuard, OnceLock};

use tracing::warn;
use verdigris_protocol::chunk::{SECTION_COUNT, blocks_rain};
use verdigris_protocol::collision::{Aabb, FluidKind, collision_boxes};
use verdigris_protocol::mth::Direction;
use verdigris_protocol::physics_tables::{FluidState, dampens_light, fluid_state, light_emission};
use verdigris_protocol::ticks::{MAX_TICKS_PER_ROUND, Tick, TickQueue, WorldTicks};
use verdigris_protocol::{
    AIR_STATE, BlockEdit, BlockPos, ItemStack, SharedChunk, WORLD_MAX_Y, WORLD_MIN_Y, World,
    block_of_state, default_state_of_name, is_air,
};
use verdigris_worldgen::feature::zoom::biome_cell;
use verdigris_worldgen::feature::{Climate, Precipitation};
use verdigris_worldgen::lcg::Lcg;
use verdigris_worldgen::xoroshiro::Xoroshiro;
use verdigris_worldgen::zoom_seed;

use super::bodies::Arrival;
use super::conditions::Conditions;
use super::explosion::Shock;
use super::light::Column;
#[cfg(test)]
use super::light::Given;
use super::sky::Sky;
use super::ticking::TickingSections;
use super::{fire, reactions};
use crate::loot::{blast_drops, block_loot};
use crate::rules::Rule;
use crate::sounds::Noise;

pub(crate) const NEIGHBORS: u16 = 1;
pub(crate) const CLIENTS: u16 = 2;
pub(crate) const FIXED_SHAPES: u16 = 16;
pub(crate) const SILENT_SHAPES: u16 = 32;
pub(crate) const UNSEEN: u16 = 512;
pub(crate) const QUIET: u16 = 256 | 4;
pub(crate) const PLACE: u16 = NEIGHBORS | CLIENTS;

const SHAPE_DEPTH: i32 = 512;
const CHAINED_UPDATES: usize = 1_000_000;

pub(crate) const BREAK_EVENT: i32 = 2001;

pub(crate) const NEIGHBOR_ORDER: [Direction; 6] = [
    Direction::West,
    Direction::East,
    Direction::Down,
    Direction::Up,
    Direction::North,
    Direction::South,
];
const SHAPE_ORDER: [Direction; 6] = [
    Direction::West,
    Direction::East,
    Direction::North,
    Direction::South,
    Direction::Down,
    Direction::Up,
];

pub(crate) fn beside(pos: BlockPos, side: Direction) -> BlockPos {
    let (dx, dy, dz) = side.delta();
    pos.offset(dx, dy, dz)
}

fn chunk_of(pos: BlockPos) -> (i32, i32) {
    (pos.x.div_euclid(16), pos.z.div_euclid(16))
}

fn place_in_section(pos: BlockPos) -> Place {
    let local = (pos.x & 15) << 8 | (pos.z & 15) << 4 | (pos.y & 15);
    ((pos.x >> 4, pos.y >> 4, pos.z >> 4), local as u16)
}

fn inside(pos: BlockPos) -> bool {
    (WORLD_MIN_Y..=WORLD_MAX_Y).contains(&pos.y)
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Effect {
    Event { kind: i32, pos: BlockPos, data: i32 },
    Drop { at: [f64; 3], stack: ItemStack },
    Spill { from: BlockPos, stack: ItemStack },
    Crush(Crush),
    Shock(Shock),
    Sound(Noise),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Crush {
    pub(crate) by: i32,
    pub(crate) kind: i32,
    pub(crate) amount: f32,
    pub(crate) area: Aabb,
}

enum Update {
    Neighbors {
        around: BlockPos,
        next: usize,
    },
    Shape {
        at: BlockPos,
        side: Direction,
        neighbor: u16,
        flags: u16,
        depth: i32,
    },
}

#[derive(Default)]
struct Updates {
    stack: Vec<Update>,
    added: Vec<Update>,
    count: usize,
    running: bool,
}

pub(crate) type Place = ((i32, i32, i32), u16);
pub(crate) type SectionChanges = BTreeMap<(i32, i32, i32), BTreeMap<u16, Option<i32>>>;

pub(crate) struct Level<'a> {
    world: &'a World,
    chunks: HashMap<(i32, i32), Option<SharedChunk>>,
    last: Option<((i32, i32), SharedChunk)>,
    updates: Updates,
    sections: &'a mut TickingSections,
    unveiled: HashMap<(i32, i32), i32>,
    glimpsed: HashMap<((i32, i32), usize), bool>,
    pub(crate) conditions: &'a Conditions,
    pub(super) columns: HashMap<(i32, i32), Column>,
    zoom_seed: Option<i64>,
    pub(crate) sky: Sky,
    #[cfg(test)]
    pub(crate) given_light: Option<Given>,
    pub(crate) rng: &'a mut Lcg,
    pub(crate) loot: &'a mut Xoroshiro,
    pub(crate) changes: SectionChanges,
    pub(super) reshaped: Vec<[i32; 3]>,
    pub(crate) effects: Vec<Effect>,
    pub(crate) arrivals: Vec<Arrival>,
}

impl<'a> Level<'a> {
    pub(crate) fn new(
        world: &'a World,
        conditions: &'a Conditions,
        sections: &'a mut TickingSections,
        rng: &'a mut Lcg,
        loot: &'a mut Xoroshiro,
    ) -> Self {
        Level {
            world,
            chunks: HashMap::new(),
            last: None,
            updates: Updates::default(),
            sections,
            unveiled: HashMap::new(),
            glimpsed: HashMap::new(),
            conditions,
            columns: HashMap::new(),
            zoom_seed: None,
            sky: Sky::default(),
            #[cfg(test)]
            given_light: None,
            rng,
            loot,
            changes: SectionChanges::new(),
            reshaped: Vec::new(),
            effects: Vec::new(),
            arrivals: Vec::new(),
        }
    }

    pub(crate) fn world(&self) -> &'a World {
        self.world
    }

    pub(crate) fn allows(&self, rule: Rule) -> bool {
        self.conditions.rules.allows(rule)
    }

    fn chunk(&mut self, at: (i32, i32)) -> Option<&SharedChunk> {
        if self.last.as_ref().is_none_or(|(last, _)| *last != at) {
            let world = self.world;
            let chunk = self
                .chunks
                .entry(at)
                .or_insert_with(|| world.loaded_chunk(at.0, at.1));
            self.last = Some((at, chunk.clone()?));
        }
        self.last.as_ref().map(|(_, chunk)| chunk)
    }

    pub(crate) fn is_loaded(&mut self, pos: BlockPos) -> bool {
        inside(pos) && self.chunk(chunk_of(pos)).is_some()
    }

    pub(crate) fn surrounded(&mut self, chunk: (i32, i32)) -> bool {
        (-1..=1).all(|dx| (-1..=1).all(|dz| self.chunk((chunk.0 + dx, chunk.1 + dz)).is_some()))
    }

    pub(crate) fn state(&mut self, pos: BlockPos) -> u16 {
        if !inside(pos) {
            return void_air();
        }
        self.chunk(chunk_of(pos)).map_or(AIR_STATE, |chunk| {
            chunk.lock().unwrap().state_at(
                pos.x.rem_euclid(16) as usize,
                (pos.y - WORLD_MIN_Y) as usize,
                pos.z.rem_euclid(16) as usize,
            )
        })
    }

    pub(crate) fn is_under_open_sky(&mut self, pos: BlockPos) -> bool {
        let lit_since = self.unveiled.get(&(pos.x, pos.z));
        if !inside(pos) || lit_since.is_some_and(|&top| top >= pos.y) {
            return false;
        }
        let (x, z) = (pos.x.rem_euclid(16) as usize, pos.z.rem_euclid(16) as usize);
        let bottom = (pos.y - WORLD_MIN_Y) as usize;
        let top = (WORLD_MAX_Y - WORLD_MIN_Y) as usize;
        self.chunk(chunk_of(pos)).is_some_and(|chunk| {
            let column = chunk.lock().unwrap();
            let covers = |state| blocks_rain(state) || dampens_light(i32::from(state));
            (bottom..=top).all(|y| !covers(column.state_at(x, y, z)))
        })
    }

    pub(super) fn descend(
        &mut self,
        x: i32,
        z: i32,
        mut visit: impl FnMut(i32, u16) -> bool,
    ) -> bool {
        let at = (x.div_euclid(16), z.div_euclid(16));
        let top = self.sections.top(at);
        let Some(chunk) = self.chunk(at) else {
            return false;
        };
        let column = chunk.lock().unwrap();
        let (x, z) = (x.rem_euclid(16) as usize, z.rem_euclid(16) as usize);
        for y in (WORLD_MIN_Y..top).rev() {
            if !visit(y, column.state_at(x, (y - WORLD_MIN_Y) as usize, z)) {
                break;
            }
        }
        true
    }

    fn glows(&mut self, at: (i32, i32), section: usize) -> bool {
        if self.sections.knows(at) {
            return self.sections.may_glow(at, section);
        }
        if let Some(&glows) = self.glimpsed.get(&(at, section)) {
            return glows;
        }
        let glows = self.chunk(at).is_some_and(|chunk| {
            let column = chunk.lock().unwrap();
            let mut states = column.sections[section].states.iter();
            states.any(|&state| light_emission(i32::from(state)) > 0)
        });
        self.glimpsed.insert((at, section), glows);
        glows
    }

    pub(crate) fn surface(&mut self, x: i32, z: i32) -> Option<i32> {
        let mut top = WORLD_MIN_Y;
        let loaded = self.descend(x, z, |y, state| {
            let empty = is_air(i32::from(state));
            if !empty {
                top = y + 1;
            }
            empty
        });
        loaded.then_some(top)
    }

    pub(super) fn may_glow(&mut self, pos: BlockPos, reach: i32) -> bool {
        let sections = |middle: i32| (middle - reach) >> 4..=(middle + reach) >> 4;
        let rows = 0..SECTION_COUNT as i32;
        sections(pos.y)
            .map(|section| section - (WORLD_MIN_Y >> 4))
            .filter(|section| rows.contains(section))
            .any(|section| {
                sections(pos.x)
                    .any(|x| sections(pos.z).any(|z| self.glows((x, z), section as usize)))
            })
    }

    pub(crate) fn seed(&self) -> i64 {
        self.world.seed()
    }

    pub(crate) fn biome(&mut self, pos: BlockPos) -> u16 {
        let world = self.world;
        let seed = *self
            .zoom_seed
            .get_or_insert_with(|| zoom_seed(world.seed()));
        let (x, y, z) = biome_cell(seed, pos.x, pos.y, pos.z);
        self.stored_biome(x, y, z)
            .or_else(|| self.stored_biome(pos.x >> 2, y, pos.z >> 2))
            .unwrap_or_default()
    }

    pub(crate) fn stored_biome(&mut self, x: i32, y: i32, z: i32) -> Option<u16> {
        let level = usize::try_from(y - (WORLD_MIN_Y >> 2)).ok()?;
        let column = self.chunk((x >> 2, z >> 2))?.lock().unwrap();
        let section = column.sections.get(level / 4)?;
        Some(section.biome_at((x & 3) as usize, level % 4, (z & 3) as usize))
    }

    pub(crate) fn precipitation(&mut self, pos: BlockPos) -> Precipitation {
        let biome = self.biome(pos);
        Climate::embedded().map_or(Precipitation::None, |climate| {
            climate.precipitation(biome, (pos.x, pos.y, pos.z))
        })
    }

    pub(crate) fn fluid(&mut self, pos: BlockPos) -> Option<FluidState> {
        fluid_state(i32::from(self.state(pos)))
    }

    pub(crate) fn fluid_of(&mut self, pos: BlockPos, kind: FluidKind) -> Option<FluidState> {
        self.fluid(pos).filter(|fluid| fluid.kind == kind)
    }

    pub(crate) fn ticks(&self) -> MutexGuard<'a, WorldTicks> {
        self.world.ticks()
    }

    pub(crate) fn due(
        &mut self,
        queue: fn(&mut WorldTicks) -> &mut TickQueue,
        near: &dyn Fn((i32, i32)) -> bool,
    ) -> Vec<Tick> {
        let mut ticks = self.ticks();
        let now = ticks.now;
        let mut chunks = queue(&mut ticks).eager_chunks(now);
        drop(ticks);
        chunks.retain(|&chunk| near(chunk) && self.surrounded(chunk));
        for &(x, z) in &chunks {
            self.world.mark_dirty(x, z);
        }
        queue(&mut self.ticks()).collect(now, MAX_TICKS_PER_ROUND, &chunks)
    }

    pub(crate) fn schedule_block(&mut self, pos: BlockPos, block: u16, delay: i64, priority: i8) {
        let (x, z) = chunk_of(pos);
        if self.is_loaded(pos) && self.ticks().schedule_block(pos, block, delay, priority) {
            self.world.mark_dirty(x, z);
        }
    }

    pub(crate) fn schedule_now(&mut self, pos: BlockPos, state: u16) {
        self.schedule_block(pos, block_of_state(i32::from(state)) as u16, 1, 0);
    }

    pub(crate) fn schedule_fluid(&mut self, pos: BlockPos, fluid: FluidState, delay: i64) {
        let (x, z) = chunk_of(pos);
        if self.is_loaded(pos) && self.ticks().schedule_fluid(pos, fluid.type_id(), delay) {
            self.world.mark_dirty(x, z);
        }
    }

    pub(crate) fn knows_ticking(&self, chunk: (i32, i32)) -> bool {
        self.sections.knows(chunk)
    }

    pub(crate) fn survey_ticking(&mut self, at: (i32, i32)) {
        if let Some(chunk) = self.chunk(at).cloned() {
            self.sections.survey(at, &chunk.lock().unwrap());
        }
    }

    pub(crate) fn ticking_blocks(&self, chunk: (i32, i32), section: usize) -> u16 {
        self.sections.count(chunk, section)
    }

    pub(crate) fn set_block(&mut self, pos: BlockPos, state: u16, flags: u16) -> bool {
        self.set_block_within(pos, state, flags, SHAPE_DEPTH)
    }

    fn set_block_within(&mut self, pos: BlockPos, state: u16, flags: u16, depth: i32) -> bool {
        if !self.is_loaded(pos) {
            return false;
        }
        let world = self.world;
        let Some(chunk) = self.chunk(chunk_of(pos)) else {
            return false;
        };
        let replaced = world.replace_state(chunk, pos, state);
        if replaced.before == state {
            return false;
        }
        for stack in replaced.contents {
            self.effects.push(Effect::Spill { from: pos, stack });
        }
        self.react(pos, replaced.before, state, flags, depth);
        true
    }

    pub(crate) fn follow_edit(&mut self, edit: &BlockEdit) {
        let shared = self
            .marked(edit.pos)
            .is_some_and(|author| author != Some(edit.author));
        let left = self.state(edit.pos);
        fire::edited(self, edit.pos, edit.before, edit.after);
        self.react(edit.pos, edit.before, edit.after, PLACE, SHAPE_DEPTH);
        let intact = !shared && self.state(edit.pos) == left;
        self.mark(edit.pos, intact.then_some(edit.author));
    }

    #[cfg(test)]
    pub(super) fn command(&mut self, pos: BlockPos, state: u16) {
        for side in SHAPE_ORDER {
            let neighbor = self.state(beside(pos, side));
            reactions::reshaped(self, pos, state, side, neighbor);
        }
        if self.set_block(pos, state, CLIENTS) {
            self.push(Update::Neighbors {
                around: pos,
                next: 0,
            });
        }
    }

    fn react(&mut self, pos: BlockPos, before: u16, after: u16, flags: u16, depth: i32) {
        self.sections.replace(pos, before, after);
        self.glimpsed.clear();
        if dampens_light(i32::from(before)) && !dampens_light(i32::from(after)) {
            let top = self.unveiled.entry((pos.x, pos.z)).or_insert(pos.y);
            *top = pos.y.max(*top);
        }
        self.columns.remove(&(pos.x, pos.z));
        if flags & UNSEEN == 0 {
            reactions::placed(self, pos, before, after);
        }
        if self.state(pos) != after {
            return;
        }
        if flags & CLIENTS != 0 {
            self.mark(pos, None);
            let boxes = [before, after].map(|state| collision_boxes(i32::from(state)));
            if boxes[0] != boxes[1] {
                self.reshaped.push([pos.x, pos.y, pos.z]);
            }
        }
        if flags & NEIGHBORS != 0 {
            self.push(Update::Neighbors {
                around: pos,
                next: 0,
            });
        }
        if flags & FIXED_SHAPES == 0 && depth > 0 {
            let flags = flags & !(NEIGHBORS | SILENT_SHAPES);
            for side in SHAPE_ORDER {
                self.push(Update::Shape {
                    at: beside(pos, side),
                    side: side.opposite(),
                    neighbor: after,
                    flags,
                    depth: depth - 1,
                });
            }
        }
    }

    fn marked(&self, pos: BlockPos) -> Option<Option<i32>> {
        let (section, local) = place_in_section(pos);
        self.changes.get(&section)?.get(&local).copied()
    }

    fn mark(&mut self, pos: BlockPos, author: Option<i32>) {
        let (section, local) = place_in_section(pos);
        self.changes
            .entry(section)
            .or_default()
            .insert(local, author);
    }

    pub(crate) fn destroy(&mut self, pos: BlockPos) {
        self.destroy_block(pos, SHAPE_DEPTH);
    }

    fn destroy_block(&mut self, pos: BlockPos, depth: i32) {
        let state = self.state(pos);
        if !fire::is_fire(state) {
            self.level_event(BREAK_EVENT, pos, i32::from(state));
        }
        self.drop_loot(pos, state);
        let left = fluid_state(i32::from(state)).map_or(AIR_STATE, FluidState::block_state);
        self.set_block_within(pos, left, PLACE, depth);
    }

    pub(crate) fn drop_loot(&mut self, pos: BlockPos, state: u16) {
        let Ok(loot) = block_loot() else {
            return;
        };
        let world = self.world;
        let above = |dy| i32::from(world.state_at(pos.x, pos.y + dy, pos.z));
        let carried = world.pack(pos).map(|entity| entity.components());
        for stack in blast_drops(
            loot,
            i32::from(state),
            None,
            &above,
            carried.as_ref(),
            self.loot,
        ) {
            self.pop_item(pos, stack);
        }
    }

    pub(crate) fn pop_item(&mut self, pos: BlockPos, stack: ItemStack) {
        if !self.allows(Rule::BlockDrops) {
            return;
        }
        let mut around =
            |corner: i32| f64::from(corner) + 0.5 + (self.rng.next_double() * 0.5 - 0.25);
        let at = [around(pos.x), around(pos.y) - 0.125, around(pos.z)];
        if stack != ItemStack::Empty {
            self.effects.push(Effect::Drop { at, stack });
        }
    }

    pub(crate) fn level_event(&mut self, kind: i32, pos: BlockPos, data: i32) {
        self.effects.push(Effect::Event { kind, pos, data });
    }

    fn push(&mut self, update: Update) {
        self.updates.count += 1;
        if self.updates.count > CHAINED_UPDATES {
            if self.updates.count == CHAINED_UPDATES + 1 {
                warn!("trop de mises a jour de voisins en chaine, le reste est abandonne");
            }
            return;
        }
        if self.updates.running {
            self.updates.added.push(update);
            return;
        }
        self.updates.running = true;
        self.updates.stack.push(update);
        self.run_updates();
        self.updates.running = false;
        self.updates.count = 0;
    }

    fn run_updates(&mut self) {
        while let Some(mut update) = self.updates.stack.pop() {
            while self.advance(&mut update) {
                if !self.updates.added.is_empty() {
                    self.updates.stack.push(update);
                    break;
                }
            }
            let added = self.updates.added.drain(..).rev();
            self.updates.stack.extend(added);
        }
    }

    fn advance(&mut self, update: &mut Update) -> bool {
        match update {
            Update::Neighbors { around, next } => {
                let at = beside(*around, NEIGHBOR_ORDER[*next]);
                *next += 1;
                let more = *next < NEIGHBOR_ORDER.len();
                let state = self.state(at);
                reactions::neighbor_changed(self, at, state);
                more
            }
            Update::Shape {
                at,
                side,
                neighbor,
                flags,
                depth,
            } => {
                let state = self.state(*at);
                let shaped = reactions::reshaped(self, *at, state, *side, *neighbor);
                if shaped == state {
                    return false;
                }
                if is_air(i32::from(shaped)) {
                    self.destroy_block(*at, *depth);
                } else {
                    self.set_block_within(*at, shaped, *flags, *depth);
                }
                false
            }
        }
    }
}

fn void_air() -> u16 {
    static VOID_AIR: OnceLock<u16> = OnceLock::new();
    *VOID_AIR.get_or_init(|| {
        default_state_of_name("minecraft:void_air").map_or(AIR_STATE, |state| state as u16)
    })
}
