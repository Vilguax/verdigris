use std::f64::consts::{FRAC_PI_2, PI};

use serde_json::Value;

use crate::feature::error::FeatureError;
use crate::feature::exact_trig::sin_cos;
use crate::feature::features::state_id_of;
use crate::feature::ground::{Ground, ground, put, state_named};
use crate::feature::lakes::field;
use crate::feature::lichen::{DOWN, STEPS, UP, WALLS, read, step};
use crate::feature::placement::{BlockPredicate, Pos};
use crate::feature::region::{Region, WORLD_MIN_Y};
use crate::feature::rng::FeatureRng;
use crate::feature::states::StateSet;

const SEA_LEVEL: i32 = 63;
const WIDE: i32 = 11;
const DEEPEST: i32 = 18;

#[derive(Clone, Debug)]
pub struct Iceberg {
    state: u32,
    snow_block: u32,
    air: u32,
    water: u32,
    ice: StateSet,
    snow: StateSet,
    replaceable: StateSet,
    ground: &'static Ground,
}

struct Ellipse {
    center: (i32, i32),
    along: f64,
    across: f64,
    turn: (f64, f64),
}

impl Ellipse {
    fn distance(&self, x: i32, z: i32) -> f64 {
        let (sine, cosine) = self.turn;
        let dx = f64::from(x - self.center.0);
        let dz = f64::from(z - self.center.1);
        let u = (dx * cosine - dz * sine) / self.along;
        let v = (dx * sine + dz * cosine) / self.across;
        u * u + v * v - 1.0
    }
}

struct Shape {
    origin: Pos,
    snowy: bool,
    angle: f64,
    turn: (f64, f64),
    oval: bool,
    long: i32,
    short: i32,
    height: i32,
    depth: i32,
    width: i32,
}

struct Slot {
    height: i32,
    at: Pos,
    radius: i32,
    along: i32,
}

fn half_up(v: f32) -> i32 {
    (v / 2.0).ceil() as i32
}

impl Shape {
    fn draw(rng: &mut FeatureRng, (x, _, z): Pos) -> Self {
        let snowy = rng.next_double() > 0.7;
        let angle = rng.next_double() * 2.0 * PI;
        let long = 11 - rng.next_int_bounded(5);
        let short = 3 + rng.next_int_bounded(3);
        let oval = rng.next_double() > 0.7;
        let mut height = if oval {
            rng.next_int_bounded(6) + 6
        } else {
            rng.next_int_bounded(15) + 3
        };
        if !oval && rng.next_double() > 0.9 {
            height += rng.next_int_bounded(19) + 7;
        }
        let depth = (height + rng.next_int_bounded(11)).min(DEEPEST);
        let wide = height + rng.next_int_bounded(7);
        Self {
            origin: (x, SEA_LEVEL, z),
            snowy,
            angle,
            turn: sin_cos(angle),
            oval,
            long,
            short,
            height,
            depth,
            width: (wide - rng.next_int_bounded(5)).min(WIDE),
        }
    }

    fn reach(&self) -> i32 {
        if self.oval { self.long } else { WIDE }
    }

    fn at(&self, (x, y, z): Pos) -> Pos {
        (self.origin.0 + x, self.origin.1 + y, self.origin.2 + z)
    }

    fn round_radius(&self, rng: &mut FeatureRng, y: i32) -> i32 {
        let k = 3.5 - rng.next_float();
        let (h, width) = (self.height as f32, self.width as f32);
        let mut size = (1.0 - (y * y) as f32 / (h * k)) * width;
        if self.height > 15 + rng.next_int_bounded(5) {
            let t = if y < 3 + rng.next_int_bounded(6) {
                y / 2
            } else {
                y
            };
            size = (1.0 - t as f32 / (h * k * 0.4)) * width;
        }
        half_up(size)
    }

    fn steep_radius(&self, rng: &mut FeatureRng, y: i32, height: i32) -> i32 {
        let k = 1.0 + rng.next_float() / 2.0;
        half_up((1.0 - y as f32 / (height as f32 * k)) * self.width as f32)
    }

    fn distance(&self, rng: &mut FeatureRng, slot: &Slot) -> f64 {
        let (x, y, z) = slot.at;
        if self.oval {
            let below_top = slot.height - y;
            let across = if y > 0 && below_top <= 3 {
                self.short - (4 - below_top)
            } else {
                self.short
            };
            return Ellipse {
                center: (0, 0),
                along: f64::from(slot.along),
                across: f64::from(across),
                turn: self.turn,
            }
            .distance(x, z);
        }
        let t = 10.0 * rng.next_float().clamp(0.2, 0.8);
        f64::from(t / slot.radius as f32) + f64::from(x * x) + f64::from(z * z)
            - f64::from(slot.radius * slot.radius)
    }
}

impl Iceberg {
    pub fn compile(config: &Value) -> Result<Self, FeatureError> {
        let ground = ground()?;
        Ok(Self {
            state: state_id_of(field(config, "state")?)?,
            snow_block: state_named("snow_block")?,
            air: state_named("air")?,
            water: state_named("water")?,
            ice: StateSet::blocks(&["packed_ice", "snow_block", "blue_ice"])?,
            snow: StateSet::blocks(&["snow"])?,
            replaceable: StateSet::blocks(&["snow_block", "ice"])?.or(&ground.open),
            ground,
        })
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        origin: Pos,
    ) -> Result<bool, FeatureError> {
        let shape = Shape::draw(rng, origin);
        let reach = shape.reach();
        for x in -reach..reach {
            for z in -reach..reach {
                for y in 0..shape.height {
                    let radius = if shape.oval {
                        0
                    } else {
                        shape.round_radius(rng, y)
                    };
                    if shape.oval || x < radius {
                        let slot = Slot {
                            height: shape.height,
                            at: (x, y, z),
                            radius,
                            along: shape.long,
                        };
                        self.place(region, rng, &shape, &slot)?;
                    }
                }
            }
        }
        self.smooth(region, &shape)?;
        for x in -reach..reach {
            for z in -reach..reach {
                for y in (1 - shape.depth..0).rev() {
                    let along = if shape.oval {
                        let narrowing = (y * y) as f32 / (shape.depth as f32 * 8.0);
                        (reach as f32 * (1.0 - narrowing)).ceil() as i32
                    } else {
                        reach
                    };
                    let radius = shape.steep_radius(rng, -y, shape.depth);
                    if x < radius {
                        let slot = Slot {
                            height: shape.depth,
                            at: (x, y, z),
                            radius,
                            along,
                        };
                        self.place(region, rng, &shape, &slot)?;
                    }
                }
            }
        }
        if rng.next_double() > if shape.oval { 0.1 } else { 0.7 } {
            self.cut(region, rng, &shape)?;
        }
        Ok(true)
    }

    fn place<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        shape: &Shape,
        slot: &Slot,
    ) -> Result<(), FeatureError> {
        let distance = shape.distance(rng, slot);
        if distance.is_nan() || distance >= 0.0 {
            return Ok(());
        }
        let edge = if shape.oval {
            -0.5
        } else {
            f64::from(-6 - rng.next_int_bounded(3))
        };
        if distance > edge && rng.next_double() > 0.9 {
            return Ok(());
        }
        let at = shape.at(slot.at);
        let there = read(region, at)?;
        if !self.replaceable.contains(there) {
            return Ok(());
        }
        let settles = !shape.oval || rng.next_double() > 0.05;
        if shape.snowy && !self.ground.water.contains(there) {
            let share = if shape.oval { 3 } else { 2 };
            let layer = rng.next_int_bounded((slot.height / share).max(1));
            let cover = f64::from(layer) + f64::from(slot.height) * 0.6;
            if f64::from(slot.height - slot.at.1) <= cover && settles {
                put(region, at, self.snow_block)?;
                return Ok(());
            }
        }
        put(region, at, self.state)?;
        Ok(())
    }

    fn smooth<R: Region>(&self, region: &mut R, shape: &Shape) -> Result<(), FeatureError> {
        let reach = if shape.oval {
            shape.long
        } else {
            shape.width / 2
        };
        for x in -reach..=reach {
            for z in -reach..=reach {
                for y in 0..=shape.height {
                    let at = shape.at((x, y, z));
                    let here = read(region, at)?;
                    let icy = self.ice.contains(here);
                    if !icy && !self.snow.contains(here) {
                        continue;
                    }
                    if self.ground.air.contains(read(region, step(at, DOWN))?) {
                        put(region, at, self.air)?;
                        put(region, step(at, UP), self.air)?;
                    } else if icy {
                        let mut bare = 0;
                        for side in WALLS {
                            let beside = read(region, step(at, side))?;
                            bare += usize::from(!self.ice.contains(beside));
                        }
                        if bare >= 3 {
                            put(region, at, self.air)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn cut<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        shape: &Shape,
    ) -> Result<(), FeatureError> {
        let mut sign = || if rng.next_boolean() { -1 } else { 1 };
        let signs = (sign(), sign());
        let half = shape.width / 2;
        let mut shift = || {
            let near = rng.next_int_bounded((half - 2).max(1));
            if rng.next_boolean() {
                half + 1 - rng.next_int_bounded((shape.width - half - 1).max(1))
            } else {
                near
            }
        };
        let mut shifts = (shift(), shift());
        if shape.oval {
            let both = rng.next_int_bounded((shape.long - 5).max(1));
            shifts = (both, both);
        }
        let center = (signs.0 * shifts.0, signs.1 * shifts.1);
        let turn = sin_cos(if shape.oval {
            shape.angle + FRAC_PI_2
        } else {
            rng.next_double() * 2.0 * PI
        });
        for y in 0..shape.height - 3 {
            let radius = shape.round_radius(rng, y);
            self.cut_layer(region, shape, (center, turn), radius, y)?;
        }
        let mut y = -1;
        while y > rng.next_int_bounded(5) - shape.height {
            let radius = shape.steep_radius(rng, -y, shape.height);
            self.cut_layer(region, shape, (center, turn), radius, y)?;
            y -= 1;
        }
        Ok(())
    }

    fn cut_layer<R: Region>(
        &self,
        region: &mut R,
        shape: &Shape,
        (center, turn): ((i32, i32), (f64, f64)),
        radius: i32,
        y: i32,
    ) -> Result<(), FeatureError> {
        let along = radius + 1 + shape.long / 3;
        let across = (radius - 3).min(3) + shape.short / 2 - 1;
        let hole = Ellipse {
            center,
            along: f64::from(along),
            across: f64::from(across),
            turn,
        };
        for x in -along..along {
            for z in -along..along {
                if hole.distance(x, z) >= 0.0 || hole.distance(x, z).is_nan() {
                    continue;
                }
                let at = shape.at((x, y, z));
                if !self.ice.contains(read(region, at)?) {
                    continue;
                }
                if y < 0 {
                    put(region, at, self.water)?;
                } else {
                    put(region, at, self.air)?;
                    let above = step(at, UP);
                    if self.snow.contains(read(region, above)?) {
                        put(region, above, self.air)?;
                    }
                }
            }
        }
        Ok(())
    }
}

const BLUE_ICE_ATTEMPTS: usize = 200;

#[derive(Clone, Debug)]
pub struct BlueIce {
    state: u32,
    packed: StateSet,
    replaceable: StateSet,
    ground: &'static Ground,
}

impl BlueIce {
    pub fn compile() -> Result<Self, FeatureError> {
        let ground = ground()?;
        Ok(Self {
            state: state_named("blue_ice")?,
            packed: StateSet::blocks(&["packed_ice"])?,
            replaceable: StateSet::blocks(&["packed_ice", "ice"])?.or(&ground.open),
            ground,
        })
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        origin: Pos,
    ) -> Result<bool, FeatureError> {
        let water = &self.ground.water;
        if origin.1 >= SEA_LEVEL
            || !water.contains(read(region, origin)?)
                && !water.contains(read(region, step(origin, DOWN))?)
        {
            return Ok(false);
        }
        let mut frozen = false;
        for direction in [UP].into_iter().chain(WALLS) {
            frozen |= self.packed.contains(read(region, step(origin, direction))?);
        }
        if !frozen {
            return Ok(false);
        }
        put(region, origin, self.state)?;
        for _ in 0..BLUE_ICE_ATTEMPTS {
            let y = rng.next_int_bounded(5) - rng.next_int_bounded(6);
            let width = if y < 2 { 3 + y / 2 } else { 3 };
            if width < 1 {
                continue;
            }
            let x = rng.next_int_bounded(width) - rng.next_int_bounded(width);
            let z = rng.next_int_bounded(width) - rng.next_int_bounded(width);
            let at = (origin.0 + x, origin.1 + y, origin.2 + z);
            if !self.replaceable.contains(read(region, at)?) {
                continue;
            }
            for direction in 0..STEPS.len() {
                if read(region, step(at, direction))? == self.state {
                    put(region, at, self.state)?;
                    break;
                }
            }
        }
        Ok(true)
    }
}

const LOWEST_SPIKE: i32 = WORLD_MIN_Y + 2;
const PILLAR_STOP: i32 = 50;
const PILLAR_LENGTH: i32 = 50;

#[derive(Clone, Debug)]
pub struct Spike {
    state: u32,
    stands_on: BlockPredicate,
    replaces: BlockPredicate,
    ground: &'static Ground,
}

impl Spike {
    pub fn compile(config: &Value) -> Result<Self, FeatureError> {
        Ok(Self {
            state: state_id_of(field(config, "state")?)?,
            stands_on: BlockPredicate::compile(field(config, "can_place_on")?)?,
            replaces: BlockPredicate::compile(field(config, "can_replace")?)?,
            ground: ground()?,
        })
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        (x, mut y, z): Pos,
    ) -> Result<bool, FeatureError> {
        while y > LOWEST_SPIKE && self.ground.air.contains(read(region, (x, y, z))?) {
            y -= 1;
        }
        if !self.stands_on.test(region, x, y, z)? {
            return Ok(false);
        }
        y += rng.next_int_bounded(4);
        let height = rng.next_int_bounded(4) + 7;
        let width = height / 4 + rng.next_int_bounded(2);
        if width > 1 && rng.next_int_bounded(60) == 0 {
            y += 10 + rng.next_int_bounded(30);
        }
        for layer in 0..height {
            self.layer(region, rng, (x, y, z), layer, (height, width))?;
        }
        let reach = (width - 1).clamp(0, 1);
        for dx in -reach..=reach {
            for dz in -reach..=reach {
                let corner = dx.abs() == 1 && dz.abs() == 1;
                self.pillar(region, rng, (x + dx, y - 1, z + dz), corner)?;
            }
        }
        Ok(true)
    }

    fn gives_way<R: Region>(&self, region: &R, at: Pos) -> Result<bool, FeatureError> {
        Ok(self.ground.air.contains(read(region, at)?)
            || self.replaces.test(region, at.0, at.1, at.2)?)
    }

    fn layer<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        (x, y, z): Pos,
        layer: i32,
        (height, width): (i32, i32),
    ) -> Result<(), FeatureError> {
        let size = (1.0 - layer as f32 / height as f32) * width as f32;
        let reach = size.ceil() as i32;
        for dx in -reach..=reach {
            for dz in -reach..=reach {
                let (ax, az) = (dx.abs() as f32 - 0.25, dz.abs() as f32 - 0.25);
                if (dx, dz) != (0, 0) && ax * ax + az * az > size * size {
                    continue;
                }
                let border = dx.abs() == reach || dz.abs() == reach;
                if border && rng.next_float() > 0.75 {
                    continue;
                }
                let above = (x + dx, y + layer, z + dz);
                if self.gives_way(region, above)? {
                    put(region, above, self.state)?;
                }
                let below = (x + dx, y - layer, z + dz);
                if layer != 0 && reach > 1 && self.gives_way(region, below)? {
                    put(region, below, self.state)?;
                }
            }
        }
        Ok(())
    }

    fn pillar<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        mut at: Pos,
        corner: bool,
    ) -> Result<(), FeatureError> {
        let mut left = if corner {
            rng.next_int_bounded(5)
        } else {
            PILLAR_LENGTH
        };
        while at.1 > PILLAR_STOP {
            if !self.gives_way(region, at)? && read(region, at)? != self.state {
                break;
            }
            put(region, at, self.state)?;
            at.1 -= 1;
            left -= 1;
            if left <= 0 {
                at.1 -= rng.next_int_bounded(5) + 1;
                left = rng.next_int_bounded(5);
            }
        }
        Ok(())
    }
}
