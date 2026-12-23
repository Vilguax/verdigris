use std::collections::VecDeque;
use std::sync::{Arc, LazyLock};

use tokio::runtime::Handle;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::{JoinHandle, spawn_blocking};
use tracing::{error, info};

use verdigris_protocol::{
    MAX_VIEW_DISTANCE, MIN_VIEW_DISTANCE, World, chunk_batch_finished_payload,
    chunk_batch_start_payload, chunk_coord, chunks_to_forget, chunks_to_load,
    forget_level_chunk_payload, set_chunk_cache_center_payload, write_chunk_payload,
};

use crate::registry::PlayerRegistry;
use crate::transport::ClientStream as TcpStream;
use crate::{
    Framing, PlayerView, Session, State, WriteError, frame_packet, play_cb, trace_packet,
    write_packet,
};

pub const DEFAULT_VIEW_DISTANCE: i32 = 10;
pub const DEFAULT_SIMULATION_DISTANCE: i32 = 10;
const NO_SIMULATION: i32 = -2;
const YIELD_STRIDE: usize = 8;
const MOST_AHEAD: usize = 16;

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

pub(crate) async fn send_view(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    view: &mut PlayerView,
    world: &Arc<World>,
    registry: Option<(&PlayerRegistry, u128)>,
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
        || send_difference(stream, framing, state, view, world, registry).await
}

pub(crate) async fn follow_player(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    session: &mut Session<'_>,
) -> bool {
    session.view.chunk_changed()
        && send_view(
            stream,
            framing,
            state,
            &mut session.view,
            session.world,
            Some((&*session.registry, session.uuid)),
        )
        .await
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
    send_difference(
        stream,
        framing,
        state,
        &mut session.view,
        session.world,
        Some((&*session.registry, session.uuid)),
    )
    .await
}

async fn send_difference(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    view: &mut PlayerView,
    world: &Arc<World>,
    registry: Option<(&PlayerRegistry, u128)>,
) -> bool {
    let forget = chunks_to_forget(view.center, view.distance, &view.sent);
    let load = chunks_to_load(view.center, view.distance, &view.sent);
    if let Some((registry, uuid)) = registry {
        registry.sync_sent_chunks(uuid, &forget, &load);
    }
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
    if !load.is_empty() && send_batch(stream, framing, state, view, world, &load).await {
        return true;
    }
    info!(
        center_x = view.center.0,
        center_z = view.center.1,
        distance = view.distance,
        forgotten = forget.len(),
        loaded = load.len(),
        "chunks mis à jour"
    );
    false
}

static SPARE_CORES: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(crate::chunk_gen_permits())));
static ENCODERS: LazyLock<Semaphore> =
    LazyLock::new(|| Semaphore::new(crate::chunk_gen_permits().div_ceil(2)));

type Prepared = JoinHandle<Result<(usize, Vec<u8>), WriteError>>;

struct Preparation<'a> {
    world: &'a Arc<World>,
    framing: Framing,
    waiting: std::slice::Iter<'a, (i32, i32)>,
    started: VecDeque<((i32, i32), Prepared)>,
}

impl<'a> Preparation<'a> {
    fn new(world: &'a Arc<World>, framing: Framing, load: &'a [(i32, i32)]) -> Self {
        Preparation {
            world,
            framing,
            waiting: load.iter(),
            started: VecDeque::new(),
        }
    }

    fn start(&mut self, spare: Option<OwnedSemaphorePermit>) {
        if let Some(&(x, z)) = self.waiting.next() {
            let world = Arc::clone(self.world);
            let framing = self.framing;
            let task = spawn_blocking(move || {
                let _spare = spare;
                let column = world.chunk(x, z);
                let _encoder = Handle::current().block_on(ENCODERS.acquire());
                let mut payload = Vec::new();
                write_chunk_payload(x, z, &column.lock().unwrap(), &mut payload);
                let packet = frame_packet(&framing, play_cb::LEVEL_CHUNK_WITH_LIGHT, &payload)?;
                Ok((payload.len(), packet))
            });
            self.started.push_back(((x, z), task));
        }
    }

    fn next(&mut self) -> Option<((i32, i32), Prepared)> {
        if self.started.is_empty() {
            self.start(None);
        }
        while self.started.len() < MOST_AHEAD
            && !self.waiting.as_slice().is_empty()
            && let Ok(spare) = Arc::clone(&SPARE_CORES).try_acquire_owned()
        {
            self.start(Some(spare));
        }
        self.started.pop_front()
    }
}

async fn send_batch(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    view: &mut PlayerView,
    world: &Arc<World>,
    load: &[(i32, i32)],
) -> bool {
    let start = chunk_batch_start_payload();
    if write_packet(stream, framing, state, play_cb::CHUNK_BATCH_START, &start)
        .await
        .is_err()
    {
        return true;
    }
    let mut preparation = Preparation::new(world, *framing, load);
    while let Some(((x, z), task)) = preparation.next() {
        let (size, packet) = match task.await {
            Ok(Ok(prepared)) => prepared,
            Ok(Err(err)) => {
                error!(x, z, erreur = %err, "chunk impossible à encoder");
                return true;
            }
            Err(err) => {
                error!(x, z, erreur = %err, "génération de chunk interrompue");
                return true;
            }
        };
        trace_packet("paquet émis", state, play_cb::LEVEL_CHUNK_WITH_LIGHT, size);
        if stream.write_all(&packet).await.is_err() {
            return true;
        }
        view.sent.insert((x, z));
        if view.sent.len().is_multiple_of(YIELD_STRIDE) {
            tokio::task::yield_now().await;
        }
    }
    let finished = chunk_batch_finished_payload(load.len() as i32);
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

    #[tokio::test]
    async fn chunks_come_in_the_asked_order_even_without_a_spare_core() {
        let world = Arc::new(World::flat().unwrap());
        let load: Vec<(i32, i32)> = (0..3 * MOST_AHEAD as i32).map(|n| (n % 7, -n)).collect();
        let every_core = crate::chunk_gen_permits() as u32;
        for busy in [false, true] {
            let held = if busy {
                Some(SPARE_CORES.acquire_many(every_core).await.unwrap())
            } else {
                None
            };
            let mut preparation = Preparation::new(&world, Framing::Compressed(256), &load);
            let mut order = Vec::new();
            while let Some((place, task)) = preparation.next() {
                let (size, packet) = task.await.unwrap().unwrap_or_else(|err| panic!("{err}"));
                assert!(size > 0 && !packet.is_empty());
                assert!(preparation.started.len() < MOST_AHEAD);
                assert!(!busy || preparation.started.is_empty());
                order.push(place);
            }
            assert_eq!(order, load);
            drop(held);
        }
    }
}
