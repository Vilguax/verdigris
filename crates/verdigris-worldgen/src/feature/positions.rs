use crate::feature::placement::Pos;

const NONE: u32 = u32::MAX;
const FIRST_CAPACITY: usize = 16;
const TREE_CAPACITY: usize = 64;
const CROWDED: usize = 8;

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
    crowded: usize,
}

impl Default for PositionSet {
    fn default() -> Self {
        Self {
            heads: vec![NONE; FIRST_CAPACITY],
            nodes: Vec::new(),
            len: 0,
            first: FIRST_CAPACITY,
            crowded: 0,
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

impl PositionSet {
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[cfg(test)]
    pub(crate) fn crowded(&self) -> usize {
        self.crowded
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
        self.link(bucket, last, added);
        self.len += 1;
        if length >= CROWDED {
            if self.heads.len() < TREE_CAPACITY {
                self.grow();
            } else {
                self.crowded += 1;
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
    }

    pub(crate) fn pop_first(&mut self) -> Option<Pos> {
        while self.first < self.heads.len() {
            if let Some(node) = self.nodes.get(self.heads[self.first] as usize) {
                self.heads[self.first] = node.next;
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
        assert_eq!(set.crowded(), 0);
        set.insert((10 * 64, 0, 0));
        assert_eq!((set.heads.len(), set.crowded()), (64, 1));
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
}
