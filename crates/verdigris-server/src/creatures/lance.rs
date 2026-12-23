use verdigris_protocol::combat_tables::{CombatTraits, Kinetic, combat_traits};
use verdigris_protocol::{ENTITY_TYPE_REGISTRY, static_registry_id};

use super::creature::{Creature, Note};
use super::gear::MAIN_HAND;
use super::scene::{Passerby, Scene};
use super::terrain::Terrain;
use crate::attributes::Attribute;
use crate::melee::Span;
use crate::spear::{Charge, ENTITY_EVENT_LANCED, along, gaze, pierced_among};
use crate::target::{Prey, Target};

const PLAYER: &str = "minecraft:player";
const REACH: f32 = 0.5;
const EASE: f32 = 0.2;

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Lance {
    pub(crate) ticks: i32,
    contacts: Vec<(Prey, i32)>,
}

impl Passerby {
    fn sighted(&self) -> Target {
        let bounds = self.bounds();
        Target {
            prey: Prey::Player(self.who),
            entity_type: static_registry_id(ENTITY_TYPE_REGISTRY, PLAYER).unwrap_or_default(),
            feet: self.pos,
            half: (bounds.max[0] - bounds.min[0]) / 2.0,
            height: bounds.max[1] - bounds.min[1],
            on_ground: true,
            drift: self.drift,
            alive: self.alive,
            spectator: false,
        }
    }
}

impl Creature {
    fn weapon(&self) -> Option<CombatTraits> {
        let held = &self.gear.at(MAIN_HAND)?.item;
        Some(combat_traits(held.item, &held.components))
    }

    pub(crate) fn kinetic(&self) -> Option<Kinetic> {
        self.weapon()?.kinetic
    }
}

impl<T: Terrain> Scene<'_, T> {
    pub(crate) fn ram(&mut self, body: &mut Creature, drift: [f64; 3]) {
        let Some(mut lance) = body.hunt.lance.take() else {
            return;
        };
        if let Some(traits) = body.weapon() {
            self.touch(body, &mut lance, &traits, drift);
        }
        lance.ticks += 1;
        body.hunt.lance = Some(lance);
    }

    fn touch(
        &mut self,
        body: &mut Creature,
        lance: &mut Lance,
        traits: &CombatTraits,
        drift: [f64; 3],
    ) {
        let (Some(kinetic), Some(range)) = (&traits.kinetic, traits.range) else {
            return;
        };
        if lance.ticks < kinetic.delay {
            return;
        }
        let arms = body.arms();
        let ahead = gaze(body.head, body.pitch);
        let span = Span {
            min: f64::from(range.min * REACH),
            max: f64::from(range.max * REACH) + along(body.velocity, ahead).max(0.0),
            margin: f64::from(range.margin),
        };
        let state = |at| self.terrain.state(at);
        let targets = pierced_among(body.eye(), ahead, &span, &state, |area| {
            let mut near = Vec::new();
            self.herd.around(area, &mut near);
            let beasts = near.iter().filter_map(|&slot| self.herd.get(slot));
            let players = self.players.iter().map(Passerby::sighted);
            let mut found: Vec<Target> = beasts.map(Creature::sighted).chain(players).collect();
            found.retain(|target| target.alive);
            found
        });
        let ticks = lance.ticks;
        lance
            .contacts
            .retain(|&(_, since)| ticks - since < kinetic.contact_cooldown);
        let charge = Charge {
            kinetic,
            enchants: &arms.enchants,
            bare: body.attributes.base(Attribute::AttackDamage) as f32,
            ease: EASE,
            ticks: ticks - kinetic.delay,
            movement: drift,
            gaze: gaze(body.yaw, body.pitch),
        };
        let knockback =
            body.attributes.value(Attribute::AttackKnockback) as f32 + arms.enchants.knockback();
        let mut touched = false;
        for target in targets {
            let prey = target.prey;
            if lance.contacts.iter().any(|&(known, _)| known == prey) {
                continue;
            }
            lance.contacts.push((prey, ticks));
            let Some(jab) = charge.meet(target) else {
                continue;
            };
            let jab = jab.pushing(knockback);
            let accepted = self.deal(body, prey.into(), jab.amount(), jab.manner());
            for _ in 0..jab.brakes() {
                body.brake();
            }
            touched |= accepted || jab.lifts();
        }
        if touched {
            self.notes.push(Note::Status(ENTITY_EVENT_LANCED));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assault::Manner;
    use crate::creatures::health::{Hit, withstand};
    use crate::creatures::quarry::Quarry;
    use crate::creatures::quarry::tests::{hunter, visitor};
    use crate::creatures::replay::{Life, recorded};

    #[test]
    fn chaque_touche_de_la_lance_s_annonce() {
        let record = recorded("lance");
        let mut life = Life::staged(&record);
        let healths = |life: &Life<_>| -> Vec<f32> {
            let known = (0..life.herd.len()).filter_map(|slot| life.herd.get(slot));
            known.map(|one| one.health).collect()
        };
        let mut struck = 0;
        for now in 1..=300 {
            let before = healths(&life);
            life.notes.clear();
            life.advance(&record, now);
            let told = |note: &Note| matches!(note, Note::Status(ENTITY_EVENT_LANCED));
            let told = life.notes.iter().any(told);
            let hurt = healths(&life) != before;
            assert!(told || !hurt, "tick {now}");
            struck += i32::from(hurt);
        }
        assert!(struck > 0);
    }

    #[test]
    fn une_poussee_sans_degat_ne_blesse_pas() {
        for (amount, love) in [(0.0, 600), (1.0, 0)] {
            let mut life = hunter(vec![visitor(0, 6.0)]);
            life.creature.love = 600;
            let manner = Manner::Thrust {
                lifts: true,
                shove: 0.0,
            };
            life.on_scene(|body, scene| {
                let prey = Quarry::Player(0);
                assert!(scene.deal(body, prey, amount, manner));
                let raid = scene.strife.raids.pop().unwrap();
                let hit = Hit::dealt(&raid.arms, amount, &raid.assault);
                let verdict = withstand(body, &hit, &raid.assault, &mut scene.toll());
                assert_eq!(verdict.accepted, amount > 0.0);
            });
            assert_eq!(life.creature.love, love);
            assert_ne!(life.creature.velocity[1], 0.0);
        }
    }
}
