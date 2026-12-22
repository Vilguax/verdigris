use std::cell::RefCell;
use std::sync::Arc;

use verdigris_protocol::level_packets::ADD_TRANSIENT_BLOCK_ID;
use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::{
    BlockPos, EntityDataValue, block_update_payload, chunk_coord, set_entity_data_payload,
};

use super::falling::FallingBlock;
use super::level::Level;
use crate::frame_arc;
use crate::item_physics::{Body, Build, DRAG, travel};
use crate::presence::Presence;
use crate::registry::PlayerRegistry;
use crate::teleport::seed_rng;

const FALLING_BLOCK_TYPE: i32 = 52;
const SIZE: f32 = 0.98;
const GRAVITY: f64 = 0.04;
const FOOTING: f32 = 0.500_001;
const FALLING_INTERVAL: i32 = 20;
const ORIGIN_INDEX: u8 = 8;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Nature {
    Block(FallingBlock),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Arrival {
    pub(crate) nature: Nature,
    pub(crate) pos: [f64; 3],
    pub(crate) velocity: [f64; 3],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Fate {
    Moving,
    Settled { pos: BlockPos, state: u16 },
    Gone,
}

pub(super) struct Moving {
    pub(super) nature: Nature,
    pub(super) body: Body,
    shown: Body,
    presence: Presence,
}

pub(crate) struct Bodies {
    pub(super) list: Vec<Moving>,
    gone: Vec<(Presence, Fate)>,
    luck: u64,
    tick: u64,
}

impl Default for Bodies {
    fn default() -> Self {
        Bodies {
            list: Vec::new(),
            gone: Vec::new(),
            luck: seed_rng(),
            tick: 0,
        }
    }
}

pub(super) fn middle_of(pos: BlockPos) -> [f64; 3] {
    [
        f64::from(pos.x) + 0.5,
        f64::from(pos.y),
        f64::from(pos.z) + 0.5,
    ]
}

pub(super) fn slowed(velocity: [f64; 3]) -> [f64; 3] {
    velocity.map(|part| part * f64::from(DRAG))
}

pub(super) fn at_rest([x, y, z]: [f64; 3]) -> [f64; 3] {
    [x * 0.7, y * -0.5, z * 0.7]
}

pub(super) fn body_at(pos: [f64; 3], velocity: [f64; 3], walks_on_snow: bool) -> Body {
    let build = Build {
        size: f64::from(SIZE),
        gravity: GRAVITY,
        footing: FOOTING,
        walks_on_snow,
    };
    Body::shaped(pos, velocity, build)
}

pub(super) fn fall(body: &mut Body, state: &impl Fn([i32; 3]) -> i32) {
    body.velocity[1] -= GRAVITY;
    travel(body, state);
}

pub(super) fn glide(level: &mut Level<'_>, body: &mut Body) {
    let level = RefCell::new(level);
    let state = |[x, y, z]: [i32; 3]| i32::from(level.borrow_mut().state(BlockPos { x, y, z }));
    fall(body, &state);
}

impl Nature {
    fn presence(&self, body: &Body, luck: &mut u64) -> Presence {
        match self {
            Nature::Block(falling) => Presence::upright(
                FALLING_BLOCK_TYPE,
                i32::from(falling.state),
                FALLING_INTERVAL,
                body,
                luck,
            ),
        }
    }

    fn data(&self) -> (u8, EntityDataValue) {
        match self {
            Nature::Block(falling) => (ORIGIN_INDEX, EntityDataValue::BlockPos(falling.from)),
        }
    }
}

impl Bodies {
    fn welcome(&mut self, arrivals: Vec<Arrival>) {
        for Arrival {
            nature,
            pos,
            velocity,
        } in arrivals
        {
            let body = body_at(pos, velocity, matches!(nature, Nature::Block(_)));
            self.list.push(Moving {
                presence: nature.presence(&body, &mut self.luck),
                nature,
                body,
                shown: body,
            });
        }
    }

    pub(super) fn advance(&mut self, level: &mut Level<'_>, near: &dyn Fn((i32, i32)) -> bool) {
        self.welcome(std::mem::take(&mut level.arrivals));
        for mut moving in std::mem::take(&mut self.list) {
            moving.shown = moving.body;
            let chunk = (
                chunk_coord(moving.body.pos[0]),
                chunk_coord(moving.body.pos[2]),
            );
            let fate = if !near(chunk) || !level.surrounded(chunk) {
                Fate::Moving
            } else {
                match &mut moving.nature {
                    Nature::Block(falling) => falling.tick(
                        level,
                        &mut moving.body,
                        moving.presence.id(),
                        &mut self.luck,
                    ),
                }
            };
            if fate == Fate::Moving {
                self.list.push(moving);
            } else {
                self.gone.push((moving.presence, fate));
            }
        }
        self.welcome(std::mem::take(&mut level.arrivals));
    }

    pub(super) fn show(&mut self, registry: &PlayerRegistry) {
        self.tick += 1;
        let tick = self.tick;
        for (presence, fate) in self.gone.drain(..) {
            if let Fate::Settled { pos, state } = fate {
                let payload = block_update_payload(pos, i32::from(state));
                presence.broadcast(frame_arc(play_cb::BLOCK_UPDATE, &payload));
                presence.broadcast(frame_arc(ADD_TRANSIENT_BLOCK_ID, &payload));
            }
            presence.broadcast(presence.removal_frame());
        }
        if self.list.is_empty() {
            return;
        }
        registry.with_watchers(|watchers| {
            for moving in &mut self.list {
                let data = moving.nature.data();
                let frame = |id| -> Option<Arc<[u8]>> {
                    frame_arc(
                        play_cb::SET_ENTITY_DATA,
                        &set_entity_data_payload(id, &[data]),
                    )
                };
                moving
                    .presence
                    .update_viewers(&moving.shown, watchers, tick, frame);
                moving.presence.synchronize(&moving.shown, false);
            }
        });
    }
}
