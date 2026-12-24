use verdigris_protocol::collision::{Aabb, BlockContact, block_contact, collision_boxes};
use verdigris_protocol::damage::{CACTUS, CAMPFIRE, HOT_FLOOR, IN_FIRE, LAVA, SWEET_BERRY_BUSH};
use verdigris_protocol::{AIR_STATE, property_of, state_to_block, with_property};

use super::creature::{Creature, Leg, Note};
use super::health::Hit;
use super::scene::Scene;
use super::terrain::{EPSILON, Terrain, Touch, axis_order, cells, traits};
use crate::current::rise;
use crate::passage::{Element, MOST_STEPS, Pending, SHRINK, is_drenched, walk};
use crate::rules::Rule;
use crate::simulation::BREAK_EVENT;
use crate::surroundings::is_hot_floor;
use crate::vitals::{CONTACT_FIRE_TICKS, HOT_FLOOR_DAMAGE, LAVA_DAMAGE, LAVA_FIRE_TICKS};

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

fn is_active(state: i32) -> bool {
    let found = traits(state);
    found.touch != Touch::Nothing || found.fluid.is_some()
}

pub(crate) fn touch_blocks<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>) {
    if creature.on_ground {
        step_on(creature, scene);
    }
    let (burned, frozen) = (creature.burning > 0, creature.frost > 0);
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
        if (burned && creature.burning <= 0) || (frozen && creature.frost <= 0) {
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
    let allowed = scene.moment.rules.allows(Rule::MobGriefing);
    if !is_egg(state) || !allowed || scene.dice.bounded(odds) != 0 {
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
    for element in pending.settled() {
        if !creature.is_alive() {
            return;
        }
        apply(creature, element, scene);
    }
}

fn apply<T: Terrain>(creature: &mut Creature, element: Element, scene: &mut Scene<'_, T>) {
    match element {
        Element::Frost => creature.frosted(),
        Element::Fire(strength) => {
            creature.frost = 0;
            creature.burning = creature.burning.max(CONTACT_FIRE_TICKS);
            scene.hurt(creature, &Hit::of(IN_FIRE, strength as f32));
        }
        Element::Lava => {
            creature.frost = 0;
            creature.burning = creature.burning.max(LAVA_FIRE_TICKS);
            if scene.hurt(creature, &Hit::of(LAVA, LAVA_DAMAGE)) {
                scene.notes.push(Note::Sound {
                    name: "minecraft:entity.generic.burn",
                    volume: 0.4,
                    pitch: 2.0 + creature.dice.float() * 0.4,
                });
            }
        }
        Element::Melt(at)
            if creature.burning > 0 && scene.moment.rules.allows(Rule::MobGriefing) =>
        {
            scene.notes.push(Note::Event {
                kind: BREAK_EVENT,
                at,
                data: scene.state(at),
            });
            scene.terrain.place(at, i32::from(AIR_STATE));
        }
        Element::Melt(_) => {}
        Element::Water => creature.burning = 0,
    }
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
    let base = pending.step();
    walk((&start, &end), moved, left, |at, step| {
        enter(creature, scene, pending, (at, base + step), &path);
    })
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
        Touch::Web if creature.species.habits.arachnid => {}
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
            creature.powdered = true;
            for element in [Element::Frost, Element::Melt(at), Element::Water] {
                pending.add(step, element);
            }
            if creature.feet() == at {
                creature.fall = 0.0;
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
        if is_drenched(at, kind, path, &read) {
            pending.add(step, kind.into());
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
