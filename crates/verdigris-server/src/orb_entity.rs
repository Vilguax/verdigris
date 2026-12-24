mod census;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tracing::debug;
use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::{
    Aabb, EntityDataValue, World, quantize_velocity, set_entity_data_payload,
    take_item_entity_payload,
};

use crate::frame_arc;
use crate::item_physics::Body;
use crate::orb_physics::{Drift, Fate, Magnet};
use crate::presence::{Presence, surroundings_loaded, unit};
use crate::registry::{PlayerRegistry, Watcher};
use crate::teleport::{next_rand, seed_rng};

pub const ORB_ENTITY_TYPE: i32 = 50;
const VALUE_INDEX: u8 = 8;
const VALUES: [i32; 11] = [2477, 1237, 617, 307, 149, 73, 37, 17, 7, 3, 1];
const LIFETIME: i32 = 6000;
const AWARD_SPREAD: f64 = 0.2;
const AWARD_LIFT: f64 = 0.4;
const AWARD_MERGE_REACH: f64 = 0.5;
const MERGE_REACH: f64 = 0.5;
const MERGE_PERIOD: i32 = 20;
pub(crate) const MERGE_STRIDE: i32 = 40;

struct Orb {
    presence: Presence,
    drift: Drift,
    value: i32,
    count: i32,
    age: i32,
    tick_count: i32,
    needs_sync: bool,
}

struct Store {
    orbs: BTreeMap<i32, Orb>,
    rng: u64,
    tick: u64,
}

pub struct ExperienceOrbs {
    store: Mutex<Store>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Absorbed {
    pub id: i32,
    pub value: i32,
    pub emptied: bool,
}

pub(crate) fn split(points: i32) -> Vec<i32> {
    let mut left = points;
    let mut values = Vec::new();
    for value in VALUES {
        while left >= value {
            left -= value;
            values.push(value);
        }
    }
    values
}

fn value_frame(id: i32, value: i32) -> Option<Arc<[u8]>> {
    let data = [(VALUE_INDEX, EntityDataValue::VarInt(value))];
    frame_arc(
        play_cb::SET_ENTITY_DATA,
        &set_entity_data_payload(id, &data),
    )
}

impl Store {
    fn insert(&mut self, pos: [f64; 3], velocity: [f64; 3], value: i32) {
        let drift = Drift::new(pos, quantize_velocity(velocity));
        let presence = Presence::new(ORB_ENTITY_TYPE, &drift.body, &mut self.rng);
        let id = presence.id();
        debug!(entity = id, value, "orbe d'expérience");
        self.orbs.insert(
            id,
            Orb {
                presence,
                drift,
                value,
                count: 1,
                age: 0,
                tick_count: 0,
                needs_sync: false,
            },
        );
    }

    fn leave(&mut self, pos: [f64; 3], value: i32, lane: Option<i32>) {
        let around = Aabb { min: pos, max: pos }.inflate([AWARD_MERGE_REACH; 3]);
        let twin = self.orbs.iter_mut().find(|(id, orb)| {
            orb.value == value
                && lane.is_some_and(|lane| (**id - lane) % MERGE_STRIDE == 0)
                && around.intersects(&orb.drift.body.bounds())
        });
        if let Some((_, orb)) = twin {
            orb.count = orb.count.saturating_add(1);
            orb.age = 0;
            return;
        }
        let mut spread = || (unit(&mut self.rng) * 2.0 - 1.0) * AWARD_SPREAD;
        let (vx, vz) = (spread(), spread());
        let velocity = [vx, unit(&mut self.rng) * AWARD_LIFT, vz];
        self.insert(pos, velocity, value);
    }

    fn remove(&mut self, id: i32) {
        if let Some(orb) = self.orbs.remove(&id) {
            orb.presence.broadcast(orb.presence.removal_frame());
        }
    }

    fn merge_around(&mut self, id: i32) {
        let Some(orb) = self.orbs.get(&id) else {
            return;
        };
        let reach = orb.drift.body.bounds().inflate([MERGE_REACH; 3]);
        let twins: Vec<i32> = self
            .orbs
            .iter()
            .filter(|&(&other, twin)| {
                other != id
                    && twin.value == orb.value
                    && (other - id) % MERGE_STRIDE == 0
                    && reach.intersects(&twin.drift.body.bounds())
            })
            .map(|(&other, _)| other)
            .collect();
        for other in twins {
            let Some((count, age)) = self.orbs.get(&other).map(|twin| (twin.count, twin.age))
            else {
                continue;
            };
            if let Some(orb) = self.orbs.get_mut(&id) {
                orb.count = orb.count.saturating_add(count);
                orb.age = orb.age.min(age);
            }
            self.remove(other);
        }
    }

    fn tick(&mut self, watchers: &[Watcher<'_>], world: &World) {
        self.tick += 1;
        let magnets: Vec<Magnet> = watchers.iter().filter_map(Watcher::magnet).collect();
        let ids: Vec<i32> = self.orbs.keys().copied().collect();
        for id in ids {
            let tick = self.tick;
            let Some(orb) = self.orbs.get_mut(&id) else {
                continue;
            };
            let value = orb.value;
            let simulated = orb
                .presence
                .update_viewers(&orb.drift.body, watchers, tick, |id| value_frame(id, value));
            orb.presence.synchronize(&orb.drift.body, orb.needs_sync);
            orb.needs_sync = false;
            if !simulated || !surroundings_loaded(&orb.drift.body, world) {
                continue;
            }
            orb.tick_count = orb.tick_count.wrapping_add(1);
            if orb.tick_count % MERGE_PERIOD == 1 {
                self.merge_around(id);
            }
            if !self.drift(id, &magnets, world) {
                self.remove(id);
            }
        }
    }

    fn drift(&mut self, id: i32, magnets: &[Magnet], world: &World) -> bool {
        let Some(orb) = self.orbs.get_mut(&id) else {
            return false;
        };
        let rng = &mut self.rng;
        let fate = orb.drift.tick(
            magnets,
            &|[x, y, z]| i32::from(world.state_at(x, y, z)),
            &mut || unit(rng),
        );
        orb.needs_sync = fate == Fate::Shoved;
        orb.age += 1;
        fate != Fate::Gone && orb.age < LIFETIME
    }
}

impl ExperienceOrbs {
    pub(crate) fn bodies(&self) -> Vec<(i32, Body)> {
        let store = self.lock();
        let bodies = store.orbs.iter().map(|(&id, orb)| (id, orb.drift.body));
        bodies.collect()
    }

    pub(crate) fn batter(&self, id: i32, amount: f32, push: [f64; 3]) {
        let mut store = self.lock();
        if let Some(orb) = store.orbs.get_mut(&id) {
            orb.needs_sync = true;
            if !orb.drift.batter(amount, push) {
                store.remove(id);
            }
        }
    }

    pub fn new() -> Self {
        ExperienceOrbs {
            store: Mutex::new(Store {
                orbs: BTreeMap::new(),
                rng: seed_rng(),
                tick: 0,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub fn points(&self) -> i32 {
        let store = self.lock();
        store.orbs.values().map(|orb| orb.value * orb.count).sum()
    }

    pub fn award(&self, pos: [f64; 3], points: i32) {
        let mut store = self.lock();
        for value in split(points) {
            let lane = (next_rand(&mut store.rng) % MERGE_STRIDE as u64) as i32;
            store.leave(pos, value, Some(lane));
        }
    }

    pub(crate) fn leave(&self, pos: [f64; 3], value: i32, lane: Option<i32>) {
        self.lock().leave(pos, value, lane);
    }

    pub fn tick(&self, registry: &PlayerRegistry, world: &World) {
        registry.with_watchers(|watchers| {
            let mut store = self.lock();
            if !store.orbs.is_empty() {
                store.tick(watchers, world);
            }
        });
    }

    pub fn absorb(&self, area: &Aabb, collector: i32) -> Option<Absorbed> {
        let mut store = self.lock();
        let reached: Vec<i32> = store
            .orbs
            .iter()
            .filter(|(_, orb)| {
                orb.presence.is_shown_to(collector, store.tick)
                    && area.intersects(&orb.drift.body.bounds())
            })
            .map(|(&id, _)| id)
            .collect();
        if reached.is_empty() {
            return None;
        }
        let pick = next_rand(&mut store.rng) as usize % reached.len();
        let id = reached[pick];
        let orb = store.orbs.get_mut(&id)?;
        orb.count -= 1;
        let absorbed = Absorbed {
            id,
            value: orb.value,
            emptied: orb.count <= 0,
        };
        let others = Some(collector);
        let taken = take_item_entity_payload(id, collector, 1);
        orb.presence
            .broadcast_except(others, frame_arc(play_cb::TAKE_ITEM_ENTITY, &taken));
        if absorbed.emptied
            && let Some(orb) = store.orbs.remove(&id)
        {
            orb.presence
                .broadcast_except(others, orb.presence.removal_frame());
        }
        Some(absorbed)
    }
}

#[cfg(test)]
mod tests {
    use verdigris_protocol::GameMode;

    use super::*;
    use crate::presence::scene::{ids, packets, scene};

    const REACH: Aabb = Aabb {
        min: [-1.0, -61.0, -1.0],
        max: [2.0, -58.0, 2.0],
    };
    const APART: [f64; 3] = [20.5, -60.0, 20.5];

    fn run(registry: &PlayerRegistry, world: &World, ticks: usize) {
        for _ in 0..ticks {
            registry.orbs.tick(registry, world);
        }
    }

    fn put(registry: &PlayerRegistry, pos: [f64; 3], value: i32) {
        registry.orbs.lock().insert(pos, [0.0; 3], value);
    }

    fn contents(registry: &PlayerRegistry) -> Vec<(i32, i32)> {
        let store = registry.orbs.lock();
        store.orbs.values().map(|o| (o.value, o.count)).collect()
    }

    #[test]
    fn points_split_into_the_official_sizes() {
        assert_eq!(split(1), [1]);
        assert_eq!(split(5), [3, 1, 1]);
        assert_eq!(split(100), [73, 17, 7, 3]);
        assert_eq!(split(5000), [2477, 2477, 37, 7, 1, 1]);
        assert!(split(0).is_empty() && split(-7).is_empty());
    }

    #[test]
    fn an_award_leaves_from_the_point_within_official_speeds() {
        let (registry, _world, _) = scene(0);
        let (mut low, mut high) = ([f64::MAX; 3], [f64::MIN; 3]);
        for index in 0..1000 {
            let from = [f64::from(index) * 3.0, 70.25, -8.5];
            registry.drop_experience(from, 1);
            let mut store = registry.orbs.lock();
            let (_, orb) = store.orbs.pop_first().unwrap();
            assert_eq!(orb.drift.body.pos, from);
            for (axis, speed) in orb.drift.body.velocity.into_iter().enumerate() {
                low[axis] = low[axis].min(speed);
                high[axis] = high[axis].max(speed);
            }
        }
        for (axis, (least, most)) in [(-0.2, 0.2), (0.0, 0.4), (-0.2, 0.2)]
            .into_iter()
            .enumerate()
        {
            let margin = 0.05 * (most - least);
            assert!(low[axis] >= least - 1.0e-4 && low[axis] < least + margin);
            assert!(high[axis] <= most + 1.0e-4 && high[axis] > most - margin);
        }
    }

    #[test]
    fn awards_on_one_point_join_without_losing_a_point() {
        let (registry, _world, _) = scene(0);
        for _ in 0..500 {
            registry.drop_experience([0.5, -60.0, 0.5], 3);
        }
        let found = contents(&registry);
        assert!(found.iter().all(|&(value, _)| value == 3));
        assert_eq!(found.iter().map(|(_, count)| count).sum::<i32>(), 500);
        assert!(found.len() < 400, "{}", found.len());
    }

    #[test]
    fn neighbours_of_one_value_merge_forty_ids_apart() {
        let (registry, world, _channels) = scene(1);
        for _ in 0..100 {
            put(&registry, APART, 7);
        }
        put(&registry, APART, 3);
        run(&registry, &world, 1);
        let store = registry.orbs.lock();
        let sevens: Vec<(i32, i32)> = store
            .orbs
            .iter()
            .filter(|(_, orb)| orb.value == 7)
            .map(|(id, orb)| (id % MERGE_STRIDE, orb.count))
            .collect();
        let mut lanes: Vec<i32> = sevens.iter().map(|(lane, _)| *lane).collect();
        lanes.sort_unstable();
        lanes.dedup();
        assert_eq!(lanes.len(), sevens.len());
        assert!(sevens.len() <= 40);
        assert_eq!(sevens.iter().map(|(_, count)| count).sum::<i32>(), 100);
        assert_eq!(store.orbs.len(), sevens.len() + 1);
    }

    #[test]
    fn an_orb_expires_after_five_minutes() {
        let (registry, world, mut channels) = scene(1);
        put(&registry, APART, 1);
        run(&registry, &world, 1);
        let shown = ids(&packets(&mut channels[0]));
        assert_eq!(shown[..4], [0x00, 0x01, 0x65, 0x00]);
        run(&registry, &world, 5998);
        assert_eq!(contents(&registry), [(1, 1)]);
        packets(&mut channels[0]);
        run(&registry, &world, 1);
        assert!(contents(&registry).is_empty());
        assert_eq!(ids(&packets(&mut channels[0])), [0x4E]);
    }

    #[test]
    fn a_stacked_orb_is_absorbed_one_share_at_a_time() {
        let (registry, world, mut channels) = scene(2);
        put(&registry, [0.5, -60.0, 0.5], 17);
        for orb in registry.orbs.lock().orbs.values_mut() {
            orb.count = 2;
        }
        run(&registry, &world, 1);
        assert_eq!(registry.orbs.absorb(&REACH, 1), None);
        run(&registry, &world, 1);
        for channel in &mut channels {
            packets(channel);
        }
        assert_eq!(
            registry.orbs.absorb(&REACH.offset([9.0, 0.0, 0.0]), 1),
            None
        );
        for (emptied, seen) in [(false, &[0x7F][..]), (true, &[0x7F, 0x4E])] {
            let orb = registry.orbs.absorb(&REACH, 1).unwrap();
            assert_eq!((orb.value, orb.emptied), (17, emptied));
            assert_eq!(ids(&packets(&mut channels[1])), seen);
            assert!(packets(&mut channels[0]).is_empty());
        }
        assert_eq!(registry.orbs.absorb(&REACH, 1), None);
    }

    #[test]
    fn a_spectator_attracts_nothing() {
        for (mode, pulled) in [(GameMode::Spectator, false), (GameMode::Survival, true)] {
            let (registry, world, _channels) = scene(1);
            registry.set_gamemode(1, mode.game_type());
            put(&registry, [4.5, -60.0, 0.5], 1);
            run(&registry, &world, 10);
            let store = registry.orbs.lock();
            let orb = store.orbs.values().next().unwrap();
            assert_eq!(orb.drift.body.pos[0] < 4.5, pulled);
        }
    }
}
