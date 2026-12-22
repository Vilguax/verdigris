use std::sync::OnceLock;

use crate::feature::palette::{physics_of_state, state_count};
use crate::feature::region::Heightmap;
use crate::feature::states::StateSet;

const COLUMNS: usize = 256;
const MAPS: [Heightmap; 4] = [
    Heightmap::WorldSurface,
    Heightmap::OceanFloor,
    Heightmap::MotionBlocking,
    Heightmap::MotionBlockingNoLeaves,
];

fn slot(map: Heightmap) -> usize {
    match map {
        Heightmap::WorldSurface | Heightmap::WorldSurfaceWg => 0,
        Heightmap::OceanFloor | Heightmap::OceanFloorWg => 1,
        Heightmap::MotionBlocking => 2,
        Heightmap::MotionBlockingNoLeaves => 3,
    }
}

fn matched_maps() -> &'static [u8] {
    static T: OnceLock<Vec<u8>> = OnceLock::new();
    T.get_or_init(|| {
        let tagged = |tag: &str| {
            StateSet::blocks(&[tag]).unwrap_or_else(|e| panic!("heightmap block tag {tag}: {e}"))
        };
        let motion = tagged("#blocks_motion_in_heightmap");
        let no_leaves = tagged("#blocks_motion_in_heightmap_no_leaves");
        (0..state_count() as u32)
            .map(|state| {
                let physics = physics_of_state(state);
                let fluid = physics.fluid != 0;
                u8::from(!physics.is_air())
                    | u8::from(motion.contains(state)) << 1
                    | u8::from(motion.contains(state) || fluid) << 2
                    | u8::from(no_leaves.contains(state) || fluid) << 3
            })
            .collect()
    })
}

pub(crate) fn stops(map: Heightmap, state: u16) -> bool {
    matches(state, slot(map))
}

fn matches(state: u16, slot: usize) -> bool {
    matched_maps()
        .get(state as usize)
        .is_some_and(|bits| bits >> slot & 1 != 0)
}

#[derive(Clone)]
pub(crate) struct LiveHeightmaps {
    min_y: i32,
    maps: [Vec<i32>; 4],
}

impl LiveHeightmaps {
    pub(crate) fn empty(min_y: i32) -> Self {
        Self {
            min_y,
            maps: MAPS.map(|_| vec![min_y; COLUMNS]),
        }
    }

    pub(crate) fn scan(states: &[u16], min_y: i32, height: usize) -> Self {
        let mut out = Self::empty(min_y);
        for (col, column) in states.chunks_exact(height).enumerate() {
            for (slot, map) in out.maps.iter_mut().enumerate() {
                map[col] = first_free(column, slot, min_y, height);
            }
        }
        out
    }

    pub(crate) fn values(&self, map: Heightmap) -> &[i32] {
        &self.maps[slot(map)]
    }

    pub(crate) fn update(&mut self, col: usize, y: i32, column: &[u16]) {
        let index = (y - self.min_y) as usize;
        for (slot, map) in self.maps.iter_mut().enumerate() {
            let free = map[col];
            if y < free - 1 {
                continue;
            }
            if matches(column[index], slot) {
                map[col] = free.max(y + 1);
            } else if y == free - 1 {
                map[col] = first_free(column, slot, self.min_y, index);
            }
        }
    }
}

fn first_free(column: &[u16], slot: usize, min_y: i32, end: usize) -> i32 {
    column[..end]
        .iter()
        .rposition(|state| matches(*state, slot))
        .map_or(min_y, |j| min_y + j as i32 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::palette::default_state_id;

    fn id(name: &str) -> u16 {
        default_state_id(name).unwrap() as u16
    }

    #[test]
    fn placing_raises_and_clearing_lowers_only_the_maps_that_match() {
        let (stone, water, leaves) = (id("stone"), id("water"), id("oak_leaves"));
        let mut states = vec![0u16; 384 * COLUMNS];
        states[..10].fill(stone);
        states[10..13].fill(water);
        let mut maps = LiveHeightmaps::scan(&states, -64, 384);
        let read = |maps: &LiveHeightmaps| MAPS.map(|m| maps.values(m)[0]);
        assert_eq!(read(&maps), [-51, -54, -51, -51]);

        states[20] = leaves;
        maps.update(0, -44, &states[..384]);
        assert_eq!(read(&maps), [-43, -43, -43, -51]);

        states[20] = id("short_grass");
        maps.update(0, -44, &states[..384]);
        assert_eq!(read(&maps), [-43, -54, -51, -51]);

        states[5] = 0;
        maps.update(0, -59, &states[..384]);
        assert_eq!(read(&maps), [-43, -54, -51, -51]);

        states[..384].fill(0);
        maps.update(0, -44, &states[..384]);
        assert_eq!(read(&maps)[0], -64);
    }
}
