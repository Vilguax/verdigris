use std::collections::VecDeque;

use verdigris_protocol::collision::{Aabb, FluidKind, collision_boxes};
use verdigris_protocol::{ItemStack, MIN_Y};

use super::aim::{thrown, turned};
use crate::creatures::{Random, Touch, traits};
use crate::current::push;
use crate::enchants::{Enchant, Enchants};
use crate::item_physics::{Body, Build, cell, fluid_depth, slide_on_honey};
use crate::knockback::normalized;
use crate::passage::{Element, MOST_STEPS, Pending, SHRINK, is_drenched, walk};
use crate::presence::distance_squared;
use crate::ray::{touched, wall};
use crate::target::{Prey, Target};
use crate::vitals::{CONTACT_FIRE_TICKS, LAVA_FIRE_TICKS};

const SIZE: f64 = 0.5;
const GRAVITY: f64 = 0.05;
const AIR_DRAG: f32 = 0.99;
const WATER_DRAG: f32 = 0.6;
const LIFETIME: i32 = 1200;
pub(crate) const QUIVER: i32 = 7;
pub(crate) const SCORCH_TICKS: i32 = 100;
const RECESS: f64 = 0.05_f32 as f64;
const HOLD: f64 = 0.06;
const LOOSE: f32 = 0.2;
const FLAME_TICKS: i32 = 2000;
const REACH: f64 = 1.0;
const MOST_MARGIN: f32 = 0.3;
const YOUTH: i32 = 2;
const MARGIN_TICKS: f32 = 20.0;
const FULL_STEP: f64 = 0.99999;
const REBOUND: f64 = -0.1;
const HALF_TURN: f32 = 170.0;
const TURN_SPREAD: f32 = 20.0;
const STILL: f64 = 1.0e-7;
const VOID_DEPTH: f64 = 64.0;
const SPLASH_SPREAD: f32 = 0.4;
const SPLASH_DRAWS: usize = 55;
const RAGE: f64 = 0.11;
const RAGE_SPREAD: f64 = 0.57425;
pub(super) const ARROW_HIT: &str = "minecraft:entity.arrow.hit";
pub(super) const BOLT_HIT: &str = "minecraft:item.crossbow.hit";
pub(crate) const BASE_DAMAGE: f64 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pickup {
    Never,
    Anyone,
    Creative,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Sound {
    pub(crate) name: &'static str,
    pub(crate) volume: f32,
    pub(crate) pitch: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Strike {
    pub(crate) prey: Prey,
    pub(crate) at: [f64; 3],
    pub(crate) amount: f32,
    pub(crate) course: [f64; 3],
    pub(crate) burning: bool,
    pub(crate) piercing: bool,
    pub(crate) punch: f64,
}

impl Strike {
    pub(crate) fn shove(&self, resistance: f64) -> Option<[f64; 3]> {
        let force = self.punch * (1.0 - resistance).max(0.0);
        let [x, _, z] = self.course;
        let [x, _, z] = normalized([x, 0.0, z]).map(|side| side * force);
        (x * x + z * z > 0.0).then_some([x, 0.1, z])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ruling {
    Accepted,
    Refused,
    Ignored,
    Awaited,
}

pub(crate) trait Field {
    fn state(&self, at: [i32; 3]) -> i32;
    fn around(&self, area: &Aabb) -> Vec<Target>;
    fn shooter(&self, prey: Prey) -> Option<Aabb>;
    fn strike(&mut self, strike: &Strike) -> Ruling;
    fn play(&mut self, at: [f64; 3], sound: Sound);
    fn drop(&mut self, at: [f64; 3], stack: ItemStack);
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Goal {
    at: [f64; 3],
    wall: Option<[i32; 3]>,
}

#[derive(Debug, Clone, PartialEq)]
struct Chase {
    goal: Goal,
    queue: VecDeque<Prey>,
    over: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Arrow {
    pub(crate) body: Body,
    pub(crate) look: [f32; 2],
    pub(crate) dice: Random,
    pub(crate) shooter: Option<Prey>,
    pub(crate) freed: bool,
    pub(crate) ammo: ItemStack,
    pub(crate) arms: Enchants,
    pub(crate) pickup: Pickup,
    pub(crate) damage: f64,
    pub(crate) critical: bool,
    pub(crate) pierce: i32,
    pub(crate) burning: i32,
    pub(crate) age: i32,
    pub(crate) wet: bool,
    pub(crate) planted: bool,
    pub(crate) wall: Option<i32>,
    pub(crate) shake: i32,
    pub(crate) life: i32,
    pub(crate) gone: bool,
    pub(crate) jolted: bool,
    pub(crate) bolt: bool,
    pierced: Vec<Prey>,
    halt: Option<(Strike, Chase)>,
}

fn collides(state: i32, at: [i32; 3], [x, y, z]: [f64; 3]) -> bool {
    let corner = at.map(f64::from);
    let holds = |part: &Aabb| {
        let part = part.offset(corner);
        let within = |axis: usize, side| (part.min[axis]..part.max[axis]).contains(&side);
        within(0, x) && within(1, y) && within(2, z)
    };
    collision_boxes(state).iter().any(holds)
}

fn is_held(around: &Aabb, field: &impl Field) -> bool {
    let [low, high] = [around.min, around.max].map(|corner| corner.map(cell));
    let holds = |at: [i32; 3]| {
        let corner = at.map(f64::from);
        let mut parts = collision_boxes(field.state(at)).iter();
        parts.any(|part| part.offset(corner).intersects(around))
    };
    (low[0]..=high[0])
        .any(|x| (low[1] - 1..=high[1]).any(|y| (low[2]..=high[2]).any(|z| holds([x, y, z]))))
}

fn aim_at(field: &impl Field, from: [f64; 3], to: [f64; 3]) -> Goal {
    let hit = wall(from, to, |at| field.state(at));
    Goal {
        at: hit.map_or(to, |hit| hit.point),
        wall: hit.map(|hit| hit.at),
    }
}

impl Arrow {
    pub(crate) fn new(pos: [f64; 3], velocity: [f64; 3], ammo: ItemStack, dice: Random) -> Self {
        Arrow {
            body: Body::shaped(pos, velocity, Build::small(SIZE, GRAVITY)),
            look: [0.0; 2],
            dice,
            shooter: None,
            freed: false,
            ammo,
            arms: Enchants::default(),
            pickup: Pickup::Never,
            damage: BASE_DAMAGE,
            critical: false,
            pierce: 0,
            burning: 0,
            age: 0,
            wet: false,
            planted: false,
            wall: None,
            shake: 0,
            life: 0,
            gone: false,
            jolted: false,
            bolt: false,
            pierced: Vec::new(),
            halt: None,
        }
    }

    pub(crate) fn armed(mut self, arms: Enchants) -> Self {
        self.pierce = arms.level(Enchant::Piercing);
        if arms.level(Enchant::Flame) > 0 {
            self.burning = FLAME_TICKS;
        }
        self.arms = arms;
        self
    }

    pub(crate) fn throw(&mut self, toward: [f64; 3], power: f32, spread: f32) {
        self.body.velocity = thrown(toward, power, spread, &mut self.dice);
        self.look = super::aim::angles(self.body.velocity);
    }

    pub(crate) fn rage(&mut self, difficulty: i32) {
        let mood =
            RAGE * f64::from(difficulty) + RAGE_SPREAD * (self.dice.double() - self.dice.double());
        self.damage = BASE_DAMAGE + mood;
    }

    pub(crate) fn awaited(&self) -> Option<Prey> {
        self.halt.as_ref().map(|(strike, _)| strike.prey)
    }

    pub(crate) fn resume(&mut self, ruling: Ruling, field: &mut impl Field) {
        if let Some((_, mut chase)) = self.halt.take() {
            self.conclude(ruling, &mut chase, field);
            self.pursue(chase, field);
        }
    }

    pub(crate) fn tick(&mut self, field: &mut impl Field) {
        self.age = self.age.saturating_add(1);
        let course = self.body.velocity;
        let at = self.body.pos.map(cell);
        let here = field.state(at);
        if collides(here, at, self.body.pos) {
            self.body.velocity = [0.0; 3];
            self.planted = true;
        }
        self.shake = (self.shake - 1).max(0);
        if self.wet {
            self.burning = 0;
        }
        if self.planted {
            self.rest(here, field);
            return;
        }
        if self.wet {
            self.slow(WATER_DRAG);
        }
        self.look = turned(self.look, course);
        self.leave_shooter(field);
        let from = self.body.pos;
        let to = std::array::from_fn(|axis| from[axis] + course[axis]);
        let chase = Chase {
            goal: aim_at(field, from, to),
            queue: VecDeque::new(),
            over: false,
        };
        self.pursue(chase, field);
    }

    fn slow(&mut self, drag: f32) {
        self.body.velocity = self.body.velocity.map(|speed| speed * f64::from(drag));
    }

    fn reach(&self) -> Aabb {
        let ahead = self.body.bounds().expand_towards(self.body.velocity);
        ahead.inflate([REACH; 3])
    }

    fn leave_shooter(&mut self, field: &impl Field) {
        if !self.freed {
            let shooter = self.shooter.and_then(|shooter| field.shooter(shooter));
            self.freed = shooter.is_none_or(|bounds| !self.reach().intersects(&bounds));
        }
    }

    fn pursue(&mut self, mut chase: Chase, field: &mut impl Field) {
        while !self.gone {
            if let Some(prey) = chase.queue.pop_front() {
                let Some(strike) = self.strike(prey) else {
                    break;
                };
                match field.strike(&strike) {
                    Ruling::Awaited => {
                        self.halt = Some((strike, chase));
                        return;
                    }
                    ruling => self.conclude(ruling, &mut chase, field),
                }
                continue;
            }
            if chase.over {
                break;
            }
            let found = self.quarries(chase.goal.at, field);
            let next = found.first().map_or(chase.goal.at, |(at, _)| *at);
            let from = std::mem::replace(&mut self.body.pos, next);
            self.traverse(from, field);
            chase.over = found.is_empty() || self.pierce <= 0;
            chase.queue = found.into_iter().map(|(_, prey)| prey).collect();
            if chase.queue.is_empty()
                && let Some(wall) = chase.goal.wall
            {
                self.plant(field.state(wall), field);
            }
        }
        self.settle(field);
    }

    fn quarries(&self, stop: [f64; 3], field: &impl Field) -> Vec<([f64; 3], Prey)> {
        let from = self.body.pos;
        let margin = ((self.age - YOUTH) as f32 / MARGIN_TICKS).clamp(0.0, MOST_MARGIN);
        let mut found = Vec::new();
        for target in field.around(&self.reach()) {
            let own = !self.freed && self.shooter == Some(target.prey);
            if own || !target.alive || target.spectator || self.pierced.contains(&target.prey) {
                continue;
            }
            let bounds = target.bounds();
            let near = || {
                let wide = bounds.inflate([f64::from(margin); 3]);
                let brushed = touched(&wide, from, stop).filter(|_| margin > 0.0)?;
                let middle =
                    std::array::from_fn(|axis| (bounds.min[axis] + bounds.max[axis]) * 0.5);
                let inward = aim_at(field, brushed, middle).at;
                touched(&bounds, brushed, inward).map(|_| brushed)
            };
            if let Some(at) = touched(&bounds, from, stop).or_else(near) {
                found.push((distance_squared(from, target.feet), at, target.prey));
            }
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        found.into_iter().map(|(_, at, prey)| (at, prey)).collect()
    }

    fn strike(&mut self, prey: Prey) -> Option<Strike> {
        let course = self.body.velocity;
        let [x, y, z] = course;
        let speed = (x * x + y * y + z * z).sqrt() as f32;
        let base = f64::from(self.arms.arrow_damage(self.damage as f32));
        let force = (f64::from(speed) * base).clamp(0.0, f64::from(i32::MAX));
        let mut amount = force.ceil() as i32;
        if self.pierce > 0 {
            if self.pierced.len() as i32 > self.pierce {
                self.gone = true;
                return None;
            }
            self.pierced.push(prey);
        }
        if self.critical {
            let extra = self.dice.bounded(amount / 2 + 2);
            amount = amount.saturating_add(extra);
        }
        Some(Strike {
            prey,
            at: self.body.pos,
            amount: amount as f32,
            course,
            burning: self.burning > 0,
            piercing: self.pierce > 0,
            punch: self.arms.punch(),
        })
    }

    fn conclude(&mut self, ruling: Ruling, chase: &mut Chase, field: &mut impl Field) {
        match ruling {
            Ruling::Accepted => {
                self.thud(field);
                self.gone = self.pierce <= 0;
            }
            Ruling::Refused => {
                self.look[0] += HALF_TURN + self.dice.float() * TURN_SPREAD;
                self.body.velocity = self.body.velocity.map(|speed| speed * REBOUND);
                self.jolted = true;
                chase.queue.clear();
                chase.over = true;
                if distance_squared(self.body.velocity, [0.0; 3]) < STILL {
                    if self.pickup == Pickup::Anyone {
                        let [x, y, z] = self.body.pos;
                        field.drop([x, y + 0.1, z], self.ammo.clone());
                    }
                    self.gone = true;
                }
            }
            Ruling::Ignored | Ruling::Awaited => {}
        }
    }

    fn thud(&mut self, field: &mut impl Field) {
        let sound = Sound {
            name: if self.bolt { BOLT_HIT } else { ARROW_HIT },
            volume: 1.0,
            pitch: 1.2 / (self.dice.float() * 0.2 + 0.9),
        };
        field.play(self.body.pos, sound);
    }

    fn plant(&mut self, wall: i32, field: &mut impl Field) {
        self.wall = Some(wall);
        for (side, speed) in self.body.pos.iter_mut().zip(self.body.velocity) {
            if speed != 0.0 {
                *side -= speed.signum() * RECESS;
            }
        }
        self.body.velocity = [0.0; 3];
        self.thud(field);
        self.bolt = false;
        self.planted = true;
        self.shake = QUIVER;
        self.critical = false;
        self.pierce = 0;
        self.pierced.clear();
    }

    fn rest(&mut self, here: i32, field: &mut impl Field) {
        let pos = self.body.pos;
        let around = Aabb { min: pos, max: pos }.inflate([HOLD; 3]);
        if Some(here) != self.wall && !is_held(&around, field) {
            self.planted = false;
            self.life = 0;
            self.jolted = true;
            for speed in &mut self.body.velocity {
                *speed *= f64::from(self.dice.float() * LOOSE);
            }
        } else {
            self.life += 1;
            self.gone = self.life >= LIFETIME;
        }
        self.traverse(pos, field);
    }

    fn settle(&mut self, field: &mut impl Field) {
        if !self.wet {
            self.slow(AIR_DRAG);
        }
        if !self.planted {
            let fall = [0.0, -GRAVITY, 0.0];
            for (speed, pull) in self.body.velocity.iter_mut().zip(fall) {
                *speed += pull;
            }
        }
        self.soak(field);
        self.burning = (self.burning - 1).max(0);
        self.gone |= self.body.pos[1] < f64::from(MIN_Y) - VOID_DEPTH;
    }

    fn soak(&mut self, field: &mut impl Field) {
        let bounds = self.body.bounds();
        let state = |at: [i32; 3]| field.state(at);
        let wet = fluid_depth(&bounds, FluidKind::Water, &state) > 0.0;
        push(&bounds, &mut self.body.velocity, &state);
        if wet && !self.wet && self.age > 1 {
            let [x, y, z] = self.body.velocity;
            let force = (x * x * 0.2 + y * y + z * z * 0.2).sqrt() as f32;
            let sound = Sound {
                name: "minecraft:entity.generic.splash",
                volume: (force * 0.2).min(1.0),
                pitch: self.dice.pitch(1.0, SPLASH_SPREAD),
            };
            for _ in 0..SPLASH_DRAWS {
                self.dice.double();
            }
            field.play(self.body.pos, sound);
        }
        self.wet = wet;
    }

    fn traverse(&mut self, from: [f64; 3], field: &mut impl Field) {
        let burned = self.burning > 0;
        let here = self.body.pos;
        let moved: [f64; 3] = std::array::from_fn(|axis| here[axis] - from[axis]);
        let end = self.body.bounds().inflate([-SHRINK; 3]);
        let start = self.body.bounds().offset(moved.map(|side| -side));
        let path = start.expand_towards(moved);
        let start = start.inflate([-SHRINK; 3]);
        let swift = distance_squared(moved, [0.0; 3]) > FULL_STEP * FULL_STEP;
        let mut pending = Pending::default();
        let mut seen = Vec::new();
        let mut enter = |arrow: &mut Arrow, at: [i32; 3], step: usize| {
            if seen.contains(&at) {
                return;
            }
            seen.push(at);
            let state = |at: [i32; 3]| field.state(at);
            let found = traits(state(at));
            match found.touch {
                Touch::Flames(_) => pending.add(step, Element::Fire(0)),
                Touch::Bubbles { sinking } if !arrow.planted => {
                    let corner = at.map(f64::from);
                    let whole = Aabb {
                        min: corner,
                        max: corner.map(|side| side + 1.0),
                    };
                    if swift || end.intersects(&whole) {
                        let above = state([at[0], at[1] + 1, at[2]]);
                        let open =
                            collision_boxes(above).is_empty() && traits(above).fluid.is_none();
                        arrow.body.velocity[1] += lift(sinking, open);
                    }
                }
                Touch::Honey => slide_on_honey(&mut arrow.body, at),
                _ => {}
            }
            if let Some(kind) = found.fluid
                && is_drenched(at, kind, &path, &state)
            {
                pending.add(step, kind.into());
            }
        };
        let steps = walk((&start, &end), moved, MOST_STEPS, |at, step| {
            enter(self, at, step);
        });
        if steps >= MOST_STEPS {
            walk((&end, &end), [0.0; 3], 1, |at, step| {
                enter(self, at, MOST_STEPS + 2 + step);
            });
        }
        for element in pending.settled() {
            self.burning = match element {
                Element::Fire(_) => self.burning.max(CONTACT_FIRE_TICKS),
                Element::Lava => self.burning.max(LAVA_FIRE_TICKS),
                Element::Water => 0,
                Element::Frost | Element::Melt(_) => self.burning,
            };
        }
        if burned && self.burning <= 0 {
            let sound = Sound {
                name: "minecraft:entity.generic.extinguish_fire",
                volume: 0.7,
                pitch: self.dice.pitch(1.6, 0.4),
            };
            field.play(here, sound);
        }
    }
}

fn lift(sinking: bool, open: bool) -> f64 {
    match (sinking, open) {
        (true, _) => -0.03,
        (false, true) => 0.1,
        (false, false) => 0.06,
    }
}
