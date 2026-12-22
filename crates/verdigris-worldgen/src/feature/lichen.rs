use std::sync::OnceLock;

use serde_json::Value;

use crate::feature::error::FeatureError;
use crate::feature::lakes::{block_set, field};
use crate::feature::palette::{DIRECTIONS, default_state_id, physics_of_state};
use crate::feature::placement::Pos;
use crate::feature::region::Region;
use crate::feature::rng::FeatureRng;
use crate::feature::states::{StateSet, property, with_property};

const STEPS: [Pos; 6] = [
    (0, -1, 0),
    (0, 1, 0),
    (0, 0, -1),
    (0, 0, 1),
    (-1, 0, 0),
    (1, 0, 0),
];
const DOWN: usize = 0;
const UP: usize = 1;
const WALLS: [usize; 4] = [2, 5, 3, 4];

const DEFAULT_SEARCH_RANGE: i64 = 10;
const DEFAULT_SPREAD: f64 = 0.5;

fn opposite(direction: usize) -> usize {
    direction ^ 1
}

fn step((x, y, z): Pos, direction: usize) -> Pos {
    let (dx, dy, dz) = STEPS[direction];
    (x + dx, y + dy, z + dz)
}

fn holding_states() -> &'static [StateSet; 6] {
    static SETS: OnceLock<[StateSet; 6]> = OnceLock::new();
    SETS.get_or_init(|| {
        std::array::from_fn(|towards| {
            let face = DIRECTIONS[opposite(towards)];
            StateSet::of(|s| {
                let physics = physics_of_state(s);
                physics.sturdy_full(face) || physics.collision_face_full(face)
            })
        })
    })
}

fn shuffle(items: &mut [usize], rng: &mut FeatureRng) {
    for i in (2..=items.len()).rev() {
        let j = rng.next_int_bounded(i as i32) as usize;
        items.swap(i - 1, j);
    }
}

fn read<R: Region>(region: &R, (x, y, z): Pos) -> Result<u32, FeatureError> {
    Ok(region.read_block(x, y, z)?.into())
}

#[derive(Clone, Debug)]
pub struct MultifaceGrowth {
    bare: u32,
    own: StateSet,
    open: StateSet,
    source: u32,
    directions: Vec<usize>,
    search_range: i64,
    spread: f32,
    supports: StateSet,
}

impl MultifaceGrowth {
    pub fn compile(config: &Value) -> Result<Self, FeatureError> {
        let bad = |key: &str| FeatureError::BadField(key.to_string());
        let block = field(config, "block")?
            .as_str()
            .ok_or_else(|| bad("block"))?;
        let flag = |key: &str| match config.get(key) {
            Some(value) => value.as_bool().ok_or_else(|| bad(key)),
            None => Ok(false),
        };
        let mut directions = Vec::new();
        if flag("can_place_on_ceiling")? {
            directions.push(UP);
        }
        if flag("can_place_on_floor")? {
            directions.push(DOWN);
        }
        if flag("can_place_on_wall")? {
            directions.extend(WALLS);
        }
        let own = StateSet::blocks(&[block])?;
        let air = StateSet::of(|s| physics_of_state(s).is_air());
        Ok(Self {
            bare: default_state_id(block)
                .ok_or_else(|| FeatureError::UnknownState(block.to_string()))?,
            own,
            open: air.or(&StateSet::blocks(&["water"])?),
            source: default_state_id("water")
                .ok_or_else(|| FeatureError::UnknownState("water".to_string()))?,
            directions,
            search_range: match config.get("search_range") {
                Some(value) => value.as_i64().ok_or_else(|| bad("search_range"))?,
                None => DEFAULT_SEARCH_RANGE,
            },
            spread: match config.get("chance_of_spreading") {
                Some(value) => value.as_f64().ok_or_else(|| bad("chance_of_spreading"))?,
                None => DEFAULT_SPREAD,
            } as f32,
            supports: block_set(field(config, "can_be_placed_on")?)?,
        })
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        pos: Pos,
    ) -> Result<bool, FeatureError> {
        let here = read(region, pos)?;
        if !self.open.contains(here) {
            return Ok(false);
        }
        let mut order = self.directions.clone();
        shuffle(&mut order, rng);
        if self.grow(region, rng, pos, here, &order)? {
            return Ok(true);
        }
        for &direction in &order {
            let mut others: Vec<usize> = self
                .directions
                .iter()
                .copied()
                .filter(|&d| d != opposite(direction))
                .collect();
            shuffle(&mut others, rng);
            let next = step(pos, direction);
            for _ in 0..self.search_range {
                let there = read(region, next)?;
                if !self.open.contains(there) && !self.own.contains(there) {
                    break;
                }
                if self.grow(region, rng, next, there, &others)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn grow<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        pos: Pos,
        old: u32,
        order: &[usize],
    ) -> Result<bool, FeatureError> {
        for &face in order {
            if !self.supports.contains(read(region, step(pos, face))?) {
                continue;
            }
            let Some(state) = self.with_face(region, old, pos, face)? else {
                return Ok(false);
            };
            region.place_block(pos.0, pos.1, pos.2, state as u16)?;
            if rng.next_float() < self.spread {
                self.spread_from(region, rng, state, pos, face)?;
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn with_face<R: Region>(
        &self,
        region: &R,
        old: u32,
        pos: Pos,
        face: usize,
    ) -> Result<Option<u32>, FeatureError> {
        let own = self.own.contains(old);
        if own && has_face(old, face) {
            return Ok(None);
        }
        if !holding_states()[face].contains(read(region, step(pos, face))?) {
            return Ok(None);
        }
        let base = if own {
            old
        } else if old == self.source {
            with_property(self.bare, "waterlogged", "true").unwrap_or(self.bare)
        } else {
            self.bare
        };
        Ok(with_property(base, DIRECTIONS[face], "true"))
    }

    fn spread_from<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        state: u32,
        pos: Pos,
        face: usize,
    ) -> Result<(), FeatureError> {
        let mut order = [0, 1, 2, 3, 4, 5];
        shuffle(&mut order, rng);
        for side in order {
            if side / 2 == face / 2 || !has_face(state, face) || has_face(state, side) {
                continue;
            }
            let beside = step(pos, side);
            let candidates = [
                (pos, side),
                (beside, face),
                (step(beside, face), opposite(side)),
            ];
            for (target, on) in candidates {
                let old = read(region, target)?;
                let free =
                    self.own.contains(old) || old == self.source || physics_of_state(old).is_air();
                if !free {
                    continue;
                }
                let Some(grown) = self.with_face(region, old, target, on)? else {
                    continue;
                };
                if region.place_block(target.0, target.1, target.2, grown as u16)? {
                    return Ok(());
                }
                break;
            }
        }
        Ok(())
    }
}

fn has_face(state: u32, face: usize) -> bool {
    property(state, DIRECTIONS[face]) == Some("true")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::feature::region::TestRegion;

    fn named(name: &str) -> u16 {
        default_state_id(name).unwrap() as u16
    }

    fn lichen(spread: f64) -> MultifaceGrowth {
        MultifaceGrowth::compile(&json!({
            "block": "glow_lichen",
            "can_be_placed_on": ["stone"],
            "can_place_on_ceiling": true,
            "can_place_on_wall": true,
            "chance_of_spreading": spread
        }))
        .unwrap()
    }

    fn faces(state: u16) -> Vec<&'static str> {
        (0..6)
            .filter(|&d| has_face(state.into(), d))
            .map(|d| DIRECTIONS[d])
            .collect()
    }

    #[test]
    fn lichen_hangs_from_the_only_support() {
        let mut region = TestRegion::new((0, 0));
        let mut rng = FeatureRng::new(1);
        assert!(!lichen(0.0).run(&mut region, &mut rng, (0, 0, 0)).unwrap());

        region.set_block_preset(0, 1, 0, named("stone"));
        assert!(lichen(0.0).run(&mut region, &mut rng, (0, 0, 0)).unwrap());
        assert_eq!(faces(region.written(0, 0, 0).unwrap()), ["up"]);
    }

    #[test]
    fn lichen_never_grows_on_the_floor_or_under_flowing_water() {
        let mut region = TestRegion::new((0, 0));
        let mut rng = FeatureRng::new(1);
        region.set_block_preset(0, -1, 0, named("stone"));
        assert!(!lichen(0.0).run(&mut region, &mut rng, (0, 0, 0)).unwrap());

        region.set_block_preset(0, 1, 0, named("stone"));
        region.set_block_preset(0, 0, 0, named("water"));
        assert!(lichen(0.0).run(&mut region, &mut rng, (0, 0, 0)).unwrap());
        let wet = region.written(0, 0, 0).unwrap();
        assert_eq!(property(wet.into(), "waterlogged"), Some("true"));
    }

    #[test]
    fn lichen_spreads_once_along_the_ceiling() {
        let mut region = TestRegion::new((0, 0));
        for x in -3..=3 {
            for z in -3..=3 {
                region.set_block_preset(x, 1, z, named("stone"));
            }
        }
        let mut rng = FeatureRng::new(1);
        assert!(lichen(1.0).run(&mut region, &mut rng, (0, 0, 0)).unwrap());
        let grown: Vec<_> = WALLS
            .iter()
            .filter_map(|&d| {
                let (x, y, z) = step((0, 0, 0), d);
                region.written(x, y, z)
            })
            .collect();
        assert_eq!(grown.len(), 1);
        assert_eq!(faces(grown[0]), ["up"]);
    }
}
