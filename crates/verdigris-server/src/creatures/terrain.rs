use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

use verdigris_protocol::blocks::EXPECTED_STATE_COUNT;
use verdigris_protocol::collision::{
    Aabb, BlockContact, FluidKind, block_contact, collision_boxes, collision_cuts, fluid_level,
};
use verdigris_protocol::physics_tables::block_has_tag;
use verdigris_protocol::{
    BlockPos, SharedChunk, WORLD_MAX_Y, WORLD_MIN_Y, World, block_of_state, is_air, property_of,
    state_to_block,
};

use super::arrival::{Moment, Setting};
use super::habitat::{has_room, is_dark};
use super::random::Random;
use crate::item_physics::{SNOW_HEIGHT, cell};
use crate::simulation::level::Level;
use crate::simulation::{probe, under};
use crate::surroundings::suffocates;

pub(crate) const EPSILON: f64 = 1.0e-7;
const NOBODY: i32 = 0;
const WHOLE: Aabb = Aabb {
    min: [0.0; 3],
    max: [1.0; 3],
};

pub(crate) trait Terrain {
    fn state(&self, at: [i32; 3]) -> i32;
    fn place(&self, at: [i32; 3], state: i32);
    fn light(&self, at: [i32; 3]) -> u8;
    fn is_open(&self, at: [i32; 3]) -> bool;
    fn is_exposed(&self, moment: &Moment, at: [i32; 3]) -> bool;
    fn setting(&self, moment: &Moment, at: [i32; 3]) -> Setting;
    fn haunts(&self, moment: &Moment, feet: [i32; 3], dice: &mut Random) -> bool;

    fn is_lit(&self, at: [i32; 3], least: u8) -> bool {
        self.light(at) >= least
    }
}

pub(crate) type Lamp<'a> = dyn Fn([i32; 3], u8) -> u8 + 'a;

pub(crate) fn unlit(_at: [i32; 3], _least: u8) -> u8 {
    0
}

type CachedChunk = Option<((i32, i32), Option<SharedChunk>)>;

pub(crate) struct Ground<'a> {
    world: &'a World,
    chunks: RefCell<HashMap<(i32, i32), Option<SharedChunk>>>,
    last: RefCell<CachedChunk>,
    lamp: &'a Lamp<'a>,
}

impl<'a> Ground<'a> {
    pub(crate) fn new(world: &'a World, lamp: &'a Lamp<'a>) -> Self {
        Ground {
            world,
            lamp,
            chunks: RefCell::new(HashMap::new()),
            last: RefCell::new(None),
        }
    }
}

impl Terrain for Ground<'_> {
    fn state(&self, [x, y, z]: [i32; 3]) -> i32 {
        let chunk = (x >> 4, z >> 4);
        let mut last = self.last.borrow_mut();
        if last.as_ref().is_none_or(|(at, _)| *at != chunk) {
            let found = self
                .chunks
                .borrow_mut()
                .entry(chunk)
                .or_insert_with(|| self.world.loaded_chunk(chunk.0, chunk.1))
                .clone();
            *last = Some((chunk, found));
        }
        let Some((_, Some(column))) = last.as_ref() else {
            return 0;
        };
        if !(WORLD_MIN_Y..=WORLD_MAX_Y).contains(&y) {
            return 0;
        }
        let height = (y - WORLD_MIN_Y) as usize;
        let column = column.lock().unwrap();
        i32::from(column.state_at((x & 15) as usize, height, (z & 15) as usize))
    }

    fn place(&self, [x, y, z]: [i32; 3], state: i32) {
        self.world
            .place_state(BlockPos { x, y, z }, state as u16, NOBODY);
    }

    fn light(&self, at: [i32; 3]) -> u8 {
        (self.lamp)(at, 0)
    }

    fn is_lit(&self, at: [i32; 3], least: u8) -> bool {
        (self.lamp)(at, least) >= least
    }

    fn is_open(&self, [x, y, z]: [i32; 3]) -> bool {
        probe(self.world, |level| level.is_open(BlockPos { x, y, z }))
    }

    fn is_exposed(&self, moment: &Moment, [x, y, z]: [i32; 3]) -> bool {
        let pos = BlockPos { x, y, z };
        under(self.world, moment.sky, |level| {
            level.is_open(pos) && !level.rains_on(pos)
        })
    }

    fn setting(&self, moment: &Moment, at @ [x, y, z]: [i32; 3]) -> Setting {
        let look = |level: &mut Level<'_>| level.biome(BlockPos { x, y, z });
        moment.setting(self.world, at, under(self.world, moment.sky, look))
    }

    fn haunts(&self, moment: &Moment, [x, y, z]: [i32; 3], dice: &mut Random) -> bool {
        let feet = BlockPos { x, y, z };
        under(self.world, moment.sky, |level| {
            has_room(level, feet) && is_dark(level, feet, moment.gloom, dice)
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Touch {
    Nothing,
    Web,
    Berries { grown: bool },
    PowderSnow,
    Cactus,
    Embers(f32),
    Flames(f32),
    Bubbles { sinking: bool },
    Honey,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Traits {
    pub(crate) touch: Touch,
    pub(crate) fluid: Option<FluidKind>,
    pub(crate) shaped: bool,
    whole: bool,
    pub(crate) stifling: bool,
    pub(crate) climbable: bool,
    pub(crate) fence: bool,
    pub(crate) wall: bool,
    pub(crate) bounce: Option<f32>,
}

fn touch_of(state: i32, name: &str) -> Touch {
    match name {
        "minecraft:cobweb" => Touch::Web,
        "minecraft:sweet_berry_bush" => Touch::Berries {
            grown: property_of(state, "age") != Some("0"),
        },
        "minecraft:powder_snow" => Touch::PowderSnow,
        "minecraft:cactus" => Touch::Cactus,
        "minecraft:campfire" if property_of(state, "lit") == Some("true") => Touch::Embers(1.0),
        "minecraft:soul_campfire" if property_of(state, "lit") == Some("true") => {
            Touch::Embers(2.0)
        }
        "minecraft:fire" => Touch::Flames(1.0),
        "minecraft:soul_fire" => Touch::Flames(2.0),
        "minecraft:bubble_column" => Touch::Bubbles {
            sinking: property_of(state, "drag") == Some("true"),
        },
        "minecraft:honey_block" => Touch::Honey,
        _ => Touch::Nothing,
    }
}

fn bounce_of(state: i32, name: &str) -> Option<f32> {
    if block_has_tag(block_of_state(state), "minecraft:suppresses_bounce") {
        return None;
    }
    match block_contact(state) {
        BlockContact::Slime => Some(1.0),
        BlockContact::Bed => Some(0.75),
        _ => (name == "minecraft:shelf_mushroom").then_some(0.75),
    }
}

impl Traits {
    fn of(state: i32) -> Self {
        let block = block_of_state(state);
        let name = state_to_block(state).name.as_str();
        let tagged = |tag: &str| block_has_tag(block, tag);
        Traits {
            touch: touch_of(state, name),
            fluid: fluid_level(state).map(|level| level.kind),
            shaped: !collision_boxes(state).is_empty(),
            whole: collision_boxes(state) == [WHOLE],
            stifling: !is_air(state) && suffocates(state),
            climbable: tagged("minecraft:climbable"),
            fence: tagged("minecraft:fences"),
            wall: tagged("minecraft:walls") || tagged("minecraft:fence_gates"),
            bounce: bounce_of(state, name),
        }
    }
}

pub(crate) fn traits(state: i32) -> &'static Traits {
    static TABLE: OnceLock<Vec<Traits>> = OnceLock::new();
    let table = TABLE.get_or_init(|| (0..EXPECTED_STATE_COUNT).map(Traits::of).collect());
    usize::try_from(state)
        .ok()
        .and_then(|index| table.get(index))
        .unwrap_or(&table[0])
}

static PACKED_SNOW: [Aabb; 1] = [Aabb {
    min: [0.0; 3],
    max: [1.0, SNOW_HEIGHT as f64, 1.0],
}];
static PACKED_CUTS: [[f64; 2]; 3] = [[0.0, 1.0], [0.0, SNOW_HEIGHT as f64], [0.0, 1.0]];

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Obstacle {
    pub(crate) at: [i32; 3],
    pub(crate) state: i32,
    packed: bool,
}

impl Obstacle {
    fn cuts(&self, axis: usize) -> &'static [f64] {
        if self.packed {
            &PACKED_CUTS[axis]
        } else {
            &collision_cuts(self.state)[axis]
        }
    }

    pub(crate) fn parts(&self) -> impl Iterator<Item = Aabb> + '_ {
        let corner = self.at.map(f64::from);
        let boxes = if self.packed {
            &PACKED_SNOW
        } else {
            collision_boxes(self.state)
        };
        boxes.iter().map(move |part| part.offset(corner))
    }

    pub(crate) fn heights(&self) -> impl Iterator<Item = f64> + '_ {
        let base = f64::from(self.at[1]);
        self.cuts(1).iter().map(move |cut| base + cut)
    }

    fn cut_between(&self, axis: usize, low: f64, high: f64, rising: bool) -> Option<f64> {
        let base = f64::from(self.at[axis]);
        let mut inside = self
            .cuts(axis)
            .iter()
            .map(|cut| base + cut)
            .filter(|cut| *cut > low && *cut < high);
        if rising {
            inside.next()
        } else {
            inside.next_back()
        }
    }

    fn gap(&self, axis: usize, bounds: &Aabb, part: &Aabb, rising: bool) -> Option<f64> {
        let crosses = (0..3).filter(|&other| other != axis).all(|other| {
            bounds.max[other] - EPSILON > part.min[other]
                && bounds.min[other] + EPSILON < part.max[other]
        });
        if !crosses {
            return None;
        }
        if rising {
            let face = bounds.max[axis];
            let near = part.min[axis];
            let near = if near - face >= -EPSILON {
                Some(near)
            } else {
                self.cut_between(axis, face - EPSILON, part.max[axis], true)
            };
            near.map(|near| near - face)
        } else {
            let face = bounds.min[axis];
            let near = part.max[axis];
            let near = if near - face <= EPSILON {
                Some(near)
            } else {
                self.cut_between(axis, part.min[axis], face + EPSILON, false)
            };
            near.map(|near| near - face)
        }
    }

    fn limit(&self, axis: usize, bounds: &Aabb, wanted: f64) -> f64 {
        let rising = wanted > 0.0;
        self.parts()
            .filter_map(|part| self.gap(axis, bounds, &part, rising))
            .fold(wanted, |allowed, gap| {
                if rising {
                    allowed.min(gap)
                } else {
                    allowed.max(gap)
                }
            })
    }
}

pub(crate) fn cells(bounds: &Aabb) -> impl Iterator<Item = [i32; 3]> + use<> {
    let low = bounds.min.map(|side| cell(side - EPSILON));
    let high = bounds.max.map(|side| cell(side + EPSILON));
    (low[0]..=high[0]).flat_map(move |x| {
        (low[1]..=high[1]).flat_map(move |y| (low[2]..=high[2]).map(move |z| [x, y, z]))
    })
}

pub(crate) fn obstacles(terrain: &impl Terrain, area: &Aabb, found: &mut Vec<Obstacle>) {
    found.clear();
    let mut reach = *area;
    reach.min[1] -= 1.0;
    let core = area.inflate([-EPSILON; 3]);
    for at in cells(&reach) {
        let state = terrain.state(at);
        if state == 0 || !traits(state).shaped {
            continue;
        }
        let obstacle = Obstacle {
            at,
            state,
            packed: false,
        };
        let met = if traits(state).whole { area } else { &core };
        if obstacle.parts().any(|part| part.intersects(met)) {
            found.push(obstacle);
        }
    }
}

pub(crate) fn pack_snow(terrain: &impl Terrain, area: &Aabb, found: &mut Vec<Obstacle>) {
    let core = area.inflate([-EPSILON; 3]);
    for at in cells(area) {
        let state = terrain.state(at);
        let obstacle = Obstacle {
            at,
            state,
            packed: true,
        };
        if traits(state).touch == Touch::PowderSnow
            && obstacle.parts().any(|part| part.intersects(&core))
        {
            found.push(obstacle);
        }
    }
}

pub(crate) fn is_clear(terrain: &impl Terrain, area: &Aabb) -> bool {
    let mut found = Vec::new();
    obstacles(terrain, area, &mut found);
    found.is_empty()
}

pub(crate) fn is_dry(terrain: &impl Terrain, area: &Aabb) -> bool {
    cells(&area.inflate([-EPSILON; 3])).all(|at| traits(terrain.state(at)).fluid.is_none())
}

fn slide(axis: usize, bounds: &Aabb, obstacles: &[Obstacle], wanted: f64) -> f64 {
    let mut allowed = wanted;
    for obstacle in obstacles {
        if allowed.abs() < EPSILON {
            return 0.0;
        }
        allowed = obstacle.limit(axis, bounds, allowed);
    }
    allowed
}

pub(crate) fn axis_order(wanted: [f64; 3]) -> [usize; 3] {
    if wanted[0].abs() < wanted[2].abs() {
        [1, 2, 0]
    } else {
        [1, 0, 2]
    }
}

pub(crate) fn slide_all(bounds: Aabb, obstacles: &[Obstacle], wanted: [f64; 3]) -> [f64; 3] {
    if obstacles.is_empty() {
        return wanted;
    }
    let mut done = [0.0; 3];
    for axis in axis_order(wanted) {
        if wanted[axis] != 0.0 {
            done[axis] = slide(axis, &bounds.offset(done), obstacles, wanted[axis]);
        }
    }
    done
}
