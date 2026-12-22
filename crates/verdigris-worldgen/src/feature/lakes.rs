use serde_json::Value;

use crate::feature::climate::Climate;
use crate::feature::error::FeatureError;
use crate::feature::features::{NamedProviders, StateProvider};
use crate::feature::palette::{default_state_id, fluid_ids, physics_of_state};
use crate::feature::placement::{BlockPredicate, Pos};
use crate::feature::region::{Region, WORLD_MIN_Y};
use crate::feature::rng::FeatureRng;
use crate::feature::states::StateSet;

const WIDTH: usize = 16;
const DEPTH: usize = 8;
const FLUID_DEPTH: usize = 4;
const LOWEST_ORIGIN: i32 = WORLD_MIN_Y + 4;

const SPRING_SIDES: [Pos; 5] = [(-1, 0, 0), (1, 0, 0), (0, 0, -1), (0, 0, 1), (0, -1, 0)];

pub(crate) fn field<'a>(config: &'a Value, key: &str) -> Result<&'a Value, FeatureError> {
    config
        .get(key)
        .ok_or_else(|| FeatureError::MissingField(key.to_string()))
}

pub(crate) fn block_set(value: &Value) -> Result<StateSet, FeatureError> {
    let names: Vec<&str> = match value {
        Value::String(name) => vec![name],
        Value::Array(names) => names.iter().filter_map(Value::as_str).collect(),
        _ => return Err(FeatureError::BadField("block set".to_string())),
    };
    StateSet::blocks(&names)
}

#[derive(Clone, Debug)]
pub struct Lake {
    fluid: StateProvider,
    barrier: StateProvider,
    fits: BlockPredicate,
    floods: BlockPredicate,
    hardens: BlockPredicate,
    cave_air: u16,
    water: Vec<u16>,
}

struct Shape([bool; WIDTH * WIDTH * DEPTH]);

impl Shape {
    fn draw(rng: &mut FeatureRng) -> Self {
        let mut shape = Self([false; WIDTH * WIDTH * DEPTH]);
        let blobs = rng.next_int_bounded(4) + 4;
        for _ in 0..blobs {
            let xr = rng.next_double() * 6.0 + 3.0;
            let yr = rng.next_double() * 4.0 + 2.0;
            let zr = rng.next_double() * 6.0 + 3.0;
            let xp = rng.next_double() * (16.0 - xr - 2.0) + 1.0 + xr / 2.0;
            let yp = rng.next_double() * (8.0 - yr - 4.0) + 2.0 + yr / 2.0;
            let zp = rng.next_double() * (16.0 - zr - 2.0) + 1.0 + zr / 2.0;
            for x in 1..WIDTH - 1 {
                for z in 1..WIDTH - 1 {
                    for y in 1..DEPTH - 1 {
                        let dx = (x as f64 - xp) / (xr / 2.0);
                        let dy = (y as f64 - yp) / (yr / 2.0);
                        let dz = (z as f64 - zp) / (zr / 2.0);
                        if dx * dx + dy * dy + dz * dz < 1.0 {
                            shape.0[Self::index(x, y, z)] = true;
                        }
                    }
                }
            }
        }
        shape
    }

    fn index(x: usize, y: usize, z: usize) -> usize {
        (x * WIDTH + z) * DEPTH + y
    }

    fn inside(&self, x: usize, y: usize, z: usize) -> bool {
        self.0[Self::index(x, y, z)]
    }

    fn on_edge(&self, x: usize, y: usize, z: usize) -> bool {
        !self.inside(x, y, z)
            && ((x < WIDTH - 1 && self.inside(x + 1, y, z))
                || (x > 0 && self.inside(x - 1, y, z))
                || (z < WIDTH - 1 && self.inside(x, y, z + 1))
                || (z > 0 && self.inside(x, y, z - 1))
                || (y < DEPTH - 1 && self.inside(x, y + 1, z))
                || (y > 0 && self.inside(x, y - 1, z)))
    }
}

fn cells() -> impl Iterator<Item = (usize, usize, usize)> {
    (0..WIDTH).flat_map(|x| (0..WIDTH).flat_map(move |z| (0..DEPTH).map(move |y| (x, y, z))))
}

impl Lake {
    pub fn compile(config: &Value, named: &NamedProviders) -> Result<Self, FeatureError> {
        Ok(Self {
            fluid: StateProvider::compile_named(field(config, "fluid")?, named)?,
            barrier: StateProvider::compile_named(field(config, "barrier")?, named)?,
            fits: BlockPredicate::compile(field(config, "can_place_feature")?)?,
            floods: BlockPredicate::compile(field(config, "can_replace_with_air_or_fluid")?)?,
            hardens: BlockPredicate::compile(field(config, "can_replace_with_barrier")?)?,
            cave_air: default_state_id("cave_air")
                .ok_or_else(|| FeatureError::UnknownState("cave_air".to_string()))?
                as u16,
            water: fluid_ids("minecraft:water"),
        })
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        zoom_seed: i64,
        pos: Pos,
    ) -> Result<bool, FeatureError> {
        if pos.1 <= LOWEST_ORIGIN {
            return Ok(false);
        }
        let corner = (pos.0 - 8, pos.1 - 4, pos.2 - 8);
        let at = |(x, y, z): (usize, usize, usize)| {
            (
                corner.0 + x as i32,
                corner.1 + y as i32,
                corner.2 + z as i32,
            )
        };
        let shape = Shape::draw(rng);
        let fluid = self
            .fluid
            .state(region, corner.0, corner.1, corner.2, rng)?;

        for cell in cells().filter(|&(x, y, z)| shape.on_edge(x, y, z)) {
            let (x, y, z) = at(cell);
            let state = u32::from(region.read_block(x, y, z)?);
            let physics = physics_of_state(state);
            let leaks = if cell.1 >= FLUID_DEPTH {
                physics.is_liquid()
            } else {
                !physics.is_legacy_solid() && state != fluid
            };
            if leaks || !self.fits.test(region, x, y, z)? {
                return Ok(false);
            }
        }

        for cell in cells().filter(|&(x, y, z)| shape.inside(x, y, z)) {
            let (x, y, z) = at(cell);
            if self.floods.test(region, x, y, z)? {
                let filling = if cell.1 >= FLUID_DEPTH {
                    self.cave_air
                } else {
                    fluid as u16
                };
                region.place_block(x, y, z, filling)?;
            }
        }

        let barrier = self
            .barrier
            .state(region, corner.0, corner.1, corner.2, rng)?;
        if !physics_of_state(barrier).is_air() {
            for cell in cells().filter(|&(x, y, z)| shape.on_edge(x, y, z)) {
                if cell.1 >= FLUID_DEPTH && rng.next_int_bounded(2) == 0 {
                    continue;
                }
                let (x, y, z) = at(cell);
                let state = u32::from(region.read_block(x, y, z)?);
                if physics_of_state(state).is_legacy_solid()
                    && self.hardens.test(region, x, y, z)?
                {
                    region.place_block(x, y, z, barrier as u16)?;
                }
            }
        }

        if self.water.contains(&physics_of_state(fluid).fluid) {
            let climate = Climate::embedded()?;
            for (x, z) in (0..WIDTH).flat_map(|x| (0..WIDTH).map(move |z| (x, z))) {
                let (x, y, z) = at((x, FLUID_DEPTH, z));
                if let Some(ice) = climate.ice_over(region, zoom_seed, (x, y, z))?
                    && self.floods.test(region, x, y, z)?
                {
                    region.place_block(x, y, z, ice)?;
                }
            }
        }
        Ok(true)
    }
}

#[derive(Clone, Debug)]
pub struct Spring {
    fluid: u16,
    needs_block_below: bool,
    rocks: i64,
    holes: i64,
    valid: StateSet,
}

impl Spring {
    pub fn compile(config: &Value) -> Result<Self, FeatureError> {
        let state = field(config, "state")?;
        let id = state
            .get("id")
            .or(Some(state))
            .and_then(Value::as_str)
            .ok_or_else(|| FeatureError::BadField("state".to_string()))?;
        let count = |key: &str, default: i64| match config.get(key) {
            Some(value) => value
                .as_i64()
                .ok_or_else(|| FeatureError::BadField(key.to_string())),
            None => Ok(default),
        };
        Ok(Self {
            fluid: default_state_id(id).ok_or_else(|| FeatureError::UnknownState(id.to_string()))?
                as u16,
            needs_block_below: match config.get("requires_block_below") {
                Some(value) => value
                    .as_bool()
                    .ok_or_else(|| FeatureError::BadField("requires_block_below".to_string()))?,
                None => true,
            },
            rocks: count("rock_count", 4)?,
            holes: count("hole_count", 1)?,
            valid: block_set(field(config, "valid_blocks")?)?,
        })
    }

    pub fn run<R: Region>(&self, region: &mut R, (x, y, z): Pos) -> Result<bool, FeatureError> {
        let read = |dx: i32, dy: i32, dz: i32| -> Result<u32, FeatureError> {
            Ok(region.read_block(x + dx, y + dy, z + dz)?.into())
        };
        let is_air = |state: u32| physics_of_state(state).is_air();
        if !self.valid.contains(read(0, 1, 0)?)
            || (self.needs_block_below && !self.valid.contains(read(0, -1, 0)?))
        {
            return Ok(false);
        }
        let here = read(0, 0, 0)?;
        if !is_air(here) && !self.valid.contains(here) {
            return Ok(false);
        }
        let (mut rocks, mut holes) = (0, 0);
        for (dx, dy, dz) in SPRING_SIDES {
            let state = read(dx, dy, dz)?;
            rocks += i64::from(self.valid.contains(state));
            holes += i64::from(is_air(state));
        }
        if (rocks, holes) != (self.rocks, self.holes) {
            return Ok(false);
        }
        region.place_block(x, y, z, self.fluid)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::feature::region::TestRegion;

    const COAL_SEED: i64 = 6_279_314_215_104_696_350;

    fn named(name: &str) -> u16 {
        default_state_id(name).unwrap() as u16
    }

    fn filled(name: &str, half: i32) -> TestRegion {
        let mut region = TestRegion::new((0, 0));
        for x in -half..=half {
            for y in -half..=half {
                for z in -half..=half {
                    region.set_block_preset(x, y, z, named(name));
                }
            }
        }
        region
    }

    fn spring() -> Spring {
        Spring::compile(&json!({
            "state": {"id": "water", "properties": {"falling": "true"}},
            "valid_blocks": ["stone", "dirt"]
        }))
        .unwrap()
    }

    #[test]
    fn spring_needs_exactly_one_hole() {
        let mut region = filled("stone", 2);
        assert!(!spring().run(&mut region, (0, 0, 0)).unwrap());

        region.set_block_preset(1, 0, 0, 0);
        assert!(spring().run(&mut region, (0, 0, 0)).unwrap());
        assert_eq!(region.written(0, 0, 0), Some(named("water")));

        let mut region = filled("stone", 2);
        region.set_block_preset(1, 0, 0, 0);
        region.set_block_preset(-1, 0, 0, 0);
        assert!(!spring().run(&mut region, (0, 0, 0)).unwrap());
        assert_eq!(region.written(0, 0, 0), Some(named("stone")));
    }

    fn lava_lake() -> Lake {
        let config = json!({
            "fluid": {"id": "lava", "properties": {"level": "0"}},
            "barrier": {"id": "granite"},
            "can_place_feature": {"type": "true"},
            "can_replace_with_air_or_fluid": {"type": "true"},
            "can_replace_with_barrier": {"type": "true"}
        });
        Lake::compile(&config, &NamedProviders::default()).unwrap()
    }

    fn dig(region: &mut TestRegion) -> bool {
        let mut rng = FeatureRng::new(COAL_SEED);
        lava_lake().run(region, &mut rng, 0, (0, 0, 0)).unwrap()
    }

    fn cells_of(region: &TestRegion, name: &str) -> Vec<Pos> {
        let wanted = Some(named(name));
        cells()
            .map(|(x, y, z)| (x as i32 - 8, y as i32 - 4, z as i32 - 8))
            .filter(|&(x, y, z)| region.written(x, y, z) == wanted)
            .collect()
    }

    #[test]
    fn lake_keeps_lava_under_air_inside_its_shell() {
        let mut region = filled("stone", 9);
        assert!(dig(&mut region));
        let (lava, air) = (cells_of(&region, "lava"), cells_of(&region, "cave_air"));
        assert!(!lava.is_empty() && !air.is_empty());
        assert!(lava.iter().all(|&(_, y, _)| y < 0));
        assert!(air.iter().all(|&(_, y, _)| y >= 0));
        for (x, y, z) in lava {
            for (dx, dy, dz) in SPRING_SIDES {
                assert_ne!(
                    region.written(x + dx, y + dy, z + dz),
                    Some(named("stone")),
                    "({x}, {y}, {z})"
                );
            }
        }
    }

    #[test]
    fn lake_refuses_water_on_its_edge() {
        let mut region = filled("stone", 9);
        assert!(dig(&mut region));
        let (x, y, z) = cells_of(&region, "granite")[0];

        let mut flooded = filled("stone", 9);
        flooded.set_block_preset(x, y, z, named("water"));
        assert!(!dig(&mut flooded));
        assert!(cells_of(&flooded, "lava").is_empty());
    }
}
