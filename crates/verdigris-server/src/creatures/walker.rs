use verdigris_protocol::WORLD_MIN_Y;
use verdigris_protocol::collision::{Aabb, FluidKind};

use super::footing::{
    FOOTINGS, Footing, Reluctance, above, below, floor_of, footing_at, footing_of,
};
use super::node::Node;
use super::terrain::{Terrain, is_clear, traits};
use crate::item_physics::cell;

const ONLY_WIDE: f32 = 1.0;
const SLIM: f32 = 0.5;
const HIGHEST_STEP: f64 = 1.125;
const LIFT: f64 = 0.001;
const HEADROOM: f64 = 0.002;
const FLOATING: f64 = 0.5;

const SIDES: [[i32; 2]; 4] = [[0, -1], [1, 0], [0, 1], [-1, 0]];

#[derive(Debug, Clone, Copy)]
pub(crate) struct Walker {
    pub(crate) pos: [f64; 3],
    pub(crate) bounds: Aabb,
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) on_ground: bool,
    pub(crate) wet: bool,
    pub(crate) floats: bool,
    pub(crate) opens_doors: bool,
    pub(crate) longest_drop: i32,
    pub(crate) reluctance: &'static Reluctance,
}

#[derive(Debug, Clone, Copy)]
struct Approach {
    climb: i32,
    floor: f64,
    step: [i32; 2],
    footing: Footing,
}

fn is_partial(footing: Footing) -> bool {
    matches!(
        footing,
        Footing::Fence | Footing::DoorWoodClosed | Footing::DoorIronClosed
    )
}

pub(crate) struct Survey<'a, T> {
    terrain: &'a T,
    walker: &'a Walker,
    span: i32,
    rise: i32,
    on_rail: bool,
    footings: std::collections::HashMap<[i32; 3], Footing>,
    places: std::collections::HashMap<[i32; 3], usize>,
    pub(crate) nodes: Vec<Node>,
}

pub(crate) fn footing_for(walker: &Walker, terrain: &impl Terrain, at: [i32; 3]) -> Footing {
    Survey::new(terrain, walker).read(at)
}

impl<'a, T: Terrain> Survey<'a, T> {
    pub(crate) fn new(terrain: &'a T, walker: &'a Walker) -> Self {
        let here = walker.pos.map(cell);
        let rail = |at| footing_of(terrain.state(at)) == Footing::Rail;
        Survey {
            terrain,
            walker,
            span: (walker.width + 1.0) as i32,
            rise: (walker.height + 1.0) as i32,
            on_rail: rail(here) || rail(below(here)),
            footings: Default::default(),
            places: Default::default(),
            nodes: Vec::new(),
        }
    }

    fn malus(&self, footing: Footing) -> f32 {
        self.walker.reluctance.of(footing)
    }

    fn node(&mut self, at: [i32; 3]) -> usize {
        let next = self.nodes.len();
        let place = *self.places.entry(at).or_insert(next);
        if place == next {
            self.nodes.push(Node::new(at));
        }
        place
    }

    fn opened(&mut self, at: [i32; 3], footing: Footing, malus: f32) -> usize {
        let place = self.node(at);
        let node = &mut self.nodes[place];
        node.footing = footing;
        node.malus = node.malus.max(malus);
        place
    }

    fn walled(&mut self, at: [i32; 3]) -> usize {
        let place = self.node(at);
        let node = &mut self.nodes[place];
        node.footing = Footing::Blocked;
        node.malus = -1.0;
        place
    }

    fn footing(&mut self, at: [i32; 3]) -> Footing {
        if let Some(&known) = self.footings.get(&at) {
            return known;
        }
        let footing = self.read(at);
        self.footings.insert(at, footing);
        footing
    }

    fn read(&self, at: [i32; 3]) -> Footing {
        let mut found = 0_u32;
        let mut here = Footing::Open;
        for dx in 0..self.span {
            for dy in 0..self.rise {
                for dz in 0..self.span {
                    let mut footing =
                        footing_at(self.terrain, [at[0] + dx, at[1] + dy, at[2] + dz]);
                    if footing == Footing::DoorWoodClosed && self.walker.opens_doors {
                        footing = Footing::WalkableDoor;
                    }
                    if footing == Footing::Rail && !self.on_rail {
                        footing = Footing::UnpassableRail;
                    }
                    if [dx, dy, dz] == [0; 3] {
                        here = footing;
                    }
                    found |= 1 << footing as u32;
                }
            }
        }
        self.worst(found, here)
    }

    fn worst(&self, found: u32, here: Footing) -> Footing {
        let has = |footing: Footing| found & 1 << footing as u32 != 0;
        if found.count_ones() == 1 {
            return here;
        }
        for barrier in [Footing::Fence, Footing::UnpassableRail] {
            if has(barrier) {
                return barrier;
            }
        }
        let mut worst = Footing::Blocked;
        let mut highest = self.malus(worst);
        for footing in FOOTINGS.into_iter().filter(|&footing| has(footing)) {
            let malus = self.malus(footing);
            if malus < 0.0 {
                return footing;
            }
            if malus >= highest {
                (worst, highest) = (footing, malus);
            }
        }
        if self.span > 1 {
            let danger = Footing::BigMobsCloseToDanger;
            if self.malus(here) < highest && self.malus(danger) < highest {
                danger
            } else {
                worst
            }
        } else if here == Footing::Open && worst != Footing::Open && highest == 0.0 {
            Footing::Open
        } else {
            worst
        }
    }

    fn floor(&self, at: [i32; 3]) -> f64 {
        let fluid = traits(self.terrain.state(at)).fluid;
        if self.walker.floats && fluid == Some(FluidKind::Water) {
            f64::from(at[1]) + FLOATING
        } else {
            floor_of(self.terrain, at)
        }
    }

    pub(crate) fn start(&mut self) -> usize {
        let [x, y, z] = self.walker.pos.map(cell);
        let is_wet = |y: i32| traits(self.terrain.state([x, y, z])).fluid == Some(FluidKind::Water);
        let height = if self.walker.floats && self.walker.wet {
            let mut top = y;
            while is_wet(top) {
                top += 1;
            }
            top - 1
        } else if self.walker.on_ground {
            cell(self.walker.pos[1] + 0.5)
        } else {
            let mut foot = cell(self.walker.pos[1] + 1.0);
            while foot > WORLD_MIN_Y + 1 && self.gives_way([x, foot - 1, z]) {
                foot -= 1;
            }
            foot
        };
        let Aabb { min, max } = self.walker.bounds;
        let corners = [min[0], max[0]]
            .into_iter()
            .flat_map(|x| [min[2], max[2]].map(|z| [cell(x), height, cell(z)]));
        let here = [x, height, z];
        let chosen = std::iter::once(here)
            .chain(corners)
            .find(|&at| self.is_start(at))
            .unwrap_or(here);
        let footing = self.footing(chosen);
        let place = self.node(chosen);
        self.nodes[place].footing = footing;
        self.nodes[place].malus = self.malus(footing);
        place
    }

    fn gives_way(&self, at: [i32; 3]) -> bool {
        verdigris_protocol::walkable::is_walked_through(self.terrain.state(at))
    }

    fn is_start(&mut self, at: [i32; 3]) -> bool {
        let footing = self.footing(at);
        footing != Footing::Open && self.malus(footing) >= 0.0
    }

    pub(crate) fn neighbors(&mut self, place: usize, found: &mut Vec<usize>) {
        found.clear();
        let node = self.nodes[place];
        let [x, y, z] = node.at;
        let overhead = self.footing(above(node.at));
        let underfoot = self.footing(node.at);
        let climbs = self.malus(overhead) >= 0.0 && underfoot != Footing::StickyHoney;
        let approach = Approach {
            climb: i32::from(climbs),
            floor: self.floor(node.at),
            step: [0; 2],
            footing: underfoot,
        };
        let sides = SIDES.map(|step| {
            let side = self.accept([x + step[0], y, z + step[1]], Approach { step, ..approach });
            let open = side.is_some_and(|side| {
                let side = &self.nodes[side];
                !side.closed && (side.malus >= 0.0 || node.malus < 0.0)
            });
            found.extend(side.filter(|_| open));
            side
        });
        for (turn, step) in SIDES.into_iter().enumerate() {
            let next = (turn + 1) % SIDES.len();
            let across = SIDES[next];
            if !self.turns(&node, sides[turn], sides[next]) {
                continue;
            }
            let at = [x + step[0] + across[0], y, z + step[1] + across[1]];
            let corner = self.accept(at, Approach { step, ..approach });
            found.extend(corner.filter(|&corner| {
                let corner = &self.nodes[corner];
                !corner.closed && corner.footing != Footing::WalkableDoor && corner.malus >= 0.0
            }));
        }
    }

    fn turns(&self, node: &Node, first: Option<usize>, second: Option<usize>) -> bool {
        let (Some(first), Some(second)) = (first, second) else {
            return false;
        };
        let sides = [&self.nodes[first], &self.nodes[second]];
        let slips =
            self.walker.width < SLIM && sides.iter().all(|side| side.footing == Footing::Fence);
        sides.iter().all(|side| {
            side.at[1] <= node.at[1]
                && side.footing != Footing::WalkableDoor
                && (self.walker.width <= ONLY_WIDE || side.malus <= 0.0)
                && (side.malus >= 0.0 || side.at[1] < node.at[1] || slips)
        })
    }

    fn accept(&mut self, at: [i32; 3], approach: Approach) -> Option<usize> {
        if self.floor(at) - approach.floor > HIGHEST_STEP {
            return None;
        }
        let footing = self.footing(at);
        let malus = self.malus(footing);
        let mut found = (malus >= 0.0).then(|| self.opened(at, footing, malus));
        if is_partial(approach.footing) {
            found = found.filter(|&place| {
                self.nodes[place].malus < 0.0 || self.reaches(self.nodes[place].at)
            });
        }
        if footing == Footing::Walkable {
            return found;
        }
        let refused = found.is_none_or(|place| self.nodes[place].malus < 0.0);
        let sheer = matches!(
            footing,
            Footing::Fence | Footing::UnpassableRail | Footing::Trapdoor | Footing::PowderSnow
        );
        if refused && approach.climb > 0 && !sheer {
            found = self.climb(at, approach);
        } else if footing == Footing::Water && !self.walker.floats {
            found = self.sink(at, found);
        } else if footing == Footing::Open {
            found = Some(self.drop(at));
        } else if is_partial(footing) && found.is_none() {
            let place = self.node(at);
            let malus = self.malus(footing);
            let node = &mut self.nodes[place];
            node.closed = true;
            node.footing = footing;
            node.malus = malus;
            found = Some(place);
        }
        found
    }

    fn reaches(&self, at: [i32; 3]) -> bool {
        let bounds = self.walker.bounds;
        let size: [f64; 3] = std::array::from_fn(|axis| bounds.max[axis] - bounds.min[axis]);
        let path: [f64; 3] = std::array::from_fn(|axis| {
            f64::from(at[axis]) - self.walker.pos[axis] + size[axis] / 2.0
        });
        let length = path.iter().map(|side| side * side).sum::<f64>().sqrt();
        let count = (length / (size.iter().sum::<f64>() / 3.0)).ceil();
        let pace = path.map(|side| side * f64::from((1.0 / count) as f32));
        let mut moved = bounds;
        (1..=count as i32).all(|_| {
            moved = moved.offset(pace);
            is_clear(self.terrain, &moved)
        })
    }

    fn climb(&mut self, at: [i32; 3], approach: Approach) -> Option<usize> {
        let climb = approach.climb - 1;
        let found = self.accept(above(at), Approach { climb, ..approach })?;
        let landed = self.nodes[found];
        let flat = matches!(landed.footing, Footing::Open | Footing::Walkable);
        if self.walker.width >= ONLY_WIDE || !flat {
            return Some(found);
        }
        let half = f64::from(self.walker.width) / 2.0;
        let x = f64::from(at[0] - approach.step[0]) + 0.5;
        let z = f64::from(at[2] - approach.step[1]) + 0.5;
        let foot = self.floor([cell(x), at[1] + 1, cell(z)]);
        let head = f64::from(self.walker.height) + self.floor(landed.at);
        let room = Aabb {
            min: [x - half, foot + LIFT, z - half],
            max: [x + half, head - HEADROOM, z + half],
        };
        is_clear(self.terrain, &room).then_some(found)
    }

    fn sink(&mut self, at: [i32; 3], found: Option<usize>) -> Option<usize> {
        let mut found = found;
        let mut under = below(at);
        while under[1] > WORLD_MIN_Y && self.footing(under) == Footing::Water {
            let malus = self.malus(Footing::Water);
            found = Some(self.opened(under, Footing::Water, malus));
            under = below(under);
        }
        found
    }

    fn drop(&mut self, at: [i32; 3]) -> usize {
        let mut under = below(at);
        while under[1] >= WORLD_MIN_Y {
            if at[1] - under[1] > self.walker.longest_drop {
                return self.walled(under);
            }
            let footing = self.footing(under);
            let malus = self.malus(footing);
            if footing != Footing::Open {
                return if malus >= 0.0 {
                    self.opened(under, footing, malus)
                } else {
                    self.walled(under)
                };
            }
            under = below(under);
        }
        self.walled(at)
    }
}
