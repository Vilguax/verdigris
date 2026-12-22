use crate::feature::crowded_bin::CrowdedBin;
use crate::feature::placement::Pos;

const NONE: u32 = u32::MAX;
const FIRST_CAPACITY: usize = 16;
const TREE_CAPACITY: usize = 64;
const CROWDED: usize = 8;
const THINNED: usize = 6;

#[derive(Clone, Copy, Debug)]
struct Node {
    pos: Pos,
    hash: u32,
    next: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct PositionSet {
    heads: Vec<u32>,
    nodes: Vec<Node>,
    len: usize,
    first: usize,
    crowded: Vec<CrowdedBin>,
}

impl Default for PositionSet {
    fn default() -> Self {
        Self {
            heads: vec![NONE; FIRST_CAPACITY],
            nodes: Vec::new(),
            len: 0,
            first: FIRST_CAPACITY,
            crowded: Vec::new(),
        }
    }
}

fn hash((x, y, z): Pos) -> u32 {
    let h = y
        .wrapping_add(z.wrapping_mul(31))
        .wrapping_mul(31)
        .wrapping_add(x) as u32;
    h ^ (h >> 16)
}

pub fn hashed_order(places: impl IntoIterator<Item = Pos>) -> Vec<Pos> {
    let mut set = PositionSet::default();
    for place in places {
        set.insert(place);
    }
    set.iter().collect()
}

impl PositionSet {
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn chain(&self, bucket: usize) -> impl Iterator<Item = u32> {
        let mut at = self.heads[bucket];
        std::iter::from_fn(move || {
            let here = at;
            at = self.nodes.get(here as usize)?.next;
            Some(here)
        })
    }

    fn bucket(&self, hash: u32) -> usize {
        hash as usize & (self.heads.len() - 1)
    }

    pub(crate) fn contains(&self, pos: Pos) -> bool {
        self.chain(self.bucket(hash(pos)))
            .any(|i| self.nodes[i as usize].pos == pos)
    }

    pub(crate) fn insert(&mut self, pos: Pos) -> bool {
        let hash = hash(pos);
        let bucket = self.bucket(hash);
        let (mut last, mut length) = (NONE, 0);
        for i in self.chain(bucket) {
            if self.nodes[i as usize].pos == pos {
                return false;
            }
            last = i;
            length += 1;
        }
        let added = self.nodes.len() as u32;
        self.nodes.push(Node {
            pos,
            hash,
            next: NONE,
        });
        self.len += 1;
        match self.crowded.iter().position(|bin| bin.bucket == bucket) {
            Some(bin) => {
                let above = self.crowded[bin].insert(added, hash);
                self.link_after(bucket, above, added);
                self.raise_root(bin);
            }
            None => {
                self.link(bucket, last, added);
                if length >= CROWDED {
                    match self.heads.len() < TREE_CAPACITY {
                        true => self.grow(),
                        false => self.crowd(bucket),
                    }
                }
            }
        }
        if self.len > self.heads.len() / 4 * 3 {
            self.grow();
        }
        true
    }

    fn link(&mut self, bucket: usize, last: u32, added: u32) {
        match self.nodes.get_mut(last as usize) {
            Some(node) => node.next = added,
            None => self.heads[bucket] = added,
        }
        self.first = self.first.min(bucket);
    }

    fn link_after(&mut self, bucket: usize, above: Option<u32>, added: u32) {
        let next = match above {
            Some(above) => &mut self.nodes[above as usize].next,
            None => &mut self.heads[bucket],
        };
        let next = std::mem::replace(next, added);
        self.nodes[added as usize].next = next;
    }

    fn crowd(&mut self, bucket: usize) {
        let mut bin = CrowdedBin::new(bucket);
        for i in self.chain(bucket) {
            bin.insert(i, self.nodes[i as usize].hash);
        }
        self.crowded.push(bin);
        self.raise_root(self.crowded.len() - 1);
    }

    fn raise_root(&mut self, bin: usize) {
        let bucket = self.crowded[bin].bucket;
        let Some(root) = self.crowded[bin].root() else {
            return;
        };
        let next = self.nodes[root as usize].next;
        let before = self
            .chain(bucket)
            .find(|i| self.nodes[*i as usize].next == root);
        if let Some(before) = before {
            self.nodes[before as usize].next = next;
            self.nodes[root as usize].next = self.heads[bucket];
            self.heads[bucket] = root;
        }
    }

    fn grow(&mut self) {
        let old = std::mem::take(&mut self.heads);
        let capacity = old.len() * 2;
        self.heads = vec![NONE; capacity];
        self.first = capacity;
        let mut tails = vec![NONE; capacity];
        for head in old {
            let mut at = head;
            while at != NONE {
                let node = &mut self.nodes[at as usize];
                let next = std::mem::replace(&mut node.next, NONE);
                let bucket = node.hash as usize & (capacity - 1);
                self.link(bucket, tails[bucket], at);
                tails[bucket] = at;
                at = next;
            }
        }
        for mut bin in std::mem::take(&mut self.crowded) {
            let halves = [bin.bucket, bin.bucket + capacity / 2];
            let sizes = halves.map(|bucket| self.chain(bucket).count());
            for (bucket, size) in halves.into_iter().zip(sizes) {
                if size <= THINNED {
                    continue;
                }
                if sizes.contains(&0) {
                    bin.bucket = bucket;
                    self.crowded.push(bin);
                    break;
                }
                self.crowd(bucket);
            }
        }
    }

    pub(crate) fn pop_first(&mut self) -> Option<Pos> {
        while self.first < self.heads.len() {
            if let Some(node) = self.nodes.get(self.heads[self.first] as usize) {
                self.heads[self.first] = node.next;
                self.crowded.retain(|bin| bin.bucket != self.first);
                self.len -= 1;
                return Some(node.pos);
            }
            self.first += 1;
        }
        None
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = Pos> {
        (self.first..self.heads.len())
            .flat_map(|bucket| self.chain(bucket))
            .map(|i| self.nodes[i as usize].pos)
    }

    pub(crate) fn by_height(&self) -> Vec<Pos> {
        let mut list: Vec<Pos> = self.iter().collect();
        list.sort_by_key(|p| p.1);
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iteration_follows_the_buckets_then_the_insertion_rank() {
        let mut set = PositionSet::default();
        for pos in [(17, 0, 0), (3, 0, 0), (1, 0, 0), (33, 0, 0)] {
            assert!(set.insert(pos));
        }
        assert!(!set.insert((1, 0, 0)));
        assert_eq!(
            set.iter().collect::<Vec<_>>(),
            [(17, 0, 0), (1, 0, 0), (33, 0, 0), (3, 0, 0)]
        );
        assert_eq!(set.pop_first(), Some((17, 0, 0)));
        assert!(!set.contains((17, 0, 0)));
        assert_eq!(set.len(), 3);
    }

    #[test]
    fn a_ninth_neighbour_doubles_a_small_table() {
        let mut set = PositionSet::default();
        for i in 0..8 {
            set.insert((i * 64, 0, 0));
        }
        assert_eq!(set.heads.len(), 16);
        set.insert((8 * 64, 0, 0));
        assert_eq!(set.heads.len(), 32);
        set.insert((9 * 64, 0, 0));
        assert_eq!(set.heads.len(), 64);
        assert!(set.crowded.is_empty());
        set.insert((10 * 64, 0, 0));
        assert_eq!((set.heads.len(), set.crowded.len()), (64, 1));
    }

    #[test]
    fn draining_an_emptied_set_accepts_new_positions() {
        let mut set = PositionSet::default();
        for i in 0..40 {
            set.insert((i, i % 5, -i));
        }
        let listed: Vec<Pos> = set.iter().collect();
        let mut drained = Vec::new();
        while let Some(pos) = set.pop_first() {
            drained.push(pos);
        }
        assert_eq!(listed, drained);
        assert!(set.is_empty());
        set.insert((2, 0, 0));
        assert_eq!(set.pop_first(), Some((2, 0, 0)));
    }

    const JAVA_ORDERS: [i64; 24] = [
        -2_058_943_507_437_563_659,
        8_591_316_027_948_241_657,
        -8_737_338_331_220_196_364,
        -8_263_443_812_572_864_055,
        -2_649_606_937_587_704_337,
        -7_630_012_929_806_817_897,
        2_392_284_140_029_080_865,
        2_414_820_337_057_502_543,
        699_277_401_170_752_532,
        7_089_668_718_566_358_078,
        4_659_988_616_410_121_000,
        2_606_483_463_494_247_765,
        -938_555_993_146_979_852,
        4_416_663_723_767_489_020,
        -2_208_210_949_905_495_578,
        -618_227_741_923_704_599,
        -5_246_378_837_620_991_773,
        4_659_077_655_401_208_170,
        -3_781_451_383_728_961_151,
        1_405_591_968_518_643_307,
        4_432_998_150_750_793_273,
        -1_684_354_371_450_114_229,
        -767_081_202_538_879_851,
        -3_297_327_784_365_723_734,
    ];

    #[test]
    fn crowded_buckets_are_walked_like_java() {
        for (case, expected) in (0i64..).zip(JAVA_ORDERS) {
            let mut seed = case * 7919 + 1;
            let mut set = PositionSet::default();
            let step = 1 << (3 + case % 5);
            for _ in 0..20 + case * case * 2 {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let r = (seed as u64 >> 33) as i64;
                set.insert((
                    ((r % 60) * step - 700 * case) as i32,
                    (r / 60 % 2 + 40) as i32,
                    (r / 120 % 5 + 1000 * case - 9000) as i32,
                ));
            }
            let order = set.iter().fold(set.len() as i64, |sum, (x, y, z)| {
                let pos = (i64::from(x) * 31 + i64::from(y)) * 31 + i64::from(z);
                sum.wrapping_mul(31).wrapping_add(pos)
            });
            assert_eq!(order, expected, "case {case}");
        }
    }
}
