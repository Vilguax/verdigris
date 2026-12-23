use verdigris_protocol::damage::{
    TAG_BYPASSES_COOLDOWN, TAG_NO_IMPACT, TAG_NO_KNOCKBACK, has_damage_tag,
};

use super::creature::{Creature, Credit, Note};
use super::spoils::{Toll, perish};
use crate::assault::{Assault, Verdict};
use crate::enchants::Enchants;
use crate::knockback::{BASE_KNOCKBACK, Push, behind, pushed};
use crate::vitals::{DamageSource, HURT_COOLDOWN, HURT_COOLDOWN_GUARD};

pub(crate) const SILENCE: i32 = -120;
pub(crate) const MOST_FLINCH: i32 = 10;
pub(crate) const MOST_CREDIT: i32 = 100;

pub(crate) struct Hit<'a> {
    pub(crate) source: DamageSource,
    pub(crate) amount: f32,
    pub(crate) origin: Option<[f64; 3]>,
    pub(crate) by: Option<u128>,
    pub(crate) weapon: Option<&'a Enchants>,
}

impl Hit<'_> {
    pub(crate) fn of(kind: i32, amount: f32) -> Self {
        Hit {
            source: DamageSource::environment(kind),
            amount,
            origin: None,
            by: None,
            weapon: None,
        }
    }
}

impl Creature {
    pub(crate) fn knock(&mut self, force: f32, toward: [f64; 2]) {
        let push = Push {
            force: f64::from(force),
            toward,
        };
        if let Some(velocity) = pushed(self.velocity, self.on_ground, &push, 0.0, &mut self.dice) {
            self.velocity = velocity;
        }
    }
}

pub(crate) fn withstand(
    creature: &mut Creature,
    hit: &Hit<'_>,
    assault: &Assault,
    toll: &mut Toll<'_>,
) -> Verdict {
    let (health, standing) = (creature.health, creature.is_alive());
    let accepted = hurt(creature, hit, toll);
    for force in assault.manner.shoves(standing, accepted) {
        creature.knock(force, behind(assault.yaw));
    }
    if accepted {
        creature.burning = creature.burning.max(assault.ignition);
    }
    Verdict {
        accepted,
        lost: health - creature.health,
    }
}

pub(crate) fn hurt(creature: &mut Creature, hit: &Hit<'_>, toll: &mut Toll<'_>) -> bool {
    if !creature.is_alive() {
        return false;
    }
    creature.idle = 0;
    let kind = hit.source.kind;
    let amount = hit.amount.max(0.0);
    let guarded =
        creature.guard > HURT_COOLDOWN_GUARD && !has_damage_tag(kind, TAG_BYPASSES_COOLDOWN);
    if guarded && amount <= creature.last_blow {
        return false;
    }
    let felt = if guarded {
        amount - creature.last_blow
    } else {
        creature.guard = HURT_COOLDOWN;
        creature.flinch = MOST_FLINCH;
        amount
    };
    creature.last_blow = amount;
    creature.wound = Some((kind, creature.now));
    creature.love = 0;
    creature.health = (creature.health - felt).max(0.0);
    if let Some(player) = hit.by {
        let left = MOST_CREDIT;
        creature.credit = Some(Credit { player, left });
    }
    if !guarded {
        toll.notes.push(Note::Hurt(hit.source));
        creature.shoved |= !has_damage_tag(kind, TAG_NO_IMPACT);
        if !has_damage_tag(kind, TAG_NO_KNOCKBACK) {
            let from = hit.origin.unwrap_or(creature.pos);
            let toward = [0, 2].map(|axis| from[axis] - creature.pos[axis]);
            creature.knock(BASE_KNOCKBACK, toward);
        }
        let voice = creature.voice();
        let note = if creature.is_alive() {
            creature.silence = SILENCE;
            creature.cry(voice.hurt)
        } else {
            creature.cry(voice.death)
        };
        toll.notes.push(note);
    }
    if !creature.is_alive() {
        perish(creature, hit.weapon, toll);
    }
    true
}
