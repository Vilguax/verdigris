use crate::creatures::mind::Being;
use crate::creatures::navigator::unit;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::{Drive, JUMP, MOVE};
use crate::presence::distance_squared;

const RANGE_SQUARED: std::ops::RangeInclusive<f64> = 4.0..=16.0;
const ODDS: i32 = 3;
const RUSH: f64 = 0.4;
const MOMENTUM: f64 = 0.2;
const LIFT: f64 = 0.4_f32 as f64;
const FAINTEST: f64 = 1.0e-7;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Pounce;

impl Drive for Pounce {
    const HOLDS: &'static [usize] = &[JUMP, MOVE];

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        let Some((_, mark)) = being.quarry() else {
            return false;
        };
        RANGE_SQUARED.contains(&distance_squared(being.body.pos, mark.pos))
            && being.body.on_ground
            && being.body.dice.bounded(ODDS) == 0
    }

    fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        !being.body.on_ground
    }

    fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        let Some((_, mark)) = being.quarry() else {
            return;
        };
        let body = &mut *being.body;
        let mut toward = [mark.pos[0] - body.pos[0], 0.0, mark.pos[2] - body.pos[2]];
        if toward[0] * toward[0] + toward[2] * toward[2] > FAINTEST {
            let ahead = unit(toward);
            toward = [0, 1, 2].map(|axis| ahead[axis] * RUSH + body.velocity[axis] * MOMENTUM);
        }
        body.velocity = [toward[0], LIFT, toward[2]];
    }
}
