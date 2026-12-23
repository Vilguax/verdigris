use std::sync::Arc;

use crate::biome::cache::{BiomeGridCache, DEFAULT_BIOME_CACHE_CAPACITY};
use crate::biome::quantize::q;
use crate::biome::search::{BiomeTree, SearchState};
use crate::df::axes::axes;
use crate::df::eval::{Mode, eval_in};
use crate::df::memo::Memo;
use crate::df::node::Node;
use crate::df::volume::contains_interpolated;

pub const QUART: i32 = 4;

pub struct BiomeSource {
    temperature: Node,
    vegetation: Node,
    continents: Node,
    erosion: Node,
    depth: Node,
    ridges: Node,
    varies_with_height: [bool; 6],
    tree: &'static BiomeTree,
    min_y: i32,
    height: usize,
    cache: BiomeGridCache,
}

impl BiomeSource {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        temperature: Node,
        vegetation: Node,
        continents: Node,
        erosion: Node,
        depth: Node,
        ridges: Node,
        min_y: i32,
        height: usize,
    ) -> Self {
        Self::with_cache_capacity(
            temperature,
            vegetation,
            continents,
            erosion,
            depth,
            ridges,
            min_y,
            height,
            DEFAULT_BIOME_CACHE_CAPACITY,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn with_cache_capacity(
        temperature: Node,
        vegetation: Node,
        continents: Node,
        erosion: Node,
        depth: Node,
        ridges: Node,
        min_y: i32,
        height: usize,
        capacity: usize,
    ) -> Self {
        let varies_with_height = [
            &temperature,
            &vegetation,
            &continents,
            &erosion,
            &depth,
            &ridges,
        ]
        .map(|function| axes(function).has_y() || contains_interpolated(function));
        BiomeSource {
            temperature,
            vegetation,
            continents,
            erosion,
            depth,
            ridges,
            varies_with_height,
            tree: BiomeTree::embedded(),
            min_y,
            height,
            cache: BiomeGridCache::new(capacity),
        }
    }

    pub fn min_y(&self) -> i32 {
        self.min_y
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn quart_y_count(&self) -> usize {
        self.height / QUART as usize
    }

    pub fn cell_count(&self) -> usize {
        self.quart_y_count() * 16
    }

    fn climate(&self) -> [&Node; 6] {
        [
            &self.temperature,
            &self.vegetation,
            &self.continents,
            &self.erosion,
            &self.depth,
            &self.ridges,
        ]
    }

    pub fn targets(&self, cx: i32, cz: i32) -> Vec<[i64; 7]> {
        let x0 = 16i32.wrapping_mul(cx);
        let z0 = 16i32.wrapping_mul(cz);
        let mut memo = Memo::new();
        let mut out = vec![[0i64; 7]; self.cell_count()];
        for column in 0..16usize {
            let x = x0 + QUART * (column % 4) as i32;
            let z = z0 + QUART * (column / 4) as i32;
            for (d, function) in self.climate().into_iter().enumerate() {
                let mut known = None;
                for qy in 0..self.quart_y_count() {
                    let y = self.min_y + QUART * qy as i32;
                    let value = known
                        .unwrap_or_else(|| q(eval_in(&mut memo, function, x, y, z, Mode::Point)));
                    if !self.varies_with_height[d] {
                        known = Some(value);
                    }
                    out[qy * 16 + column][d] = value;
                }
            }
        }
        out
    }

    pub fn biome_at_point(&self, state: &mut SearchState, x: i32, y: i32, z: i32) -> u16 {
        state.reset();
        let mut memo = Memo::new();
        let mut target = [0i64; 7];
        for (slot, function) in target.iter_mut().zip(self.climate()) {
            *slot = q(eval_in(&mut memo, function, x, y, z, Mode::Point));
        }
        self.tree.search(state, &target)
    }

    fn fill_grid_computed(&self, cx: i32, cz: i32, state: &mut SearchState, out: &mut [u16]) {
        let targets = self.targets(cx, cz);
        let qy_count = self.quart_y_count();
        let sections = qy_count.div_ceil(4);
        for section in 0..sections {
            for qx in 0..4usize {
                for yl in 0..4usize {
                    let qy = section * 4 + yl;
                    if qy >= qy_count {
                        continue;
                    }
                    for qz in 0..4usize {
                        let cell = qy * 16 + qz * 4 + qx;
                        out[cell] = self.tree.search(state, &targets[cell]);
                    }
                }
            }
        }
    }

    pub fn grid(&self, cx: i32, cz: i32, state: &mut SearchState) -> Arc<[u16]> {
        state.reset();
        if let Some(g) = self.cache.get((cx, cz)) {
            return g;
        }
        let mut buf = vec![0u16; self.cell_count()];
        self.fill_grid_computed(cx, cz, state, &mut buf);
        let arc: Arc<[u16]> = Arc::from(buf);
        self.cache.insert((cx, cz), arc.clone());
        arc
    }

    pub fn fill_chunk(&self, cx: i32, cz: i32, state: &mut SearchState, out: &mut [u16]) {
        state.reset();
        if let Some(g) = self.cache.get((cx, cz)) {
            out.copy_from_slice(&g);
            return;
        }
        self.fill_grid_computed(cx, cz, state, out);
        self.cache.insert((cx, cz), Arc::from(&out[..]));
    }

    pub fn compute_grid_uncached(&self, cx: i32, cz: i32, state: &mut SearchState) -> Vec<u16> {
        state.reset();
        let mut buf = vec![0u16; self.cell_count()];
        self.fill_grid_computed(cx, cz, state, &mut buf);
        buf
    }

    pub fn cache_stats(&self) -> (u64, u64) {
        self.cache.stats()
    }

    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }

    pub fn reset_cache_stats(&self) {
        self.cache.reset_stats();
    }
}
