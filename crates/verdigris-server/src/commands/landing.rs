use tokio::time::Instant;
use tracing::info;
use verdigris_protocol::commands::{Coordinates, Fault, Turn};
use verdigris_protocol::survival::OVERWORLD;
use verdigris_protocol::survival::packet_ids::clientbound::SET_DEFAULT_SPAWN_POSITION;
use verdigris_protocol::{Arg, Component};

use super::call::{Call, Outcome};
use super::select::Wanted;
use super::text::text;
use super::visit::PATIENCE;
use crate::broadcast_to_all;
use crate::landing::{Home, SpawnPoint, is_within};

impl Call {
    fn spawn_point(&self) -> Result<SpawnPoint, Fault> {
        let from = self.source.bearings();
        let pos = match self.given::<&Coordinates>("pos") {
            Some(place) => place.block(&from),
            None => self.source.pos.map(|axis| axis.floor() as i32),
        };
        if !is_within(pos) {
            return Err(Fault::new("argument.pos.outofbounds"));
        }
        let turn = self.given::<&Turn>("rotation");
        let (yaw, pitch) = turn.map_or((0.0, 0.0), |turn| turn.from(&from));
        Ok(SpawnPoint::new(pos, yaw, pitch))
    }
}

fn shown(point: &SpawnPoint) -> [Arg; 6] {
    let [x, y, z] = point.pos.map(Arg::Int);
    let [yaw, pitch] = [point.yaw, point.pitch].map(Arg::Float);
    [x, y, z, yaw, pitch, text(OVERWORLD)]
}

pub(super) async fn set_world_spawn(call: &Call) -> Outcome {
    let point = call.spawn_point()?;
    let registry = &call.realm.registry;
    call.realm.spawn().await;
    if registry.move_world_spawn(point) {
        let [x, y, z] = point.pos;
        info!(x, y, z, "point d'apparition du monde déplacé");
        broadcast_to_all(registry, SET_DEFAULT_SPAWN_POSITION, &point.payload());
    }
    let line = Component::translate("commands.setworldspawn.success");
    call.announce(&shown(&point).into_iter().fold(line, Component::with));
    Ok(1)
}

pub(super) async fn spawnpoint(call: &Call) -> Outcome {
    let targets = call.targets_or_myself("targets", Wanted::Players).await?;
    let point = call.spawn_point()?;
    let until = Instant::now() + PATIENCE;
    let moves = targets.iter().filter_map(|being| {
        call.realm.visit(being, move |host| {
            Box::pin(async move { host.session.player.home = Home::Forced(point) })
        })
    });
    for moved in moves.collect::<Vec<_>>() {
        moved.wait(until).await;
    }
    call.announce_count("commands.spawnpoint.success", &targets, &shown(&point));
    Ok(targets.len() as i32)
}
