use super::creature::{Creature, Note};

const PRIMED: &str = "minecraft:entity.creeper.primed";
const PRIMED_PITCH: f32 = 0.5;
const SHRINKING: i32 = -1;
const GROWING: i32 = 1;
const USUAL_LENGTH: i32 = 30;
const USUAL_RADIUS: i32 = 3;
const CHARGE: f32 = 2.0;
const JOLT: f64 = 1.5;
const MERCY: i32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Fuse {
    pub(crate) trend: i32,
    pub(crate) swelling: i32,
    pub(crate) length: i32,
    pub(crate) radius: i32,
    pub(crate) charged: bool,
    pub(crate) lit: bool,
}

impl Default for Fuse {
    fn default() -> Self {
        Fuse {
            trend: SHRINKING,
            swelling: 0,
            length: USUAL_LENGTH,
            radius: USUAL_RADIUS,
            charged: false,
            lit: false,
        }
    }
}

impl Fuse {
    pub(crate) fn is_growing(&self) -> bool {
        self.trend > 0
    }

    pub(crate) fn lean(&mut self, growing: bool) {
        self.trend = if growing { GROWING } else { SHRINKING };
    }

    pub(crate) fn power(&self) -> f32 {
        self.radius as f32 * if self.charged { CHARGE } else { 1.0 }
    }

    pub(crate) fn jolt(&mut self, height: f64) {
        let shaken = self.swelling.saturating_add((height * JOLT) as i32);
        self.swelling = shaken.min(self.length - MERCY);
    }
}

impl Creature {
    pub(crate) fn smoulder(&mut self, notes: &mut Vec<Note>) -> bool {
        if !self.species.habits.swells || !self.is_alive() {
            return false;
        }
        let fuse = &mut self.fuse;
        if fuse.lit {
            fuse.lean(true);
        }
        if fuse.is_growing() && fuse.swelling == 0 {
            notes.push(Note::Sound {
                name: PRIMED,
                volume: 1.0,
                pitch: PRIMED_PITCH,
            });
        }
        fuse.swelling = (fuse.swelling + fuse.trend).max(0);
        fuse.swelling >= fuse.length
    }
}
