use verdigris_protocol::collision::FluidKind;
use verdigris_protocol::physics_tables::is_legacy_solid;
use verdigris_protocol::{WORLD_MAX_Y, WORLD_MIN_Y, is_air};

use super::creature::Creature;
use super::footing::{Footing, above, below, floor_of};
use super::route::{Route, Search, Step, seek};
use super::steering::Steering;
use super::terrain::{Terrain, traits};
use super::walker::Walker;
use crate::item_physics::cell;
use crate::presence::distance_squared;

const SHORTEST_RANGE: f64 = 16.0;
const NODES_PER_BLOCK: f64 = 16.0;
const DEEPEST_DIVE: i32 = 16;
const WIDE: f32 = 0.75;
const NEAR_SQUARED: f64 = 4.0;
const CLOSE_SQUARED: f64 = 0.5;
const CHECK_PERIOD: i32 = 100;
const LEAST_PART: f32 = 0.25;
const TICKS_PER_SECOND: f64 = 20.0;
const PATIENCE: f64 = 3.0;
const REDO_PERIOD: i64 = 20;

#[derive(Debug, Clone, Default)]
struct Stall {
    at: Option<[i32; 3]>,
    spent: i64,
    limit: f64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Navigator {
    route: Option<Route>,
    goal: Option<[i32; 3]>,
    reach: i32,
    pub(crate) pace: f64,
    bearing: Option<[i32; 3]>,
    pub(crate) shuns_sky: bool,
    clock: i32,
    checked: i32,
    checked_at: [f64; 3],
    stall: Stall,
    seen: i64,
    stale: bool,
    redone: i64,
}

pub(crate) fn surface(terrain: &impl Terrain, target: [i32; 3]) -> [i32; 3] {
    let empty = |at: [i32; 3]| is_air(terrain.state(at));
    let mut goal = target;
    if empty(goal) {
        let mut under = below(goal);
        while under[1] > WORLD_MIN_Y && empty(under) {
            under = below(under);
        }
        if under[1] > WORLD_MIN_Y {
            return above(under);
        }
        while goal[1] <= WORLD_MAX_Y && empty(goal) {
            goal = above(goal);
        }
    }
    while goal[1] <= WORLD_MAX_Y && is_legacy_solid(terrain.state(goal)) {
        goal = above(goal);
    }
    goal
}

fn is_afoot(creature: &Creature) -> bool {
    creature.on_ground || creature.is_in_liquid() || creature.saddle.mount.is_some()
}

pub(crate) fn walker_of(creature: &Creature) -> Walker {
    let build = creature.build();
    let habits = creature.species.habits;
    Walker {
        pos: creature.pos,
        bounds: creature.bounds(),
        width: build.width,
        height: build.height,
        on_ground: creature.on_ground,
        wet: creature.water > 0.0,
        floats: habits.floats,
        opens_doors: creature.fiend.breaks_doors,
        longest_drop: creature.longest_drop(),
        reluctance: &habits.reluctance,
    }
}

fn tracked(creature: &Creature, terrain: &impl Terrain) -> [f64; 3] {
    let [x, y, z] = creature.pos;
    let foot = creature.feet();
    let height = if creature.water > 0.0 && creature.species.habits.floats {
        let is_wet = |rise: &i32| {
            let state = terrain.state([foot[0], foot[1] + rise, foot[2]]);
            traits(state).fluid == Some(FluidKind::Water)
        };
        let depth = (0..=DEEPEST_DIVE).take_while(is_wet).count() as i32;
        foot[1] + if depth > DEEPEST_DIVE { 0 } else { depth }
    } else {
        cell(y + 0.5)
    };
    [x, f64::from(height), z]
}

fn bottom_of(step: &Step) -> [f64; 3] {
    let [x, y, z] = step.at.map(f64::from);
    [x + 0.5, y, z + 0.5]
}

fn squared(v: [f64; 3]) -> f64 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}

pub(crate) fn unit(v: [f64; 3]) -> [f64; 3] {
    const FAINTEST: f64 = 1.0e-5_f32 as f64;
    let length = squared(v).sqrt();
    if length < FAINTEST {
        [0.0; 3]
    } else {
        v.map(|side| side / length)
    }
}

fn turns_back(here: [f64; 3], route: &Route) -> bool {
    let (step, Some(after)) = (&route.steps[route.next], route.steps.get(route.next + 1)) else {
        return false;
    };
    let fenced = matches!(
        step.footing,
        Footing::FireInNeighbor | Footing::DamagingInNeighbor | Footing::WalkableDoor
    );
    let node = bottom_of(step);
    if fenced || distance_squared(here, node) >= NEAR_SQUARED {
        return false;
    }
    let toward = |to: [f64; 3]| -> [f64; 3] { std::array::from_fn(|axis| to[axis] - here[axis]) };
    let (first, second) = (toward(node), toward(bottom_of(after)));
    let (nearest, next) = (squared(first), squared(second));
    if next >= nearest && nearest >= CLOSE_SQUARED {
        return false;
    }
    let (first, second) = (unit(first), unit(second));
    (0..3).map(|axis| first[axis] * second[axis]).sum::<f64>() < 0.0
}

impl Navigator {
    pub(crate) fn is_done(&self) -> bool {
        self.route.as_ref().is_none_or(Route::is_done)
    }

    pub(crate) fn halt(&mut self) {
        self.route = None;
    }

    #[cfg(test)]
    pub(crate) fn awaits(&self) -> bool {
        self.stale
    }

    pub(crate) fn route(&self) -> Option<&Route> {
        self.route.as_ref()
    }

    pub(crate) fn plot(
        &mut self,
        creature: &Creature,
        terrain: &impl Terrain,
        target: [i32; 3],
        reach: i32,
    ) -> Option<Route> {
        self.bearing = Some(target);
        self.chart(creature, terrain, target, reach)
    }

    fn chart(
        &mut self,
        creature: &Creature,
        terrain: &impl Terrain,
        target: [i32; 3],
        reach: i32,
    ) -> Option<Route> {
        if creature.pos[1] < f64::from(WORLD_MIN_Y) || !is_afoot(creature) {
            return None;
        }
        let goal = surface(terrain, target);
        if let Some(route) = &self.route
            && !route.is_done()
            && self.goal == Some(goal)
        {
            return Some(route.clone());
        }
        let range = creature.range().max(SHORTEST_RANGE);
        let search = Search {
            goal,
            reach,
            longest: range as f32,
            most_nodes: (range * NODES_PER_BLOCK) as i32,
        };
        self.goal = Some(goal);
        self.reach = reach;
        self.stall = Stall::default();
        Some(seek(terrain, &walker_of(creature), &search))
    }

    pub(crate) fn set_out(
        &mut self,
        creature: &Creature,
        terrain: &impl Terrain,
        route: Option<Route>,
        pace: f64,
    ) -> bool {
        self.pace = pace;
        let Some(route) = route else {
            self.route = None;
            return false;
        };
        if self
            .route
            .as_ref()
            .is_none_or(|known| !known.is_like(&route))
        {
            self.route = Some(route);
        }
        if self.is_done() {
            return false;
        }
        self.keep_covered(creature, terrain);
        if self.is_done() {
            return false;
        }
        self.checked = self.clock;
        self.checked_at = tracked(creature, terrain);
        true
    }

    fn keep_covered(&mut self, creature: &Creature, terrain: &impl Terrain) {
        let [x, y, z] = creature.pos;
        if !self.shuns_sky || terrain.is_open([x, y + 0.5, z].map(cell)) {
            return;
        }
        if let Some(route) = &mut self.route {
            let covered = route.steps.iter().position(|step| terrain.is_open(step.at));
            route.steps.truncate(covered.unwrap_or(route.steps.len()));
        }
    }

    pub(crate) fn tick(
        &mut self,
        creature: &Creature,
        terrain: &impl Terrain,
        now: i64,
        steering: &mut Steering,
    ) {
        if creature.species.habits.arachnid && self.is_done() {
            self.head_straight(creature, steering);
            return;
        }
        self.clock += 1;
        if self.stale {
            self.redo(creature, terrain, now);
        }
        if self.is_done() {
            return;
        }
        if is_afoot(creature) {
            self.advance(creature, terrain, now);
        } else {
            self.glide(creature, terrain);
        }
        if let Some(route) = &self.route
            && let Some(step) = route.steps.get(route.next)
        {
            let middle = f64::from((creature.build().width + 1.0) as i32) * 0.5;
            let [x, y, z] = step.at.map(f64::from);
            let to = [x + middle, y, z + middle];
            let under = to.map(cell);
            let floor = if is_air(terrain.state(below(under))) {
                y
            } else {
                floor_of(terrain, under)
            };
            steering.seek([to[0], floor, to[2]], self.pace);
        }
    }

    fn head_straight(&mut self, creature: &Creature, steering: &mut Steering) {
        let Some(at) = self.bearing else {
            return;
        };
        let width = f64::from(creature.build().width);
        let near = |height: i32| {
            let middle = [at[0], height, at[2]].map(|side| f64::from(side) + 0.5);
            distance_squared(middle, creature.pos) < width * width
        };
        let height = creature.pos[1];
        if near(at[1]) || height > f64::from(at[1]) && near(cell(height)) {
            self.bearing = None;
        } else {
            steering.seek(at.map(f64::from), self.pace);
        }
    }

    pub(crate) fn disturb(
        &mut self,
        creature: &Creature,
        terrain: &impl Terrain,
        now: i64,
        at: [i32; 3],
    ) {
        let Some(route) = self.route.as_ref().filter(|route| !route.is_done()) else {
            return;
        };
        let Some(last) = route.steps.last().filter(|_| !self.stale) else {
            return;
        };
        let ahead = (route.steps.len() - route.next) as f64;
        let middle =
            std::array::from_fn(|axis| (f64::from(last.at[axis]) + creature.pos[axis]) / 2.0);
        if distance_squared(at.map(|side| f64::from(side) + 0.5), middle) < ahead * ahead {
            self.redo(creature, terrain, now);
        }
    }

    fn redo(&mut self, creature: &Creature, terrain: &impl Terrain, now: i64) {
        let ready = now - self.redone > REDO_PERIOD && is_afoot(creature);
        let Some(goal) = self.goal.filter(|_| ready) else {
            self.stale = true;
            return;
        };
        self.stale = false;
        self.redone = now;
        self.route = None;
        self.route = self.chart(creature, terrain, goal, self.reach);
    }

    fn glide(&mut self, creature: &Creature, terrain: &impl Terrain) {
        let here = tracked(creature, terrain);
        let Some(route) = &mut self.route else {
            return;
        };
        let middle = f64::from((creature.build().width + 1.0) as i32) * 0.5;
        let [x, y, z] = route.steps[route.next].at.map(f64::from);
        let same_column = cell(here[0]) == cell(x + middle) && cell(here[2]) == cell(z + middle);
        if here[1] > y && same_column {
            route.next += 1;
        }
    }

    fn advance(&mut self, creature: &Creature, terrain: &impl Terrain, now: i64) {
        let here = tracked(creature, terrain);
        let width = creature.build().width;
        let slack = f64::from(if width > WIDE {
            width / 2.0
        } else {
            WIDE - width / 2.0
        });
        if let Some(route) = &mut self.route {
            let node = bottom_of(&route.steps[route.next]);
            let gap = |axis: usize| (creature.pos[axis] - node[axis]).abs();
            let arrived = gap(0) < slack && gap(2) < slack && gap(1) < 1.0;
            if arrived || turns_back(here, route) {
                route.next += 1;
            }
        }
        self.watch_progress(creature, here, now);
    }

    fn watch_progress(&mut self, creature: &Creature, here: [f64; 3], now: i64) {
        let speed = creature.pace;
        if self.clock - self.checked > CHECK_PERIOD {
            let expected = if speed >= 1.0 { speed } else { speed * speed };
            let least = expected * CHECK_PERIOD as f32 * LEAST_PART;
            if distance_squared(here, self.checked_at) < f64::from(least * least) {
                self.halt();
            }
            self.checked = self.clock;
            self.checked_at = here;
        }
        let Some(step) = self
            .route
            .as_ref()
            .and_then(|route| route.steps.get(route.next))
        else {
            return;
        };
        if self.stall.at == Some(step.at) {
            self.stall.spent += now - self.seen;
        } else {
            self.stall.at = Some(step.at);
            let far = distance_squared(here, bottom_of(step)).sqrt();
            self.stall.limit = if speed > 0.0 {
                far / f64::from(speed) * TICKS_PER_SECOND
            } else {
                0.0
            };
        }
        if self.stall.limit > 0.0 && self.stall.spent as f64 > self.stall.limit * PATIENCE {
            self.stall = Stall::default();
            self.halt();
        }
        self.seen = now;
    }
}
