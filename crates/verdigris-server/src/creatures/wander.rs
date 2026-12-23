use std::f32::consts::{FRAC_PI_2, SQRT_2};

use verdigris_protocol::collision::FluidKind;
use verdigris_protocol::mth::atan2;
use verdigris_protocol::physics_tables::{is_legacy_solid, is_solid_render};
use verdigris_protocol::{WORLD_MAX_Y, WORLD_MIN_Y, state_to_block};

use super::creature::Creature;
use super::footing::{above, below, footing_at};
use super::random::Random;
use super::species::Nature;
use super::terrain::{Terrain, traits};
use crate::item_physics::cell;

const TRIES: usize = 10;
const GRASS_WORTH: f32 = 10.0;
const FULL_LIGHT: f32 = 15.0;
pub(crate) const HALF_LIGHT: f32 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Aim {
    Land,
    Anywhere,
}

pub(crate) fn brightness(light: u8) -> f32 {
    let part = f32::from(light) / FULL_LIGHT;
    part / (4.0 - 3.0 * part)
}

fn stray(dice: &mut Random, reach: i32) -> i32 {
    dice.bounded(2 * reach + 1) - reach
}

fn worth(nature: Nature, terrain: &impl Terrain, at: [i32; 3]) -> f32 {
    if nature == Nature::Monster {
        HALF_LIGHT - brightness(terrain.light(at))
    } else if state_to_block(terrain.state(below(at))).name == "minecraft:grass_block" {
        GRASS_WORTH
    } else {
        brightness(terrain.light(at)) - HALF_LIGHT
    }
}

fn settle(creature: &Creature, terrain: &impl Terrain, aim: Aim, at: [i32; 3]) -> Option<[i32; 3]> {
    let within = (WORLD_MIN_Y..=WORLD_MAX_Y).contains(&at[1]);
    if !within || !is_solid_render(terrain.state(below(at))) {
        return None;
    }
    let mut at = at;
    if aim == Aim::Land {
        while at[1] <= WORLD_MAX_Y && is_legacy_solid(terrain.state(at)) {
            at = above(at);
        }
        if traits(terrain.state(at)).fluid == Some(FluidKind::Water) {
            return None;
        }
    }
    let malus = creature
        .species
        .habits
        .reluctance
        .of(footing_at(terrain, at));
    (malus == 0.0).then_some(at)
}

pub(crate) fn random_spot(
    creature: &mut Creature,
    terrain: &impl Terrain,
    aim: Aim,
    reach: i32,
    rise: i32,
) -> Option<[f64; 3]> {
    best_spot(creature, terrain, aim, |dice| {
        Some([reach, rise, reach].map(|most| f64::from(stray(dice, most))))
    })
}

pub(crate) fn spot_away(
    creature: &mut Creature,
    terrain: &impl Terrain,
    aim: Aim,
    foe: [f64; 3],
    [least, most]: [f64; 2],
    rise: i32,
) -> Option<[f64; 3]> {
    let mut away = [0, 2].map(|axis| creature.pos[axis] - foe[axis]);
    if away == [0.0; 2] {
        away = away.map(|_| creature.dice.double() - 0.5);
    }
    let ahead = atan2(away[1], away[0]) - f64::from(FRAC_PI_2);
    best_spot(creature, terrain, aim, |dice| {
        let spread = 2.0 * dice.float() - 1.0;
        let angle = ahead + f64::from(spread) * f64::from(FRAC_PI_2);
        let part = dice.double().sqrt();
        let distance = (least + part * (most - least)) * f64::from(SQRT_2);
        let (x, z) = (-distance * angle.sin(), distance * angle.cos());
        let within = x.abs() <= most && z.abs() <= most;
        within.then(|| [x.floor(), f64::from(stray(dice, rise)), z.floor()])
    })
}

fn best_spot(
    creature: &mut Creature,
    terrain: &impl Terrain,
    aim: Aim,
    mut stray: impl FnMut(&mut Random) -> Option<[f64; 3]>,
) -> Option<[f64; 3]> {
    let mut best: Option<(f32, [i32; 3])> = None;
    for _ in 0..TRIES {
        let Some(away) = stray(&mut creature.dice) else {
            continue;
        };
        let at = std::array::from_fn(|axis| cell(creature.pos[axis] + away[axis]));
        let Some(at) = settle(creature, terrain, aim, at) else {
            continue;
        };
        if best.is_some_and(|(most, _)| most >= GRASS_WORTH) {
            continue;
        }
        let worth = worth(creature.species.nature, terrain, at);
        if best.is_none_or(|(most, _)| worth > most) {
            best = Some((worth, at));
        }
    }
    best.map(|(_, at)| {
        let [x, y, z] = at.map(f64::from);
        [x + 0.5, y, z + 0.5]
    })
}
