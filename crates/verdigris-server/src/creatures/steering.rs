use verdigris_protocol::block_of_state;
use verdigris_protocol::mth::{atan2_degrees, cos_wide, sin_wide};
use verdigris_protocol::physics_tables::block_has_tag;

use super::creature::{Creature, held, toward};
use super::footing::{Footing, top_of};
use super::navigator::walker_of;
use super::terrain::{Terrain, traits};
use super::walker::footing_for;
use crate::item_physics::cell;

const ARRIVED_SQUARED: f64 = 2.500_000_3e-7_f32 as f64;
const SHARPEST_TURN: f32 = 90.0;
const EAST: f32 = 90.0;
const STEP_HEIGHT: f64 = 0.6_f32 as f64;
const STEADY: f64 = 1.0e-5_f32 as f64;
const HEAD_TURN: f32 = 10.0;
const HEAD_TILT: f32 = 40.0;
const NECK_TWIST: f32 = 75.0;
const STEEPEST: f32 = 90.0;
const SIDLE_PACE: f32 = 0.25;
const DEGREE: f32 = std::f32::consts::PI / 180.0;
const GLANCE_TICKS: i32 = 2;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Stride {
    #[default]
    Rest,
    Seek,
    Sidle,
    Leap,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Steering {
    pub(crate) stride: Stride,
    to: [f64; 3],
    pace: f64,
    lean: [f32; 2],
}

pub(crate) fn heading(ahead: f64, across: f64) -> f32 {
    atan2_degrees(ahead, across) as f32
}

fn is_ledge(terrain: &impl Terrain, at: [i32; 3], foot: f64) -> bool {
    let state = terrain.state(at);
    let found = traits(state);
    found.shaped
        && foot < top_of(state) + f64::from(at[1])
        && !found.fence
        && !block_has_tag(block_of_state(state), "minecraft:doors")
}

impl Steering {
    pub(crate) fn seek(&mut self, to: [f64; 3], pace: f64) {
        self.to = to;
        self.pace = pace;
        if self.stride != Stride::Leap {
            self.stride = Stride::Seek;
        }
    }

    pub(crate) fn sidle(&mut self, ahead: f32, across: f32) {
        self.lean = [ahead, across];
        self.stride = Stride::Sidle;
    }

    pub(crate) fn tick(&mut self, creature: &mut Creature, terrain: &impl Terrain) -> bool {
        match self.stride {
            Stride::Rest => {
                creature.forward = 0.0;
                false
            }
            Stride::Seek => {
                self.stride = Stride::Rest;
                self.approach(creature, terrain)
            }
            Stride::Sidle => {
                self.stride = Stride::Rest;
                self.edge(creature, terrain);
                false
            }
            Stride::Leap => {
                self.push(creature);
                if creature.on_ground || creature.is_in_liquid() {
                    self.stride = Stride::Rest;
                }
                false
            }
        }
    }

    fn edge(&self, creature: &mut Creature, terrain: &impl Terrain) {
        let pace = SIDLE_PACE * creature.speed() as f32;
        let [mut ahead, mut across] = self.lean;
        let scale = pace / (ahead * ahead + across * across).sqrt().max(1.0);
        let turned = f64::from(creature.yaw * DEGREE);
        let (sine, cosine) = (sin_wide(turned), cos_wide(turned));
        let (along, aside) = (ahead * scale, across * scale);
        let [x, y, z] = creature.pos;
        let to = [
            cell(x + f64::from(aside * cosine - along * sine)),
            cell(y),
            cell(z + f64::from(along * cosine + aside * sine)),
        ];
        if footing_for(&walker_of(creature), terrain, to) != Footing::Walkable {
            (ahead, across) = (1.0, 0.0);
        }
        (creature.pace, creature.forward, creature.sideways) = (pace, ahead, across);
    }

    fn push(&self, creature: &mut Creature) {
        creature.pace = (self.pace * creature.speed()) as f32;
        creature.forward = creature.pace;
    }

    fn approach(&mut self, creature: &mut Creature, terrain: &impl Terrain) -> bool {
        let [dx, dy, dz]: [f64; 3] = std::array::from_fn(|axis| self.to[axis] - creature.pos[axis]);
        if dx * dx + dy * dy + dz * dz < ARRIVED_SQUARED {
            creature.forward = 0.0;
            return false;
        }
        let mut yaw = toward(creature.yaw, heading(dz, dx) - EAST, SHARPEST_TURN);
        if yaw < 0.0 {
            yaw += 360.0;
        } else if yaw > 360.0 {
            yaw -= 360.0;
        }
        creature.yaw = yaw;
        self.push(creature);
        let near = dx * dx + dz * dz < f64::from(creature.build().width.max(1.0));
        let leaps = dy > STEP_HEIGHT && near || is_ledge(terrain, creature.feet(), creature.pos[1]);
        if leaps {
            self.stride = Stride::Leap;
        }
        leaps
    }
}

impl Creature {
    pub(crate) fn face(&mut self, at: [f64; 3], turn: f32) {
        let eye = self.eye();
        let [dx, dy, dz]: [f64; 3] = std::array::from_fn(|axis| at[axis] - eye[axis]);
        self.pitch = toward(self.pitch, -heading(dy, (dx * dx + dz * dz).sqrt()), turn);
        self.yaw = toward(self.yaw, heading(dz, dx) - EAST, turn);
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Gaze {
    at: [f64; 3],
    turn: f32,
    tilt: f32,
    left: i32,
}

impl Gaze {
    pub(crate) fn aim(&mut self, at: [f64; 3], turn: f32, tilt: f32) {
        *self = Gaze {
            at,
            turn,
            tilt,
            left: GLANCE_TICKS,
        };
    }

    pub(crate) fn rest_on(&mut self, at: [f64; 3]) {
        self.aim(at, HEAD_TURN, HEAD_TILT);
    }

    pub(crate) fn tick(&mut self, creature: &mut Creature, walking: bool) {
        creature.pitch = 0.0;
        if self.left > 0 {
            self.left -= 1;
            let eye = creature.eye();
            let [dx, dy, dz]: [f64; 3] = std::array::from_fn(|axis| self.at[axis] - eye[axis]);
            if dx.abs() > STEADY || dz.abs() > STEADY {
                creature.head = toward(creature.head, heading(dz, dx) - EAST, self.turn);
            }
            let pitch = -heading(dy, (dx * dx + dz * dz).sqrt());
            creature.pitch = (toward(0.0, pitch, self.tilt) % 360.0).clamp(-STEEPEST, STEEPEST);
        } else {
            creature.head = toward(creature.head, creature.trunk, HEAD_TURN);
        }
        if walking {
            creature.head = held(creature.head, creature.trunk, NECK_TWIST);
        }
    }
}
