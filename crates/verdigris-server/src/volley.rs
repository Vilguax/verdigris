use verdigris_protocol::mth::wrap_degrees;
use verdigris_protocol::survival::{entity_event_payload, packet_ids::clientbound as survival_cb};
use verdigris_protocol::{GameMode, ItemStack};

use crate::arrows::{Pickup, Shot, fan};
use crate::dice::Dice;
use crate::eating::Hand;
use crate::enchants::{Enchant, Enchants};
use crate::item_slot::stack_of;
use crate::player::ItemSlot;
use crate::quiver::is_intangible;
use crate::registry::OutboundSender;
use crate::surroundings::Stance;
use crate::survival::{Noise, neighbours, sound_of, stance};
use crate::target::Prey;
use crate::wear::{Worn, wear};
use crate::{Session, frame_arc, push_frame};

const SPREAD: f32 = 1.0;
const BELOW_EYES: f64 = 0.1_f32 as f64;
const STEEPEST: f32 = 90.0;

pub(crate) fn squared([yaw, pitch]: [f32; 2]) -> [f32; 2] {
    let [yaw, pitch] = [yaw, pitch].map(|angle| wrap_degrees(f64::from(angle)) as f32);
    [yaw, pitch.clamp(-STEEPEST, STEEPEST)]
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Archer {
    prey: Prey,
    from: [f64; 3],
    creative: bool,
}

impl Archer {
    pub(crate) fn at(prey: Prey, stance: &Stance, creative: bool) -> Self {
        let [x, y, z] = stance.feet;
        let eye = y + f64::from(stance.posture.eye_height() as f32);
        Archer {
            prey,
            from: [x, eye - BELOW_EYES, z],
            creative,
        }
    }

    pub(crate) fn of(session: &Session<'_>) -> Self {
        let creative = session.player.mode == GameMode::Creative;
        Archer::at(Prey::Player(session.uuid), &stance(session), creative)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Force {
    pub(crate) power: f32,
    pub(crate) critical: bool,
}

pub(crate) struct Round {
    pub(crate) shots: Vec<Shot>,
    pub(crate) worn: Worn,
}

pub(crate) fn fire(
    archer: &Archer,
    weapon: &mut Option<ItemSlot>,
    ammo: Vec<ItemSlot>,
    force: Force,
    toward: impl Fn(f32) -> [f64; 3],
    dice: &mut dyn Dice,
) -> Round {
    let opening = Enchants::of(weapon.as_ref()).level(Enchant::Multishot);
    let angles = fan(ammo.len(), opening);
    let mut round = Round {
        shots: Vec::new(),
        worn: Worn::Untouched,
    };
    for (ammo, angle) in ammo.into_iter().zip(angles) {
        round.shots.push(Shot {
            shooter: Some(archer.prey),
            weapon: weapon.clone(),
            critical: force.critical,
            pickup: match is_intangible(&ammo) {
                true => Pickup::Creative,
                false => Pickup::Anyone,
            },
            ammo: ItemStack::from(ammo),
            ..Shot::new(archer.from, toward(angle), force.power, SPREAD)
        });
        if archer.creative {
            continue;
        }
        match wear(weapon, 1, dice) {
            Worn::Untouched => {}
            worn => round.worn = worn,
        }
        if weapon.is_none() {
            break;
        }
    }
    round
}

pub(crate) fn put_back(
    session: &mut Session<'_>,
    hand: Hand,
    weapon: Option<ItemSlot>,
    worn: Worn,
) {
    if worn == Worn::Untouched {
        return;
    }
    let case = hand.case(&session.player);
    session.player.set_window_slot(case, stack_of(weapon));
    session.player.fighter.scuff(case);
    if worn == Worn::Broken {
        let payload = entity_event_payload(session.entity_id, hand.worn().break_event());
        let observers = session.registry.observers_of(session.uuid);
        tell(session, observers, survival_cb::ENTITY_EVENT, &payload);
    }
}

fn tell(session: &Session<'_>, mut listeners: Vec<OutboundSender>, id: i32, payload: &[u8]) {
    listeners.extend(session.registry.sender_of(session.uuid));
    if let Some(frame) = frame_arc(id, payload) {
        push_frame(&listeners, &frame);
    }
}

pub(crate) fn resound(session: &mut Session<'_>, noise: Noise<'_>) {
    if let Some(sound) = sound_of(session, noise) {
        tell(session, neighbours(session), survival_cb::SOUND, &sound);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::Value;

    use super::*;
    use crate::arrows::Arrow;
    use crate::creatures::Random;
    use crate::enchants::tests::enchanted;
    use crate::player::PlayerState;
    use crate::quiver::draw;
    use crate::surroundings::Posture;
    use verdigris_protocol::item_id_of_name;

    const RECORDED: &str = include_str!("../../../tests-data/player-shots.json");
    const SHOOTER: Prey = Prey::Player(1);

    pub(crate) struct Case(Value);

    struct Digest(u64);

    impl Digest {
        fn add(&mut self, word: u64) {
            for byte in word.to_le_bytes() {
                self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }

        fn arrow(&mut self, arrow: &Arrow) {
            let body = &arrow.body;
            for side in body.pos.into_iter().chain(body.velocity) {
                self.add(side.to_bits());
            }
            for angle in arrow.look {
                self.add(u64::from(angle.to_bits()));
            }
            self.add(match arrow.pickup {
                Pickup::Never => 0,
                Pickup::Anyone => 1,
                Pickup::Creative => 2,
            });
            self.add(u64::from(arrow.critical));
            self.add(arrow.pierce as u64);
            self.add(arrow.burning as u64);
        }
    }

    impl Case {
        pub(crate) fn recorded(crossbow: bool) -> Vec<Case> {
            let recorded: Value = serde_json::from_str(RECORDED).unwrap();
            let shots = recorded["shots"].as_array().unwrap().iter();
            let kind = i64::from(crossbow);
            let shots = shots.filter(|shot| shot[0] == kind);
            shots.cloned().map(Case).collect()
        }

        pub(crate) fn whole(&self, rank: usize) -> i64 {
            self.0[rank].as_i64().unwrap()
        }

        pub(crate) fn angle(&self, rank: usize) -> f32 {
            self.0[rank].as_f64().unwrap() as f32
        }

        fn sides(&self, rank: usize) -> [f64; 3] {
            std::array::from_fn(|side| self.0[rank][side].as_f64().unwrap())
        }

        pub(crate) fn weapon(&self) -> ItemSlot {
            let crossbow = self.whole(0) == 1;
            let name = if crossbow { "crossbow" } else { "bow" };
            let item = item_id_of_name(&format!("minecraft:{name}")).unwrap();
            let names = ["multishot", "unbreaking", "piercing", "flame"];
            let levels = names.into_iter().zip([1, 2, 3, 4]);
            let levels: Vec<_> = levels
                .map(|(name, rank)| (name, self.whole(rank) as i32))
                .filter(|(_, level)| *level > 0)
                .collect();
            let mut weapon = enchanted(item, &levels);
            weapon.components = weapon.components.with_damage(self.whole(5) as i32);
            weapon
        }

        pub(crate) fn archer(&self) -> Archer {
            let stance = Stance {
                feet: self.sides(9),
                posture: match self.whole(7) {
                    0 => Posture::Standing,
                    _ => Posture::Crouching,
                },
            };
            Archer::at(SHOOTER, &stance, self.whole(6) == 1)
        }

        pub(crate) fn supplied(&self, weapon: &ItemSlot) -> Vec<ItemSlot> {
            let mode = match self.whole(6) {
                0 => GameMode::Survival,
                _ => GameMode::Creative,
            };
            let mut player = PlayerState::with_mode("Alice", mode);
            let arrow = item_id_of_name("minecraft:arrow").unwrap();
            player.set_window_slot(9, ItemStack::new(arrow, 9));
            draw(&mut player, weapon).ammo
        }

        pub(crate) fn dice(&self) -> [Random; 2] {
            [14, 15].map(|rank| Random::seeded(self.whole(rank)))
        }

        pub(crate) fn check(
            &self,
            round: &Round,
            weapon: Option<&ItemSlot>,
            heard: &[f32],
            own: &Random,
        ) {
            let [x, y, z] = self.sides(12);
            let drift = [x, if self.whole(13) == 1 { 0.0 } else { y }, z];
            let seeds = self.0[16].as_array().unwrap();
            assert_eq!(round.shots.len(), seeds.len(), "{}", self.0);
            let mut digest = Digest(0xcbf2_9ce4_8422_2325);
            let mut told = Vec::new();
            for (shot, seed) in round.shots.iter().zip(seeds) {
                let dice = Random::seeded(seed.as_i64().unwrap());
                let arrow = shot.loosed(drift, dice);
                digest.arrow(&arrow);
                told.push((arrow.body.velocity, arrow.look));
            }
            let left = weapon.map_or(-1, |weapon| weapon.components.damage());
            digest.add(i64::from(left) as u64);
            for pitch in heard {
                digest.add(u64::from(1.0_f32.to_bits()));
                digest.add(u64::from(pitch.to_bits()));
            }
            digest.add(own.state());
            let found = format!("{:x}", digest.0);
            assert_eq!(found, self.0[17], "{}\n{told:?} {left} {heard:?}", self.0);
        }
    }

    #[test]
    fn regard_ramene_comme_sur_le_jeu() {
        assert_eq!(squared([190.0, 100.0]), [-170.0, 90.0]);
        assert_eq!(squared([-540.0, 200.0]), [-180.0, -90.0]);
        assert_eq!(squared([12.5, -30.25]), [12.5, -30.25]);
    }
}
