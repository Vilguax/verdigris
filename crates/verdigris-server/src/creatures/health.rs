use verdigris_protocol::damage::{
    TAG_BYPASSES_COOLDOWN, TAG_NO_IMPACT, TAG_NO_KNOCKBACK, has_damage_tag,
};
use verdigris_protocol::survival::ENTITY_EVENT_DEATH;

use super::creature::{Creature, Note};
use crate::vitals::{DamageSource, HURT_COOLDOWN, HURT_COOLDOWN_GUARD};

pub(crate) const SILENCE: i32 = -120;
const KNOCKBACK: f64 = 0.4_f32 as f64;
const KNOCKBACK_LIFT: f64 = 0.4;
const FAINTEST: f64 = 1.0e-5_f32 as f64;

pub(crate) fn hurt(
    creature: &mut Creature,
    source: &DamageSource,
    amount: f32,
    notes: &mut Vec<Note>,
) -> bool {
    if !creature.is_alive() {
        return false;
    }
    creature.idle = 0;
    let amount = amount.max(0.0);
    let guarded =
        creature.guard > HURT_COOLDOWN_GUARD && !has_damage_tag(source.kind, TAG_BYPASSES_COOLDOWN);
    if guarded && amount <= creature.last_blow {
        return false;
    }
    let felt = if guarded {
        amount - creature.last_blow
    } else {
        creature.guard = HURT_COOLDOWN;
        amount
    };
    creature.last_blow = amount;
    creature.wound = Some((source.kind, creature.now));
    creature.love = 0;
    creature.health = (creature.health - felt).max(0.0);
    if !guarded {
        notes.push(Note::Hurt(*source));
        creature.shoved |= !has_damage_tag(source.kind, TAG_NO_IMPACT);
        if !has_damage_tag(source.kind, TAG_NO_KNOCKBACK) {
            knock_back(creature, source.position);
        }
        let voice = creature.voice();
        if creature.is_alive() {
            creature.silence = SILENCE;
            notes.push(creature.cry(voice.hurt));
        } else {
            notes.push(creature.cry(voice.death));
        }
    }
    if !creature.is_alive() {
        notes.push(Note::Status(ENTITY_EVENT_DEATH));
    }
    true
}

fn knock_back(creature: &mut Creature, from: Option<[f64; 3]>) {
    let (mut dx, mut dz) = from.map_or((0.0, 0.0), |from| {
        (from[0] - creature.pos[0], from[2] - creature.pos[2])
    });
    while dx * dx + dz * dz < FAINTEST {
        dx = (creature.dice.double() - creature.dice.double()) * 0.01;
        dz = (creature.dice.double() - creature.dice.double()) * 0.01;
    }
    let length = (dx * dx + dz * dz).sqrt();
    let [vx, vy, vz] = creature.velocity;
    creature.velocity = [
        vx / 2.0 - dx / length * KNOCKBACK,
        if creature.on_ground {
            KNOCKBACK_LIFT.min(vy / 2.0 + KNOCKBACK)
        } else {
            vy
        },
        vz / 2.0 - dz / length * KNOCKBACK,
    ];
}
