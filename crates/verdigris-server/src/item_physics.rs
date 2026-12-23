use verdigris_protocol::collision::{
    Aabb, BlockContact, FluidKind, block_contact, block_friction, block_speed_factor,
    collision_boxes, fluid_level, is_full_collision,
};

use crate::current::{bubbles, push, rise};

pub const ITEM_SIZE: f64 = 0.25;
const GRAVITY: f64 = 0.04;
pub const DRAG: f32 = 0.98;
const WATER_DRAG: f32 = 0.99;
const LAVA_DRAG: f32 = 0.95;
const FLOAT_LIFT: f32 = 5.0e-4;
const FLOAT_CEILING: f32 = 0.06;
const FLOAT_DEPTH: f64 = 0.1;
const REST_SPEED_SQUARED: f32 = 1.0e-5;
const SLIME_RESTITUTION: f32 = 0.8;
const BED_RESTITUTION: f32 = 0.6;
const SMALL_FOOTING: f32 = 0.999_999;
const EPSILON: f64 = 1.0e-7;
pub(crate) const SNOW_CATCH: f64 = 2.5;
pub(crate) const SNOW_HEIGHT: f32 = 0.9;
const SLIME_GRIP: f64 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Body {
    pub pos: [f64; 3],
    pub velocity: [f64; 3],
    pub on_ground: bool,
    pub fallen: f64,
    stuck: Option<[f64; 3]>,
    build: Build,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Build {
    pub size: f64,
    pub gravity: f64,
    pub footing: f32,
    pub walks_on_snow: bool,
}

impl Build {
    pub fn small(size: f64, gravity: f64) -> Self {
        Build {
            size,
            gravity,
            footing: SMALL_FOOTING,
            walks_on_snow: false,
        }
    }
}

impl Body {
    pub fn new(pos: [f64; 3], velocity: [f64; 3]) -> Self {
        Body::shaped(pos, velocity, Build::small(ITEM_SIZE, GRAVITY))
    }

    pub fn shaped(pos: [f64; 3], velocity: [f64; 3], build: Build) -> Self {
        Body {
            pos,
            velocity,
            on_ground: false,
            fallen: 0.0,
            stuck: None,
            build,
        }
    }

    fn half_width(&self) -> f64 {
        self.build.size / 2.0
    }

    pub fn bounds(&self) -> Aabb {
        let [x, y, z] = self.pos;
        let half = self.half_width();
        Aabb {
            min: [x - half, y, z - half],
            max: [x + half, y + self.build.size, z + half],
        }
    }
}

pub fn cell(value: f64) -> i32 {
    value.floor() as i32
}

fn cells(bounds: &Aabb, margin: i32) -> impl Iterator<Item = [i32; 3]> + use<> {
    let low = bounds.min.map(|v| cell(v - EPSILON) - margin);
    let high = bounds.max.map(|v| cell(v + EPSILON) + margin);
    (low[0]..=high[0]).flat_map(move |x| {
        (low[1]..=high[1]).flat_map(move |y| (low[2]..=high[2]).map(move |z| [x, y, z]))
    })
}

fn obstacles(bounds: &Aabb, state: &impl Fn([i32; 3]) -> i32) -> Vec<Aabb> {
    let mut found = Vec::new();
    for at in cells(bounds, 1) {
        for shape in collision_boxes(state(at)) {
            found.push(shape.offset(at.map(f64::from)));
        }
    }
    found
}

pub fn overlaps_block(bounds: &Aabb, state: &impl Fn([i32; 3]) -> i32) -> bool {
    obstacles(bounds, state)
        .iter()
        .any(|obstacle| obstacle.intersects(bounds))
}

fn packed_snow(body: &Body, bounds: &Aabb, state: &impl Fn([i32; 3]) -> i32) -> Vec<Aabb> {
    let height = if body.fallen > SNOW_CATCH {
        f64::from(SNOW_HEIGHT)
    } else if body.build.walks_on_snow {
        1.0
    } else {
        return Vec::new();
    };
    let slab = Aabb {
        min: [0.0; 3],
        max: [1.0, height, 1.0],
    };
    cells(bounds, 0)
        .filter(|&at| block_contact(state(at)) == BlockContact::PowderSnow)
        .map(|at| slab.offset(at.map(f64::from)))
        .collect()
}

fn slide(axis: usize, bounds: &Aabb, obstacles: &[Aabb], wanted: f64) -> f64 {
    let mut allowed = wanted;
    for obstacle in obstacles {
        if allowed.abs() < EPSILON {
            return 0.0;
        }
        let crosses = (0..3).filter(|&other| other != axis).all(|other| {
            bounds.max[other] - EPSILON > obstacle.min[other]
                && bounds.min[other] + EPSILON < obstacle.max[other]
        });
        if !crosses {
            continue;
        }
        if allowed > 0.0 {
            let gap = obstacle.min[axis] - bounds.max[axis];
            if gap >= -EPSILON {
                allowed = allowed.min(gap);
            }
        } else {
            let gap = obstacle.max[axis] - bounds.min[axis];
            if gap <= EPSILON {
                allowed = allowed.max(gap);
            }
        }
    }
    allowed
}

pub fn fluid_height(
    at: [i32; 3],
    kind: FluidKind,
    state: &impl Fn([i32; 3]) -> i32,
) -> Option<f64> {
    let level = fluid_level(state(at)).filter(|level| level.kind == kind)?;
    let above = state([at[0], at[1] + 1, at[2]]);
    if fluid_level(above).is_some_and(|above| above.kind == kind) {
        Some(1.0)
    } else {
        Some(f64::from(f32::from(level.amount) / 9.0))
    }
}

pub fn fluid_depth(bounds: &Aabb, kind: FluidKind, state: &impl Fn([i32; 3]) -> i32) -> f64 {
    let low = bounds.min.map(|v| v + 0.001);
    let high = bounds.max.map(|v| v - 0.001);
    let mut depth = 0.0f64;
    for x in cell(low[0])..high[0].ceil() as i32 {
        for y in cell(low[1])..high[1].ceil() as i32 {
            for z in cell(low[2])..high[2].ceil() as i32 {
                if let Some(height) = fluid_height([x, y, z], kind, state) {
                    depth = depth.max(f64::from(y) + height - bounds.min[1]);
                }
            }
        }
    }
    depth
}

fn float_in(velocity: &mut [f64; 3], drag: f32) {
    let drag = f64::from(drag);
    velocity[0] *= drag;
    velocity[2] *= drag;
    if velocity[1] < f64::from(FLOAT_CEILING) {
        velocity[1] += f64::from(FLOAT_LIFT);
    }
}

pub fn push_out(
    body: &mut Body,
    state: &impl Fn([i32; 3]) -> i32,
    random: &mut impl FnMut() -> f64,
) {
    let middle = [body.pos[0], body.pos[1] + body.half_width(), body.pos[2]];
    let at = middle.map(cell);
    let inside: [f64; 3] = std::array::from_fn(|axis| middle[axis] - f64::from(at[axis]));
    let mut nearest = f64::MAX;
    let mut exit = (1, 1.0);
    for (axis, sign) in [(2, -1.0), (2, 1.0), (0, -1.0), (0, 1.0), (1, 1.0)] {
        let mut neighbor = at;
        neighbor[axis] += sign as i32;
        let distance = if sign > 0.0 {
            1.0 - inside[axis]
        } else {
            inside[axis]
        };
        if distance < nearest && !is_full_collision(state(neighbor)) {
            nearest = distance;
            exit = (axis, sign);
        }
    }
    let speed = f64::from(random() as f32 * 0.2 + 0.1);
    let (axis, sign) = exit;
    for (index, value) in body.velocity.iter_mut().enumerate() {
        *value = if index == axis {
            sign * speed
        } else {
            *value * 0.75
        };
    }
}

pub fn below(body: &Body, distance: f32) -> [i32; 3] {
    let [x, y, z] = body.pos;
    [cell(x), cell(y - f64::from(distance)), cell(z)]
}

fn bounce(body: &Body, travelled: f64, restitution: f32) -> f64 {
    let lost = 1.0 - f64::from(DRAG);
    (-body.velocity[1] + travelled * body.build.gravity)
        * (1.0 - lost * travelled)
        * f64::from(restitution)
}

pub(crate) fn slide_on_honey(body: &mut Body, at: [i32; 3]) {
    let reach = 0.4375 + body.half_width();
    let beside = |axis: usize| (f64::from(at[axis]) + 0.5 - body.pos[axis]).abs() + EPSILON > reach;
    let drag = f64::from(DRAG);
    let fall = body.velocity[1] / drag + 0.08;
    if body.on_ground
        || body.pos[1] > f64::from(at[1]) + 0.9375 - EPSILON
        || fall >= -0.08
        || !(beside(0) || beside(2))
    {
        return;
    }
    if fall < -0.13 {
        let ratio = -0.05 / fall;
        body.velocity[0] *= ratio;
        body.velocity[2] *= ratio;
    }
    body.velocity[1] = (-0.05 - 0.08) * drag;
}

fn touch_blocks(body: &mut Body, rising: bool, state: &impl Fn([i32; 3]) -> i32) {
    let bounds = body.bounds().inflate([-1.0e-5; 3]);
    let (low, high) = (cell(bounds.min[1]), cell(bounds.max[1]));
    for x in cell(bounds.min[0])..=cell(bounds.max[0]) {
        for step in 0..=high - low {
            let y = if rising { low + step } else { high - step };
            for z in cell(bounds.min[2])..=cell(bounds.max[2]) {
                let there = state([x, y, z]);
                if let Some(sinking) = bubbles(there) {
                    let above = state([x, y + 1, z]);
                    let open = collision_boxes(above).is_empty() && fluid_level(above).is_none();
                    rise(&mut body.velocity[1], sinking, open);
                }
                match block_contact(there) {
                    BlockContact::Cobweb => {
                        body.stuck = Some([0.25, f64::from(0.05f32), 0.25]);
                    }
                    BlockContact::PowderSnow => {
                        body.stuck = Some([f64::from(0.9f32), 1.5, f64::from(0.9f32)]);
                    }
                    BlockContact::Honey => slide_on_honey(body, [x, y, z]),
                    BlockContact::Plain | BlockContact::Slime | BlockContact::Bed => {}
                }
                if body.stuck.is_some() {
                    body.fallen = 0.0;
                }
            }
        }
    }
}

fn length_squared(v: [f64; 3]) -> f64 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}

pub fn travel(body: &mut Body, state: &impl Fn([i32; 3]) -> i32) {
    if let Some(stuck) = body.stuck.take() {
        let slowed: [f64; 3] = std::array::from_fn(|axis| body.velocity[axis] * stuck[axis]);
        body.velocity = [0.0; 3];
        advance(body, slowed, state);
    } else {
        advance(body, body.velocity, state);
    }
}

fn advance(body: &mut Body, wanted: [f64; 3], state: &impl Fn([i32; 3]) -> i32) {
    if body.on_ground {
        body.fallen = 0.0;
    }
    let mut bounds = body.bounds();
    let swept = bounds.expand_towards(wanted);
    let mut blocking = obstacles(&swept, state);
    blocking.extend(packed_snow(body, &swept, state));
    blocking.retain(|obstacle| obstacle.intersects(&swept));
    let mut done = [0.0; 3];
    let order = if wanted[0].abs() < wanted[2].abs() {
        [1, 2, 0]
    } else {
        [1, 0, 2]
    };
    for axis in order {
        if wanted[axis] != 0.0 {
            done[axis] = slide(axis, &bounds, &blocking, wanted[axis]);
            bounds.min[axis] += done[axis];
            bounds.max[axis] += done[axis];
        }
    }
    let moved = length_squared(done);
    if moved > EPSILON || length_squared(wanted) - moved < EPSILON {
        for (axis, step) in done.iter().enumerate() {
            body.pos[axis] += step;
        }
    }
    let landed = wanted[1] != done[1];
    body.on_ground = landed && wanted[1] < 0.0;
    if done[1] < 0.0 {
        body.fallen += f64::from((-done[1]) as f32);
    }
    for axis in [0, 2] {
        if (wanted[axis] - done[axis]).abs() >= 1.0e-5 {
            body.velocity[axis] = 0.0;
        }
    }
    if landed {
        let restitution = match block_contact(state(below(body, 0.2))) {
            BlockContact::Slime => Some(SLIME_RESTITUTION),
            BlockContact::Bed => Some(BED_RESTITUTION),
            _ => None,
        };
        body.velocity[1] = match restitution {
            Some(restitution) if body.velocity[1] < -body.build.gravity => {
                bounce(body, done[1] / wanted[1], restitution)
            }
            _ => 0.0,
        };
    }
    let mut factor = block_speed_factor(state(body.pos.map(cell)));
    if factor == 1.0 {
        factor = block_speed_factor(state(below(body, body.build.footing)));
    }
    body.velocity[0] *= f64::from(factor);
    body.velocity[2] *= f64::from(factor);
    let bounced = body.velocity[1].abs();
    if body.on_ground
        && bounced < SLIME_GRIP
        && block_contact(state(below(body, 0.2))) == BlockContact::Slime
    {
        body.velocity[0] *= 0.4 + bounced * 0.2;
        body.velocity[2] *= 0.4 + bounced * 0.2;
    }
    touch_blocks(body, done[1] >= 0.0, state);
}

pub fn step(
    body: &mut Body,
    phase: i32,
    state: &impl Fn([i32; 3]) -> i32,
    random: &mut impl FnMut() -> f64,
) {
    let bounds = body.bounds();
    push(&bounds, &mut body.velocity, state);
    drift(body, phase, state, random);
    push(&body.bounds(), &mut body.velocity, state);
}

fn drift(
    body: &mut Body,
    phase: i32,
    state: &impl Fn([i32; 3]) -> i32,
    random: &mut impl FnMut() -> f64,
) {
    let bounds = body.bounds();
    if fluid_depth(&bounds, FluidKind::Water, state) > FLOAT_DEPTH {
        body.fallen = 0.0;
        float_in(&mut body.velocity, WATER_DRAG);
    } else if fluid_depth(&bounds, FluidKind::Lava, state) > FLOAT_DEPTH {
        float_in(&mut body.velocity, LAVA_DRAG);
    } else {
        body.velocity[1] -= GRAVITY;
    }
    let buried = overlaps_block(&bounds.inflate([-EPSILON; 3]), state);
    if buried {
        push_out(body, state, random);
    }
    let [vx, _, vz] = body.velocity;
    if body.on_ground
        && vx * vx + vz * vz <= f64::from(REST_SPEED_SQUARED)
        && phase.rem_euclid(4) != 0
    {
        touch_blocks(body, true, state);
        return;
    }
    if buried {
        for axis in 0..3 {
            body.pos[axis] += body.velocity[axis];
        }
    } else {
        travel(body, state);
    }
    let drag = if body.on_ground {
        block_friction(state(below(body, 0.500001))) * DRAG
    } else {
        DRAG
    };
    body.velocity[0] *= f64::from(drag);
    body.velocity[1] *= f64::from(DRAG);
    body.velocity[2] *= f64::from(drag);
    if body.on_ground && body.velocity[1] < 0.0 {
        body.velocity[1] *= -0.5;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::{Value, from_value};
    use verdigris_protocol::{ItemStack, item_id_of_name};

    use super::*;
    use crate::item_hazards::Wear;

    const SURFACES: &str = include_str!("../../../tests-data/item-physics.json");
    const CURRENTS: &str = include_str!("../../../tests-data/item-current.json");

    struct Fixture {
        ground: Vec<(i32, i32)>,
        cases: Vec<Case>,
    }

    struct Case {
        name: String,
        blocks: Vec<[i32; 7]>,
        pos: [f64; 3],
        velocity: [f64; 3],
        stack: ItemStack,
        ticks: Vec<(Tick, Option<[f64; 2]>)>,
    }

    type Tick = (i32, f64, f64, f64, f64, f64, f64, bool);

    const LAST_TICK: i32 = 70;

    fn fixture(source: &str) -> Fixture {
        let raw: Value = serde_json::from_str(source).unwrap();
        Fixture {
            ground: from_value(raw["ground"].clone()).unwrap(),
            cases: raw["cases"]
                .as_array()
                .unwrap()
                .iter()
                .map(|case| Case {
                    name: from_value(case["name"].clone()).unwrap(),
                    blocks: from_value(case["blocks"].clone()).unwrap(),
                    pos: from_value(case["pos"].clone()).unwrap(),
                    velocity: from_value(case["velocity"].clone()).unwrap(),
                    stack: ItemStack::new(
                        item_id_of_name(&format!(
                            "minecraft:{}",
                            case["item"].as_str().unwrap_or("stone")
                        ))
                        .unwrap(),
                        1,
                    ),
                    ticks: case["ticks"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|row| {
                            let (motion, wear) = row.as_array().unwrap().split_at(8);
                            (
                                from_value(motion.into()).unwrap(),
                                from_value(wear.into()).ok(),
                            )
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    fn first_gap(case: &Case, ground: &HashMap<i32, i32>, parity: i32) -> Option<String> {
        let state = |[x, y, z]: [i32; 3]| {
            case.blocks
                .iter()
                .rev()
                .find(|b| {
                    (b[0]..=b[3]).contains(&x)
                        && (b[1]..=b[4]).contains(&y)
                        && (b[2]..=b[5]).contains(&z)
                })
                .map(|b| b[6])
                .or_else(|| ground.get(&y).copied())
                .unwrap_or(0)
        };
        let mut body = Body::new(case.pos, case.velocity);
        let mut wear = Wear::new(&case.stack);
        let mut tick = 0;
        let pass = |body: &mut Body, wear: &mut Wear, tick| {
            let before = *body;
            step(body, tick + parity, &state, &mut || 0.0);
            let travelled = std::array::from_fn(|axis| body.pos[axis] - before.pos[axis]);
            wear.endure(&before.bounds(), travelled, &state)
        };
        for &((target, x, y, z, vx, vy, vz, on_ground), worn) in &case.ticks {
            while tick < target {
                tick += 1;
                pass(&mut body, &mut wear, tick);
            }
            let got = [f64::from(wear.fire), f64::from(wear.health)];
            if let Some(want) = worn
                && want != got
            {
                return Some(format!(
                    "{} tick {target}: feu et sante {got:?} au lieu de {want:?}",
                    case.name
                ));
            }
            let gap = body
                .pos
                .iter()
                .chain(&body.velocity)
                .zip([x, y, z, vx, vy, vz])
                .map(|(got, want)| (got - want).abs())
                .fold(0.0, f64::max);
            if gap > 1e-12 || body.on_ground != on_ground {
                let want = [x, y, z, vx, vy, vz];
                return Some(format!(
                    "{} tick {target}: {body:?} au lieu de {want:?} {on_ground}",
                    case.name
                ));
            }
        }
        let gone = case.ticks.iter().any(|(_, worn)| worn.is_some()) && tick < LAST_TICK;
        if gone && pass(&mut body, &mut wear, tick + 1) {
            return Some(format!("{} tick {tick}: survit, {wear:?}", case.name));
        }
        None
    }

    #[test]
    fn matches_the_official_server_on_every_surface() {
        assert_eq!(failures(&fixture(SURFACES), 51), [""; 0]);
    }

    #[test]
    fn matches_the_official_server_in_every_current() {
        assert_eq!(failures(&fixture(CURRENTS), 57), [""; 0]);
    }

    fn failures(fixture: &Fixture, cases: usize) -> Vec<String> {
        let ground: HashMap<i32, i32> = fixture.ground.iter().copied().collect();
        assert_eq!(fixture.cases.len(), cases);
        fixture
            .cases
            .iter()
            .filter_map(|case| {
                let gaps: Vec<Option<String>> = (0..4)
                    .map(|parity| first_gap(case, &ground, parity))
                    .collect();
                if gaps.iter().any(Option::is_none) {
                    None
                } else {
                    gaps.into_iter().next().flatten()
                }
            })
            .collect()
    }

    #[test]
    fn an_item_inside_a_block_leaves_by_the_nearest_open_side() {
        let stone = verdigris_protocol::default_state_of_name("minecraft:stone").unwrap();
        let state = |at: [i32; 3]| if at == [0, 0, 0] { stone } else { 0 };
        let mut body = Body::new([0.5, 0.3, 0.3], [0.0; 3]);
        step(&mut body, 1, &state, &mut || 0.925);
        let shove = f64::from(0.925f32 * 0.2 + 0.1);
        assert!((body.pos[2] - (0.3 - shove)).abs() < 1e-9, "{body:?}");
        assert!((body.pos[1] - 0.27).abs() < 1e-9, "{body:?}");
        assert_eq!(body.pos[0], 0.5);
    }
}
