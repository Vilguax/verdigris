use std::collections::{HashSet, VecDeque};
use std::pin::Pin;
use std::sync::{Arc, LazyLock};

use tokio::sync::{AcquireError, OwnedSemaphorePermit, Semaphore};
use tokio::task::{JoinError, JoinSet};

use verdigris_protocol::{World, chunks_to_load, in_view, write_chunk_payload};

use crate::{Framing, WriteError, frame_packet, play_cb};

pub(crate) type Place = (i32, i32);
pub(crate) type Packet = Result<(usize, Vec<u8>), WriteError>;

const FIRST_PACE: f32 = 9.0;
const SLOWEST_PACE: f32 = 0.01;
const FASTEST_PACE: f32 = 64.0;
const OPEN_BATCHES: u32 = 10;
const AHEAD: usize = 64;
const PLACES_PER_LANE: usize = 3;
const MOST_PLACES_PER_LANE: usize = 8;

static SPARE_CORES: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(crate::chunk_gen_permits())));
static LANES: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(crate::chunk_gen_permits().div_ceil(2))));

type LaneRequest =
    Pin<Box<dyn Future<Output = Result<OwnedSemaphorePermit, AcquireError>> + Send + Sync>>;

pub(crate) enum News {
    Grown,
    Lane,
    Encoded(Vec<(Place, Packet)>),
}

pub(crate) struct Choice {
    pub(crate) places: Vec<Place>,
    lanes: Vec<OwnedSemaphorePermit>,
}

pub(crate) struct ChunkFlow {
    center: Place,
    distance: i32,
    queue: VecDeque<Place>,
    growing: JoinSet<Place>,
    started: HashSet<Place>,
    grown: HashSet<Place>,
    encoding: JoinSet<(usize, Vec<(Place, Packet)>)>,
    encoded: Vec<(usize, Vec<(Place, Packet)>)>,
    coming: HashSet<Place>,
    request: Option<LaneRequest>,
    lane: Option<OwnedSemaphorePermit>,
    due: bool,
    pace: f32,
    quota: f32,
    open: u32,
    answered: bool,
    pub(crate) explores: bool,
}

impl ChunkFlow {
    pub(crate) fn new() -> Self {
        ChunkFlow {
            center: (0, 0),
            distance: 0,
            queue: VecDeque::new(),
            growing: JoinSet::new(),
            started: HashSet::new(),
            grown: HashSet::new(),
            encoding: JoinSet::new(),
            encoded: Vec::new(),
            coming: HashSet::new(),
            request: None,
            lane: None,
            due: true,
            pace: FIRST_PACE,
            quota: FIRST_PACE,
            open: 0,
            answered: false,
            explores: true,
        }
    }

    pub(crate) fn aim(&mut self, center: Place, distance: i32, sent: &HashSet<Place>) {
        self.center = center;
        self.distance = distance;
        self.queue = chunks_to_load(center, distance, sent)
            .into_iter()
            .filter(|place| !self.coming.contains(place))
            .collect();
        self.grown.retain(|&place| in_view(center, distance, place));
    }

    pub(crate) fn wants(&self, place: Place) -> bool {
        in_view(self.center, self.distance, place)
    }

    pub(crate) fn is_encoding(&self) -> bool {
        !self.encoding.is_empty()
    }

    pub(crate) fn grow(&mut self, world: &Arc<World>) {
        if !self.explores {
            let here = |place: &Place| world.is_chunk_loaded(place.0, place.1);
            let (near, absent): (VecDeque<Place>, VecDeque<Place>) =
                self.queue.drain(..).partition(here);
            self.queue = near;
            self.queue.extend(absent);
        }
        for &place in self.queue.iter().take(AHEAD) {
            if !self.explores && !world.is_chunk_loaded(place.0, place.1) {
                return;
            }
            if self.started.contains(&place) || self.grown.contains(&place) {
                continue;
            }
            let spare = if self.started.is_empty() {
                None
            } else {
                match Arc::clone(&SPARE_CORES).try_acquire_owned() {
                    Ok(spare) => Some(spare),
                    Err(_) => return,
                }
            };
            let world = Arc::clone(world);
            self.growing.spawn_blocking(move || {
                let _spare = spare;
                world.chunk(place.0, place.1);
                place
            });
            self.started.insert(place);
        }
    }

    pub(crate) fn refill(&mut self) {
        self.quota = (self.quota + self.pace).min(self.pace.max(1.0));
        self.due = true;
    }

    pub(crate) fn answer(&mut self, pace: f32) {
        self.pace = if pace.is_nan() {
            SLOWEST_PACE
        } else {
            pace.clamp(SLOWEST_PACE, FASTEST_PACE)
        };
        self.open = self.open.saturating_sub(1);
        self.answered = true;
    }

    fn ready(&self) -> usize {
        let most_open = if self.answered { OPEN_BATCHES } else { 1 };
        if !self.due || self.is_encoding() || self.open >= most_open {
            return 0;
        }
        let allowed = self.queue.iter().take(self.quota as usize);
        allowed
            .take_while(|place| self.grown.contains(place))
            .count()
    }

    pub(crate) fn queue_up(&mut self) {
        if self.request.is_none() && self.lane.is_none() && self.ready() > 0 {
            self.request = Some(Box::pin(Arc::clone(&LANES).acquire_owned()));
        }
    }

    pub(crate) fn choose(&mut self) -> Option<Choice> {
        let first = self.lane.take()?;
        let ready = self.ready();
        if ready == 0 {
            return None;
        }
        let mut lanes = vec![first];
        while lanes.len() * PLACES_PER_LANE < ready
            && let Ok(lane) = Arc::clone(&LANES).try_acquire_owned()
        {
            lanes.push(lane);
        }
        let count = ready.min(lanes.len() * MOST_PLACES_PER_LANE);
        self.due = count < ready;
        let places: Vec<Place> = self.queue.drain(..count).collect();
        self.quota -= count as f32;
        for place in &places {
            self.grown.remove(place);
            self.coming.insert(*place);
        }
        Some(Choice { places, lanes })
    }

    pub(crate) fn encode(&mut self, world: &Arc<World>, framing: Framing, choice: Choice) {
        let share = choice.places.len().div_ceil(choice.lanes.len());
        let parts = choice.places.chunks(share);
        for (rank, (part, lane)) in parts.zip(choice.lanes).enumerate() {
            let (part, world) = (part.to_vec(), Arc::clone(world));
            self.encoding.spawn_blocking(move || {
                let _lane = lane;
                let packets = part
                    .into_iter()
                    .map(|place| (place, encode_chunk(&world, &framing, place)));
                (rank, packets.collect())
            });
        }
    }

    pub(crate) fn landed(&mut self, places: impl Iterator<Item = Place>) {
        for place in places {
            self.coming.remove(&place);
        }
    }

    pub(crate) fn opened(&mut self) {
        self.open += 1;
    }

    pub(crate) async fn news(&mut self) -> Result<News, JoinError> {
        loop {
            tokio::select! {
                Some(grown) = self.growing.join_next() => {
                    let place = grown?;
                    self.started.remove(&place);
                    if self.wants(place) {
                        self.grown.insert(place);
                    }
                    return Ok(News::Grown);
                }
                Some(lane) = granted(&mut self.request) => {
                    self.request = None;
                    self.lane = lane.ok();
                    return Ok(News::Lane);
                }
                Some(part) = self.encoding.join_next() => {
                    self.encoded.push(part?);
                    if self.encoding.is_empty() {
                        self.encoded.sort_by_key(|(rank, _)| *rank);
                        let parts = self.encoded.drain(..).flat_map(|(_, packets)| packets);
                        return Ok(News::Encoded(parts.collect()));
                    }
                }
                else => std::future::pending().await,
            }
        }
    }
}

async fn granted(
    request: &mut Option<LaneRequest>,
) -> Option<Result<OwnedSemaphorePermit, AcquireError>> {
    match request {
        Some(request) => Some(request.await),
        None => None,
    }
}

fn encode_chunk(world: &World, framing: &Framing, (x, z): Place) -> Packet {
    let column = world.chunk(x, z);
    let mut payload = Vec::new();
    write_chunk_payload(x, z, &column.lock().unwrap(), &mut payload);
    let packet = frame_packet(framing, play_cb::LEVEL_CHUNK_WITH_LIGHT, &payload)?;
    Ok((payload.len(), packet))
}

#[cfg(test)]
mod tests {
    use tokio::time::{Duration, timeout};

    use super::*;

    const PATIENCE: Duration = Duration::from_secs(20);

    struct Bench {
        flow: ChunkFlow,
        world: Arc<World>,
    }

    impl Bench {
        fn aimed(center: Place, distance: i32) -> Bench {
            let mut flow = ChunkFlow::new();
            flow.aim(center, distance, &HashSet::new());
            let world = Arc::new(World::flat().unwrap());
            Bench { flow, world }
        }

        async fn grown(mut self) -> Bench {
            while self.flow.grown.len() < self.flow.queue.len().min(AHEAD) {
                self.flow.grow(&self.world);
                let news = timeout(PATIENCE, self.flow.news()).await.unwrap();
                assert!(matches!(news.unwrap(), News::Grown));
            }
            self
        }

        async fn chosen(&mut self) -> Choice {
            loop {
                if let Some(choice) = self.flow.choose() {
                    return choice;
                }
                self.flow.queue_up();
                let news = timeout(PATIENCE, self.flow.news()).await.unwrap();
                assert!(matches!(news.unwrap(), News::Grown | News::Lane));
            }
        }

        async fn batch(&mut self) -> Vec<Place> {
            let choice = self.chosen().await;
            let chosen = choice.places.clone();
            self.flow
                .encode(&self.world, Framing::Compressed(256), choice);
            assert!(self.flow.is_encoding() && self.flow.ready() == 0);
            loop {
                match self.flow.news().await.unwrap() {
                    News::Grown | News::Lane => {}
                    News::Encoded(packets) => {
                        let places: Vec<Place> = packets.iter().map(|(place, _)| *place).collect();
                        assert!(packets.iter().all(|(_, packet)| packet.is_ok()));
                        assert_eq!(places, chosen);
                        self.flow.landed(places.iter().copied());
                        self.flow.opened();
                        return places;
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn the_whole_view_leaves_once_from_the_nearest_to_the_farthest() {
        let mut bench = Bench::aimed((3, -2), 6);
        let expected = chunks_to_load((3, -2), 6, &HashSet::new());
        let mut received = Vec::new();
        while received.len() < expected.len() {
            bench = bench.grown().await;
            let batch = bench.batch().await;
            assert!(batch.len() <= FASTEST_PACE as usize);
            received.extend(batch);
            bench.flow.answer(FASTEST_PACE);
            bench.flow.refill();
        }
        assert_eq!(received, expected);
        assert!(bench.flow.queue.is_empty() && bench.flow.coming.is_empty());
        assert_eq!(bench.flow.ready(), 0);
    }

    #[tokio::test]
    async fn a_new_client_gets_one_batch_until_it_answers() {
        let mut bench = Bench::aimed((0, 0), 5).grown().await;
        let mut first = bench.batch().await.len();
        assert!((1..=FIRST_PACE as usize).contains(&first));
        for _ in 0..5 {
            bench.flow.refill();
            assert_eq!(bench.flow.ready(), 0, "pas de réponse");
        }
        for _ in 0..OPEN_BATCHES {
            bench.flow.answer(2.0);
            bench.flow.refill();
            first += bench.batch().await.len();
        }
        bench.flow.open = OPEN_BATCHES;
        bench.flow.refill();
        assert_eq!(bench.flow.ready(), 0, "trop de lots ouverts");
        assert!(first <= FIRST_PACE as usize + 2 * OPEN_BATCHES as usize);
    }

    #[tokio::test]
    async fn the_pace_asked_by_the_client_is_kept_within_bounds() {
        let mut flow = ChunkFlow::new();
        for (asked, kept) in [
            (f32::NAN, SLOWEST_PACE),
            (f32::NEG_INFINITY, SLOWEST_PACE),
            (0.0, SLOWEST_PACE),
            (0.25, 0.25),
            (30.0, 30.0),
            (f32::INFINITY, FASTEST_PACE),
        ] {
            flow.answer(asked);
            assert_eq!(flow.pace.to_bits(), kept.to_bits(), "{asked}");
        }
        flow.answer(0.25);
        flow.quota = 0.0;
        let turns = [0.25, 0.5, 0.75, 1.0, 1.0].map(|quota: f32| {
            flow.refill();
            flow.quota.to_bits() == quota.to_bits()
        });
        assert_eq!(turns, [true; 5]);
    }

    #[tokio::test]
    async fn a_player_who_leaves_and_returns_never_gets_a_chunk_twice() {
        let mut bench = Bench::aimed((0, 0), 2).grown().await;
        let choice = bench.chosen().await;
        let places = choice.places.clone();
        bench
            .flow
            .encode(&bench.world, Framing::Compressed(256), choice);
        bench.flow.aim((500, 500), 2, &HashSet::new());
        assert!(places.iter().all(|&place| !bench.flow.wants(place)));
        assert!(bench.flow.grown.is_empty());
        bench.flow.aim((0, 0), 2, &HashSet::new());
        for place in &places {
            assert!(bench.flow.wants(*place));
            assert!(!bench.flow.queue.contains(place));
        }
        bench.flow.landed(places.iter().copied());
        bench.flow.aim((0, 0), 2, &places.iter().copied().collect());
        let left = chunks_to_load((0, 0), 2, &places.iter().copied().collect());
        assert_eq!(bench.flow.queue, left);
    }

    #[tokio::test]
    async fn a_watcher_who_may_not_explore_only_gets_what_is_there() {
        let mut bench = Bench::aimed((0, 0), 3);
        let known = [(2, 1), (-1, 0)];
        for (x, z) in known {
            bench.world.chunk(x, z);
        }
        bench.flow.explores = false;
        while bench.flow.grown.len() < known.len() {
            bench.flow.grow(&bench.world);
            let news = timeout(PATIENCE, bench.flow.news()).await.unwrap();
            assert!(matches!(news.unwrap(), News::Grown));
        }
        bench.flow.grow(&bench.world);
        assert_eq!(bench.world.loaded_len(), known.len());
        let mut received = bench.batch().await;
        received.sort();
        assert_eq!(received, [(-1, 0), (2, 1)]);
        bench.flow.explores = true;
        bench.flow.grow(&bench.world);
        let news = timeout(PATIENCE, bench.flow.news()).await.unwrap();
        assert!(matches!(news.unwrap(), News::Grown));
        assert!(bench.world.loaded_len() > known.len());
    }
}
