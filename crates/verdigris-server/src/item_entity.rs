mod census;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tracing::debug;
use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::{
    Aabb, BlockPos, ItemStack, World, item_entity_data_payload, quantize_velocity,
    take_item_entity_payload,
};

use crate::frame_arc;
use crate::item_hazards::Wear;
use crate::item_physics::{Body, ITEM_SIZE, cell, step};
use crate::item_slot::slot_of;
use crate::player::ItemSlot;
use crate::presence::{Presence, distance_squared, surroundings_loaded, unit};
use crate::registry::{PlayerRegistry, Watcher};
use crate::teleport::{next_rand, seed_rng};

pub const ITEM_ENTITY_TYPE: i32 = 72;
const LIFETIME: i32 = 6000;
const NEVER: i32 = 32_767;
const THROW_DELAY: i32 = 40;
const IMPULSE_SQUARED: f64 = 0.01;
const THROW_SPEED: f64 = 0.3;
const HAND_DROP: f64 = 0.3;
const BURST_SPEED: f64 = 0.5;
const BURST_LIFT: f64 = 0.2;
const SCATTER_SPREAD: f64 = 0.114_85;
const BLOCK_DROP_DELAY: i32 = 10;
const BLOCK_DROP_SPREAD: f64 = 0.25;
const BLOCK_DROP_SPEED: f64 = 0.1;
const BLOCK_DROP_LIFT: f64 = 0.2;
const VOID_DEPTH: f64 = 64.0;
const MERGE_REACH: [f64; 3] = [0.5, 0.0, 0.5];

struct ItemEntity {
    presence: Presence,
    stack: ItemStack,
    body: Body,
    wear: Wear,
    age: i32,
    pickup_delay: i32,
    tick_count: i32,
    needs_sync: bool,
    owner: Option<u128>,
}

impl ItemEntity {
    fn joins(&self, other: &ItemEntity) -> bool {
        other.pickup_delay != NEVER
            && self.owner == other.owner
            && mergeable(&self.stack, &other.stack)
    }
}

struct Store {
    items: BTreeMap<i32, ItemEntity>,
    rng: u64,
    tick: u64,
}

pub struct ItemEntities {
    store: Mutex<Store>,
}

pub struct Taken {
    pub amount: i32,
    pub aftermath: Option<Arc<[u8]>>,
}

fn count_of(stack: &ItemStack) -> i32 {
    match stack {
        ItemStack::Empty => 0,
        ItemStack::Item { count, .. } => *count,
    }
}

fn with_count(stack: ItemStack, count: i32) -> ItemStack {
    match stack {
        ItemStack::Item {
            item, components, ..
        } if count > 0 => ItemStack::with_components(item, count, components),
        _ => ItemStack::Empty,
    }
}

fn mergeable(a: &ItemStack, b: &ItemStack) -> bool {
    count_of(a) + count_of(b) <= stack_limit(a) && with_count(a.clone(), count_of(b)) == *b
}

fn throw_velocity(yaw: f32, pitch: f32, rng: &mut u64) -> [f64; 3] {
    let yaw = f64::from(yaw).to_radians();
    let pitch = f64::from(pitch).to_radians();
    let angle = unit(rng) * std::f64::consts::TAU;
    let radius = 0.02 * unit(rng);
    let lift = (unit(rng) - unit(rng)) * 0.1;
    [
        -yaw.sin() * pitch.cos() * THROW_SPEED + angle.cos() * radius,
        -pitch.sin() * THROW_SPEED + 0.1 + lift,
        yaw.cos() * pitch.cos() * THROW_SPEED + angle.sin() * radius,
    ]
}

fn burst_velocity(rng: &mut u64) -> [f64; 3] {
    let speed = BURST_SPEED * unit(rng);
    let angle = unit(rng) * std::f64::consts::TAU;
    [angle.cos() * speed, BURST_LIFT, angle.sin() * speed]
}

fn stack_frame(id: i32, stack: &ItemStack) -> Option<Arc<[u8]>> {
    frame_arc(
        play_cb::SET_ENTITY_DATA,
        &item_entity_data_payload(id, stack),
    )
}

impl ItemEntity {
    fn simulate(&mut self, id: i32, world: &World, rng: &mut u64) -> bool {
        self.tick_count = self.tick_count.wrapping_add(1);
        self.pickup_delay = (self.pickup_delay - 1).max(0);
        let before = self.body;
        let state = |[x, y, z]: [i32; 3]| i32::from(world.state_at(x, y, z));
        step(
            &mut self.body,
            self.tick_count.wrapping_add(id),
            &state,
            &mut || unit(rng),
        );
        let travelled = std::array::from_fn(|axis| self.body.pos[axis] - before.pos[axis]);
        let intact = self.wear.endure(&before.bounds(), travelled, &state);
        self.age += 1;
        if distance_squared(self.body.velocity, before.velocity) > IMPULSE_SQUARED {
            self.needs_sync = true;
        }
        intact
            && self.age < LIFETIME
            && self.body.pos[1] >= f64::from(verdigris_protocol::MIN_Y) - VOID_DEPTH
    }
}

impl Store {
    fn insert(
        &mut self,
        pos: [f64; 3],
        velocity: [f64; 3],
        stack: ItemStack,
        pickup_delay: i32,
    ) -> Option<&mut ItemEntity> {
        if count_of(&stack) <= 0 {
            return None;
        }
        let body = Body::new(pos, quantize_velocity(velocity));
        let presence = Presence::new(ITEM_ENTITY_TYPE, &body, &mut self.rng);
        let id = presence.id();
        debug!(entity = id, ?stack, "objet au sol");
        self.items.insert(
            id,
            ItemEntity {
                presence,
                wear: Wear::new(&stack),
                stack,
                body,
                age: 0,
                pickup_delay,
                tick_count: 0,
                needs_sync: false,
                owner: None,
            },
        );
        self.items.get_mut(&id)
    }

    fn drop_from_hand(
        &mut self,
        eye: [f64; 3],
        look: [f32; 2],
        stack: ItemStack,
        pickup_delay: i32,
    ) -> Option<&mut ItemEntity> {
        let velocity = throw_velocity(look[0], look[1], &mut self.rng);
        let hand = [eye[0], eye[1] - HAND_DROP, eye[2]];
        self.insert(hand, velocity, stack, pickup_delay)
    }

    fn remove(&mut self, id: i32) {
        if let Some(item) = self.items.remove(&id) {
            item.presence.broadcast(item.presence.removal_frame());
        }
    }

    fn merge_around(&mut self, id: i32) {
        let Some(item) = self.items.get(&id) else {
            return;
        };
        if count_of(&item.stack) >= stack_limit(&item.stack) {
            return;
        }
        let reach = item.body.bounds().inflate(MERGE_REACH);
        let neighbors: Vec<i32> = self
            .items
            .iter()
            .filter(|&(&other, entity)| {
                other != id && item.joins(entity) && reach.intersects(&entity.body.bounds())
            })
            .map(|(&other, _)| other)
            .collect();
        for other in neighbors {
            let (Some(a), Some(b)) = (self.items.get(&id), self.items.get(&other)) else {
                return;
            };
            if !mergeable(&a.stack, &b.stack) {
                continue;
            }
            let total = count_of(&a.stack) + count_of(&b.stack);
            let delay = a.pickup_delay.max(b.pickup_delay);
            let age = a.age.min(b.age);
            let (kept, gone) = if count_of(&b.stack) < count_of(&a.stack) {
                (id, other)
            } else {
                (other, id)
            };
            if let Some(kept_item) = self.items.get_mut(&kept) {
                kept_item.stack = with_count(kept_item.stack.clone(), total);
                kept_item.pickup_delay = delay;
                kept_item.age = age;
                let frame = stack_frame(kept, &kept_item.stack);
                kept_item.presence.broadcast(frame);
            }
            self.remove(gone);
            if gone == id {
                return;
            }
        }
    }

    fn tick(&mut self, watchers: &[Watcher<'_>], world: &World) {
        self.tick += 1;
        let ids: Vec<i32> = self.items.keys().copied().collect();
        for id in ids {
            let tick = self.tick;
            let Some(item) = self.items.get_mut(&id) else {
                continue;
            };
            let stack = &item.stack;
            let simulated = item
                .presence
                .update_viewers(&item.body, watchers, tick, |id| stack_frame(id, stack));
            item.presence.synchronize(&item.body, item.needs_sync);
            item.needs_sync = false;
            if !simulated || !surroundings_loaded(&item.body, world) {
                continue;
            }
            let from = item.body.pos.map(cell);
            if !item.simulate(id, world, &mut self.rng) {
                self.remove(id);
                continue;
            }
            let pace = if from == item.body.pos.map(cell) {
                40
            } else {
                2
            };
            if item.tick_count % pace == 0 {
                self.merge_around(id);
            }
        }
    }
}

fn stack_limit(stack: &ItemStack) -> i32 {
    match stack {
        ItemStack::Empty => 0,
        ItemStack::Item {
            item, components, ..
        } => components.max_stack_size(*item),
    }
}

impl ItemEntities {
    pub(crate) fn bodies(&self) -> Vec<(i32, Body)> {
        let store = self.lock();
        let bodies = store.items.iter().map(|(&id, item)| (id, item.body));
        bodies.collect()
    }

    pub(crate) fn batter(&self, id: i32, amount: f32, push: [f64; 3]) {
        let mut store = self.lock();
        if let Some(item) = store.items.get_mut(&id) {
            item.needs_sync = true;
            item.wear.health = (item.wear.health as f32 - amount) as i32;
            for (speed, push) in item.body.velocity.iter_mut().zip(push) {
                *speed += push;
            }
            if item.wear.health <= 0 {
                store.remove(id);
            }
        }
    }

    pub fn new() -> Self {
        ItemEntities {
            store: Mutex::new(Store {
                items: BTreeMap::new(),
                rng: seed_rng(),
                tick: 0,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn throw(&self, eye: [f64; 3], yaw: f32, pitch: f32, stack: ItemStack) {
        let mut store = self.lock();
        store.drop_from_hand(eye, [yaw, pitch], stack, THROW_DELAY);
    }

    pub(crate) fn hand(&self, eye: [f64; 3], look: [f32; 2], stack: ItemStack, owner: u128) {
        let mut store = self.lock();
        if let Some(item) = store.drop_from_hand(eye, look, stack, 0) {
            item.owner = Some(owner);
        }
    }

    pub(crate) fn flash(&self, eye: [f64; 3], look: [f32; 2], stack: ItemStack) {
        let mut store = self.lock();
        if let Some(item) = store.drop_from_hand(eye, look, stack, NEVER) {
            item.age = LIFETIME - 1;
        }
    }

    #[cfg(test)]
    pub(crate) fn lay(&self, pos: [f64; 3], stack: ItemStack) {
        self.lock().insert(pos, [0.0; 3], stack, 0);
    }

    #[cfg(test)]
    pub fn stacks(&self) -> Vec<ItemStack> {
        let store = self.lock();
        store
            .items
            .values()
            .map(|item| item.stack.clone())
            .collect()
    }

    pub fn burst(&self, eye: [f64; 3], stacks: Vec<ItemStack>) {
        let mut store = self.lock();
        for stack in stacks {
            let velocity = burst_velocity(&mut store.rng);
            store.insert(
                [eye[0], eye[1] - HAND_DROP, eye[2]],
                velocity,
                stack,
                THROW_DELAY,
            );
        }
    }

    pub fn scatter(&self, from: BlockPos, stack: ItemStack) {
        let mut store = self.lock();
        let room = 1.0 - ITEM_SIZE;
        let pos = [
            f64::from(from.x) + unit(&mut store.rng) * room + ITEM_SIZE / 2.0,
            f64::from(from.y) + unit(&mut store.rng) * room,
            f64::from(from.z) + unit(&mut store.rng) * room + ITEM_SIZE / 2.0,
        ];
        let mut left = count_of(&stack);
        while left > 0 {
            let part = left.min((next_rand(&mut store.rng) % 21) as i32 + 10);
            left -= part;
            let mut spread = || SCATTER_SPREAD * (unit(&mut store.rng) - unit(&mut store.rng));
            let velocity = [spread(), 0.2 + spread(), spread()];
            store.insert(pos, velocity, with_count(stack.clone(), part), 0);
        }
    }

    pub fn drop_from_block(&self, from: BlockPos, stack: ItemStack) {
        let pos = {
            let mut store = self.lock();
            let mut around = || (unit(&mut store.rng) * 2.0 - 1.0) * BLOCK_DROP_SPREAD;
            [
                f64::from(from.x) + 0.5 + around(),
                f64::from(from.y) + 0.5 + around() - ITEM_SIZE / 2.0,
                f64::from(from.z) + 0.5 + around(),
            ]
        };
        self.pop(pos, stack);
    }

    pub fn pop(&self, pos: [f64; 3], stack: ItemStack) {
        self.fling(pos, [0.0; 3], stack);
    }

    pub(crate) fn fling(&self, pos: [f64; 3], push: [f64; 3], stack: ItemStack) {
        let mut store = self.lock();
        let mut around = |spread: f64| (unit(&mut store.rng) * 2.0 - 1.0) * spread;
        let velocity = [
            around(BLOCK_DROP_SPEED) + push[0],
            BLOCK_DROP_LIFT + push[1],
            around(BLOCK_DROP_SPEED) + push[2],
        ];
        store.insert(pos, velocity, stack, BLOCK_DROP_DELAY);
    }

    pub fn tick(&self, registry: &PlayerRegistry, world: &World) {
        registry.with_watchers(|watchers| {
            let mut store = self.lock();
            if !store.items.is_empty() {
                store.tick(watchers, world);
            }
        });
    }

    pub fn bounds_of(&self, id: i32) -> Option<Aabb> {
        Some(self.lock().items.get(&id)?.body.bounds())
    }

    pub fn within_reach(&self, area: &Aabb, collector: i32, uuid: u128) -> Vec<i32> {
        let store = self.lock();
        store
            .items
            .iter()
            .filter(|(_, item)| {
                item.pickup_delay == 0
                    && item.owner.is_none_or(|owner| owner == uuid)
                    && item.presence.is_shown_to(collector, store.tick)
                    && area.intersects(&item.body.bounds())
            })
            .map(|(&id, _)| id)
            .collect()
    }

    pub(crate) fn loose(&self, area: &Aabb) -> Vec<(i32, ItemSlot)> {
        let store = self.lock();
        let near = store
            .items
            .iter()
            .filter(|(_, item)| item.pickup_delay == 0 && area.intersects(&item.body.bounds()));
        near.filter_map(|(&id, item)| Some((id, slot_of(item.stack.clone())?)))
            .collect()
    }

    pub(crate) fn seize(&self, id: i32, by: i32, count: i32) -> Option<ItemSlot> {
        let mut store = self.lock();
        let item = store.items.get_mut(&id)?;
        let found = slot_of(item.stack.clone())?;
        let count = count.min(found.count);
        let left = found.count - count;
        let taken = take_item_entity_payload(id, by, count);
        item.presence
            .broadcast(frame_arc(play_cb::TAKE_ITEM_ENTITY, &taken));
        if left > 0 {
            item.stack = found.with_count(left).into();
            item.presence.broadcast(stack_frame(id, &item.stack));
        } else {
            store.remove(id);
        }
        Some(found.with_count(count))
    }

    pub fn take(
        &self,
        id: i32,
        collector: i32,
        keep: impl FnOnce(ItemStack) -> ItemStack,
    ) -> Option<Taken> {
        let mut store = self.lock();
        let item = store.items.get_mut(&id)?;
        let amount = count_of(&item.stack);
        let left = keep(item.stack.clone());
        let remains = count_of(&left);
        if remains >= amount {
            return None;
        }
        item.stack = left;
        let others = Some(collector);
        let taken = take_item_entity_payload(id, collector, amount);
        item.presence
            .broadcast_except(others, frame_arc(play_cb::TAKE_ITEM_ENTITY, &taken));
        let aftermath = if remains > 0 {
            stack_frame(id, &item.stack)
        } else {
            item.presence.removal_frame()
        };
        item.presence.broadcast_except(others, aftermath.clone());
        if remains <= 0 {
            store.items.remove(&id);
        }
        Some(Taken { amount, aftermath })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use tokio::sync::mpsc::unbounded_channel;
    use verdigris_protocol::{ItemComponents, read_var_int};

    use super::*;
    use crate::presence::scene::{ids, packets, scene};

    const STONE: i32 = 1;

    fn stone(count: i32) -> ItemStack {
        ItemStack::new(STONE, count)
    }

    fn run(registry: &PlayerRegistry, world: &World, ticks: usize) {
        for _ in 0..ticks {
            registry.items.tick(registry, world);
        }
    }

    fn counts(registry: &PlayerRegistry) -> Vec<i32> {
        let store = registry.items.lock();
        store.items.values().map(|i| count_of(&i.stack)).collect()
    }

    fn put(registry: &PlayerRegistry, pos: [f64; 3], stack: ItemStack) {
        registry.items.lock().insert(pos, [0.0; 3], stack, 0);
    }

    #[test]
    fn throw_goes_where_the_player_looks() {
        let mut rng = 7;
        for _ in 0..200 {
            let [x, y, z] = throw_velocity(0.0, 0.0, &mut rng);
            assert!(x.abs() <= 0.02 && (0.0..=0.2).contains(&y) && (0.28..=0.32).contains(&z));
            let [x, _, z] = throw_velocity(90.0, 0.0, &mut rng);
            assert!((-0.32..=-0.28).contains(&x) && z.abs() <= 0.021);
            let [_, y, _] = throw_velocity(0.0, -90.0, &mut rng);
            assert!((0.3..=0.5).contains(&y));
        }
    }

    #[test]
    fn a_burst_spreads_every_stack_around_the_eyes() {
        let (registry, world, _channels) = scene(1);
        let stacks = (1..=40).map(stone).collect();
        registry.items.burst([0.5, -58.38, 0.5], stacks);
        let store = registry.items.lock();
        assert_eq!(store.items.len(), 40);
        for item in store.items.values() {
            assert_eq!(item.body.pos, [0.5, -58.38 - 0.3, 0.5]);
            assert_eq!(item.pickup_delay, 40);
            let [x, y, z] = item.body.velocity;
            assert!((y - 0.2).abs() < 1e-3 && x.hypot(z) < 0.501);
        }
        let sides = |axis: usize| {
            let ahead = store.items.values();
            ahead.filter(|item| item.body.velocity[axis] > 0.0).count()
        };
        assert!((5..35).contains(&sides(0)) && (5..35).contains(&sides(2)));
        drop(store);
        run(&registry, &world, 1);
        assert_eq!(counts(&registry).iter().sum::<i32>(), 820);
    }

    #[test]
    fn a_thrown_item_appears_lands_and_synchronizes_for_everyone() {
        let (registry, world, mut channels) = scene(2);
        registry.items.throw([0.5, -58.38, 0.5], 0.0, 0.0, stone(5));
        run(&registry, &world, 1);
        for channel in &mut channels {
            let found = packets(channel);
            assert_eq!(ids(&found)[..4], [0x00, 0x01, 0x65, 0x00]);
        }
        run(&registry, &world, 60);
        for channel in &mut channels {
            let found = packets(channel);
            let last = found.iter().rfind(|(id, _)| *id == 0x23).unwrap();
            let (_, read) = read_var_int(&last.1).unwrap().unwrap();
            let y = f64::from_be_bytes(last.1[read + 9..read + 17].try_into().unwrap());
            assert_eq!(y, -60.0);
            assert_eq!(*last.1.last().unwrap(), 1);
            assert!(ids(&found).contains(&0x67));
        }
    }

    #[test]
    fn a_late_viewer_receives_the_resting_item_and_a_leaver_loses_it() {
        let (registry, world, _channels) = scene(1);
        put(&registry, [0.5, -60.0, 3.5], stone(5));
        run(&registry, &world, 30);
        let (sender, mut late) = unbounded_channel();
        registry.register(9, 90, (0.5, -60.0, 0.5), "Tard".to_owned(), 1, 0, sender);
        registry.update_sent_chunks(9, &HashSet::from([(0, 0)]));
        registry.activate(9);
        run(&registry, &world, 1);
        assert_eq!(ids(&packets(&mut late))[..4], [0x00, 0x01, 0x65, 0x00]);
        registry.set_position(9, 500.0, -60.0, 0.5, true);
        run(&registry, &world, 1);
        assert!(ids(&packets(&mut late)).contains(&0x4E));
        assert_eq!(counts(&registry), [5]);
    }

    #[test]
    fn items_move_up_to_the_simulation_distance() {
        for (distance, height) in [(1, -50.0), (2, -60.0)] {
            let (registry, world, _channels) = scene(1);
            let registry = registry.with_distances(10, distance);
            put(&registry, [40.5, -50.0, 0.5], stone(1));
            run(&registry, &world, 60);
            let store = registry.items.lock();
            assert_eq!(store.items.values().next().unwrap().body.pos[1], height);
        }
    }

    #[test]
    fn neighbors_merge_up_to_a_full_stack() {
        let (registry, world, _channels) = scene(1);
        for count in [20, 30, 40] {
            put(&registry, [0.5, -60.0, 3.5], stone(count));
        }
        put(&registry, [2.5, -60.0, 3.5], stone(1));
        run(&registry, &world, 45);
        let mut found = counts(&registry);
        found.sort_unstable();
        assert_eq!(found.iter().sum::<i32>(), 91);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0], 1);
        assert!(found[2] <= 64);
    }

    #[test]
    fn different_items_never_merge() {
        let (registry, world, _channels) = scene(1);
        put(&registry, [0.5, -60.0, 3.5], stone(1));
        put(&registry, [0.5, -60.0, 3.5], ItemStack::new(2, 1));
        run(&registry, &world, 45);
        assert_eq!(counts(&registry), [1, 1]);
    }

    #[test]
    fn only_identical_components_merge_and_they_stay_with_the_stack() {
        let (registry, world, _channels) = scene(1);
        let named = |count, letter| {
            let name = ItemComponents::EMPTY.with(6, vec![8, 0, 1, letter]);
            ItemStack::with_components(STONE, count, name.unwrap())
        };
        for stack in [named(3, b'a'), named(4, b'b'), stone(5), named(6, b'a')] {
            put(&registry, [0.5, -60.0, 3.5], stack);
        }
        run(&registry, &world, 45);
        let store = registry.items.lock();
        let mut left: Vec<ItemStack> = store.items.values().map(|i| i.stack.clone()).collect();
        left.sort_by_key(count_of);
        assert_eq!(left, [named(4, b'b'), stone(5), named(9, b'a')]);
    }

    #[test]
    fn items_expire_after_five_minutes_and_fall_out_of_the_world() {
        let (registry, world, mut channels) = scene(1);
        put(&registry, [0.5, -60.0, 3.5], stone(1));
        put(&registry, [0.5, -127.0, 3.5], stone(2));
        run(&registry, &world, 40);
        assert_eq!(counts(&registry), [1]);
        run(&registry, &world, 5959);
        assert_eq!(counts(&registry), [1]);
        packets(&mut channels[0]);
        run(&registry, &world, 1);
        assert!(counts(&registry).is_empty());
        assert_eq!(ids(&packets(&mut channels[0])), [0x4E]);
    }

    #[test]
    fn an_item_nobody_sees_waits_without_ageing() {
        let (registry, world, _channels) = scene(0);
        put(&registry, [0.5, -50.0, 3.5], stone(1));
        run(&registry, &world, 50);
        let store = registry.items.lock();
        let item = store.items.values().next().unwrap();
        assert_eq!((item.age, item.body.pos[1]), (0, -50.0));
    }

    #[test]
    fn scatter_splits_large_stacks_like_vanilla() {
        let (registry, _world, _channels) = scene(0);
        let from = BlockPos { x: 3, y: -60, z: 4 };
        for _ in 0..50 {
            registry.items.scatter(from, stone(64));
            let mut store = registry.items.lock();
            let parts: Vec<i32> = store.items.values().map(|i| count_of(&i.stack)).collect();
            assert_eq!(parts.iter().sum::<i32>(), 64);
            assert!(
                parts[..parts.len() - 1]
                    .iter()
                    .all(|p| (10..=30).contains(p))
            );
            for item in store.items.values() {
                let [x, y, z] = item.body.pos;
                assert!((3.125..=3.875).contains(&x) && (4.125..=4.875).contains(&z));
                assert!((-60.0..=-59.25).contains(&y));
                assert_eq!(item.pickup_delay, 0);
            }
            store.items.clear();
        }
    }

    #[test]
    fn a_mined_block_drops_within_vanilla_bounds() {
        let (registry, _world, _) = scene(0);
        let from = BlockPos {
            x: 3,
            y: -60,
            z: -2,
        };
        for _ in 0..1000 {
            registry.items.drop_from_block(from, stone(1));
        }
        let store = registry.items.lock();
        assert_eq!(store.items.len(), 1000);
        let mut low = [f64::MAX; 5];
        let mut high = [f64::MIN; 5];
        for item in store.items.values() {
            let [x, y, z] = item.body.pos;
            let [vx, vy, vz] = item.body.velocity;
            assert!((vy - 0.2).abs() < 1.0e-4, "{vy}");
            assert_eq!(item.pickup_delay, 10);
            let measured = [x - 3.5, y + 59.625, z + 1.5, vx, vz];
            for (axis, value) in measured.into_iter().enumerate() {
                low[axis] = low[axis].min(value);
                high[axis] = high[axis].max(value);
            }
        }
        for (axis, bound) in [0.25, 0.25, 0.25, 0.1, 0.1].into_iter().enumerate() {
            assert!(low[axis] >= -bound - 1.0e-4 && low[axis] < -0.9 * bound);
            assert!(high[axis] <= bound + 1.0e-4 && high[axis] > 0.9 * bound);
        }
    }

    #[test]
    fn a_partial_pickup_keeps_the_rest_on_the_ground() {
        let (registry, world, mut channels) = scene(2);
        registry
            .items
            .throw([0.5, -58.38, 0.5], 0.0, 90.0, stone(10));
        let area = Aabb {
            min: [-1.0, -61.0, -1.0],
            max: [2.0, -58.0, 2.0],
        };
        run(&registry, &world, 39);
        assert!(registry.items.within_reach(&area, 1, 1).is_empty());
        run(&registry, &world, 1);
        let found = registry.items.within_reach(&area, 1, 1);
        assert_eq!(found.len(), 1);
        for channel in &mut channels {
            packets(channel);
        }
        assert!(registry.items.take(found[0], 1, |stack| stack).is_none());
        let taken = registry
            .items
            .take(found[0], 1, |stack| with_count(stack, 6))
            .unwrap();
        assert_eq!(taken.amount, 10);
        assert_eq!(counts(&registry), [6]);
        assert_eq!(ids(&packets(&mut channels[1])), [0x7F, 0x65]);
        assert!(packets(&mut channels[0]).is_empty());
        registry
            .items
            .take(found[0], 1, |_| ItemStack::Empty)
            .unwrap();
        assert!(counts(&registry).is_empty());
        assert_eq!(ids(&packets(&mut channels[1])), [0x7F, 0x4E]);
        assert!(
            registry
                .items
                .take(found[0], 2, |_| ItemStack::Empty)
                .is_none()
        );
    }

    #[test]
    fn a_player_cannot_reach_an_item_not_yet_shown() {
        let (registry, world, _channels) = scene(1);
        put(&registry, [0.5, -60.0, 0.5], stone(1));
        let area = Aabb {
            min: [-1.0, -61.0, -1.0],
            max: [2.0, -58.0, 2.0],
        };
        assert!(registry.items.within_reach(&area, 1, 1).is_empty());
        run(&registry, &world, 1);
        assert!(registry.items.within_reach(&area, 1, 1).is_empty());
        run(&registry, &world, 1);
        assert_eq!(registry.items.within_reach(&area, 1, 1).len(), 1);
    }
}
