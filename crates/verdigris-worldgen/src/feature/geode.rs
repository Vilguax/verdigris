use serde_json::Value;

use crate::feature::error::FeatureError;
use crate::feature::features::{NamedProviders, StateProvider, state_id_of};
use crate::feature::ground::{Ground, ground, put, real_or, whole_or};
use crate::feature::lakes::{block_set, field};
use crate::feature::lichen::{read, step};
use crate::feature::numbers::IntProvider;
use crate::feature::palette::{DIRECTIONS, physics_of_state};
use crate::feature::placement::Pos;
use crate::feature::region::Region;
use crate::feature::rng::FeatureRng;
use crate::feature::states::{StateSet, with_property};
use crate::normal_noise::{NormalNoiseDef, Normalize};
use crate::octaves::OctaveStack;
use crate::sources::root;

const FULL_FLUID: u8 = 8;
const CRACK_HEIGHTS: [i32; 3] = [7, 5, 1];

#[derive(Clone, Debug)]
pub struct Geode {
    filling: StateProvider,
    inner: StateProvider,
    alternate: StateProvider,
    middle: StateProvider,
    outer: StateProvider,
    crystals: Vec<u32>,
    invalid: StateSet,
    protected: StateSet,
    layers: [f64; 4],
    crack_chance: f64,
    crack_size: f64,
    crack_offset: i32,
    crystal_chance: f64,
    alternate_chance: f64,
    crystals_need_alternate: bool,
    wall_distance: IntProvider,
    points: IntProvider,
    point_offset: IntProvider,
    offsets: (i32, i32),
    noise_multiplier: f64,
    invalid_threshold: i32,
    ground: &'static Ground,
}

type Weighted = (Pos, i32);

struct Thresholds {
    filling: f64,
    inner: f64,
    middle: f64,
    outer: f64,
    crack: f64,
}

fn inverse_root(v: f64) -> f64 {
    1.0 / v.sqrt()
}

fn squared_distance(a: Pos, b: Pos) -> i32 {
    let (dx, dy, dz) = (a.0 - b.0, a.1 - b.1, a.2 - b.2);
    dx * dx + dy * dy + dz * dz
}

fn world_noise(level_seed: i64) -> OctaveStack {
    NormalNoiseDef {
        base_amplitude: 1.0,
        base_octave: -4,
        octave_count: 1,
        amplitude_modifiers: Vec::new(),
        normalize: Normalize::Legacy,
    }
    .instantiate_from(root(level_seed, true))
}

impl Geode {
    pub fn compile(config: &Value, named: &NamedProviders) -> Result<Self, FeatureError> {
        let blocks = field(config, "blocks")?;
        let crack = field(config, "crack")?;
        let layers = field(config, "layers")?;
        let provider = |key: &str| StateProvider::compile_named(field(blocks, key)?, named);
        let range = |key: &str, min: i32, max: i32| match config.get(key) {
            Some(value) => IntProvider::parse(value),
            None => Ok(IntProvider::Uniform { min, max }),
        };
        let crystals = field(blocks, "inner_placements")?
            .as_array()
            .ok_or_else(|| FeatureError::BadField("inner_placements".to_string()))?
            .iter()
            .map(state_id_of)
            .collect::<Result<_, _>>()?;
        Ok(Self {
            filling: provider("filling_provider")?,
            inner: provider("inner_layer_provider")?,
            alternate: provider("alternate_inner_layer_provider")?,
            middle: provider("middle_layer_provider")?,
            outer: provider("outer_layer_provider")?,
            crystals,
            invalid: block_set(field(blocks, "invalid_blocks")?)?,
            protected: block_set(field(blocks, "cannot_replace")?)?,
            layers: [
                real_or(layers, "filling", 1.7)?,
                real_or(layers, "inner_layer", 2.2)?,
                real_or(layers, "middle_layer", 3.2)?,
                real_or(layers, "outer_layer", 4.2)?,
            ],
            crack_chance: real_or(crack, "generate_crack_chance", 1.0)?,
            crack_size: real_or(crack, "base_crack_size", 2.0)?,
            crack_offset: whole_or(crack, "crack_point_offset", 2)?,
            crystal_chance: real_or(config, "use_potential_placements_chance", 0.35)?,
            alternate_chance: real_or(config, "use_alternate_layer0_chance", 0.0)?,
            crystals_need_alternate: match config.get("placements_require_layer0_alternate") {
                Some(value) => value.as_bool().ok_or_else(|| {
                    FeatureError::BadField("placements_require_layer0_alternate".to_string())
                })?,
                None => true,
            },
            wall_distance: range("outer_wall_distance", 4, 5)?,
            points: range("distribution_points", 3, 4)?,
            point_offset: range("point_offset", 1, 2)?,
            offsets: (
                whole_or(config, "min_gen_offset", -16)?,
                whole_or(config, "max_gen_offset", 16)?,
            ),
            noise_multiplier: real_or(config, "noise_multiplier", 0.05)?,
            invalid_threshold: whole_or(config, "invalid_blocks_threshold", 0)?,
            ground: ground()?,
        })
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        level_seed: i64,
        origin: Pos,
    ) -> Result<bool, FeatureError> {
        let count = self.points.sample(rng);
        let spread = f64::from(count) / f64::from(self.wall_distance.bounds().1);
        let crack_spread = if count > 3 { spread } else { 0.0 };
        let thresholds = Thresholds {
            filling: inverse_root(self.layers[0]),
            inner: inverse_root(self.layers[1] + spread),
            middle: inverse_root(self.layers[2] + spread),
            outer: inverse_root(self.layers[3] + spread),
            crack: inverse_root(self.crack_size + rng.next_double() / 2.0 + crack_spread),
        };
        let cracked = f64::from(rng.next_float()) < self.crack_chance;

        let Some(points) = self.draw_points(region, rng, origin, count)? else {
            return Ok(false);
        };
        let cracks = if cracked {
            self.draw_crack(rng, origin, count)
        } else {
            Vec::new()
        };

        let noise = world_noise(level_seed);
        let (low, high) = self.offsets;
        let mut kept = Vec::new();
        for dz in low..=high {
            for dy in low..=high {
                for dx in low..=high {
                    let at = (origin.0 + dx, origin.1 + dy, origin.2 + dz);
                    let sampled =
                        noise.sample_point(f64::from(at.0), f64::from(at.1), f64::from(at.2), None);
                    let ripple = f64::from(sampled) * self.noise_multiplier;
                    let sum = |points: &[Weighted]| {
                        points.iter().fold(0.0, |total, &(point, weight)| {
                            total
                                + inverse_root(f64::from(squared_distance(at, point) + weight))
                                + ripple
                        })
                    };
                    let density = sum(&points);
                    if density < thresholds.outer {
                        continue;
                    }
                    if density >= thresholds.filling {
                        self.fill(region, rng, at, &self.filling)?;
                    } else if cracked && sum(&cracks) >= thresholds.crack {
                        self.replace(region, at, 0)?;
                    } else if density >= thresholds.inner {
                        let alternate = f64::from(rng.next_float()) < self.alternate_chance;
                        let layer = if alternate {
                            &self.alternate
                        } else {
                            &self.inner
                        };
                        self.fill(region, rng, at, layer)?;
                        if (alternate || !self.crystals_need_alternate)
                            && f64::from(rng.next_float()) < self.crystal_chance
                        {
                            kept.push(at);
                        }
                    } else if density >= thresholds.middle {
                        self.fill(region, rng, at, &self.middle)?;
                    } else {
                        self.fill(region, rng, at, &self.outer)?;
                    }
                }
            }
        }
        self.grow_crystals(region, rng, &kept)?;
        Ok(true)
    }

    fn draw_points<R: Region>(
        &self,
        region: &R,
        rng: &mut FeatureRng,
        origin: Pos,
        count: i32,
    ) -> Result<Option<Vec<Weighted>>, FeatureError> {
        let mut points = Vec::new();
        let mut invalid = 0;
        for _ in 0..count {
            let dx = self.wall_distance.sample(rng);
            let dy = self.wall_distance.sample(rng);
            let dz = self.wall_distance.sample(rng);
            let point = (origin.0 + dx, origin.1 + dy, origin.2 + dz);
            let state = read(region, point)?;
            if self.ground.air.contains(state) || self.invalid.contains(state) {
                invalid += 1;
                if invalid > self.invalid_threshold {
                    return Ok(None);
                }
            }
            points.push((point, self.point_offset.sample(rng)));
        }
        Ok(Some(points))
    }

    fn draw_crack(&self, rng: &mut FeatureRng, origin: Pos, count: i32) -> Vec<Weighted> {
        let reach = count * 2 + 1;
        let (x, z) = match rng.next_int_bounded(4) {
            0 => (reach, 0),
            1 => (0, reach),
            2 => (reach, reach),
            _ => (0, 0),
        };
        CRACK_HEIGHTS
            .iter()
            .map(|y| {
                (
                    (origin.0 + x, origin.1 + y, origin.2 + z),
                    self.crack_offset,
                )
            })
            .collect()
    }

    fn fill<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        at: Pos,
        layer: &StateProvider,
    ) -> Result<(), FeatureError> {
        let state = layer.state(region, at.0, at.1, at.2, rng)?;
        self.replace(region, at, state)
    }

    fn replace<R: Region>(&self, region: &mut R, at: Pos, state: u32) -> Result<(), FeatureError> {
        if !self.protected.contains(read(region, at)?) {
            put(region, at, state)?;
        }
        Ok(())
    }

    fn grow_crystals<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        kept: &[Pos],
    ) -> Result<(), FeatureError> {
        for &at in kept {
            let pick = rng.next_int_bounded(self.crystals.len() as i32) as usize;
            let Some(&crystal) = self.crystals.get(pick) else {
                continue;
            };
            for (direction, facing) in DIRECTIONS.iter().enumerate() {
                let beside = step(at, direction);
                let there = read(region, beside)?;
                let flooded = self.ground.water.contains(there)
                    && physics_of_state(there).fluid_amount == FULL_FLUID;
                if !flooded && !self.ground.air.contains(there) {
                    continue;
                }
                let wet = if self.ground.source.contains(there) {
                    "true"
                } else {
                    "false"
                };
                let turned = with_property(crystal, "facing", facing).unwrap_or(crystal);
                let state = with_property(turned, "waterlogged", wet).unwrap_or(turned);
                self.replace(region, beside, state)?;
                break;
            }
        }
        Ok(())
    }
}
