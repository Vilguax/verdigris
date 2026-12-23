use super::arrival::{Setting, arrive, beside};
use super::creature::Creature;
use super::random::Random;
use super::saddle::Partner;
use super::skeleton::string;
use super::species::SKELETON;
use crate::difficulty::Difficulty;

const RIDER_ODDS: i32 = 100;
const HEX_ODDS: f32 = 0.1;
const HEXES: i32 = 5;

pub(crate) fn weave(
    spider: &Creature,
    setting: &Setting,
    first: bool,
    seeds: &mut u64,
    dice: &mut Random,
) -> Option<Partner> {
    let mounted = dice.bounded(RIDER_ODDS) == 0;
    let rider = mounted.then(|| {
        let mut skeleton = beside(&SKELETON, spider, seeds);
        arrive(&mut skeleton, setting.climate, true, dice);
        string(&mut skeleton, setting, dice);
        Partner::Rider(Box::new(skeleton))
    });
    let peril = &setting.peril;
    let hexed = first && peril.difficulty == Difficulty::Hard;
    if hexed && dice.float() < HEX_ODDS * peril.special() {
        dice.bounded(HEXES);
    }
    rider
}
