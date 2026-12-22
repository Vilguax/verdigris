use serde_json::Value;

use crate::feature::error::FeatureError;
use crate::feature::ground::{Ground, Shaft, ground, put, real_or, state_named, text, whole_or};
use crate::feature::lakes::{block_set, field};
use crate::feature::lichen::{DOWN, UP, WALLS, opposite, read, step};
use crate::feature::numbers::{FloatProvider, IntProvider};
use crate::feature::palette::DIRECTIONS;
use crate::feature::placement::Pos;
use crate::feature::region::Region;
use crate::feature::rng::FeatureRng;
use crate::feature::states::{StateSet, with_property};

#[derive(Clone, Debug)]
struct Family {
    base: u32,
    base_states: StateSet,
    pointed_states: StateSet,
    rooting: StateSet,
    replaceable: StateSet,
    pointed: u32,
    ground: &'static Ground,
}

impl Family {
    fn compile(config: &Value) -> Result<Self, FeatureError> {
        let base = text(config, "base_block")?;
        let pointed = text(config, "pointed_block")?;
        let base_states = StateSet::blocks(&[base])?;
        let replaceable = block_set(field(config, "replaceable_blocks")?)?;
        Ok(Self {
            base: state_named(base)?,
            rooting: base_states.clone().or(&replaceable),
            base_states,
            pointed_states: StateSet::blocks(&[pointed])?,
            replaceable,
            pointed: state_named(pointed)?,
            ground: ground()?,
        })
    }

    fn harden<R: Region>(&self, region: &mut R, at: Pos) -> Result<bool, FeatureError> {
        let fits = self.replaceable.contains(read(region, at)?);
        if fits {
            put(region, at, self.base)?;
        }
        Ok(fits)
    }

    fn harden_column<R: Region>(
        &self,
        region: &mut R,
        mut at: Pos,
        direction: usize,
        depth: i32,
    ) -> Result<(), FeatureError> {
        for _ in 0..depth {
            if !self.harden(region, at)? {
                break;
            }
            at = step(at, direction);
        }
        Ok(())
    }

    fn grow<R: Region>(
        &self,
        region: &mut R,
        mut at: Pos,
        direction: usize,
        length: i32,
        merged: bool,
    ) -> Result<(), FeatureError> {
        if !self
            .rooting
            .contains(read(region, step(at, opposite(direction)))?)
        {
            return Ok(());
        }
        for done in 0..length {
            let thickness = match length - done {
                1 if merged => "tip_merge",
                1 => "tip",
                2 => "frustum",
                _ if done == 0 => "base",
                _ => "middle",
            };
            let wet = self.ground.wet.contains(read(region, at)?);
            let state = [
                ("vertical_direction", DIRECTIONS[direction]),
                ("thickness", thickness),
                ("waterlogged", if wet { "true" } else { "false" }),
            ]
            .iter()
            .fold(self.pointed, |state, (name, value)| {
                with_property(state, name, value).unwrap_or(state)
            });
            put(region, at, state)?;
            at = step(at, direction);
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Speleothem {
    family: Family,
    taller: f32,
    spread: f32,
    farther: [f32; 2],
}

impl Speleothem {
    pub fn compile(config: &Value) -> Result<Self, FeatureError> {
        let chance = |key: &str, default: f64| real_or(config, key, default).map(|v| v as f32);
        Ok(Self {
            family: Family::compile(config)?,
            taller: chance("chance_of_taller_generation", 0.2)?,
            spread: chance("chance_of_directional_spread", 0.7)?,
            farther: [
                chance("chance_of_spread_radius2", 0.5)?,
                chance("chance_of_spread_radius3", 0.5)?,
            ],
        })
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        pos: Pos,
    ) -> Result<bool, FeatureError> {
        let above = self.family.rooting.contains(read(region, step(pos, UP))?);
        let below = self.family.rooting.contains(read(region, step(pos, DOWN))?);
        let direction = match (above, below) {
            (true, true) if rng.next_boolean() => DOWN,
            (true, true) => UP,
            (true, false) => DOWN,
            (false, true) => UP,
            (false, false) => return Ok(false),
        };
        self.widen_root(region, rng, step(pos, opposite(direction)))?;
        let taller = rng.next_float() < self.taller
            && self
                .family
                .ground
                .open
                .contains(read(region, step(pos, direction))?);
        self.family
            .grow(region, pos, direction, if taller { 2 } else { 1 }, false)?;
        Ok(true)
    }

    fn widen_root<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        root: Pos,
    ) -> Result<(), FeatureError> {
        self.family.harden(region, root)?;
        for side in WALLS {
            if rng.next_float() > self.spread {
                continue;
            }
            let mut at = step(root, side);
            self.family.harden(region, at)?;
            for chance in self.farther {
                if rng.next_float() > chance {
                    break;
                }
                at = step(at, rng.next_int_bounded(6) as usize);
                self.family.harden(region, at)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct SpeleothemCluster {
    family: Family,
    height: IntProvider,
    radius: IntProvider,
    layer: IntProvider,
    density: FloatProvider,
    wetness: FloatProvider,
    search_range: i32,
    height_difference: i32,
    height_deviation: f32,
    edge_chance: f32,
    edge_distance: i32,
    center_distance: i32,
}

struct Draws {
    height: i32,
    wetness: f32,
    density: f32,
    radius: (i32, i32),
}

impl SpeleothemCluster {
    pub fn compile(config: &Value) -> Result<Self, FeatureError> {
        let ints = |key: &str| IntProvider::parse(field(config, key)?);
        let floats = |key: &str| FloatProvider::parse(field(config, key)?);
        let whole = |key: &str| {
            field(config, key)?;
            whole_or(config, key, 0)
        };
        Ok(Self {
            family: Family::compile(config)?,
            height: ints("height")?,
            radius: ints("radius")?,
            layer: ints("speleothem_block_layer_thickness")?,
            density: floats("density")?,
            wetness: floats("wetness")?,
            search_range: whole("floor_to_ceiling_search_range")?,
            height_difference: whole("max_stalagmite_stalactite_height_diff")?,
            height_deviation: whole("height_deviation")? as f32,
            edge_chance: real_or(
                config,
                "chance_of_speleothem_at_max_distance_from_center",
                0.0,
            )? as f32,
            edge_distance: whole("max_distance_from_edge_affecting_chance_of_speleothem")?,
            center_distance: whole("max_distance_from_center_affecting_height_bias")?,
        })
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        pos: Pos,
    ) -> Result<bool, FeatureError> {
        if !self.family.ground.open.contains(read(region, pos)?) {
            return Ok(false);
        }
        let height = self.height.sample(rng);
        let wetness = self.wetness.sample(rng);
        let density = self.density.sample(rng);
        let radius = (self.radius.sample(rng), self.radius.sample(rng));
        let draws = Draws {
            height,
            wetness,
            density,
            radius,
        };
        for dx in -radius.0..=radius.0 {
            for dz in -radius.1..=radius.1 {
                self.column(region, rng, pos, (dx, dz), &draws)?;
            }
        }
        Ok(true)
    }

    fn column<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        origin: Pos,
        (dx, dz): (i32, i32),
        draws: &Draws,
    ) -> Result<(), FeatureError> {
        let ground = self.family.ground;
        let at = |y: i32| (origin.0 + dx, y, origin.2 + dz);
        let shaft = Shaft::around(region, at(origin.1), self.search_range, &ground.open, |s| {
            !ground.open.contains(s)
        })?;
        let (mut floor, ceiling) = match shaft {
            Some(shaft) if shaft.floor.is_some() || shaft.ceiling.is_some() => {
                (shaft.floor, shaft.ceiling)
            }
            _ => return Ok(()),
        };
        let chance = f64::from(self.chance((dx, dz), draws.radius));

        let wet = rng.next_float() < draws.wetness;
        if let Some(y) = floor
            && wet
            && self.holds_pool(region, at(y))?
        {
            put(region, at(y), state_named("water")?)?;
            floor = Some(y - 1);
        }

        let hangs = rng.next_double() < chance;
        let mut hanging = 0;
        if let Some(y) = ceiling
            && hangs
            && !ground.lava.contains(read(region, at(y))?)
        {
            let depth = self.layer.sample(rng);
            self.family.harden_column(region, at(y), UP, depth)?;
            let limit = floor.map_or(draws.height, |f| draws.height.min(y - f));
            hanging = self.length(rng, (dx, dz), draws.density, limit);
        }

        let stands = rng.next_double() < chance;
        let mut standing = 0;
        if let Some(y) = floor
            && stands
            && !ground.lava.contains(read(region, at(y))?)
        {
            let depth = self.layer.sample(rng);
            self.family.harden_column(region, at(y), DOWN, depth)?;
            standing = if ceiling.is_some() {
                let spread = self.height_difference;
                (hanging + rng.next_int_between(-spread, spread)).max(0)
            } else {
                self.length(rng, (dx, dz), draws.density, draws.height)
            };
        }

        if let (Some(low), Some(high)) = (floor, ceiling)
            && high - hanging <= low + standing
        {
            let from = (high - hanging).max(low + 1);
            let to = (low + standing).min(high - 1);
            let meeting = rng.next_int_between(from, to + 1);
            hanging = high - meeting;
            standing = meeting - 1 - low;
        }

        let merged = rng.next_boolean()
            && hanging > 0
            && standing > 0
            && matches!((floor, ceiling), (Some(low), Some(high))
                if hanging + standing == high - low - 1);
        if let Some(y) = ceiling {
            self.family.grow(region, at(y - 1), DOWN, hanging, merged)?;
        }
        if let Some(y) = floor {
            self.family.grow(region, at(y + 1), UP, standing, merged)?;
        }
        Ok(())
    }

    fn chance(&self, (dx, dz): (i32, i32), (rx, rz): (i32, i32)) -> f32 {
        let edge = (rx - dx.abs()).min(rz - dz.abs());
        let inside = edge as f32 / self.edge_distance as f32;
        if inside > 1.0 {
            1.0
        } else {
            self.edge_chance + inside * (1.0 - self.edge_chance)
        }
    }

    fn length(&self, rng: &mut FeatureRng, (dx, dz): (i32, i32), density: f32, limit: i32) -> i32 {
        if rng.next_float() > density {
            return 0;
        }
        let away = f64::from(dx.abs() + dz.abs()) / f64::from(self.center_distance);
        let half = f64::from(limit) / 2.0;
        let mean = if away > 1.0 {
            0.0
        } else {
            (half + away * (0.0 - half)) as f32
        };
        let drawn = mean + rng.next_gaussian() as f32 * self.height_deviation;
        drawn.clamp(0.0, limit.max(0) as f32) as i32
    }

    fn holds_pool<R: Region>(&self, region: &R, floor: Pos) -> Result<bool, FeatureError> {
        let ground = self.family.ground;
        let here = read(region, floor)?;
        if ground.water.contains(here)
            || self.family.base_states.contains(here)
            || self.family.pointed_states.contains(here)
            || ground.wet.contains(read(region, step(floor, UP))?)
        {
            return Ok(false);
        }
        for direction in WALLS.into_iter().chain([DOWN]) {
            let beside = read(region, step(floor, direction))?;
            if !ground.base_stone.contains(beside) && !ground.wet.contains(beside) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
