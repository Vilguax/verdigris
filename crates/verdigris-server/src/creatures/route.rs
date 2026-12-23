use super::node::Node;
use super::terrain::Terrain;
use super::walker::{Survey, Walker};

const EAGERNESS: f32 = 1.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Step {
    pub(crate) at: [i32; 3],
    pub(crate) footing: super::footing::Footing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Route {
    pub(crate) steps: Vec<Step>,
    pub(crate) next: usize,
    pub(crate) goal: [i32; 3],
    pub(crate) reached: bool,
}

impl Route {
    pub(crate) fn is_done(&self) -> bool {
        self.next >= self.steps.len()
    }

    pub(crate) fn is_like(&self, other: &Route) -> bool {
        self.steps.len() == other.steps.len()
            && self
                .steps
                .iter()
                .zip(&other.steps)
                .all(|(mine, theirs)| mine.at == theirs.at)
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Search {
    pub(crate) goal: [i32; 3],
    pub(crate) reach: i32,
    pub(crate) longest: f32,
    pub(crate) most_nodes: i32,
}

fn distance(from: [i32; 3], to: [i32; 3]) -> f32 {
    let [x, y, z]: [f32; 3] = std::array::from_fn(|axis| (to[axis] - from[axis]) as f32);
    (x * x + y * y + z * z).sqrt()
}

fn paces(from: [i32; 3], to: [i32; 3]) -> i32 {
    (0..3).map(|axis| (to[axis] - from[axis]).abs()).sum()
}

#[derive(Default)]
struct Frontier {
    heap: Vec<usize>,
}

impl Frontier {
    fn put(&mut self, nodes: &mut [Node], rank: usize, place: usize) {
        self.heap[rank] = place;
        nodes[place].rank = Some(rank);
    }

    fn insert(&mut self, nodes: &mut [Node], place: usize) {
        self.heap.push(place);
        self.raise(nodes, self.heap.len() - 1);
    }

    fn pop(&mut self, nodes: &mut [Node]) -> Option<usize> {
        let first = *self.heap.first()?;
        let last = self.heap.pop()?;
        if !self.heap.is_empty() {
            self.put(nodes, 0, last);
            self.lower(nodes, 0);
        }
        nodes[first].rank = None;
        Some(first)
    }

    fn change(&mut self, nodes: &mut [Node], place: usize, total: f32) {
        let before = nodes[place].total;
        nodes[place].total = total;
        if let Some(rank) = nodes[place].rank {
            if total < before {
                self.raise(nodes, rank);
            } else {
                self.lower(nodes, rank);
            }
        }
    }

    fn raise(&mut self, nodes: &mut [Node], mut rank: usize) {
        let place = self.heap[rank];
        let total = nodes[place].total;
        while rank > 0 {
            let parent = (rank - 1) / 2;
            let upper = self.heap[parent];
            if total >= nodes[upper].total {
                break;
            }
            self.put(nodes, rank, upper);
            rank = parent;
        }
        self.put(nodes, rank, place);
    }

    fn lower(&mut self, nodes: &mut [Node], mut rank: usize) {
        let place = self.heap[rank];
        let total = nodes[place].total;
        loop {
            let left = 2 * rank + 1;
            let right = left + 1;
            let Some(&first) = self.heap.get(left) else {
                break;
            };
            let first_total = nodes[first].total;
            let second = self.heap.get(right).map(|&second| nodes[second].total);
            let (child, least) = match second {
                Some(second) if first_total >= second => (right, second),
                _ => (left, first_total),
            };
            if least >= total {
                break;
            }
            let lifted = self.heap[child];
            self.put(nodes, rank, lifted);
            rank = child;
        }
        self.put(nodes, rank, place);
    }
}

fn retrace(nodes: &[Node], last: usize, search: &Search, reached: bool) -> Route {
    let mut steps: Vec<Step> = std::iter::successors(Some(last), |&place| nodes[place].from)
        .map(|place| Step {
            at: nodes[place].at,
            footing: nodes[place].footing,
        })
        .collect();
    steps.reverse();
    Route {
        steps,
        next: 0,
        goal: search.goal,
        reached,
    }
}

pub(crate) fn explore<T: Terrain>(survey: &mut Survey<'_, T>, search: &Search) -> Route {
    let start = survey.start();
    let origin = survey.nodes[start].at;
    let mut best = (distance(origin, search.goal), start);
    survey.nodes[start].guess = best.0;
    survey.nodes[start].total = best.0;
    let mut frontier = Frontier::default();
    frontier.insert(&mut survey.nodes, start);
    let mut around = Vec::new();
    for _ in 1..search.most_nodes {
        let Some(place) = frontier.pop(&mut survey.nodes) else {
            break;
        };
        survey.nodes[place].closed = true;
        let node = survey.nodes[place];
        if paces(node.at, search.goal) <= search.reach {
            return retrace(&survey.nodes, best.1, search, true);
        }
        if distance(node.at, origin) >= search.longest {
            continue;
        }
        survey.neighbors(place, &mut around);
        for &near in &around {
            let next = &mut survey.nodes[near];
            let pace = distance(node.at, next.at);
            next.walked = node.walked + pace;
            let cost = node.cost + pace + next.malus;
            if next.walked >= search.longest || (next.rank.is_some() && cost >= next.cost) {
                continue;
            }
            let left = distance(next.at, search.goal);
            next.from = Some(place);
            next.cost = cost;
            next.guess = left * EAGERNESS;
            let total = cost + next.guess;
            if left < best.0 {
                best = (left, near);
            }
            if next.rank.is_some() {
                frontier.change(&mut survey.nodes, near, total);
            } else {
                next.total = total;
                frontier.insert(&mut survey.nodes, near);
            }
        }
    }
    retrace(&survey.nodes, best.1, search, false)
}

pub(crate) fn seek<T: Terrain>(terrain: &T, walker: &Walker, search: &Search) -> Route {
    explore(&mut Survey::new(terrain, walker), search)
}
