use super::peril::Peril;
use super::random::Random;
use crate::difficulty::Difficulty;

const RIDER_ODDS: i32 = 100;
const HEX_ODDS: f32 = 0.1;
const HEXES: i32 = 5;

pub(crate) fn weave(peril: &Peril, first: bool, dice: &mut Random) {
    dice.bounded(RIDER_ODDS);
    let hexed = first && peril.difficulty == Difficulty::Hard;
    if hexed && dice.float() < HEX_ODDS * peril.special() {
        dice.bounded(HEXES);
    }
}
