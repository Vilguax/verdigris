use std::sync::OnceLock;

use serde::Deserialize;

use crate::blocks::block_states_of_name;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

impl Aabb {
    pub fn offset(self, by: [f64; 3]) -> Aabb {
        Aabb {
            min: std::array::from_fn(|axis| self.min[axis] + by[axis]),
            max: std::array::from_fn(|axis| self.max[axis] + by[axis]),
        }
    }

    pub fn expand_towards(self, by: [f64; 3]) -> Aabb {
        Aabb {
            min: std::array::from_fn(|axis| self.min[axis] + by[axis].min(0.0)),
            max: std::array::from_fn(|axis| self.max[axis] + by[axis].max(0.0)),
        }
    }

    pub fn inflate(self, by: [f64; 3]) -> Aabb {
        Aabb {
            min: std::array::from_fn(|axis| self.min[axis] - by[axis]),
            max: std::array::from_fn(|axis| self.max[axis] + by[axis]),
        }
    }

    pub fn intersects(&self, other: &Aabb) -> bool {
        (0..3).all(|axis| self.min[axis] < other.max[axis] && self.max[axis] > other.min[axis])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FluidKind {
    Water,
    Lava,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FluidLevel {
    pub kind: FluidKind,
    pub amount: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockContact {
    Plain,
    Slime,
    Bed,
    Honey,
    Cobweb,
    PowderSnow,
}

#[derive(Deserialize)]
struct RawTable<T> {
    values: Vec<T>,
    runs: Vec<u32>,
}

#[derive(Deserialize)]
struct RawCollision {
    shapes: RawTable<Vec<[f64; 6]>>,
    friction: RawTable<f32>,
    speed_factor: RawTable<f32>,
    fluids: RawTable<Option<(String, u8)>>,
}

#[derive(Deserialize)]
struct RawCuts {
    cuts: Vec<(usize, [Vec<f64>; 3])>,
}

struct Tables {
    shapes: Vec<Vec<Aabb>>,
    cuts: Vec<[Vec<f64>; 3]>,
    shape_of: Vec<u16>,
    friction: Vec<f32>,
    speed_factor: Vec<f32>,
    fluids: Vec<Option<FluidLevel>>,
    contacts: Vec<BlockContact>,
}

static TABLES: OnceLock<Tables> = OnceLock::new();

fn unroll(runs: &[u32]) -> impl Iterator<Item = usize> + '_ {
    runs.as_chunks::<2>()
        .0
        .iter()
        .flat_map(|&[index, length]| std::iter::repeat_n(index as usize, length as usize))
}

fn fluid_of(raw: &Option<(String, u8)>) -> Option<FluidLevel> {
    raw.as_ref().map(|(name, amount)| FluidLevel {
        kind: match name.as_str() {
            "water" => FluidKind::Water,
            "lava" => FluidKind::Lava,
            other => panic!("fluide inconnu {other}"),
        },
        amount: *amount,
    })
}

const BED_COLORS: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

fn contact_table(states: usize) -> Vec<BlockContact> {
    let mut contacts = vec![BlockContact::Plain; states];
    let mut mark = |name: &str, contact: BlockContact| {
        let range = block_states_of_name(name).unwrap_or_else(|| panic!("bloc absent {name}"));
        for state in range {
            contacts[state as usize] = contact;
        }
    };
    mark("minecraft:slime_block", BlockContact::Slime);
    mark("minecraft:honey_block", BlockContact::Honey);
    mark("minecraft:cobweb", BlockContact::Cobweb);
    mark("minecraft:powder_snow", BlockContact::PowderSnow);
    for color in BED_COLORS {
        mark(&format!("minecraft:{color}_bed"), BlockContact::Bed);
    }
    contacts
}

fn sides(boxes: &[Aabb]) -> [Vec<f64>; 3] {
    std::array::from_fn(|axis| {
        let mut cuts: Vec<f64> = boxes
            .iter()
            .flat_map(|part| [part.min[axis], part.max[axis]])
            .collect();
        cuts.sort_by(f64::total_cmp);
        cuts.dedup();
        cuts
    })
}

fn cut_table(shapes: &[Vec<Aabb>], shape_of: &[u16]) -> Vec<[Vec<f64>; 3]> {
    let raw: RawCuts = serde_json::from_str(include_str!("../data/26.3/shape_cuts.json"))
        .expect("embedded 26.3/shape_cuts.json is valid");
    let mut cuts: Vec<[Vec<f64>; 3]> = shapes.iter().map(|boxes| sides(boxes)).collect();
    for (state, finer) in raw.cuts {
        cuts[usize::from(shape_of[state])] = finer;
    }
    cuts
}

fn tables() -> &'static Tables {
    TABLES.get_or_init(|| {
        let raw: RawCollision = serde_json::from_str(include_str!("../data/26.3/collision.json"))
            .expect("embedded 26.3/collision.json is valid");
        let shape_of: Vec<u16> = unroll(&raw.shapes.runs).map(|index| index as u16).collect();
        let contacts = contact_table(shape_of.len());
        let shapes: Vec<Vec<Aabb>> = raw
            .shapes
            .values
            .iter()
            .map(|boxes| {
                boxes
                    .iter()
                    .map(|b| Aabb {
                        min: [b[0], b[1], b[2]],
                        max: [b[3], b[4], b[5]],
                    })
                    .collect()
            })
            .collect();
        Tables {
            cuts: cut_table(&shapes, &shape_of),
            shapes,
            shape_of,
            friction: unroll(&raw.friction.runs)
                .map(|index| raw.friction.values[index])
                .collect(),
            speed_factor: unroll(&raw.speed_factor.runs)
                .map(|index| raw.speed_factor.values[index])
                .collect(),
            fluids: unroll(&raw.fluids.runs)
                .map(|index| fluid_of(&raw.fluids.values[index]))
                .collect(),
            contacts,
        }
    })
}

fn at<T: Copy>(values: &[T], state: i32, default: T) -> T {
    usize::try_from(state)
        .ok()
        .and_then(|index| values.get(index).copied())
        .unwrap_or(default)
}

pub fn collision_boxes(state: i32) -> &'static [Aabb] {
    let tables = tables();
    &tables.shapes[usize::from(at(&tables.shape_of, state, 0))]
}

pub fn collision_cuts(state: i32) -> &'static [Vec<f64>; 3] {
    let tables = tables();
    &tables.cuts[usize::from(at(&tables.shape_of, state, 0))]
}

pub fn is_full_collision(state: i32) -> bool {
    matches!(
        collision_boxes(state),
        [Aabb {
            min: [0.0, 0.0, 0.0],
            max: [1.0, 1.0, 1.0]
        }]
    )
}

pub fn block_friction(state: i32) -> f32 {
    at(&tables().friction, state, 0.6)
}

pub fn block_speed_factor(state: i32) -> f32 {
    at(&tables().speed_factor, state, 1.0)
}

pub fn fluid_level(state: i32) -> Option<FluidLevel> {
    at(&tables().fluids, state, None)
}

pub fn block_contact(state: i32) -> BlockContact {
    at(&tables().contacts, state, BlockContact::Plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::{blocks_data, default_state_of_name};

    fn state(name: &str) -> i32 {
        default_state_of_name(name).expect(name)
    }

    #[test]
    fn every_table_covers_every_state() {
        let last = blocks_data().blocks.last().unwrap();
        let count = (last.first_state + last.state_count) as usize;
        let tables = tables();
        assert_eq!(count, 35_723);
        assert_eq!(tables.shape_of.len(), count);
        assert_eq!(tables.friction.len(), count);
        assert_eq!(tables.speed_factor.len(), count);
        assert_eq!(tables.fluids.len(), count);
        assert_eq!(tables.contacts.len(), count);
    }

    #[test]
    fn known_shapes() {
        assert!(collision_boxes(0).is_empty());
        assert!(is_full_collision(state("minecraft:stone")));
        assert!(collision_boxes(state("minecraft:short_grass")).is_empty());
        let slab = collision_boxes(state("minecraft:stone_slab"));
        assert_eq!(slab.len(), 1);
        assert_eq!(slab[0].max, [1.0, 0.5, 1.0]);
        assert!(!is_full_collision(state("minecraft:stone_slab")));
        assert_eq!(collision_boxes(state("minecraft:oak_fence"))[0].max[1], 1.5);
        assert_eq!(collision_boxes(state("minecraft:oak_stairs")).len(), 2);
    }

    #[test]
    fn cuts_follow_the_grid_of_each_shape() {
        let cuts = |name: &str| &collision_cuts(state(name))[1];
        assert_eq!(cuts("minecraft:stone"), &[0.0, 1.0]);
        assert_eq!(cuts("minecraft:stone_slab"), &[0.0, 0.5, 1.0]);
        assert_eq!(cuts("minecraft:oak_fence"), &[0.0, 1.5]);
        assert!(cuts("minecraft:air").is_empty());
        for state in 0..35_723 {
            for (axis, cuts) in collision_cuts(state).iter().enumerate() {
                assert!(cuts.is_sorted(), "{state}");
                for part in collision_boxes(state) {
                    assert!(cuts.contains(&part.min[axis]), "{state}");
                    assert!(cuts.contains(&part.max[axis]), "{state}");
                }
            }
        }
    }

    #[test]
    fn known_surfaces_and_fluids() {
        assert_eq!(block_friction(state("minecraft:ice")), 0.98);
        assert_eq!(block_friction(state("minecraft:blue_ice")), 0.989);
        assert_eq!(block_friction(state("minecraft:stone")), 0.6);
        assert_eq!(block_speed_factor(state("minecraft:soul_sand")), 0.4);
        assert_eq!(
            fluid_level(state("minecraft:water")),
            Some(FluidLevel {
                kind: FluidKind::Water,
                amount: 8
            })
        );
        assert_eq!(fluid_level(state("minecraft:stone")), None);
        assert_eq!(block_contact(state("minecraft:red_bed")), BlockContact::Bed);
        assert_eq!(block_contact(state("minecraft:stone")), BlockContact::Plain);
    }

    #[test]
    fn unknown_states_are_empty_and_harmless() {
        for state in [-1, i32::MAX] {
            assert!(collision_boxes(state).is_empty());
            assert_eq!(block_friction(state), 0.6);
            assert_eq!(fluid_level(state), None);
        }
    }
}
