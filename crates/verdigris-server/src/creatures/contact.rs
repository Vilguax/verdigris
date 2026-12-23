use verdigris_protocol::collision::{
    Aabb, BlockContact, FluidKind, block_contact, collision_boxes,
};
use verdigris_protocol::damage::{CACTUS, CAMPFIRE, HOT_FLOOR, IN_FIRE, LAVA, SWEET_BERRY_BUSH};
use verdigris_protocol::{AIR_STATE, property_of, state_to_block, with_property};

use super::creature::{Creature, Leg, Note};
use super::health::Hit;
use super::scene::Scene;
use super::terrain::{EPSILON, Terrain, Touch, axis_order, cells, traits};
use crate::current::rise;
use crate::item_physics::{cell, fluid_height};
use crate::simulation::BREAK_EVENT;
use crate::surroundings::is_hot_floor;
use crate::vitals::{CONTACT_FIRE_TICKS, HOT_FLOOR_DAMAGE, LAVA_DAMAGE, LAVA_FIRE_TICKS};

const SHRINK: f64 = 1.0e-5_f32 as f64;
const MOST_STEPS: usize = 16;
const FLOOR_DEPTH: f32 = 0.2;
const SOFT_WALK: f64 = 0.1;
const WALKED_ODDS: i32 = 100;
const EGG_PITCH: f32 = 0.9;
const EGG_PITCH_SPREAD: f32 = 0.2;
const WEB_GRIP: [f64; 3] = [0.25, 0.05_f32 as f64, 0.25];
const BERRY_GRIP: [f64; 3] = [0.8_f32 as f64, 0.75, 0.8_f32 as f64];
const SNOW_GRIP: [f64; 3] = [0.9_f32 as f64, 1.5, 0.9_f32 as f64];
const PRICKLY_MOVE: f64 = 0.003_f32 as f64;
const DRAG: f64 = 0.98_f32 as f64;
const HONEY_TOP: f64 = 0.9375;
const HONEY_SIDE: f64 = 0.4375;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Element {
    Fire(i32),
    Lava,
    Water,
}

#[derive(Default)]
struct Pending {
    step: usize,
    current: Vec<Element>,
    settled: Vec<Element>,
}

impl Pending {
    fn add(&mut self, step: usize, element: Element) {
        if step != self.step {
            self.flush();
            self.step = step;
        }
        if !self.current.contains(&element) {
            self.current.push(element);
        }
    }

    fn flush(&mut self) {
        self.current.sort();
        self.settled.append(&mut self.current);
    }
}

fn is_active(state: i32) -> bool {
    let found = traits(state);
    found.touch != Touch::Nothing || found.fluid.is_some()
}

pub(crate) fn touch_blocks<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>) {
    if creature.on_ground {
        step_on(creature, scene);
    }
    let burned = creature.burning > 0;
    let mut trail = std::mem::take(&mut creature.trail);
    if trail.is_empty() {
        trail.push(Leg {
            from: creature.pos,
            to: creature.pos,
            wanted: None,
        });
    }
    let bounds = creature.bounds();
    let swept = trail.iter().fold(bounds, |swept, leg| {
        let back = std::array::from_fn(|axis| leg.from[axis] - creature.pos[axis]);
        let there = bounds.offset(back);
        Aabb {
            min: std::array::from_fn(|axis| swept.min[axis].min(there.min[axis])),
            max: std::array::from_fn(|axis| swept.max[axis].max(there.max[axis])),
        }
    });
    if cells(&swept).any(|at| is_active(scene.state(at))) {
        cross(creature, scene, &trail);
        if burned && creature.burning <= 0 {
            scene.notes.push(Note::Sound {
                name: "minecraft:entity.generic.extinguish_fire",
                volume: 0.7,
                pitch: creature.dice.pitch(1.6, 0.4),
            });
        }
    }
    trail.clear();
    creature.trail = trail;
}

fn step_on<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>) {
    let under = creature.beneath(FLOOR_DEPTH, scene.terrain);
    let floor = scene.state(under);
    crush_egg(scene, under, WALKED_ODDS);
    if is_hot_floor(floor) {
        let hit = Hit::of(HOT_FLOOR, HOT_FLOOR_DAMAGE);
        scene.hurt(creature, &hit);
    } else if block_contact(floor) == BlockContact::Slime {
        let speed = creature.velocity[1].abs();
        if speed < SOFT_WALK {
            let factor = 0.4 + speed * 0.2;
            creature.velocity[0] *= factor;
            creature.velocity[2] *= factor;
        }
    }
}

pub(crate) fn is_egg(state: i32) -> bool {
    state != 0 && state_to_block(state).name == "minecraft:turtle_egg"
}

impl<T: Terrain> Scene<'_, T> {
    pub(crate) fn crack_egg(&mut self, at: [i32; 3]) {
        let pitch = EGG_PITCH + self.dice.float() * EGG_PITCH_SPREAD;
        self.notes.push(Note::EggCrack { at, pitch });
    }
}

pub(crate) fn crush_egg<T: Terrain>(scene: &mut Scene<'_, T>, at: [i32; 3], odds: i32) {
    let state = scene.state(at);
    if !is_egg(state) || scene.dice.bounded(odds) != 0 {
        return;
    }
    scene.crack_egg(at);
    scene.notes.push(Note::Event {
        kind: BREAK_EVENT,
        at,
        data: state,
    });
    let left = property_of(state, "eggs").and_then(|eggs| match eggs {
        "2" => Some("1"),
        "3" => Some("2"),
        "4" => Some("3"),
        _ => None,
    });
    let left = left.and_then(|eggs| with_property(state, "eggs", eggs));
    scene
        .terrain
        .place(at, left.unwrap_or(i32::from(AIR_STATE)));
}

fn cross<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>, trail: &[Leg]) {
    let mut pending = Pending::default();
    let mut left = MOST_STEPS;
    scene.scratch.seen.clear();
    for leg in trail {
        let moved: [f64; 3] = std::array::from_fn(|axis| leg.to[axis] - leg.from[axis]);
        let pieces = leg.wanted.filter(|_| moved != [0.0; 3]).map(axis_order);
        let mut from = leg.from;
        match pieces {
            Some(order) => {
                for axis in order.into_iter().filter(|&axis| moved[axis] != 0.0) {
                    let mut to = from;
                    to[axis] += moved[axis];
                    let used = sweep(creature, scene, &mut pending, (from, to), left);
                    left = left.saturating_sub(used);
                    from = to;
                }
            }
            None => {
                let used = sweep(creature, scene, &mut pending, (from, leg.to), left);
                left = left.saturating_sub(used);
            }
        }
        if left == 0 {
            sweep(creature, scene, &mut pending, (leg.to, leg.to), 1);
        }
    }
    pending.flush();
    for element in pending.settled {
        if !creature.is_alive() {
            return;
        }
        apply(creature, element, scene);
    }
}

fn apply<T: Terrain>(creature: &mut Creature, element: Element, scene: &mut Scene<'_, T>) {
    match element {
        Element::Fire(strength) => {
            creature.burning = creature.burning.max(CONTACT_FIRE_TICKS);
            scene.hurt(creature, &Hit::of(IN_FIRE, strength as f32));
        }
        Element::Lava => {
            creature.burning = creature.burning.max(LAVA_FIRE_TICKS);
            if scene.hurt(creature, &Hit::of(LAVA, LAVA_DAMAGE)) {
                scene.notes.push(Note::Sound {
                    name: "minecraft:entity.generic.burn",
                    volume: 0.4,
                    pitch: 2.0 + creature.dice.float() * 0.4,
                });
            }
        }
        Element::Water => creature.burning = 0,
    }
}

fn length_squared(v: [f64; 3]) -> f64 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}

fn furthest_corner(moved: [f64; 3]) -> [f64; 3] {
    let [x, y, z] = moved.map(f64::abs);
    let [sx, sy, sz] = moved.map(|side| if side >= 0.0 { 1.0 } else { -1.0 });
    if x <= y && x <= z {
        [-sx, -sz, sy]
    } else if y <= z {
        [sz, -sy, -sx]
    } else {
        [-sy, sx, -sz]
    }
}

fn directed(low: f64, high: f64, moved: f64) -> impl Iterator<Item = i32> + Clone {
    let (low, high) = (cell(low.min(high)), cell(low.max(high)));
    let count = high - low;
    (0..=count).map(move |step| {
        if moved >= 0.0 {
            low + step
        } else {
            high - step
        }
    })
}

fn block_cells(area: &Aabb, moved: [f64; 3]) -> Vec<[i32; 3]> {
    let side = |axis: usize| directed(area.min[axis], area.max[axis], moved[axis]);
    let mut found = Vec::new();
    for y in side(1) {
        if moved[0].abs() < moved[2].abs() {
            for z in side(2) {
                found.extend(side(0).map(|x| [x, y, z]));
            }
        } else {
            for x in side(0) {
                found.extend(side(2).map(|z| [x, y, z]));
            }
        }
    }
    found
}

fn still_cells(area: &Aabb) -> Vec<[i32; 3]> {
    let side = |axis: usize| cell(area.min[axis])..=cell(area.max[axis]);
    let mut found = Vec::new();
    for z in side(2) {
        for y in side(1) {
            found.extend(side(0).map(|x| [x, y, z]));
        }
    }
    found
}

fn sweep<T: Terrain>(
    creature: &mut Creature,
    scene: &mut Scene<'_, T>,
    pending: &mut Pending,
    (from, to): ([f64; 3], [f64; 3]),
    left: usize,
) -> usize {
    let moved: [f64; 3] = std::array::from_fn(|axis| to[axis] - from[axis]);
    let place = |pos: [f64; 3]| {
        let by = std::array::from_fn(|axis| pos[axis] - creature.pos[axis]);
        creature.bounds().offset(by).inflate([-SHRINK; 3])
    };
    let (start, end) = (place(from), place(to));
    let path = place(from).inflate([SHRINK; 3]).expand_towards(moved);
    let base = pending.step;
    if length_squared(moved) < SHRINK * SHRINK {
        for at in still_cells(&end) {
            enter(creature, scene, pending, (at, base + 1), &path);
        }
        return 1;
    }
    for at in block_cells(&start, moved) {
        enter(creature, scene, pending, (at, base + 1), &path);
    }
    let corner = furthest_corner(moved);
    let size: [f64; 3] = std::array::from_fn(|axis| end.max[axis] - end.min[axis]);
    let tip: [f64; 3] = std::array::from_fn(|axis| {
        (end.min[axis] + end.max[axis]) * 0.5 + size[axis] * 0.5 * corner[axis]
    });
    let tail: [f64; 3] = std::array::from_fn(|axis| tip[axis] - moved[axis]);
    let mut at = tail.map(cell);
    let mut next: [f64; 3] = std::array::from_fn(|axis| {
        let inside = tail[axis] - f64::from(at[axis]);
        if moved[axis] > 0.0 {
            (1.0 - inside) / moved[axis]
        } else if moved[axis] < 0.0 {
            inside / -moved[axis]
        } else {
            f64::MAX
        }
    });
    let mut steps = 0;
    while next.iter().any(|&time| time <= 1.0) {
        let axis = if next[0] < next[1] {
            if next[0] < next[2] { 0 } else { 2 }
        } else if next[1] < next[2] {
            1
        } else {
            2
        };
        steps += 1;
        if steps > left {
            return left;
        }
        let time = next[axis];
        at[axis] += if moved[axis] > 0.0 { 1 } else { -1 };
        next[axis] += 1.0 / moved[axis].abs();
        let near: [f64; 3] = std::array::from_fn(|axis| {
            let low = f64::from(at[axis]);
            (tail[axis] + moved[axis] * time).clamp(low + SHRINK, low + 1.0 - SHRINK)
        });
        let far: [f64; 3] = std::array::from_fn(|axis| near[axis] - size[axis] * corner[axis]);
        let area = Aabb {
            min: std::array::from_fn(|axis| near[axis].min(far[axis])),
            max: std::array::from_fn(|axis| near[axis].max(far[axis])),
        };
        for at in block_cells(&area, moved) {
            enter(creature, scene, pending, (at, base + 1 + steps), &path);
        }
    }
    for at in block_cells(&end, moved) {
        enter(creature, scene, pending, (at, base + 2 + steps), &path);
    }
    steps + 1
}

fn enter<T: Terrain>(
    creature: &mut Creature,
    scene: &mut Scene<'_, T>,
    pending: &mut Pending,
    (at, step): ([i32; 3], usize),
    path: &Aabb,
) {
    if !creature.is_alive() || scene.scratch.seen.contains(&at) {
        return;
    }
    scene.scratch.seen.push(at);
    let state = scene.state(at);
    let found = traits(state);
    let mut prick = |creature: &mut Creature, kind: i32, amount: f32| {
        scene.hurt(creature, &Hit::of(kind, amount));
    };
    match found.touch {
        Touch::Nothing => {}
        Touch::Web => {
            creature.fall = 0.0;
            creature.stuck = Some(WEB_GRIP);
        }
        Touch::Berries { grown } => {
            creature.fall = 0.0;
            creature.stuck = Some(BERRY_GRIP);
            let moved =
                |axis: usize| (creature.pos[axis] - creature.earlier[axis]).abs() >= PRICKLY_MOVE;
            if grown && (moved(0) || moved(2)) {
                prick(creature, SWEET_BERRY_BUSH, 1.0);
            }
        }
        Touch::PowderSnow => {
            if creature.feet() == at {
                creature.stuck = Some(SNOW_GRIP);
            }
        }
        Touch::Cactus => prick(creature, CACTUS, 1.0),
        Touch::Embers(heat) => prick(creature, CAMPFIRE, heat),
        Touch::Flames(heat) => pending.add(step, Element::Fire(heat as i32)),
        Touch::Bubbles { sinking } => {
            let above = scene.state([at[0], at[1] + 1, at[2]]);
            let open = collision_boxes(above).is_empty() && traits(above).fluid.is_none();
            rise(&mut creature.velocity[1], sinking, open);
        }
        Touch::Honey => slide_on_honey(creature, scene, at),
    }
    if let Some(kind) = found.fluid {
        let read = |at: [i32; 3]| scene.terrain.state(at);
        let height = fluid_height(at, kind, &read).unwrap_or(0.0);
        let low = at.map(f64::from);
        let filled = Aabb {
            min: low,
            max: [low[0] + 1.0, low[1] + height, low[2] + 1.0],
        };
        if filled.intersects(&path.inflate([-EPSILON; 3])) {
            let element = match kind {
                FluidKind::Water => Element::Water,
                FluidKind::Lava => Element::Lava,
            };
            pending.add(step, element);
        }
    }
}

fn slide_on_honey<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>, at: [i32; 3]) {
    let reach = HONEY_SIDE + f64::from(creature.build().width / 2.0);
    let beside =
        |axis: usize| (f64::from(at[axis]) + 0.5 - creature.pos[axis]).abs() + EPSILON > reach;
    let fall = creature.velocity[1] / DRAG + 0.08;
    if creature.on_ground
        || creature.pos[1] > f64::from(at[1]) + HONEY_TOP - EPSILON
        || fall >= -0.08
        || !(beside(0) || beside(2))
    {
        return;
    }
    if fall < -0.13 {
        let ratio = -0.05 / fall;
        creature.velocity[0] *= ratio;
        creature.velocity[2] *= ratio;
    }
    creature.velocity[1] = (-0.05 - 0.08) * DRAG;
    creature.fall = 0.0;
    scene.dice.bounded(5);
    scene.dice.bounded(5);
}
