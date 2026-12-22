use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};

use crate::play::BlockPos;

pub const MAX_TICKS_PER_ROUND: usize = 65_536;
pub const HIGHEST_PRIORITY: i8 = -3;
pub const LOWEST_PRIORITY: i8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedTick {
    pub x: u8,
    pub y: i16,
    pub z: u8,
    pub kind: u16,
    pub delay: i32,
    pub priority: i8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedTicks {
    pub blocks: Vec<SavedTick>,
    pub fluids: Vec<SavedTick>,
}

impl SavedTicks {
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty() && self.fluids.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Tick {
    pub pos: BlockPos,
    pub kind: u16,
}

#[derive(Default)]
struct ChunkTicks {
    asleep: Vec<SavedTick>,
    awake: BTreeMap<(i64, i8, i64), Tick>,
    waiting: HashSet<Tick>,
}

impl ChunkTicks {
    fn first_due(&self, now: i64) -> Option<(i8, i64)> {
        let (&(due, priority, order), _) = self.awake.first_key_value()?;
        (due <= now).then_some((priority, order))
    }

    fn pop(&mut self) -> Option<Tick> {
        let (_, tick) = self.awake.pop_first()?;
        self.waiting.remove(&tick);
        Some(tick)
    }

    fn wake(&mut self, chunk: (i32, i32), now: i64) {
        let asleep = std::mem::take(&mut self.asleep);
        let count = asleep.len() as i64;
        for (index, saved) in asleep.into_iter().enumerate() {
            let key = (
                now + i64::from(saved.delay),
                saved.priority,
                index as i64 - count,
            );
            self.awake.insert(key, tick_at(chunk, &saved));
        }
    }

    fn save(&self, now: i64) -> Vec<SavedTick> {
        let mut awake: Vec<(i64, SavedTick)> = self
            .awake
            .iter()
            .map(|(&(due, priority, order), tick)| {
                let saved = SavedTick {
                    x: tick.pos.x.rem_euclid(16) as u8,
                    y: tick.pos.y as i16,
                    z: tick.pos.z.rem_euclid(16) as u8,
                    kind: tick.kind,
                    delay: (due - now).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
                    priority,
                };
                (order, saved)
            })
            .collect();
        awake.sort_by_key(|&(order, _)| order);
        self.asleep
            .iter()
            .copied()
            .chain(awake.into_iter().map(|(_, saved)| saved))
            .collect()
    }
}

fn tick_at(chunk: (i32, i32), saved: &SavedTick) -> Tick {
    Tick {
        pos: BlockPos {
            x: chunk.0 * 16 + i32::from(saved.x),
            y: i32::from(saved.y),
            z: chunk.1 * 16 + i32::from(saved.z),
        },
        kind: saved.kind,
    }
}

fn chunk_of(pos: BlockPos) -> (i32, i32) {
    (pos.x.div_euclid(16), pos.z.div_euclid(16))
}

#[derive(Default)]
pub struct TickQueue {
    chunks: HashMap<(i32, i32), ChunkTicks>,
    round: HashSet<Tick>,
}

impl TickQueue {
    fn restore(&mut self, chunk: (i32, i32), saved: Vec<SavedTick>) {
        if saved.is_empty() {
            return;
        }
        let ticks = self.chunks.entry(chunk).or_default();
        for saved in saved {
            if ticks.waiting.insert(tick_at(chunk, &saved)) {
                ticks.asleep.push(saved);
            }
        }
    }

    fn schedule(&mut self, tick: Tick, due: i64, priority: i8, order: i64) -> bool {
        let ticks = self.chunks.entry(chunk_of(tick.pos)).or_default();
        let added = ticks.waiting.insert(tick);
        if added {
            let priority = priority.clamp(HIGHEST_PRIORITY, LOWEST_PRIORITY);
            ticks.awake.insert((due, priority, order), tick);
        }
        added
    }

    pub fn is_waiting(&self, pos: BlockPos, kind: u16) -> bool {
        self.chunks
            .get(&chunk_of(pos))
            .is_some_and(|ticks| ticks.waiting.contains(&Tick { pos, kind }))
    }

    pub fn runs_this_round(&self, pos: BlockPos, kind: u16) -> bool {
        self.round.contains(&Tick { pos, kind })
    }

    pub fn eager_chunks(&self, now: i64) -> Vec<(i32, i32)> {
        self.chunks
            .iter()
            .filter(|(_, ticks)| !ticks.asleep.is_empty() || ticks.first_due(now).is_some())
            .map(|(&chunk, _)| chunk)
            .collect()
    }

    pub fn collect(&mut self, now: i64, limit: usize, chunks: &[(i32, i32)]) -> Vec<Tick> {
        let mut heads = BinaryHeap::new();
        for &chunk in chunks {
            let Some(ticks) = self.chunks.get_mut(&chunk) else {
                continue;
            };
            ticks.wake(chunk, now);
            if let Some(head) = ticks.first_due(now) {
                heads.push(Reverse((head, chunk)));
            }
        }
        let mut round = Vec::new();
        while round.len() < limit
            && let Some(Reverse((_, chunk))) = heads.pop()
        {
            let Some(ticks) = self.chunks.get_mut(&chunk) else {
                continue;
            };
            round.extend(ticks.pop());
            if let Some(head) = ticks.first_due(now) {
                heads.push(Reverse((head, chunk)));
            }
            if ticks.waiting.is_empty() {
                self.chunks.remove(&chunk);
            }
        }
        self.round = round.iter().copied().collect();
        round
    }

    pub fn started(&mut self, tick: Tick) {
        self.round.remove(&tick);
    }

    pub fn len(&self) -> usize {
        self.chunks.values().map(|ticks| ticks.waiting.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    fn save(&self, chunk: (i32, i32), now: i64) -> Vec<SavedTick> {
        self.chunks
            .get(&chunk)
            .map(|ticks| ticks.save(now))
            .unwrap_or_default()
    }
}

#[derive(Default)]
pub struct WorldTicks {
    pub blocks: TickQueue,
    pub fluids: TickQueue,
    pub now: i64,
    next_order: i64,
}

impl WorldTicks {
    pub fn schedule_block(&mut self, pos: BlockPos, block: u16, delay: i64, priority: i8) -> bool {
        let order = self.take_order();
        let tick = Tick { pos, kind: block };
        self.blocks
            .schedule(tick, self.now + delay, priority, order)
    }

    pub fn schedule_fluid(&mut self, pos: BlockPos, fluid: u16, delay: i64) -> bool {
        let order = self.take_order();
        let tick = Tick { pos, kind: fluid };
        self.fluids.schedule(tick, self.now + delay, 0, order)
    }

    fn take_order(&mut self) -> i64 {
        let order = self.next_order;
        self.next_order += 1;
        order
    }

    pub fn restore(&mut self, chunk: (i32, i32), saved: SavedTicks) {
        self.blocks.restore(chunk, saved.blocks);
        self.fluids.restore(chunk, saved.fluids);
    }

    pub fn save(&self, chunk: (i32, i32)) -> SavedTicks {
        SavedTicks {
            blocks: self.blocks.save(chunk, self.now),
            fluids: self.fluids.save(chunk, self.now),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: i32, z: i32) -> BlockPos {
        BlockPos { x, y: 64, z }
    }

    fn run(ticks: &mut WorldTicks, now: i64) -> Vec<(i32, u16)> {
        ticks.now = now;
        let chunks = ticks.blocks.eager_chunks(now);
        ticks
            .blocks
            .collect(now, MAX_TICKS_PER_ROUND, &chunks)
            .into_iter()
            .map(|tick| (tick.pos.x, tick.kind))
            .collect()
    }

    #[test]
    fn a_waiting_tick_is_never_moved() {
        let mut ticks = WorldTicks::default();
        assert!(ticks.schedule_block(at(0, 0), 7, 10, 0));
        assert!(!ticks.schedule_block(at(0, 0), 7, 1, -3));
        assert!(ticks.schedule_block(at(0, 0), 8, 1, 0));
        assert!(ticks.blocks.is_waiting(at(0, 0), 7));
        assert_eq!(run(&mut ticks, 1), [(0, 8)]);
        assert_eq!(run(&mut ticks, 9), []);
        assert_eq!(run(&mut ticks, 10), [(0, 7)]);
        assert!(!ticks.blocks.is_waiting(at(0, 0), 7));
        assert!(ticks.blocks.is_empty());
    }

    #[test]
    fn one_chunk_sorts_by_due_time_then_priority_then_order() {
        let mut ticks = WorldTicks::default();
        ticks.schedule_block(at(1, 0), 1, 5, 0);
        ticks.schedule_block(at(2, 0), 1, 5, -1);
        ticks.schedule_block(at(3, 0), 1, 4, 3);
        ticks.schedule_block(at(4, 0), 1, 5, 0);
        ticks.schedule_block(at(5, 0), 1, 5, -9);
        let order = [(3, 1), (5, 1), (2, 1), (1, 1), (4, 1)];
        assert_eq!(run(&mut ticks, 6), order);
    }

    #[test]
    fn chunks_compare_priority_and_order_but_not_due_time() {
        let mut ticks = WorldTicks::default();
        ticks.schedule_block(at(0, 0), 1, 5, 0);
        ticks.schedule_block(at(16, 0), 1, 2, 0);
        ticks.schedule_block(at(1, 0), 1, 1, 0);
        ticks.schedule_block(at(17, 0), 1, 3, -2);
        assert_eq!(
            run(&mut ticks, 9),
            [(16, 1), (17, 1), (1, 1), (0, 1)],
            "la priorite cachee derriere un tick plus ancien attend son tour"
        );
    }

    #[test]
    fn the_rest_of_a_full_round_keeps_its_due_time() {
        let mut ticks = WorldTicks::default();
        for x in 0..5 {
            ticks.schedule_block(at(x, 0), 1, 1, 0);
        }
        ticks.now = 1;
        let first = ticks.blocks.collect(1, 3, &[(0, 0)]);
        assert_eq!(first.len(), 3);
        assert!(ticks.blocks.runs_this_round(at(0, 0), 1));
        ticks.blocks.started(first[0]);
        assert!(!ticks.blocks.runs_this_round(at(0, 0), 1));
        assert!(ticks.schedule_block(at(0, 0), 1, 0, -3));
        assert_eq!(run(&mut ticks, 1), [(0, 1), (3, 1), (4, 1)]);
    }

    #[test]
    fn a_silent_chunk_keeps_its_ticks() {
        let mut ticks = WorldTicks::default();
        ticks.schedule_block(at(0, 0), 1, 1, 0);
        ticks.schedule_block(at(16, 0), 1, 1, 0);
        let round = ticks.blocks.collect(5, 10, &[(1, 0)]);
        assert_eq!(round.len(), 1);
        assert_eq!(run(&mut ticks, 6), [(0, 1)]);
    }

    #[test]
    fn saved_ticks_sleep_until_the_chunk_runs_and_go_first() {
        let mut ticks = WorldTicks::default();
        let saved = |x, delay, priority| SavedTick {
            x,
            y: 64,
            z: 0,
            kind: 1,
            delay,
            priority,
        };
        let list = vec![saved(3, 2, 0), saved(1, 2, 0), saved(3, 9, 0)];
        ticks.restore(
            (0, 0),
            SavedTicks {
                blocks: list.clone(),
                fluids: Vec::new(),
            },
        );
        ticks.now = 100;
        assert!(!ticks.schedule_block(at(1, 0), 1, 0, 0));
        assert!(ticks.schedule_block(at(5, 0), 1, 2, 0));
        let mut kept = list[..2].to_vec();
        kept.push(saved(5, 2, 0));
        assert_eq!(ticks.save((0, 0)).blocks, kept);

        assert_eq!(ticks.blocks.collect(100, 10, &[(0, 0)]), []);
        ticks.now = 101;
        kept.iter_mut().for_each(|tick| tick.delay = 1);
        assert_eq!(ticks.save((0, 0)).blocks, kept);
        assert_eq!(run(&mut ticks, 102), [(3, 1), (1, 1), (5, 1)]);
        assert!(ticks.save((0, 0)).is_empty());
    }

    #[test]
    fn negative_chunks_round_trip() {
        let mut ticks = WorldTicks::default();
        let pos = BlockPos {
            x: -1,
            y: -64,
            z: -17,
        };
        ticks.schedule_fluid(pos, 2, 5);
        let saved = ticks.save((-1, -2));
        assert_eq!((saved.fluids[0].x, saved.fluids[0].z), (15, 15));
        let mut other = WorldTicks::default();
        other.restore((-1, -2), saved);
        assert!(other.fluids.is_waiting(pos, 2));
        assert_eq!(other.fluids.eager_chunks(5), [(-1, -2)]);
        assert_eq!(other.fluids.collect(5, 10, &[(-1, -2)]), []);
        assert!(other.fluids.eager_chunks(9).is_empty());
        assert_eq!(
            other.fluids.collect(10, 10, &[(-1, -2)]),
            [Tick { pos, kind: 2 }]
        );
    }
}
