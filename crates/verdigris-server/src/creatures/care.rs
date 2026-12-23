use verdigris_protocol::combat::{
    PARTICLE_GROWTH, PARTICLE_GROWTH_HALTED, PARTICLE_GROWTH_RESUMED,
};
use verdigris_protocol::survival::ENTITY_EVENT_LOVE_HEARTS;

use super::arrival::NEWBORN_AGE;
use super::creature::{Creature, Note};
use super::terrain::Terrain;

const COURTING: i32 = 600;
const GRAZED: i32 = 1200;
const SECOND: i32 = 20;
const SHARE: f32 = 0.1;
const SPARKLING: i32 = 40;
const FED_BEAT: i32 = 4;
const TURNED_BEAT: i32 = 2;
const CROWN: f64 = 0.2;
const FED_LIFT: f64 = 0.5;
const HALTED_LIFT: f64 = 0.2_f32 as f64;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Care {
    pub(crate) debt: i32,
    pub(crate) locked: bool,
    pub(crate) kept: bool,
    fed: i32,
    turned: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Meal {
    Courting,
    Growing,
}

impl Creature {
    pub(crate) fn can_grow(&self) -> bool {
        self.is_young() && !self.care.locked
    }

    pub(crate) fn feed(&mut self, notes: &mut Vec<Note>) -> Option<Meal> {
        let meal = if self.age == 0 && self.love == 0 {
            self.love = COURTING;
            notes.push(Note::Status(ENTITY_EVENT_LOVE_HEARTS));
            Meal::Courting
        } else if self.can_grow() {
            let gain = ((self.age / -SECOND) as f32 * SHARE) as i32 * SECOND;
            self.age += gain;
            self.care.debt = self.care.debt.saturating_add(gain);
            if self.care.fed == 0 {
                self.care.fed = SPARKLING;
            }
            Meal::Growing
        } else {
            return None;
        };
        if let Some(name) = self.voice().meal {
            notes.push(self.cry(name));
        }
        Some(meal)
    }

    pub(crate) fn turn_growth(&mut self) -> bool {
        if !self.is_young() || self.care.turned > 0 {
            return false;
        }
        self.care.locked = !self.care.locked;
        self.care.kept |= self.care.locked;
        self.care.turned = SPARKLING;
        self.age = NEWBORN_AGE;
        true
    }

    pub(crate) fn graze(&mut self, terrain: &impl Terrain) {
        self.marks.coat.shorn = false;
        if !self.can_grow() {
            return;
        }
        let age = (self.age + GRAZED).min(0);
        self.set_age(if age == 0 { self.care.debt } else { age }, terrain);
    }

    pub(crate) fn sparkle(&mut self, notes: &mut Vec<Note>) {
        if beats(&mut self.care.fed, FED_BEAT) {
            let height = f64::from(self.build().height);
            self.spark(PARTICLE_GROWTH, notes, |foot, draw| {
                foot + height * draw + FED_LIFT
            });
        }
        if beats(&mut self.care.turned, TURNED_BEAT) {
            let height = f64::from(self.build().height);
            let (particle, lift) = if self.care.locked {
                (PARTICLE_GROWTH_HALTED, HALTED_LIFT)
            } else {
                (PARTICLE_GROWTH_RESUMED, 0.0)
            };
            self.spark(particle, notes, |foot, draw| {
                foot + height * ((2.0 * draw - 1.0) * CROWN) + height + lift
            });
        }
    }

    fn spark(&mut self, particle: i32, notes: &mut Vec<Note>, level: impl Fn(f64, f64) -> f64) {
        let width = f64::from(self.build().width);
        let [x, y, z] = self.pos;
        let [rx, ry, rz] = std::array::from_fn(|_| self.dice.double());
        let at = [
            x + width * (2.0 * rx - 1.0),
            level(y, ry),
            z + width * (2.0 * rz - 1.0),
        ];
        notes.push(Note::Spark { particle, at });
    }
}

fn beats(left: &mut i32, period: i32) -> bool {
    let due = *left > 0 && *left % period == 0;
    *left = (*left - 1).max(0);
    due
}
