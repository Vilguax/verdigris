use std::sync::atomic::AtomicBool;

use verdigris_protocol::combat_tables::combat_traits;
use verdigris_protocol::damage::MOB_ATTACK;
use verdigris_protocol::{ENTITY_TYPE_REGISTRY, static_registry_id};

use super::creature::{Creature, Note};
use super::gear::MAIN_HAND;
use super::health::{Hit, withstand};
use super::herd::Kin;
use super::mind::Being;
use super::peril::Peril;
use super::quarry::Quarry;
use super::scene::Scene;
use super::spoils::Toll;
use super::terrain::Terrain;
use crate::arrows::Shot;
use crate::assault::{Assault, Manner};
use crate::attributes::Attribute;
use crate::enchants::Enchants;
use crate::melee::Arms;
use crate::rules::Rule;
use crate::target::Prey;
use crate::vitals::{Attacker, DamageSource};

const PLAYER: &str = "minecraft:player";
const SPREAD_ODDS: f32 = 0.3;
const SPREAD_TICKS: i32 = 40;
const BRAKE: f64 = 0.6;

#[derive(Debug)]
pub(crate) struct Raid {
    pub(crate) victim: Prey,
    pub(crate) arms: Arms,
    pub(crate) amount: f32,
    pub(crate) assault: Assault,
}

#[derive(Debug, Default)]
pub(crate) struct Strife {
    pub(crate) raids: Vec<Raid>,
    pub(crate) shots: Vec<Shot>,
    pub(crate) echoes: Vec<(usize, Note)>,
}

impl Creature {
    pub(crate) fn brake(&mut self) {
        self.velocity[0] *= BRAKE;
        self.velocity[2] *= BRAKE;
    }

    pub(crate) fn arms(&self) -> Arms {
        let held = self.gear.at(MAIN_HAND).map(|piece| &piece.item);
        let traits = held
            .map(|item| combat_traits(item.item, &item.components))
            .unwrap_or_default();
        Arms {
            source: DamageSource {
                kind: traits.damage_type.unwrap_or(MOB_ATTACK),
                cause: Some(Attacker {
                    entity_id: self.id,
                    is_player: false,
                }),
                direct: Some(self.id),
                position: None,
            },
            enchants: Enchants::of(held),
            disables_shield: traits.weapon.map_or(0.0, |weapon| weapon.disables_shield),
            grip: None,
        }
    }

    fn spreads_fire(&mut self, local: f32) -> i32 {
        let able = self.species.habits.spreads_fire && self.gear.at(MAIN_HAND).is_none();
        if self.burning > 0 && able && self.dice.float() < local * SPREAD_ODDS {
            SPREAD_TICKS * local as i32
        } else {
            0
        }
    }
}

impl<T: Terrain> Being<'_, '_, T> {
    pub(crate) fn strike(&mut self, quarry: Quarry) {
        let local = self.scene.peril(self.body.feet()).local;
        let body = &mut *self.body;
        let arms = body.arms();
        let kind = match quarry {
            Quarry::Player(_) => PLAYER,
            Quarry::Beast(kin) => match self.scene.herd.get(kin.slot) {
                Some(victim) => victim.species.name,
                None => return,
            },
        };
        let entity_type = static_registry_id(ENTITY_TYPE_REGISTRY, kind).unwrap_or_default();
        let damage = body.attributes.value(Attribute::AttackDamage) as f32;
        let amount = arms.enchants.sharpen(damage, entity_type);
        let knockback = body.attributes.value(Attribute::AttackKnockback) as f32;
        let shove = (knockback + arms.enchants.knockback()) / 2.0;
        let manner = Manner::Strike { shove };
        let accepted = self.scene.deal(body, quarry, amount, manner);
        if accepted {
            let ticks = body.spreads_fire(local);
            self.scene.kindle(quarry, ticks);
        }
        if accepted && shove > 0.0 {
            body.brake();
        }
    }
}

impl<T: Terrain> Scene<'_, T> {
    fn peril(&self, feet: [i32; 3]) -> Peril {
        self.terrain.setting(self.moment, feet).peril
    }

    pub(crate) fn deal(
        &mut self,
        body: &Creature,
        quarry: Quarry,
        amount: f32,
        manner: Manner,
    ) -> bool {
        let arms = body.arms();
        let assault = Assault {
            author: Prey::Creature(body.id),
            origin: body.pos,
            yaw: body.yaw,
            manner,
            breach: arms.enchants.breach(),
            disables_shield: arms.disables_shield,
            ignition: arms.enchants.ignition_ticks(),
            reply: None,
            answered: AtomicBool::new(false),
        };
        match quarry {
            Quarry::Player(who) => {
                self.strife.raids.push(Raid {
                    victim: Prey::Player(who),
                    arms,
                    amount,
                    assault,
                });
                true
            }
            Quarry::Beast(mut kin) => {
                let slayer = body.species.entity_type();
                self.herd.find(&mut kin).is_some()
                    && self.wound(kin, &arms, slayer, amount, &assault)
            }
        }
    }

    fn kindle(&mut self, quarry: Quarry, ticks: i32) {
        match quarry {
            Quarry::Player(_) => {
                if let Some(raid) = self.strife.raids.last_mut() {
                    raid.assault.ignition = raid.assault.ignition.max(ticks);
                }
            }
            Quarry::Beast(kin) => {
                if let Some(victim) = self.herd.get_mut(kin.slot) {
                    victim.burning = victim.burning.max(ticks);
                }
            }
        }
    }

    fn wound(
        &mut self,
        kin: Kin,
        arms: &Arms,
        slayer: i32,
        amount: f32,
        assault: &Assault,
    ) -> bool {
        let Some(victim) = self.herd.get_mut(kin.slot) else {
            return false;
        };
        victim.now = self.now;
        let mut notes = Vec::new();
        let mut toll = Toll {
            notes: &mut notes,
            dice: self.dice,
            sequences: self.sequences,
            yields: self.moment.rules.allows(Rule::MobDrops),
        };
        let hit = Hit {
            slayer: Some(slayer),
            ..Hit::dealt(arms, amount, assault)
        };
        let verdict = withstand(victim, &hit, assault, &mut toll);
        let echoes = notes.into_iter().map(|note| (kin.slot, note));
        self.strife.echoes.extend(echoes);
        verdict.accepted
    }
}
