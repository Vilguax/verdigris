use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;

use crate::blocks::{blocks_data, default_state_of_name, state_to_block, with_property};
use crate::collision::{Aabb, FluidKind, collision_boxes, is_full_collision};
use crate::item_tables::tag_ids;
use crate::mining_tables::entry;
use crate::mth::Direction;

const LEGACY_SOLID: u32 = 1 << 2;
const REPLACEABLE: u32 = 1 << 3;
const SOLID_RENDER: u32 = 1 << 4;
const IGNITED_BY_LAVA: u32 = 1 << 9;
const RANDOMLY_TICKING: u32 = 1 << 10;
const SHAPED_SHADOW: u32 = 1 << 13;
const OCCLUDING_FACES: u32 = 30;
const FULL_COLLISION_FACES: u32 = 18;

const STRONGEST: u8 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FluidState {
    pub kind: FluidKind,
    pub amount: u8,
    pub source: bool,
}

impl FluidState {
    pub fn source(kind: FluidKind) -> FluidState {
        FluidState {
            kind,
            amount: STRONGEST,
            source: true,
        }
    }

    pub fn flowing(kind: FluidKind, amount: u8) -> FluidState {
        FluidState {
            kind,
            amount,
            source: false,
        }
    }

    pub fn falling(kind: FluidKind) -> FluidState {
        FluidState::flowing(kind, STRONGEST)
    }

    pub fn is_falling(self) -> bool {
        !self.source && self.amount == STRONGEST
    }

    pub fn own_height(self) -> f32 {
        f32::from(self.amount) / 9.0
    }

    pub fn type_id(self) -> u16 {
        match (self.kind, self.source) {
            (FluidKind::Water, false) => 1,
            (FluidKind::Water, true) => 2,
            (FluidKind::Lava, false) => 3,
            (FluidKind::Lava, true) => 4,
        }
    }

    pub fn block_state(self) -> u16 {
        let level = match self {
            FluidState { source: true, .. } => 0,
            _ if self.is_falling() => 8,
            FluidState { amount, .. } => STRONGEST - amount,
        };
        liquid_states()[self.kind as usize][usize::from(level)]
    }
}

fn liquid_states() -> &'static [[u16; 9]; 2] {
    static STATES: OnceLock<[[u16; 9]; 2]> = OnceLock::new();
    STATES.get_or_init(|| {
        ["minecraft:water", "minecraft:lava"].map(|name| {
            std::array::from_fn(|level| {
                default_state_of_name(name)
                    .and_then(|state| with_property(state, "level", &level.to_string()))
                    .unwrap_or_else(|| panic!("{name} sans niveau {level}")) as u16
            })
        })
    })
}

pub fn fluid_state(state: i32) -> Option<FluidState> {
    let entry = entry(state)?;
    let kind = match entry.fluid {
        1 | 2 => FluidKind::Water,
        3 | 4 => FluidKind::Lava,
        _ => return None,
    };
    Some(FluidState {
        kind,
        amount: entry.fluid_amount,
        source: entry.fluid.is_multiple_of(2),
    })
}

fn has_flag(state: i32, flag: u32) -> bool {
    entry(state).is_some_and(|entry| entry.flags & flag != 0)
}

pub fn is_legacy_solid(state: i32) -> bool {
    has_flag(state, LEGACY_SOLID)
}

pub fn is_replaceable(state: i32) -> bool {
    has_flag(state, REPLACEABLE)
}

pub fn is_solid_render(state: i32) -> bool {
    has_flag(state, SOLID_RENDER)
}

pub fn is_ignited_by_lava(state: i32) -> bool {
    has_flag(state, IGNITED_BY_LAVA)
}

pub fn ticks_randomly(state: i32) -> bool {
    has_flag(state, RANDOMLY_TICKING)
}

pub fn is_face_sturdy(state: i32, face: Direction) -> bool {
    entry(state).is_some_and(|entry| entry.faces & (1 << face as u32) != 0)
}

pub fn is_top_full(state: i32) -> bool {
    entry(state)
        .is_some_and(|entry| entry.faces >> (FULL_COLLISION_FACES + Direction::Up as u32) & 1 != 0)
}

pub fn light_emission(state: i32) -> u8 {
    entry(state).map_or(0, |entry| entry.light_emission)
}

pub fn light_dampening(state: i32) -> u8 {
    entry(state).map_or(0, |entry| entry.light_dampening)
}

pub fn shades_face(state: i32, face: Direction) -> bool {
    entry(state).is_some_and(|entry| {
        entry.flags & SHAPED_SHADOW != 0 && entry.faces >> (OCCLUDING_FACES + face as u32) & 1 != 0
    })
}

pub fn explosion_resistance(state: i32) -> f32 {
    entry(state).map_or(0.0, |entry| entry.explosion_resistance)
}

pub fn dampens_light(state: i32) -> bool {
    entry(state).is_some_and(|entry| entry.light_dampening > 0)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FireOdds {
    pub ignite: i32,
    pub burn: i32,
}

#[derive(Deserialize)]
struct Flammability {
    blocks: HashMap<String, (i32, i32)>,
}

fn block_fire_odds() -> &'static [FireOdds] {
    static ODDS: OnceLock<Vec<FireOdds>> = OnceLock::new();
    ODDS.get_or_init(|| {
        let raw: Flammability =
            serde_json::from_str(include_str!("../data/26.3/flammability.json"))
                .expect("embedded 26.3/flammability.json is valid");
        let mut odds = vec![FireOdds::default(); blocks_data().blocks.len()];
        for block in &blocks_data().blocks {
            if let Some(&(ignite, burn)) = raw.blocks.get(&block.name) {
                odds[block.id as usize] = FireOdds { ignite, burn };
            }
        }
        odds
    })
}

pub fn fire_odds(state: i32) -> FireOdds {
    if fluid_state(state).is_some() {
        return FireOdds::default();
    }
    let block = state_to_block(state).id as usize;
    block_fire_odds().get(block).copied().unwrap_or_default()
}

pub fn block_has_tag(block: i32, tag: &str) -> bool {
    tag_ids("minecraft:block", tag).is_some_and(|ids| ids.contains(&block))
}

struct Face {
    min: [f64; 2],
    max: [f64; 2],
}

fn faces(boxes: &[Aabb], side: Direction) -> impl Iterator<Item = Face> + '_ {
    let (axis, positive) = match side {
        Direction::Down => (1, false),
        Direction::Up => (1, true),
        Direction::North => (2, false),
        Direction::South => (2, true),
        Direction::West => (0, false),
        Direction::East => (0, true),
    };
    let (u, v) = [(1, 2), (0, 2), (0, 1)][axis];
    boxes
        .iter()
        .filter(move |cube| {
            if positive {
                cube.max[axis] >= 1.0
            } else {
                cube.min[axis] <= 0.0
            }
        })
        .map(move |cube| Face {
            min: [cube.min[u], cube.min[v]],
            max: [cube.max[u], cube.max[v]],
        })
}

fn covers_square(faces: &[Face]) -> bool {
    let cuts = |axis: usize| {
        let mut cuts: Vec<f64> = faces
            .iter()
            .flat_map(|face| [face.min[axis], face.max[axis]])
            .chain([0.0, 1.0])
            .filter(|cut| (0.0..=1.0).contains(cut))
            .collect();
        cuts.sort_by(f64::total_cmp);
        cuts.dedup();
        cuts
    };
    let (rows, columns) = (cuts(0), cuts(1));
    rows.windows(2).all(|row| {
        columns.windows(2).all(|column| {
            faces.iter().any(|face| {
                face.min[0] <= row[0]
                    && face.max[0] >= row[1]
                    && face.min[1] <= column[0]
                    && face.max[1] >= column[1]
            })
        })
    })
}

pub fn wall_blocks(from: i32, side: Direction, to: i32) -> bool {
    if is_full_collision(from) || is_full_collision(to) {
        return true;
    }
    let (near, far) = (collision_boxes(from), collision_boxes(to));
    if near.is_empty() && far.is_empty() {
        return false;
    }
    let joined: Vec<Face> = faces(near, side)
        .chain(faces(far, side.opposite()))
        .collect();
    !joined.is_empty() && covers_square(&joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wood_burns_unless_it_is_soaked() {
        let odds = |name: &str| fire_odds(default_state_of_name(name).unwrap());
        let known = block_fire_odds().iter().filter(|odds| odds.ignite > 0);
        assert_eq!(known.count(), 254);
        for (name, ignite, burn) in [
            ("minecraft:oak_planks", 5, 20),
            ("minecraft:white_wool", 30, 60),
            ("minecraft:tnt", 15, 100),
            ("minecraft:crimson_planks", 0, 0),
            ("minecraft:chest", 0, 0),
        ] {
            assert_eq!(odds(name), FireOdds { ignite, burn }, "{name}");
        }
        let slab = default_state_of_name("minecraft:oak_slab").unwrap();
        assert_eq!(fire_odds(slab).ignite, 5);
        let soaked = with_property(slab, "waterlogged", "true").unwrap();
        assert_eq!(fire_odds(soaked), FireOdds::default());
    }
}
