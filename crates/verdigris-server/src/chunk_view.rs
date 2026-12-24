use tracing::{error, info};

use verdigris_protocol::{
    GameMode, MAX_VIEW_DISTANCE, MIN_VIEW_DISTANCE, chunk_batch_finished_payload,
    chunk_batch_start_payload, chunk_coord, chunks_to_forget, forget_level_chunk_payload,
    set_chunk_cache_center_payload,
};

use crate::chunk_flow::{Packet, Place};
use crate::registry::PlayerRegistry;
use crate::rules::Rule;
use crate::transport::ClientStream as TcpStream;
use crate::{Framing, PlayerView, Session, State, play_cb, trace_packet, write_packet};

pub const DEFAULT_VIEW_DISTANCE: i32 = 10;
pub const DEFAULT_SIMULATION_DISTANCE: i32 = 10;
const NO_SIMULATION: i32 = -2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Distances {
    pub view: i32,
    pub simulation: i32,
}

impl Default for Distances {
    fn default() -> Self {
        Distances {
            view: DEFAULT_VIEW_DISTANCE,
            simulation: DEFAULT_SIMULATION_DISTANCE,
        }
    }
}

pub fn view_within_bounds(distance: i32) -> i32 {
    distance.clamp(MIN_VIEW_DISTANCE, MAX_VIEW_DISTANCE)
}

pub fn simulation_within_bounds(distance: i32) -> i32 {
    distance.clamp(NO_SIMULATION, MAX_VIEW_DISTANCE)
}

impl Distances {
    pub fn new(view: i32, simulation: i32) -> Self {
        Distances {
            view: view_within_bounds(view),
            simulation: simulation_within_bounds(simulation),
        }
    }

    pub fn granted(&self, requested: i8) -> i32 {
        i32::from(requested).clamp(MIN_VIEW_DISTANCE, self.view)
    }
}

pub(crate) async fn follow_player(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    session: &mut Session<'_>,
) -> bool {
    session.view.chunk_changed()
        && (announce_center(stream, framing, state, &mut session.view).await
            || renew_view(stream, framing, state, session).await)
}

pub(crate) async fn announce_center(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    view: &mut PlayerView,
) -> bool {
    view.center = (chunk_coord(view.x), chunk_coord(view.z));
    let center = set_chunk_cache_center_payload(view.center.0, view.center.1);
    write_packet(
        stream,
        framing,
        state,
        play_cb::SET_CHUNK_CACHE_CENTER,
        &center,
    )
    .await
    .is_err()
}

pub(crate) async fn change_distance(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    session: &mut Session<'_>,
    requested: i8,
) -> bool {
    session.player.view_distance = requested;
    let granted = session.registry.distances().granted(requested);
    if granted == session.view.distance {
        return false;
    }
    session.view.distance = granted;
    renew_view(stream, framing, state, session).await
}

async fn renew_view(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    session: &mut Session<'_>,
) -> bool {
    let view = &mut session.view;
    let forget = chunks_to_forget(view.center, view.distance, &view.sent);
    session.registry.forget_chunks(session.uuid, &forget);
    for &(x, z) in &forget {
        let payload = forget_level_chunk_payload(x, z);
        if write_packet(
            stream,
            framing,
            state,
            play_cb::FORGET_LEVEL_CHUNK,
            &payload,
        )
        .await
        .is_err()
        {
            return true;
        }
        view.sent.remove(&(x, z));
    }
    view.flow.aim(view.center, view.distance, &view.sent);
    view.flow.grow(session.world);
    info!(
        center_x = view.center.0,
        center_z = view.center.1,
        distance = view.distance,
        forgotten = forget.len(),
        "vue du joueur mise à jour"
    );
    false
}

pub(crate) fn explores(registry: &PlayerRegistry, mode: GameMode) -> bool {
    mode != GameMode::Spectator || registry.rules.allows(Rule::SpectatorsGenerateChunks)
}

pub(crate) fn prepare_chunks(framing: &Framing, session: &mut Session<'_>) {
    let flow = &mut session.view.flow;
    flow.explores = explores(&session.registry, session.player.mode);
    if let Some(choice) = flow.choose() {
        session.registry.expect_chunks(session.uuid, &choice.places);
        flow.encode(session.world, *framing, choice);
    }
    flow.grow(session.world);
    flow.queue_up();
}

pub(crate) async fn serve_chunks(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    session: &mut Session<'_>,
    batch: Vec<(Place, Packet)>,
) -> bool {
    let flow = &mut session.view.flow;
    flow.landed(batch.iter().map(|(place, _)| *place));
    let (kept, late): (Vec<_>, Vec<_>) =
        batch.into_iter().partition(|(place, _)| flow.wants(*place));
    let places =
        |part: &[(Place, Packet)]| -> Vec<Place> { part.iter().map(|(place, _)| *place).collect() };
    let served = places(&kept);
    session
        .registry
        .settle_chunks(session.uuid, &served, &places(&late));
    if kept.is_empty() {
        return false;
    }
    let start = chunk_batch_start_payload();
    if write_packet(stream, framing, state, play_cb::CHUNK_BATCH_START, &start)
        .await
        .is_err()
    {
        return true;
    }
    for ((x, z), packet) in kept {
        let (size, packet) = match packet {
            Ok(packet) => packet,
            Err(err) => {
                error!(x, z, erreur = %err, "chunk impossible à encoder");
                return true;
            }
        };
        trace_packet("paquet émis", state, play_cb::LEVEL_CHUNK_WITH_LIGHT, size);
        if stream.write_all(&packet).await.is_err() {
            return true;
        }
        session.view.sent.insert((x, z));
    }
    session.view.flow.opened();
    let finished = chunk_batch_finished_payload(served.len() as i32);
    write_packet(
        stream,
        framing,
        state,
        play_cb::CHUNK_BATCH_FINISHED,
        &finished,
    )
    .await
    .is_err()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_gets_its_own_distance_up_to_the_one_of_the_server() {
        let distances = Distances::new(12, 5);
        for (requested, granted) in [
            (i8::MIN, 2),
            (-1, 2),
            (0, 2),
            (1, 2),
            (2, 2),
            (7, 7),
            (12, 12),
            (13, 12),
            (i8::MAX, 12),
        ] {
            assert_eq!(distances.granted(requested), granted, "demande {requested}");
        }
    }

    #[test]
    fn only_a_spectator_stops_exploring_and_only_without_the_rule() {
        for (allowed, mode, expected) in [
            (1, GameMode::Spectator, true),
            (0, GameMode::Spectator, false),
            (0, GameMode::Creative, true),
        ] {
            let rule = Rule::SpectatorsGenerateChunks;
            let registry = PlayerRegistry::new("", 20).with_rule(rule, allowed);
            assert_eq!(explores(&registry, mode), expected, "{allowed} {mode:?}");
        }
    }
}
