use std::sync::atomic::{AtomicBool, Ordering};

use verdigris_protocol::damage::{TAG_NO_IMPACT, TAG_NO_KNOCKBACK, has_damage_tag};

use crate::arrows::Strike;
use crate::attributes::Attribute;
use crate::dice::Dice;
use crate::guard::{Gear, Threat};
use crate::knockback::{BASE_KNOCKBACK, Push, behind, pushed, tilt};
use crate::registry::{ControlMsg, Outbound, OutboundSender};
use crate::target::Prey;
use crate::vitals::{Blow, DamageSource, Rules, Vitals};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Manner {
    Strike { shove: f32 },
    Sweep,
    Thrust { lifts: bool, shove: f32 },
    Thorns,
    Shot(Strike),
}

impl Manner {
    fn toward(self, origin: [f64; 3], feet: [f64; 3]) -> [f64; 2] {
        match self {
            Manner::Shot(strike) => [0, 2].map(|axis| -strike.course[axis]),
            _ => [0, 2].map(|axis| origin[axis] - feet[axis]),
        }
    }

    pub(crate) fn shoves(self, standing: bool, accepted: bool) -> [f32; 2] {
        match self {
            Manner::Strike { shove } if accepted => [shove, 0.0],
            Manner::Sweep if accepted => [BASE_KNOCKBACK, 0.0],
            Manner::Thrust { lifts: true, shove } if standing => [BASE_KNOCKBACK, shove],
            _ => [0.0; 2],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Verdict {
    pub(crate) accepted: bool,
    pub(crate) lost: f32,
}

#[derive(Debug)]
pub(crate) struct Reply {
    pub(crate) sender: OutboundSender,
    pub(crate) ticket: u64,
}

#[derive(Debug)]
pub struct Assault {
    pub(crate) author: Prey,
    pub(crate) origin: [f64; 3],
    pub(crate) yaw: f32,
    pub(crate) manner: Manner,
    pub(crate) breach: f32,
    pub(crate) disables_shield: f32,
    pub(crate) ignition: i32,
    pub(crate) reply: Option<Reply>,
    pub(crate) answered: AtomicBool,
}

impl Assault {
    pub(crate) fn threat(&self) -> Threat {
        let piercing = matches!(self.manner, Manner::Shot(strike) if strike.piercing);
        Threat {
            origin: (!piercing).then_some(self.origin),
            breach: self.breach,
            disables_shield: self.disables_shield,
        }
    }

    pub(crate) fn answer(&self, verdict: Verdict) {
        let Some(reply) = &self.reply else {
            return;
        };
        if !self.answered.swap(true, Ordering::Relaxed) {
            let ticket = reply.ticket;
            let outcome = ControlMsg::Outcome { ticket, verdict };
            let _ = reply.sender.send(Outbound::Control(outcome));
        }
    }
}

impl Drop for Assault {
    fn drop(&mut self) {
        self.answer(Verdict::default());
    }
}

pub(crate) struct Body<'a> {
    pub(crate) velocity: &'a mut [f64; 3],
    pub(crate) on_ground: bool,
    pub(crate) keeps_push: bool,
    pub(crate) dice: &'a mut dyn Dice,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Reception {
    pub(crate) blow: Option<Blow>,
    pub(crate) verdict: Verdict,
    pub(crate) tilt: Option<f32>,
    pub(crate) thrown: Option<[f64; 3]>,
    pub(crate) bumped: bool,
    pub(crate) pushed: bool,
}

impl Body<'_> {
    fn push(&mut self, force: f32, toward: [f64; 2], resistance: f64) -> bool {
        let push = Push {
            force: f64::from(force),
            toward,
        };
        let moved = pushed(*self.velocity, self.on_ground, &push, resistance, self.dice);
        if let Some(velocity) = moved {
            *self.velocity = velocity;
        }
        moved.is_some()
    }
}

pub(crate) fn receive(
    vitals: &mut Vitals,
    gear: &mut Gear<'_>,
    body: &mut Body<'_>,
    source: &DamageSource,
    amount: f32,
    assault: &Assault,
    rules: Rules,
) -> Reception {
    let health = vitals.health();
    let standing = !vitals.is_dead();
    let before = *body.velocity;
    let blow = vitals.suffer(source, amount, rules, gear);
    let stopped = gear.report.stopped;
    let full = blow.is_some_and(|blow| blow.full) && !stopped;
    let mut reception = Reception {
        blow,
        verdict: Verdict {
            accepted: blow.is_some() && !stopped,
            lost: health - vitals.health(),
        },
        bumped: full && !has_damage_tag(source.kind, TAG_NO_IMPACT),
        ..Reception::default()
    };
    let resistance = gear.attributes.value(Attribute::KnockbackResistance);
    if full && !has_damage_tag(source.kind, TAG_NO_KNOCKBACK) {
        let toward = assault.manner.toward(assault.origin, gear.feet);
        reception.pushed |= body.push(BASE_KNOCKBACK, toward, resistance);
        if gear.report.clang.is_none() {
            reception.tilt = Some(tilt(toward, gear.facing));
        }
    }
    let accepted = reception.verdict.accepted;
    let [shoved, dragged] = assault.manner.shoves(standing, accepted);
    reception.pushed |= body.push(shoved, behind(assault.yaw), resistance);
    let struck = matches!(
        assault.manner,
        Manner::Strike { .. } | Manner::Thrust { lifts: true, .. }
    );
    if struck && accepted && reception.bumped && !body.keeps_push {
        reception.bumped = false;
        reception.thrown = Some(std::mem::replace(body.velocity, before));
    }
    reception.pushed |= body.push(dragged, behind(assault.yaw), resistance);
    if let Manner::Shot(strike) = assault.manner
        && accepted
        && let Some(shove) = strike.shove(resistance)
    {
        for (speed, push) in body.velocity.iter_mut().zip(shove) {
            *speed += push;
        }
        reception.pushed = true;
    }
    reception
}
