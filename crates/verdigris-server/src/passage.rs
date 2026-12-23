use verdigris_protocol::collision::{Aabb, FluidKind};

use crate::item_physics::{cell, fluid_height};

pub(crate) const SHRINK: f64 = 1.0e-5_f32 as f64;
pub(crate) const MOST_STEPS: usize = 16;
const EDGE: f64 = 1.0e-7;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Element {
    Frost,
    Fire(i32),
    Lava,
    Melt([i32; 3]),
    Water,
}

impl From<FluidKind> for Element {
    fn from(kind: FluidKind) -> Self {
        match kind {
            FluidKind::Water => Element::Water,
            FluidKind::Lava => Element::Lava,
        }
    }
}

#[derive(Default)]
pub(crate) struct Pending {
    step: usize,
    current: Vec<Element>,
    settled: Vec<Element>,
}

impl Pending {
    pub(crate) fn add(&mut self, step: usize, element: Element) {
        if step != self.step {
            self.flush();
            self.step = step;
        }
        if !self.current.contains(&element) {
            self.current.push(element);
        }
    }

    pub(crate) fn step(&self) -> usize {
        self.step
    }

    fn flush(&mut self) {
        self.current.sort();
        self.settled.append(&mut self.current);
    }

    pub(crate) fn settled(mut self) -> Vec<Element> {
        self.flush();
        self.settled
    }
}

pub(crate) fn is_drenched(
    at: [i32; 3],
    kind: FluidKind,
    path: &Aabb,
    state: &impl Fn([i32; 3]) -> i32,
) -> bool {
    let height = fluid_height(at, kind, state).unwrap_or(0.0);
    let low = at.map(f64::from);
    let filled = Aabb {
        min: low,
        max: [low[0] + 1.0, low[1] + height, low[2] + 1.0],
    };
    filled.intersects(&path.inflate([-EDGE; 3]))
}

fn length_squared(v: [f64; 3]) -> f64 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}

fn furthest_corner(moved: [f64; 3]) -> [f64; 3] {
    let [x, y, z] = moved.map(f64::abs);
    let [sx, sy, sz] = moved.map(|side| if side >= 0.0 { 1.0 } else { -1.0 });
    if x <= y && x <= z {
        [-sx, -sz, sy]
    } else if y <= z {
        [sz, -sy, -sx]
    } else {
        [-sy, sx, -sz]
    }
}

fn directed(low: f64, high: f64, moved: f64) -> impl Iterator<Item = i32> + Clone {
    let (low, high) = (cell(low.min(high)), cell(low.max(high)));
    let count = high - low;
    (0..=count).map(move |step| {
        if moved >= 0.0 {
            low + step
        } else {
            high - step
        }
    })
}

fn block_cells(area: &Aabb, moved: [f64; 3]) -> Vec<[i32; 3]> {
    let side = |axis: usize| directed(area.min[axis], area.max[axis], moved[axis]);
    let mut found = Vec::new();
    for y in side(1) {
        if moved[0].abs() < moved[2].abs() {
            for z in side(2) {
                found.extend(side(0).map(|x| [x, y, z]));
            }
        } else {
            for x in side(0) {
                found.extend(side(2).map(|z| [x, y, z]));
            }
        }
    }
    found
}

fn still_cells(area: &Aabb) -> Vec<[i32; 3]> {
    let side = |axis: usize| cell(area.min[axis])..=cell(area.max[axis]);
    let mut found = Vec::new();
    for z in side(2) {
        for y in side(1) {
            found.extend(side(0).map(|x| [x, y, z]));
        }
    }
    found
}

pub(crate) fn walk(
    (start, end): (&Aabb, &Aabb),
    moved: [f64; 3],
    left: usize,
    mut visit: impl FnMut([i32; 3], usize),
) -> usize {
    if length_squared(moved) < SHRINK * SHRINK {
        for at in still_cells(end) {
            visit(at, 1);
        }
        return 1;
    }
    for at in block_cells(start, moved) {
        visit(at, 1);
    }
    let corner = furthest_corner(moved);
    let size: [f64; 3] = std::array::from_fn(|axis| end.max[axis] - end.min[axis]);
    let tip: [f64; 3] = std::array::from_fn(|axis| {
        (end.min[axis] + end.max[axis]) * 0.5 + size[axis] * 0.5 * corner[axis]
    });
    let tail: [f64; 3] = std::array::from_fn(|axis| tip[axis] - moved[axis]);
    let mut at = tail.map(cell);
    let mut next: [f64; 3] = std::array::from_fn(|axis| {
        let inside = tail[axis] - f64::from(at[axis]);
        if moved[axis] > 0.0 {
            (1.0 - inside) / moved[axis]
        } else if moved[axis] < 0.0 {
            inside / -moved[axis]
        } else {
            f64::MAX
        }
    });
    let mut steps = 0;
    while next.iter().any(|&time| time <= 1.0) {
        let axis = if next[0] < next[1] {
            if next[0] < next[2] { 0 } else { 2 }
        } else if next[1] < next[2] {
            1
        } else {
            2
        };
        steps += 1;
        if steps > left {
            return left;
        }
        let time = next[axis];
        at[axis] += if moved[axis] > 0.0 { 1 } else { -1 };
        next[axis] += 1.0 / moved[axis].abs();
        let near: [f64; 3] = std::array::from_fn(|axis| {
            let low = f64::from(at[axis]);
            (tail[axis] + moved[axis] * time).clamp(low + SHRINK, low + 1.0 - SHRINK)
        });
        let far: [f64; 3] = std::array::from_fn(|axis| near[axis] - size[axis] * corner[axis]);
        let area = Aabb {
            min: std::array::from_fn(|axis| near[axis].min(far[axis])),
            max: std::array::from_fn(|axis| near[axis].max(far[axis])),
        };
        for at in block_cells(&area, moved) {
            visit(at, 1 + steps);
        }
    }
    for at in block_cells(end, moved) {
        visit(at, 2 + steps);
    }
    steps + 1
}
