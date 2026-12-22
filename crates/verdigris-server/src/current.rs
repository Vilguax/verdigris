use std::sync::OnceLock;

use verdigris_protocol::collision::{Aabb, FluidKind};
use verdigris_protocol::mth::Direction;
use verdigris_protocol::physics_tables::{FluidState, block_has_tag, fluid_state, is_face_sturdy};
use verdigris_protocol::{block_id_of_name, block_of_state, property_of};

use crate::item_physics::cell;

const WATER_PUSH: f64 = 0.014;
const LAVA_PUSH: f64 = 0.002_333_333_333_333_333_5;
const SHALLOW: f64 = 0.4;
const SLOW: f64 = 0.003;
const FAINTEST_PUSH: f64 = 0.0045;
const FAINTEST_STREAM: f32 = 1.0e-5;
const WATERFALL: f64 = -6.0;
const FULL_STEP: f32 = 0.888_888_9;
const TINY: f64 = 1.0e-4;

const SIDES: [Direction; 4] = [
    Direction::North,
    Direction::East,
    Direction::South,
    Direction::West,
];

fn length_squared(v: [f64; 3]) -> f64 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}

fn length(v: [f64; 3]) -> f64 {
    length_squared(v).sqrt()
}

fn normalized(v: [f64; 3]) -> [f64; 3] {
    let length = length(v);
    if length < TINY {
        [0.0; 3]
    } else {
        v.map(|part| part / length)
    }
}

fn is_ice(state: i32) -> bool {
    static ICE: OnceLock<[Option<i32>; 2]> = OnceLock::new();
    let ice = ICE.get_or_init(|| ["minecraft:ice", "minecraft:frosted_ice"].map(block_id_of_name));
    ice.contains(&Some(block_of_state(state)))
}

fn same(state: i32, kind: FluidKind) -> Option<FluidState> {
    fluid_state(state).filter(|fluid| fluid.kind == kind)
}

fn near([x, y, z]: [i32; 3], side: Direction, up: i32) -> [i32; 3] {
    let (dx, dy, dz) = side.delta();
    [x + dx, y + dy + up, z + dz]
}

pub fn flow(at: [i32; 3], fluid: FluidState, state: &impl Fn([i32; 3]) -> i32) -> [f64; 3] {
    let own = fluid.own_height();
    let (mut x, mut z) = (0.0f64, 0.0f64);
    for side in SIDES {
        let there = state(near(at, side, 0));
        let drop = match fluid_state(there) {
            Some(other) if other.kind != fluid.kind => continue,
            Some(other) => own - other.own_height(),
            None => {
                let blocked = block_has_tag(block_of_state(there), "minecraft:blocks_fluid_flow");
                match same(state(near(at, side, -1)), fluid.kind) {
                    Some(lower) if !blocked => own - (lower.own_height() - FULL_STEP),
                    _ => continue,
                }
            }
        };
        let (dx, _, dz) = side.delta();
        x += f64::from(dx as f32 * drop);
        z += f64::from(dz as f32 * drop);
    }
    let mut stream = [x, 0.0, z];
    let walled = |at: [i32; 3], side: Direction| {
        let there = state(at);
        same(there, fluid.kind).is_none() && !is_ice(there) && is_face_sturdy(there, side)
    };
    if fluid.is_falling()
        && SIDES
            .into_iter()
            .any(|side| walled(near(at, side, 0), side) || walled(near(at, side, 1), side))
    {
        stream = normalized(stream);
        stream[1] += WATERFALL;
    }
    normalized(stream)
}

pub fn bubbles(state: i32) -> Option<bool> {
    static COLUMN: OnceLock<Option<i32>> = OnceLock::new();
    let column = COLUMN.get_or_init(|| block_id_of_name("minecraft:bubble_column"));
    (*column == Some(block_of_state(state))).then(|| property_of(state, "drag") == Some("true"))
}

pub fn rise(vertical: &mut f64, sinking: bool, open: bool) {
    *vertical = match (sinking, open) {
        (true, true) => (*vertical - 0.03).max(-0.9),
        (true, false) => (*vertical - 0.03).max(-0.3),
        (false, true) => (*vertical + 0.1).min(1.8),
        (false, false) => (*vertical + 0.06).min(0.7),
    };
}

pub fn push(bounds: &Aabb, velocity: &mut [f64; 3], state: &impl Fn([i32; 3]) -> i32) {
    for (kind, force) in [(FluidKind::Water, WATER_PUSH), (FluidKind::Lava, LAVA_PUSH)] {
        let mut sum = drift(bounds, kind, state);
        if length_squared(sum) < f64::from(FAINTEST_STREAM) {
            continue;
        }
        sum = normalized(sum).map(|part| part * force);
        if velocity[0].abs() < SLOW && velocity[2].abs() < SLOW && length(sum) < FAINTEST_PUSH {
            sum = normalized(sum).map(|part| part * FAINTEST_PUSH);
        }
        for (speed, push) in velocity.iter_mut().zip(sum) {
            *speed += push;
        }
    }
}

fn drift(bounds: &Aabb, kind: FluidKind, state: &impl Fn([i32; 3]) -> i32) -> [f64; 3] {
    let low = bounds.min.map(|v| v + 0.001);
    let high = bounds.max.map(|v| v - 0.001);
    let mut depth = 0.0f64;
    let mut sum = [0.0; 3];
    let mut cells = 0;
    for x in cell(low[0])..high[0].ceil() as i32 {
        for y in cell(low[1])..high[1].ceil() as i32 {
            for z in cell(low[2])..high[2].ceil() as i32 {
                let Some(fluid) = same(state([x, y, z]), kind) else {
                    continue;
                };
                let covered = same(state([x, y + 1, z]), kind).is_some();
                let height = if covered { 1.0 } else { fluid.own_height() };
                let surface = f64::from(y) + f64::from(height);
                if surface < bounds.min[1] {
                    continue;
                }
                depth = depth.max(surface - bounds.min[1]);
                let mut stream = flow([x, y, z], fluid, state);
                if depth < SHALLOW {
                    stream = stream.map(|part| part * depth);
                }
                for (total, part) in sum.iter_mut().zip(stream) {
                    *total += part;
                }
                cells += 1;
            }
        }
    }
    if cells > 0 {
        sum.map(|part| part / f64::from(cells))
    } else {
        sum
    }
}
