use tokio::time::Instant;
use tracing::info;
use verdigris_protocol::commands::{Coordinates, Fault, Selector, Turn};
use verdigris_protocol::mth::atan2_degrees;
use verdigris_protocol::play::packet_ids::clientbound::PLAYER_POSITION;
use verdigris_protocol::{
    Arg, Component, PLAYER_LOOK_AT, look_at_payload, player_position_payload,
};

use super::call::{Call, Outcome};
use super::crowd::{Being, Place};
use super::select::Wanted;
use super::text::text;
use super::visit::{Host, PATIENCE};
use crate::creatures::wrap;
use crate::{ON_GROUND, State, follow_player, publish_orientation, teleport as ids};

const FARTHEST: f64 = 30_000_000.0;
const HIGHEST: f64 = 20_000_000.0;
const STEEPEST: f32 = 90.0;
const RELATIVE_AXES: [i32; 3] = [0x01 | 0x20, 0x02 | 0x40, 0x04 | 0x80];
const RELATIVE_TURNS: [i32; 2] = [0x08, 0x10];

#[derive(Debug, Clone, Copy)]
struct Facing {
    point: [f64; 3],
    entity: Option<(i32, bool)>,
}

#[derive(Debug, Clone, Copy)]
struct Goal {
    pos: [f64; 3],
    kept: [bool; 3],
    turn: Option<Heading>,
    facing: Option<Facing>,
}

#[derive(Debug, Clone, Copy)]
struct Heading {
    angles: [f32; 2],
    relative: [bool; 2],
}

fn is_reachable([x, y, z]: [f64; 3]) -> bool {
    x.abs() < FARTHEST && z.abs() < FARTHEST && y.abs() < HIGHEST
}

fn toward(from: [f64; 3], to: [f64; 3]) -> [f32; 2] {
    let [x, y, z]: [f64; 3] = std::array::from_fn(|axis| to[axis] - from[axis]);
    let pitch = -atan2_degrees(y, x.hypot(z));
    let yaw = atan2_degrees(z, x) - 90.0;
    [wrap(yaw as f32), wrap(pitch as f32)]
}

impl Goal {
    fn place(&self, own: [f32; 2], eyes: f64) -> Place {
        let [x, y, z] = self.pos;
        let [yaw, pitch] = match self.facing {
            Some(facing) => toward([x, y + eyes, z], facing.point),
            None => self.turn.map_or(own, |turn| turn.angles.map(wrap)),
        };
        Place {
            pos: self.pos,
            yaw,
            pitch: pitch.clamp(-STEEPEST, STEEPEST),
            kept: self.kept,
        }
    }
}

async fn leap(host: &mut Host<'_, '_>, goal: Goal, eyes: f64) {
    let session = &mut *host.session;
    let awaited = session.awaiting_teleport.map(|(id, _)| id);
    let id = ids::alloc(&mut session.next_teleport_id, awaited);
    let (x, y, z) = session.player.pos;
    let from = [x, y, z];
    let own = [session.player.yaw, session.player.pitch];
    let place = goal.place(own, eyes);
    let mut relatives = 0;
    let shown = std::array::from_fn(|axis| {
        if !goal.kept[axis] {
            return goal.pos[axis];
        }
        relatives |= RELATIVE_AXES[axis];
        goal.pos[axis] - from[axis]
    });
    let turn: [f32; 2] = std::array::from_fn(|side| match goal.turn {
        Some(turn) if !turn.relative[side] => wrap(turn.angles[side]),
        turn => {
            relatives |= RELATIVE_TURNS[side];
            turn.map_or(0.0, |turn| wrap(turn.angles[side] - own[side]))
        }
    });
    let [x, y, z] = place.pos;
    (session.view.x, session.view.y, session.view.z) = (x, y, z);
    session.view.flags |= ON_GROUND;
    session.player.pos = (x, y, z);
    session.player.yaw = place.yaw;
    session.player.pitch = place.pitch;
    session.awaiting_teleport = Some((id, session.player.pos));
    let registry = &session.registry;
    registry.set_position(session.uuid, x, y, z, true);
    publish_orientation(session);
    info!(player = %session.player.name, x, y, z, "joueur téléporté");
    let position = player_position_payload(id, shown, [0.0; 3], turn[0], turn[1], relatives);
    host.send(PLAYER_POSITION, &position).await;
    if let Some(facing) = goal.facing {
        let look = look_at_payload(facing.point, facing.entity);
        host.send(PLAYER_LOOK_AT, &look).await;
    }
    host.lost =
        host.lost || follow_player(host.stream, host.framing, State::Play, host.session).await;
}

impl Call {
    async fn travellers(&self) -> Result<Vec<Being>, Fault> {
        match self.given::<&Selector>("targets") {
            Some(_) => self.entities("targets").await,
            None => Ok(vec![self.myself(Wanted::Entities).await?]),
        }
    }

    async fn facing(&self) -> Result<Option<Facing>, Fault> {
        if let Some(place) = self.given::<&Coordinates>("facingLocation") {
            return Ok(Some(Facing {
                point: place.centered(&self.source.bearings()),
                entity: None,
            }));
        }
        if self.given::<&Selector>("facingEntity").is_none() {
            return Ok(None);
        }
        let being = self.entity("facingEntity").await?;
        let eyes = self.given("facingAnchor").unwrap_or(false);
        Ok(Some(Facing {
            point: if eyes { being.eye() } else { being.pos },
            entity: Some((being.id, eyes)),
        }))
    }

    async fn carry(&self, being: &Being, goal: Goal, until: Instant) -> Result<(), Fault> {
        if !is_reachable(goal.pos) {
            return Err(Fault::new("commands.teleport.invalidPosition"));
        }
        let eyes = if self.source.eyes == 0.0 {
            0.0
        } else {
            being.eyes
        };
        let leaping = self.realm.visit(being, move |host| {
            Box::pin(async move { leap(host, goal, eyes).await })
        });
        match leaping {
            Some(leaping) => leaping.wait(until).await,
            None => {
                let place = goal.place([being.yaw, being.pitch], eyes);
                self.realm.shift(being, place).await;
            }
        }
        Ok(())
    }
}

fn arrival(kind: &str, travellers: &[Being]) -> Component {
    let key = format!("commands.teleport.success.{kind}");
    match travellers {
        [only] => Component::translate(format!("{key}.single")).with(only.shown()),
        many => Component::translate(format!("{key}.multiple")).with(Arg::Int(many.len() as i32)),
    }
}

pub(super) async fn teleport(call: &Call) -> Outcome {
    let travellers = call.travellers().await?;
    let until = Instant::now() + PATIENCE;
    if call.given::<&Selector>("destination").is_some() {
        let destination = call.entity("destination").await?;
        for being in &travellers {
            let goal = Goal {
                pos: destination.pos,
                kept: [false; 3],
                turn: Some(Heading {
                    angles: [destination.yaw, destination.pitch],
                    relative: [false; 2],
                }),
                facing: None,
            };
            call.carry(being, goal, until).await?;
        }
        call.announce(&arrival("entity", &travellers).with(destination.shown()));
        return Ok(travellers.len() as i32);
    }
    let location: &Coordinates = call.need("location")?;
    let from = call.source.bearings();
    let (pos, kept) = (location.centered(&from), location.has_relative());
    let turn = call.given::<&Turn>("rotation").map(|turn| Heading {
        angles: turn.from(&from).into(),
        relative: [turn.yaw.relative, turn.pitch.relative],
    });
    let goal = Goal {
        pos,
        kept,
        turn,
        facing: call.facing().await?,
    };
    for being in &travellers {
        call.carry(being, goal, until).await?;
    }
    let shown = pos.map(|axis| text(format!("{axis:.6}")));
    call.announce(
        &shown
            .into_iter()
            .fold(arrival("location", &travellers), Component::with),
    );
    Ok(travellers.len() as i32)
}
