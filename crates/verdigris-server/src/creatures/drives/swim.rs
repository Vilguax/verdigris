use crate::creatures::mind::Being;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::{Drive, JUMP};

const STROKE: f32 = 0.8;

#[derive(Debug, Clone, Default)]
pub(crate) struct Swim;

impl Drive for Swim {
    const HOLDS: &'static [usize] = &[JUMP];
    const RESTLESS: bool = true;

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        being.body.water > being.body.swim_level() || being.body.lava > 0.0
    }

    fn act<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        if being.body.dice.float() < STROKE {
            being.limbs.leaps = true;
        }
    }
}
