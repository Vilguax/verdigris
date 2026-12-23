use std::ops::Range;
use std::sync::OnceLock;

use crate::biome::boxes::{ParamBox, dist, gap};
use crate::biome::data::{DIMENSIONS, biome_entries};
use crate::biome::tree::build_tree;

const FANOUT: usize = 19;

type Bounds = [[i64; DIMENSIONS]; 2];

struct Index {
    entries: Vec<usize>,
    levels: Vec<Vec<Bounds>>,
}

impl Index {
    fn new(boxes: &[ParamBox], rank: &[u16]) -> Self {
        let mut entries: Vec<usize> = (0..boxes.len()).collect();
        entries.sort_by_key(|&entry| rank[entry]);
        let mut levels: Vec<Vec<Bounds>> = vec![
            entries
                .iter()
                .map(|&entry| [boxes[entry].a, boxes[entry].b])
                .collect(),
        ];
        while levels[levels.len() - 1].len() > FANOUT {
            let above = levels[levels.len() - 1]
                .chunks(FANOUT)
                .map(enclosing)
                .collect();
            levels.push(above);
        }
        Index { entries, levels }
    }

    fn nearest(&self, target: &[i64; DIMENSIONS], below: i64) -> Option<usize> {
        let mut found = (below, None);
        let top = self.levels.len() - 1;
        self.descend(top, 0..self.levels[top].len(), target, &mut found);
        found.1.map(|position: usize| self.entries[position])
    }

    fn descend(
        &self,
        level: usize,
        nodes: Range<usize>,
        target: &[i64; DIMENSIONS],
        found: &mut (i64, Option<usize>),
    ) {
        for node in nodes {
            let [low, high] = &self.levels[level][node];
            let d = gap(low, high, target);
            if d >= found.0 {
                continue;
            }
            if level == 0 {
                *found = (d, Some(node));
            } else {
                let first = node * FANOUT;
                let end = (first + FANOUT).min(self.levels[level - 1].len());
                self.descend(level - 1, first..end, target, found);
            }
        }
    }
}

fn enclosing(nodes: &[Bounds]) -> Bounds {
    let mut all = nodes[0];
    for [low, high] in &nodes[1..] {
        for d in 0..DIMENSIONS {
            all[0][d] = all[0][d].min(low[d]);
            all[1][d] = all[1][d].max(high[d]);
        }
    }
    all
}

pub struct BiomeTree {
    boxes: Vec<ParamBox>,
    rank: Vec<u16>,
    index: Index,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SearchState {
    pub last: Option<usize>,
}

impl SearchState {
    pub fn new() -> Self {
        SearchState { last: None }
    }

    pub fn reset(&mut self) {
        self.last = None;
    }
}

impl BiomeTree {
    pub fn build() -> Self {
        let boxes: Vec<ParamBox> = biome_entries().iter().map(ParamBox::from_raw).collect();
        let built = build_tree(&boxes);
        BiomeTree::from_parts(boxes, built.rank)
    }

    pub fn embedded() -> &'static BiomeTree {
        static TREE: OnceLock<BiomeTree> = OnceLock::new();
        TREE.get_or_init(BiomeTree::build)
    }

    pub fn from_parts(boxes: Vec<ParamBox>, rank: Vec<u16>) -> Self {
        assert_eq!(boxes.len(), rank.len(), "boxes and rank must align");
        let index = Index::new(&boxes, &rank);
        BiomeTree { boxes, rank, index }
    }

    pub fn boxes(&self) -> &[ParamBox] {
        &self.boxes
    }

    pub fn rank(&self) -> &[u16] {
        &self.rank
    }

    pub fn min_info(&self, target: &[i64; DIMENSIONS]) -> (i64, Vec<u16>) {
        let mut min_dist = i64::MAX;
        for bx in &self.boxes {
            let d = dist(bx, target);
            if d < min_dist {
                min_dist = d;
            }
        }
        let mut biomes = Vec::new();
        for bx in &self.boxes {
            if dist(bx, target) == min_dist && !biomes.contains(&bx.biome) {
                biomes.push(bx.biome);
            }
        }
        (min_dist, biomes)
    }

    pub fn search(&self, state: &mut SearchState, target: &[i64; DIMENSIONS]) -> u16 {
        let kept = state
            .last
            .map(|last| (last, dist(&self.boxes[last], target)));
        let chosen = match kept {
            Some((last, d)) => self.index.nearest(target, d).unwrap_or(last),
            None => self
                .index
                .nearest(target, i64::MAX)
                .expect("the biome tree holds at least one box"),
        };
        state.last = Some(chosen);
        self.boxes[chosen].biome
    }
}

#[cfg(test)]
mod tests {
    use super::{BiomeTree, SearchState, dist};
    use crate::sources::root;

    #[test]
    fn search_prefers_smaller_rank_on_ties() {
        let tree = BiomeTree::embedded();
        let mut state = SearchState::new();
        let far = [1_000_000i64; 7];
        let biome = tree.search(&mut state, &far);
        assert!(biome < 67);
        assert!(state.last.is_some());
    }

    fn scan(tree: &BiomeTree, last: Option<usize>, target: &[i64; 7]) -> usize {
        let nearest = tree
            .boxes()
            .iter()
            .map(|bx| dist(bx, target))
            .min()
            .unwrap();
        last.filter(|&last| dist(&tree.boxes()[last], target) == nearest)
            .unwrap_or_else(|| {
                (0..tree.boxes().len())
                    .filter(|&entry| dist(&tree.boxes()[entry], target) == nearest)
                    .min_by_key(|&entry| tree.rank()[entry])
                    .unwrap()
            })
    }

    #[test]
    fn search_agrees_with_a_full_scan() {
        let tree = BiomeTree::embedded();
        let mut random = root(20261029, false);
        let mut state = SearchState::new();
        let mut ties = 0;
        for round in 0..4000 {
            let near = random.next_int_bounded(tree.boxes().len() as i32) as usize;
            let spread = [1, 40, 900, 12_000][round % 4];
            let mut target = [0i64; 7];
            for (d, slot) in target.iter_mut().enumerate().take(6) {
                let bx = &tree.boxes()[near];
                let edge = [bx.a[d], bx.b[d], bx.center(d)][random.next_int_bounded(3) as usize];
                *slot = edge + i64::from(random.next_int_bounded(2 * spread + 1) - spread);
            }
            if round % 7 == 0 {
                state.reset();
            }
            let expected = scan(tree, state.last, &target);
            ties += usize::from(tree.min_info(&target).1.len() > 1);
            assert_eq!(
                tree.search(&mut state, &target),
                tree.boxes()[expected].biome
            );
            assert_eq!(state.last, Some(expected), "{target:?}");
        }
        assert!(ties > 100, "{ties}");
    }

    #[test]
    fn sticky_last_result_is_kept_on_equal_distance() {
        let tree = BiomeTree::embedded();
        let mut state = SearchState::new();
        let entry0 = &tree.boxes()[0];
        let mut target = [0i64; 7];
        for (d, slot) in target.iter_mut().enumerate() {
            *slot = entry0.center(d);
        }
        let first = tree.search(&mut state, &target);
        let last_after = state.last;
        let second = tree.search(&mut state, &target);
        assert_eq!(first, second);
        assert_eq!(last_after, state.last);
    }
}
