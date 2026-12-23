use std::sync::LazyLock;

use verdigris_protocol::item_id_of_name;

use crate::Session;
use crate::arrows::glance;
use crate::brandish::Raised;
use crate::dice::{Dice, Luck};
use crate::player::ItemSlot;
use crate::quiver;
use crate::survival::Noise;
use crate::volley::{Archer, Force, Round, fire, put_back, resound, squared};
use crate::wear::Worn;

const FULL_DRAW: f32 = 20.0;
const WEAKEST: f32 = 0.1;
const SWIFTNESS: f32 = 3.0;
const SOUND: &str = "minecraft:entity.arrow.shoot";

static BOW: LazyLock<Option<i32>> = LazyLock::new(|| item_id_of_name("minecraft:bow"));

pub(crate) fn is_bow(item: i32) -> bool {
    *BOW == Some(item)
}

fn drawn(ticks: i32) -> f32 {
    let share = ticks as f32 / FULL_DRAW;
    ((share * share + share * 2.0) / 3.0).min(1.0)
}

fn shoot(
    archer: &Archer,
    weapon: &mut Option<ItemSlot>,
    ammo: Vec<ItemSlot>,
    drawn: f32,
    look: [f32; 2],
    dice: &mut dyn Dice,
) -> (Round, f32) {
    let [yaw, pitch] = squared(look);
    let force = Force {
        power: drawn * SWIFTNESS,
        critical: drawn >= 1.0,
        bolt: false,
    };
    let toward = |angle| glance(yaw + angle, pitch);
    let round = fire(archer, weapon, ammo, force, toward, dice);
    let twang = 1.0 / (dice.float() * 0.4 + 1.2) + drawn * 0.5;
    (round, twang)
}

pub(crate) fn release(session: &mut Session<'_>, raised: Raised) {
    let drawn = drawn(raised.ticks);
    let mut weapon = raised.hand.held(&session.player);
    let Some(held) = weapon.as_ref().filter(|_| drawn >= WEAKEST) else {
        return;
    };
    let volley = quiver::draw(&mut session.player, held);
    if volley.ammo.is_empty() {
        return;
    }
    let archer = Archer::of(session);
    let look = [session.player.yaw, session.player.pitch];
    let dice = &mut Luck(&mut session.rng);
    let (round, pitch) = shoot(&archer, &mut weapon, volley.ammo, drawn, look, dice);
    for shot in round.shots {
        session.registry.arrows.launch(&session.registry, shot);
    }
    if let Some(case) = volley.emptied {
        session.player.fighter.scuff(case);
    }
    if round.worn != Worn::Untouched {
        let case = raised.hand.case(&session.player);
        session.player.fighter.scuff(case);
    }
    put_back(session, raised.hand, weapon, round.worn);
    let noise = Noise {
        pitch,
        ..Noise::of_player(SOUND)
    };
    resound(session, noise);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::volley::tests::Case;

    #[test]
    fn puissance_au_tick_pres() {
        let told: [f32; 19] = [
            0.034166668,
            0.07,
            0.10750001,
            0.14666666,
            0.1875,
            0.23000002,
            0.27416667,
            0.32000002,
            0.36749998,
            0.41666666,
            0.4675,
            0.52000004,
            0.5741666,
            0.63,
            0.6875,
            0.74666667,
            0.80750006,
            0.86999995,
            0.93416667,
        ];
        for (ticks, power) in (1..).zip(told) {
            assert_eq!(drawn(ticks), power, "{ticks} ticks");
            assert_eq!(drawn(ticks) >= WEAKEST, ticks > 2);
        }
        assert_eq!([20, 21, 400].map(drawn), [1.0; 3]);
    }

    #[test]
    fn cinq_cents_tirs_d_arc_du_jeu_au_bit_pres() {
        let cases = Case::recorded(false);
        assert_eq!(cases.len(), 500);
        for case in cases {
            let mut weapon = Some(case.weapon());
            let ammo = case.supplied(weapon.as_ref().unwrap());
            let [mut level, own] = case.dice();
            let look = [case.angle(10), case.angle(11)];
            let drawn = drawn(case.whole(8) as i32);
            let (round, pitch) = shoot(&case.archer(), &mut weapon, ammo, drawn, look, &mut level);
            case.check(&round, weapon.as_ref(), &[pitch], &own);
        }
    }
}
