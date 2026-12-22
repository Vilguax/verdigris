use std::f32::consts::{PI, TAU};

use serde_json::Value;

use crate::carver::sincos::{SinTable, sin_table};
use crate::feature::error::FeatureError;
use crate::feature::ground::{Ground, Shaft, ground, put, real_or, state_named, whole_or};
use crate::feature::lakes::{block_set, field};
use crate::feature::lichen::{DOWN, UP, opposite, read, step};
use crate::feature::numbers::{FloatProvider, IntProvider};
use crate::feature::placement::Pos;
use crate::feature::region::{Heightmap, Region};
use crate::feature::rng::FeatureRng;
use crate::feature::states::StateSet;

const DEFAULT_SEARCH_RANGE: i32 = 30;
const LOWEST_CAVE: i32 = 4;
const DEEPEST_ROOT: i32 = 10;
const FARTHEST_SHIFT: i32 = 16;
const SHORTENED: f32 = 0.2;
const SHORTEST: f32 = 0.8;

#[derive(Clone, Debug)]
pub struct LargeDripstone {
    search_range: i32,
    radius: (i32, i32),
    scale: FloatProvider,
    radius_to_height: f32,
    hanging_bluntness: FloatProvider,
    standing_bluntness: FloatProvider,
    wind_speed: FloatProvider,
    windy_radius: i32,
    windy_bluntness: f32,
    edge: StateSet,
    base: u32,
    ground: &'static Ground,
}

struct Wind {
    x: f32,
    z: f32,
    reach: i32,
    origin_y: i32,
}

struct Column {
    tip: usize,
    axis: Pos,
    bluntness: f64,
    scale: f64,
}

struct Rooted {
    root: Pos,
    radius: i32,
}

fn profile(distance: f64, radius: i32, scale: f64, bluntness: f64) -> i32 {
    let radius = f64::from(radius);
    let x = distance.max(bluntness) / radius * 0.384;
    let height = scale
        * (0.75 * x.powf(1.3333333333333333)
            - x.powf(0.6666666666666666)
            - 0.3333333333333333 * x.ln());
    (height.max(0.0) / 0.384 * radius) as i32
}

fn shift(wind: Option<&Wind>, (x, y, z): Pos) -> Pos {
    let Some(wind) = wind else {
        return (x, y, z);
    };
    let drop = f64::from(wind.origin_y - y);
    let along = |speed: f32| {
        let moved = (f64::from(speed) * drop).floor() as i32;
        moved.clamp(-wind.reach, wind.reach)
    };
    (x + along(wind.x), y, z + along(wind.z))
}

impl LargeDripstone {
    pub fn compile(config: &Value) -> Result<Self, FeatureError> {
        let floats = |key: &str| FloatProvider::parse(field(config, key)?);
        let ground = ground()?;
        Ok(Self {
            search_range: whole_or(
                config,
                "floor_to_ceiling_search_range",
                DEFAULT_SEARCH_RANGE,
            )?,
            radius: IntProvider::parse(field(config, "column_radius")?)?.bounds(),
            scale: floats("height_scale")?,
            radius_to_height: real_or(config, "max_column_radius_to_cave_height_ratio", 0.0)?
                as f32,
            hanging_bluntness: floats("stalactite_bluntness")?,
            standing_bluntness: floats("stalagmite_bluntness")?,
            wind_speed: floats("wind_speed")?,
            windy_radius: whole_or(config, "min_radius_for_wind", 0)?,
            windy_bluntness: real_or(config, "min_bluntness_for_wind", 0.0)? as f32,
            edge: block_set(field(config, "replaceable_blocks")?)?
                .or(&StateSet::blocks(&["dripstone_block"])?)
                .or(&ground.lava),
            base: state_named("dripstone_block")?,
            ground,
        })
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        origin: Pos,
    ) -> Result<bool, FeatureError> {
        let shaft = Shaft::around(region, origin, self.search_range, &self.ground.open, |s| {
            self.edge.contains(s)
        })?;
        let Some((floor, ceiling)) = shaft.and_then(|s| s.floor.zip(s.ceiling)) else {
            return Ok(false);
        };
        let height = ceiling - floor - 1;
        if height < LOWEST_CAVE {
            return Ok(false);
        }
        let (narrowest, widest) = self.radius;
        let limit = (height as f32 * self.radius_to_height) as i32;
        let radius = rng.next_int_between(narrowest, limit.clamp(narrowest, widest));
        let mut column = |tip: usize, y: i32, bluntness: &FloatProvider| Column {
            tip,
            axis: (origin.0, y, origin.2),
            bluntness: f64::from(bluntness.sample(rng)),
            scale: f64::from(self.scale.sample(rng)),
        };
        let hanging = column(DOWN, ceiling - 1, &self.hanging_bluntness);
        let standing = column(UP, floor + 1, &self.standing_bluntness);

        let calm = f64::from(self.windy_bluntness);
        let windy =
            radius >= self.windy_radius && hanging.bluntness >= calm && standing.bluntness >= calm;
        let table = sin_table();
        let wind = windy.then(|| {
            let speed = self.wind_speed.sample(rng);
            let angle = rng.next_float() * PI;
            Wind {
                x: table.cos_t(angle) * speed,
                z: table.sin_t(angle) * speed,
                reach: FARTHEST_SHIFT - radius,
                origin_y: origin.1,
            }
        });
        let wind = wind.as_ref();

        let above = self.root(region, table, &hanging, radius, wind)?;
        let below = self.root(region, table, &standing, radius, wind)?;
        for (column, rooted) in [(&hanging, above), (&standing, below)] {
            if let Some(rooted) = rooted {
                self.build(region, rng, column, &rooted, wind)?;
            }
        }
        Ok(true)
    }

    fn root<R: Region>(
        &self,
        region: &R,
        table: &SinTable,
        column: &Column,
        mut radius: i32,
        wind: Option<&Wind>,
    ) -> Result<Option<Rooted>, FeatureError> {
        while radius > 1 {
            let mut root = column.axis;
            let depth = profile(0.0, radius, column.scale, column.bluntness).min(DEEPEST_ROOT);
            for _ in 0..depth {
                if self.ground.lava.contains(read(region, root)?) {
                    return Ok(None);
                }
                if self.embedded(region, table, shift(wind, root), radius)? {
                    return Ok(Some(Rooted { root, radius }));
                }
                root = step(root, opposite(column.tip));
            }
            radius /= 2;
        }
        Ok(None)
    }

    fn embedded<R: Region>(
        &self,
        region: &R,
        table: &SinTable,
        (x, y, z): Pos,
        radius: i32,
    ) -> Result<bool, FeatureError> {
        let hollow = |at: Pos| Ok(self.ground.hollow.contains(read(region, at)?));
        if hollow((x, y, z))? {
            return Ok(false);
        }
        let radius = radius as f32;
        let turn = 6.0 / radius;
        let mut angle = 0.0f32;
        while angle < TAU {
            let dx = (table.cos_t(angle) * radius) as i32;
            let dz = (table.sin_t(angle) * radius) as i32;
            if hollow((x + dx, y, z + dz))? {
                return Ok(false);
            }
            angle += turn;
        }
        Ok(true)
    }

    fn build<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        column: &Column,
        rooted: &Rooted,
        wind: Option<&Wind>,
    ) -> Result<(), FeatureError> {
        let radius = rooted.radius;
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                let distance = ((dx * dx + dz * dz) as f32).sqrt();
                if distance > radius as f32 {
                    continue;
                }
                let full = profile(f64::from(distance), radius, column.scale, column.bluntness);
                if full <= 0 {
                    continue;
                }
                let height = if rng.next_float() < SHORTENED {
                    (full as f32 * (rng.next_float() * (1.0 - SHORTEST) + SHORTEST)) as i32
                } else {
                    full
                };
                let foot = (rooted.root.0 + dx, rooted.root.1, rooted.root.2 + dz);
                self.pillar(region, column.tip, foot, height, wind)?;
            }
        }
        Ok(())
    }

    fn pillar<R: Region>(
        &self,
        region: &mut R,
        tip: usize,
        mut at: Pos,
        height: i32,
        wind: Option<&Wind>,
    ) -> Result<(), FeatureError> {
        let top = if tip == UP {
            region.read_heightmap(Heightmap::WorldSurfaceWg, at.0, at.2)?
        } else {
            i32::MAX
        };
        let mut out = false;
        for _ in 0..height {
            if at.1 >= top {
                break;
            }
            let target = shift(wind, at);
            let there = read(region, target)?;
            if self.ground.hollow.contains(there) {
                out = true;
                put(region, target, self.base)?;
            } else if out && self.ground.base_stone.contains(there) {
                break;
            }
            at = step(at, tip);
        }
        Ok(())
    }
}
