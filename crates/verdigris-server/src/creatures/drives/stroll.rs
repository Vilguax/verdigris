use crate::creatures::mind::Being;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::{Drive, MOVE};
use crate::creatures::wander::{Aim, random_spot};

const BORED: i32 = 100;
const ODDS: i32 = 60;
const REACH: i32 = 10;
const SHORE_REACH: i32 = 15;
const RISE: i32 = 7;
const ANYWHERE: f32 = 0.001;

#[derive(Debug, Clone)]
pub(crate) struct Stroll {
    pace: f64,
    goal: [f64; 3],
}

impl Stroll {
    pub(crate) fn new(pace: f64) -> Self {
        Stroll {
            pace,
            goal: [0.0; 3],
        }
    }
}

impl Drive for Stroll {
    const HOLDS: &'static [usize] = &[MOVE];

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        let body = &mut *being.body;
        if body.is_ridden() || body.idle >= BORED || body.dice.bounded(ODDS) != 0 {
            return false;
        }
        let terrain = being.scene.terrain;
        let goal = if body.water > 0.0 {
            random_spot(body, terrain, Aim::Land, SHORE_REACH, RISE)
                .or_else(|| random_spot(body, terrain, Aim::Anywhere, REACH, RISE))
        } else if body.dice.float() >= ANYWHERE {
            random_spot(body, terrain, Aim::Land, REACH, RISE)
        } else {
            random_spot(body, terrain, Aim::Anywhere, REACH, RISE)
        };
        self.goal = goal.unwrap_or(self.goal);
        goal.is_some()
    }

    fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        !being.limbs.navigator.is_done() && !being.body.is_ridden()
    }

    fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        being.go(self.goal, self.pace);
    }

    fn stop<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        being.limbs.navigator.halt();
    }
}
