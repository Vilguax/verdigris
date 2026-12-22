use std::collections::BTreeMap;

use verdigris_protocol::collision::{Aabb, FluidKind, block_friction};
use verdigris_protocol::{MIN_Y, is_air, state_to_block};

use crate::item_physics::{
    Body, Build, DRAG, below, cell, fluid_depth, fluid_height, overlaps_block, push_out, travel,
};

pub const ORB_SIZE: f64 = 0.5;
const GRAVITY: f64 = 0.03;
pub const EYE_HEIGHT: f32 = 0.425;
const WATER_DRAG: f32 = 0.99;
const WATER_LIFT: f32 = 5.0e-4;
const WATER_CEILING: f32 = 0.06;
const LAVA_SPREAD: f64 = 0.2;
const LAVA_LIFT: f64 = 0.2;
const REBOUND: f64 = 0.4;
const FRICTION_DEPTH: f32 = 0.999_999;
const PULL_RANGE: f64 = 8.0;
const PULL: f64 = 0.1;
const HEALTH: i32 = 5;
const LAVA_DAMAGE: i32 = 4;
const FIRE_TICKS: i32 = 160;
const LAVA_FIRE_TICKS: i32 = 300;
const BURN_PERIOD: i32 = 20;
const VOID_DEPTH: f64 = 64.0;
const TOUCH_MARGIN: f64 = 1.0e-5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Magnet {
    pub id: i32,
    pub feet: [f64; 3],
    pub eye_height: f32,
    pub alive: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    Drifting,
    Shoved,
    Gone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Drift {
    pub body: Body,
    followed: Option<i32>,
    health: i32,
    burning: i32,
}

fn squared(v: [f64; 3]) -> f64 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}

fn between(from: [f64; 3], to: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|axis| to[axis] - from[axis])
}

fn along(axis: usize, length: f64) -> [f64; 3] {
    std::array::from_fn(|index| if index == axis { length } else { 0.0 })
}

fn flames(state: i32) -> i32 {
    match state_to_block(state).name.as_str() {
        "minecraft:fire" => 1,
        "minecraft:soul_fire" => 2,
        _ => 0,
    }
}

impl Drift {
    pub fn new(pos: [f64; 3], velocity: [f64; 3]) -> Self {
        Drift {
            body: Body::shaped(pos, velocity, Build::small(ORB_SIZE, GRAVITY)),
            followed: None,
            health: HEALTH,
            burning: 0,
        }
    }

    pub fn batter(&mut self, amount: f32, push: [f64; 3]) -> bool {
        self.health = (self.health as f32 - amount) as i32;
        for (speed, push) in self.body.velocity.iter_mut().zip(push) {
            *speed += push;
        }
        self.health > 0
    }

    pub fn tick(
        &mut self,
        magnets: &[Magnet],
        state: &impl Fn([i32; 3]) -> i32,
        random: &mut impl FnMut() -> f64,
    ) -> Fate {
        if self.body.pos[1] < f64::from(MIN_Y) - VOID_DEPTH {
            return Fate::Gone;
        }
        self.smoulder(state);
        let start = self.body.bounds();
        let shoved = self.advance(magnets, state, random);
        self.suffer(start, state);
        match (self.health > 0, shoved) {
            (false, _) => Fate::Gone,
            (true, true) => Fate::Shoved,
            (true, false) => Fate::Drifting,
        }
    }

    fn advance(
        &mut self,
        magnets: &[Magnet],
        state: &impl Fn([i32; 3]) -> i32,
        random: &mut impl FnMut() -> f64,
    ) -> bool {
        let buried = overlaps_block(&self.body.bounds(), state);
        if self.eye_in_water(state) {
            let [vx, vy, vz] = self.body.velocity;
            let drag = f64::from(WATER_DRAG);
            let lifted = (vy + f64::from(WATER_LIFT)).min(f64::from(WATER_CEILING));
            self.body.velocity = [vx * drag, lifted, vz * drag];
        } else if !buried {
            self.body.velocity[1] -= GRAVITY;
        }
        if fluid_height(self.body.pos.map(cell), FluidKind::Lava, state).is_some() {
            let mut spread = || (random() - random()) * LAVA_SPREAD;
            self.body.velocity = [spread(), LAVA_LIFT, spread()];
        }
        let magnet = self.follow(magnets);
        if let Some(magnet) = magnet {
            self.approach(&magnet);
        }
        let body = &mut self.body;
        let shoved = buried
            && magnet.is_none()
            && overlaps_block(&body.bounds().offset(body.velocity), state);
        if shoved {
            push_out(body, state, random);
        }
        let fall = body.velocity[1];
        travel(body, state);
        let drag = if body.on_ground {
            f64::from(block_friction(state(below(body, FRICTION_DEPTH))) * DRAG)
        } else {
            f64::from(DRAG)
        };
        body.velocity[0] *= drag;
        body.velocity[1] *= f64::from(DRAG);
        body.velocity[2] *= drag;
        if body.on_ground && fall < -GRAVITY {
            body.velocity[1] = -fall * REBOUND;
        }
        shoved
    }

    fn eye_in_water(&self, state: &impl Fn([i32; 3]) -> i32) -> bool {
        let [x, y, z] = self.body.pos;
        let eye = y + f64::from(EYE_HEIGHT);
        let at = [x, eye, z].map(cell);
        fluid_height(at, FluidKind::Water, state)
            .is_some_and(|height| eye < f64::from(at[1]) + height)
    }

    fn follow(&mut self, magnets: &[Magnet]) -> Option<Magnet> {
        let pos = self.body.pos;
        let distance = |magnet: &Magnet| squared(between(pos, magnet.feet));
        let reach = PULL_RANGE * PULL_RANGE;
        let kept = magnets
            .iter()
            .find(|magnet| Some(magnet.id) == self.followed && distance(magnet) <= reach);
        let magnet = kept.or_else(|| {
            magnets
                .iter()
                .filter(|magnet| distance(magnet) < reach)
                .min_by(|a, b| distance(a).total_cmp(&distance(b)))
        });
        let magnet = magnet.filter(|magnet| magnet.alive);
        self.followed = magnet.map(|magnet| magnet.id);
        magnet.copied()
    }

    fn approach(&mut self, magnet: &Magnet) {
        let mut target = magnet.feet;
        target[1] += f64::from(magnet.eye_height) / 2.0;
        let path = between(self.body.pos, target);
        let length = squared(path).sqrt();
        if length < f64::from(1.0e-5f32) {
            return;
        }
        let closeness = 1.0 - length / PULL_RANGE;
        let pull = closeness * closeness * PULL;
        for (speed, part) in self.body.velocity.iter_mut().zip(path) {
            *speed += part / length * pull;
        }
    }

    fn smoulder(&mut self, state: &impl Fn([i32; 3]) -> i32) {
        if self.burning <= 0 {
            return;
        }
        let in_lava = fluid_depth(&self.body.bounds(), FluidKind::Lava, state) > 0.0;
        if self.burning % BURN_PERIOD == 0 && !in_lava {
            self.health -= 1;
        }
        self.burning -= 1;
    }

    fn suffer(&mut self, start: Aabb, state: &impl Fn([i32; 3]) -> i32) {
        let end = self.body.bounds().inflate([-TOUCH_MARGIN; 3]);
        let mut soaked = false;
        for (at, lowest) in crossed(start.inflate([-TOUCH_MARGIN; 3]), &end) {
            let found = state(at);
            if is_air(found) {
                continue;
            }
            let immersed = |kind| {
                fluid_height(at, kind, state)
                    .is_some_and(|height| lowest < f64::from(at[1]) + height)
            };
            soaked |= immersed(FluidKind::Water);
            if immersed(FluidKind::Lava) {
                self.health -= LAVA_DAMAGE;
                self.burning = self.burning.max(LAVA_FIRE_TICKS);
            }
            let heat = flames(found);
            if heat > 0 {
                self.health -= heat;
                self.burning = self.burning.max(FIRE_TICKS);
            }
            if state_to_block(found).name == "minecraft:cactus" {
                self.health -= 1;
            }
        }
        if soaked {
            self.burning = 0;
        }
    }
}

fn crossed(start: Aabb, end: &Aabb) -> BTreeMap<[i32; 3], f64> {
    let path = between(start.min, end.min);
    let order = if path[0].abs() < path[2].abs() {
        [1, 2, 0]
    } else {
        [1, 0, 2]
    };
    let mut lowest = BTreeMap::new();
    let mut bounds = start;
    for axis in order {
        let step = along(axis, path[axis]);
        let swept = bounds.expand_towards(step);
        let (low, high) = (swept.min.map(cell), swept.max.map(cell));
        for x in low[0]..=high[0] {
            for y in low[1]..=high[1] {
                for z in low[2]..=high[2] {
                    let depth = lowest.entry([x, y, z]).or_insert(swept.min[1]);
                    *depth = swept.min[1].min(*depth);
                }
            }
        }
        bounds = bounds.offset(step);
    }
    lowest
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::{Value, from_value};

    use super::*;

    const EXACT: f64 = 1.0e-12;

    type Tick = (i32, f64, f64, f64, f64, f64, f64, bool);

    struct Case {
        name: String,
        blocks: Vec<[i32; 7]>,
        pos: [f64; 3],
        velocity: [f64; 3],
        player: Option<[f64; 4]>,
        random: Option<f64>,
        removed: Option<i32>,
        ticks: Vec<Tick>,
    }

    fn cases(raw: &Value) -> Vec<Case> {
        let read_case = |case: &Value| Case {
            name: from_value(case["name"].clone()).unwrap(),
            blocks: from_value(case["blocks"].clone()).unwrap(),
            pos: from_value(case["pos"].clone()).unwrap(),
            velocity: from_value(case["velocity"].clone()).unwrap(),
            player: from_value(case["player"].clone()).unwrap(),
            random: from_value(case["random"].clone()).unwrap(),
            removed: from_value(case["removed"].clone()).unwrap(),
            ticks: from_value(case["ticks"].clone()).unwrap(),
        };
        let list = raw["cases"].as_array().unwrap();
        list.iter().map(read_case).collect()
    }

    fn first_gap(case: &Case, ground: &HashMap<i32, i32>) -> Option<String> {
        let state = |[x, y, z]: [i32; 3]| {
            let holds = |b: &&[i32; 7]| {
                (b[0]..=b[3]).contains(&x)
                    && (b[1]..=b[4]).contains(&y)
                    && (b[2]..=b[5]).contains(&z)
            };
            let placed = case.blocks.iter().rev().find(holds).map(|b| b[6]);
            placed.or_else(|| ground.get(&y).copied()).unwrap_or(0)
        };
        let magnets: Vec<Magnet> = case
            .player
            .iter()
            .map(|&[x, y, z, eye]| Magnet {
                id: 7,
                feet: [x, y, z],
                eye_height: eye as f32,
                alive: true,
            })
            .collect();
        let mut random = || case.random.unwrap_or(0.0);
        let mut drift = Drift::new(case.pos, case.velocity);
        let mut tick = 0;
        let mut step = |drift: &mut Drift| {
            tick += 1;
            (tick, drift.tick(&magnets, &state, &mut random))
        };
        for &(target, x, y, z, vx, vy, vz, on_ground) in &case.ticks {
            loop {
                let (tick, fate) = step(&mut drift);
                if fate == Fate::Gone {
                    return Some(format!("{}: disparue au tick {tick}", case.name));
                }
                if tick >= target {
                    break;
                }
            }
            let body = &drift.body;
            let gap = body
                .pos
                .iter()
                .chain(&body.velocity)
                .zip([x, y, z, vx, vy, vz])
                .map(|(got, want)| (got - want).abs())
                .fold(0.0, f64::max);
            if gap > EXACT || body.on_ground != on_ground {
                return Some(format!("{} tick {target}: {body:?} ecart {gap}", case.name));
            }
        }
        let removed = case.removed?;
        loop {
            match step(&mut drift) {
                (tick, Fate::Gone) if tick == removed => return None,
                (tick, fate) if fate == Fate::Gone || tick >= removed => {
                    return Some(format!("{} tick {tick}: attendu {removed}", case.name));
                }
                _ => {}
            }
        }
    }

    #[test]
    fn matches_the_official_server_on_every_case() {
        let raw: Value =
            serde_json::from_str(include_str!("../../../tests-data/orb-physics.json")).unwrap();
        let ground: Vec<(i32, i32)> = from_value(raw["ground"].clone()).unwrap();
        let ground = ground.into_iter().collect();
        let cases = cases(&raw);
        assert_eq!(cases.len(), 100);
        let gaps: Vec<String> = cases.iter().filter_map(|c| first_gap(c, &ground)).collect();
        assert!(gaps.is_empty(), "{}", gaps.join("\n"));
    }

    #[test]
    fn a_followed_player_is_kept_until_out_of_reach() {
        let magnet = |id, x: f64| Magnet {
            id,
            feet: [x, 0.0, 0.0],
            eye_height: 1.62,
            alive: true,
        };
        let mut drift = Drift::new([0.0; 3], [0.0; 3]);
        let followed = |drift: &mut Drift, magnets: &[Magnet]| drift.follow(magnets).map(|m| m.id);
        assert_eq!(
            followed(&mut drift, &[magnet(1, 5.0), magnet(2, 3.0)]),
            Some(2)
        );
        assert_eq!(
            followed(&mut drift, &[magnet(1, 1.0), magnet(2, 8.0)]),
            Some(2)
        );
        assert_eq!(
            followed(&mut drift, &[magnet(1, 1.0), magnet(2, 8.1)]),
            Some(1)
        );
        assert_eq!(followed(&mut drift, &[magnet(2, 8.0)]), None);
        assert_eq!(followed(&mut drift, &[]), None);
    }

    #[test]
    fn a_dead_player_attracts_nothing_and_hides_the_living_behind() {
        let magnet = |id, x: f64, alive| Magnet {
            id,
            feet: [x, 0.0, 0.0],
            eye_height: 1.62,
            alive,
        };
        let mut drift = Drift::new([0.0; 3], [0.0; 3]);
        let mut followed = |magnets: &[Magnet]| drift.follow(magnets).map(|m| m.id);
        assert_eq!(followed(&[magnet(1, 2.0, false)]), None);
        assert_eq!(
            followed(&[magnet(1, 2.0, false), magnet(2, 4.0, true)]),
            None
        );
        assert_eq!(
            followed(&[magnet(1, 4.0, false), magnet(2, 2.0, true)]),
            Some(2)
        );
        assert_eq!(
            followed(&[magnet(1, 4.0, true), magnet(2, 2.0, false)]),
            None
        );
        assert_eq!(followed(&[magnet(1, 4.0, true)]), Some(1));
    }
}
