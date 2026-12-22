use serde_json::Value;

use crate::feature::error::FeatureError;
use crate::feature::features::{float_of, int_of, state_id_of};
use crate::feature::lakes::field;
use crate::feature::palette::{default_state_id, physics_of_state};
use crate::feature::placement::{BlockPredicate, Pos};
use crate::feature::region::{Region, WORLD_MIN_Y};
use crate::feature::rng::FeatureRng;
use crate::feature::states::StateSet;

const LOWEST_ROCK: i32 = WORLD_MIN_Y + 3;
const ROCK_BLOBS: usize = 3;

const FACING_SIDES: [(Pos, &str); 4] = [
    ((0, 0, -1), "south"),
    ((1, 0, 0), "west"),
    ((0, 0, 1), "north"),
    ((-1, 0, 0), "east"),
];

fn cuboid(from: Pos, to: Pos) -> impl Iterator<Item = Pos> {
    (from.2..=to.2)
        .flat_map(move |z| (from.1..=to.1).map(move |y| (y, z)))
        .flat_map(move |(y, z)| (from.0..=to.0).map(move |x| (x, y, z)))
}

#[derive(Clone, Debug)]
pub struct BlockBlob {
    state: u16,
    ground: BlockPredicate,
}

impl BlockBlob {
    pub fn compile(config: &Value) -> Result<Self, FeatureError> {
        Ok(Self {
            state: state_id_of(field(config, "state")?)? as u16,
            ground: BlockPredicate::compile(field(config, "can_place_on")?)?,
        })
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        (mut x, mut y, mut z): Pos,
    ) -> Result<bool, FeatureError> {
        while y > LOWEST_ROCK && !self.ground.test(region, x, y - 1, z)? {
            y -= 1;
        }
        if y <= LOWEST_ROCK {
            return Ok(false);
        }
        for _ in 0..ROCK_BLOBS {
            let xr = rng.next_int_bounded(2);
            let yr = rng.next_int_bounded(2);
            let zr = rng.next_int_bounded(2);
            let reach = (xr + yr + zr) as f32 * 0.333 + 0.5;
            let from = (x - xr, y - yr, z - zr);
            for (bx, by, bz) in cuboid(from, (x + xr, y + yr, z + zr)) {
                let (dx, dy, dz) = (bx - x, by - y, bz - z);
                if f64::from(dx * dx + dy * dy + dz * dz) <= f64::from(reach * reach) {
                    region.place_block(bx, by, bz, self.state)?;
                }
            }
            x += rng.next_int_bounded(2) - 1;
            y -= rng.next_int_bounded(2);
            z += rng.next_int_bounded(2) - 1;
        }
        Ok(true)
    }
}

#[derive(Clone, Debug)]
pub struct UnderwaterMagma {
    search_range: i32,
    radius: i32,
    chance: f32,
    water: StateSet,
    magma: u16,
}

impl UnderwaterMagma {
    pub fn compile(config: &Value) -> Result<Self, FeatureError> {
        let obj = config
            .as_object()
            .ok_or_else(|| FeatureError::BadField("underwater_magma".to_string()))?;
        Ok(Self {
            search_range: int_of(obj, "floor_search_range")?,
            radius: int_of(obj, "placement_radius_around_floor")?,
            chance: float_of(obj, "placement_probability_per_valid_position")?,
            water: StateSet::blocks(&["water"])?,
            magma: default_state_id("magma_block")
                .ok_or_else(|| FeatureError::UnknownState("magma_block".to_string()))?
                as u16,
        })
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        (x, y, z): Pos,
    ) -> Result<bool, FeatureError> {
        let Some(floor) = self.floor(region, (x, y, z))? else {
            return Ok(false);
        };
        let r = self.radius;
        let mut placed = false;
        for at in cuboid((x - r, floor - r, z - r), (x + r, floor + r, z + r)) {
            if rng.next_float() < self.chance && self.is_enclosed(region, at)? {
                region.place_block(at.0, at.1, at.2, self.magma)?;
                placed = true;
            }
        }
        Ok(placed)
    }

    fn floor<R: Region>(
        &self,
        region: &R,
        (x, start, z): Pos,
    ) -> Result<Option<i32>, FeatureError> {
        let wet = |y: i32| -> Result<bool, FeatureError> {
            Ok(self.water.contains(region.read_block(x, y, z)?.into()))
        };
        if !wet(start)? {
            return Ok(None);
        }
        let mut y = start;
        for _ in 1..self.search_range {
            if !wet(y)? {
                break;
            }
            y -= 1;
        }
        Ok((!wet(y)?).then_some(y))
    }

    fn is_enclosed<R: Region>(&self, region: &R, (x, y, z): Pos) -> Result<bool, FeatureError> {
        let covers = |(dx, dy, dz): Pos, face: &str| -> Result<bool, FeatureError> {
            let state = region.read_block(x + dx, y + dy, z + dz)?;
            Ok(physics_of_state(state.into()).occlusion_face_full(face))
        };
        let here = u32::from(region.read_block(x, y, z)?);
        if self.water.contains(here)
            || physics_of_state(here).is_air()
            || !covers((0, -1, 0), "up")?
        {
            return Ok(false);
        }
        for (side, face) in FACING_SIDES {
            if !covers(side, face)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::feature::region::TestRegion;

    fn named(name: &str) -> u16 {
        default_state_id(name).unwrap() as u16
    }

    fn slab(region: &mut TestRegion, ys: std::ops::Range<i32>, name: &str) {
        for y in ys {
            for x in -4..=4 {
                for z in -4..=4 {
                    region.set_block_preset(x, y, z, named(name));
                }
            }
        }
    }

    #[test]
    fn rock_sinks_to_its_ground() {
        let rock = BlockBlob::compile(&json!({
            "state": "mossy_cobblestone",
            "can_place_on": {"type": "matching_blocks", "blocks": "dirt"}
        }))
        .unwrap();
        let mut region = TestRegion::new((0, 0));
        let mut rng = FeatureRng::new(3);
        assert!(!rock.run(&mut region, &mut rng, (0, 20, 0)).unwrap());

        slab(&mut region, 9..10, "dirt");
        assert!(rock.run(&mut region, &mut rng, (0, 20, 0)).unwrap());
        assert_eq!(region.written(0, 10, 0), Some(named("mossy_cobblestone")));
    }

    #[test]
    fn magma_fills_only_the_enclosed_floor() {
        let magma = UnderwaterMagma::compile(&json!({
            "floor_search_range": 5,
            "placement_probability_per_valid_position": 1.0,
            "placement_radius_around_floor": 1
        }))
        .unwrap();
        let mut region = TestRegion::new((0, 0));
        slab(&mut region, 0..10, "stone");
        slab(&mut region, 10..20, "water");
        let mut rng = FeatureRng::new(3);
        assert!(!magma.run(&mut region, &mut rng, (0, 15, 0)).unwrap());
        assert!(magma.run(&mut region, &mut rng, (0, 13, 0)).unwrap());
        for (x, y, z) in cuboid((-1, 8, -1), (1, 9, 1)) {
            assert_eq!(region.written(x, y, z), Some(named("magma_block")));
        }
        assert_eq!(region.written(0, 10, 0), Some(named("water")));
        assert_eq!(region.written(2, 9, 0), Some(named("stone")));
    }
}
