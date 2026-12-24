use std::f32::consts::TAU;
use std::sync::OnceLock;

use verdigris_protocol::survival::SOUND_SOURCE_BLOCKS;
use verdigris_protocol::{BlockPos, block_id_of_name, block_of_state};

use super::bodies::{Arrival, Fate, Nature, at_rest, glide, middle_of, slowed, stream};
use super::explosion::{Blast, Charge};
use super::level::{Effect, Level};
use crate::item_physics::Body;
use crate::rules::Rule;
use crate::sounds::Noise;
use crate::vitals::Attacker;

const FUSE: i32 = 80;
const POWER: f32 = 4.0;
const HOP: f64 = 0.02;
const LIFT: f32 = 0.2;
const HEART: f64 = 0.0625;
const HEIGHT: f32 = 0.98;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Tnt {
    pub(super) fuse: i32,
    pub(super) shown: i32,
    owner: Option<Attacker>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Primer {
    pub(crate) at: BlockPos,
    pub(crate) by: Attacker,
}

pub(crate) fn is_tnt(state: u16) -> bool {
    static BLOCK: OnceLock<Option<i32>> = OnceLock::new();
    let block = *BLOCK.get_or_init(|| block_id_of_name("minecraft:tnt"));
    block == Some(block_of_state(i32::from(state)))
}

fn light(
    level: &mut Level<'_>,
    pos: BlockPos,
    owner: Option<Attacker>,
    fuse: impl FnOnce(&mut Level<'_>) -> i32,
) {
    let angle = level.rng.next_double() * f64::from(TAU);
    let fuse = fuse(level);
    level.arrivals.push(Arrival {
        nature: Nature::Tnt(Tnt {
            fuse,
            shown: fuse,
            owner,
        }),
        pos: middle_of(pos),
        velocity: [-angle.sin() * HOP, f64::from(LIFT), -angle.cos() * HOP],
    });
}

pub(super) fn prime(level: &mut Level<'_>, pos: BlockPos, owner: Option<Attacker>) {
    if !level.allows(Rule::TntExplodes) {
        return;
    }
    light(level, pos, owner, |_| FUSE);
    level.effects.push(Effect::Sound(Noise {
        name: "minecraft:entity.tnt.primed",
        source: SOUND_SOURCE_BLOCKS,
        at: middle_of(pos),
        pitch: 1.0,
    }));
}

pub(super) fn chain(level: &mut Level<'_>, pos: BlockPos, owner: Option<Attacker>) {
    if !level.allows(Rule::TntExplodes) {
        return;
    }
    light(level, pos, owner, |level| {
        level.rng.next_int_bounded(FUSE / 4) + FUSE / 8
    });
}

impl Tnt {
    pub(super) fn tick(&mut self, level: &mut Level<'_>, body: &mut Body, id: i32) -> Fate {
        glide(level, body);
        body.velocity = slowed(body.velocity);
        if body.on_ground {
            body.velocity = at_rest(body.velocity);
        }
        self.fuse -= 1;
        if self.fuse > 0 {
            stream(level, body);
            return Fate::Moving;
        }
        if !level.allows(Rule::TntExplodes) {
            return Fate::Gone;
        }
        let [x, y, z] = body.pos;
        Fate::Blown(Blast {
            center: [x, y + HEART * f64::from(HEIGHT), z],
            power: POWER,
            fire: false,
            charge: Charge::Tnt,
            by: Some(id),
            cause: self.owner,
            beheads: false,
        })
    }
}
