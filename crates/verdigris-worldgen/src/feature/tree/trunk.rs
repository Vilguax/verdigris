use std::f32::consts::TAU;
use std::f64::consts::PI;

use serde_json::Value;

use crate::arith::floor_i32;
use crate::carver::sincos::sin_table;
use crate::feature::directions::{Direction, above, shifted, walk};
use crate::feature::error::{FeatureError, strip_ns};
use crate::feature::features::{float_of, int_of};
use crate::feature::lakes::field;
use crate::feature::numbers::IntProvider;
use crate::feature::placement::Pos;
use crate::feature::region::Region;
use crate::feature::rng::FeatureRng;
use crate::feature::states::StateSet;
use crate::feature::tree::growth::{Growth, Wood};
use crate::feature::tree::object_of;

const SQUARE: [(i32, i32); 4] = [(0, 0), (1, 0), (1, 1), (0, 1)];
const GROUND_ROWS: [Pos; 4] = [(0, 0, 0), (1, 0, 0), (0, 0, 1), (1, 0, 1)];
const FANCY_CROWN: i32 = 5;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Attachment {
    pub(crate) pos: Pos,
    pub(crate) extra: i32,
    pub(crate) double: bool,
}

fn single(pos: Pos) -> Attachment {
    Attachment {
        pos,
        extra: 0,
        double: false,
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TrunkPlacer {
    base_height: i32,
    height_rand_a: i32,
    height_rand_b: i32,
    shape: Shape,
}

#[derive(Clone, Debug)]
enum Shape {
    Straight,
    Giant,
    MegaJungle,
    DarkOak,
    Forking,
    Bending {
        min_height_for_leaves: i32,
        bend_length: IntProvider,
    },
    Fancy,
    Cherry(Box<Cherry>),
    UpwardsBranching(Box<UpwardsBranching>),
    Poplar {
        branches: IntProvider,
        above_branches: i32,
    },
}

#[derive(Clone, Debug)]
struct Cherry {
    count: IntProvider,
    length: IntProvider,
    start: (i32, i32),
    end: IntProvider,
}

#[derive(Clone, Debug)]
struct UpwardsBranching {
    steps: IntProvider,
    chance: f32,
    length: IntProvider,
}

struct Cluster {
    pos: Pos,
    base: i32,
}

impl TrunkPlacer {
    pub(crate) fn compile(config: &Value) -> Result<Self, FeatureError> {
        let obj = object_of(config, "trunk_placer")?;
        let provider = |key: &str| IntProvider::parse(field(config, key)?);
        let ty = field(config, "type")?.as_str().map(strip_ns);
        let shape = match ty {
            Some("straight_trunk_placer") => Shape::Straight,
            Some("giant_trunk_placer") => Shape::Giant,
            Some("mega_jungle_trunk_placer") => Shape::MegaJungle,
            Some("dark_oak_trunk_placer") => Shape::DarkOak,
            Some("forking_trunk_placer") => Shape::Forking,
            Some("fancy_trunk_placer") => Shape::Fancy,
            Some("bending_trunk_placer") => Shape::Bending {
                min_height_for_leaves: match obj.contains_key("min_height_for_leaves") {
                    true => int_of(obj, "min_height_for_leaves")?,
                    false => 1,
                },
                bend_length: provider("bend_length")?,
            },
            Some("cherry_trunk_placer") => {
                let start = field(config, "branch_start_offset_from_top")?;
                let start = object_of(start, "branch_start_offset_from_top")?;
                Shape::Cherry(Box::new(Cherry {
                    count: provider("branch_count")?,
                    length: provider("branch_horizontal_length")?,
                    start: (
                        int_of(start, "min_inclusive")?,
                        int_of(start, "max_inclusive")?,
                    ),
                    end: provider("branch_end_offset_from_top")?,
                }))
            }
            Some("upwards_branching_trunk_placer") => {
                Shape::UpwardsBranching(Box::new(UpwardsBranching {
                    steps: provider("extra_branch_steps")?,
                    chance: float_of(obj, "place_branch_per_log_probability")?,
                    length: provider("extra_branch_length")?,
                }))
            }
            Some("poplar_trunk_placer") => Shape::Poplar {
                branches: provider("branch_amount")?,
                above_branches: int_of(obj, "trunk_height_above_branches")?,
            },
            other => {
                return Err(FeatureError::UnknownType {
                    namespace: "trunk_placer".to_string(),
                    name: other.unwrap_or_default().to_string(),
                });
            }
        };
        Ok(Self {
            base_height: int_of(obj, "base_height")?,
            height_rand_a: int_of(obj, "height_rand_a")?,
            height_rand_b: int_of(obj, "height_rand_b")?,
            shape,
        })
    }

    pub(crate) fn height(&self, rng: &mut FeatureRng) -> i32 {
        self.base_height
            + rng.next_int_bounded(self.height_rand_a + 1)
            + rng.next_int_bounded(self.height_rand_b + 1)
    }

    pub(crate) fn grow<R: Region>(
        &self,
        g: &mut Growth<R>,
        wood: &Wood,
        height: i32,
        foot: Pos,
    ) -> Result<Vec<Attachment>, FeatureError> {
        match &self.shape {
            Shape::Straight => {
                g.place_below_trunk(wood, foot)?;
                column(g, wood, foot, height)?;
                Ok(vec![single(shifted(foot, (0, height, 0)))])
            }
            Shape::Giant => giant(g, wood, height, foot),
            Shape::MegaJungle => mega_jungle(g, wood, height, foot),
            Shape::DarkOak => dark_oak(g, wood, height, foot),
            Shape::Forking => forking(g, wood, height, foot),
            Shape::Bending {
                min_height_for_leaves,
                bend_length,
            } => bending(g, wood, height, foot, *min_height_for_leaves, bend_length),
            Shape::Fancy => fancy(g, wood, height, foot),
            Shape::Cherry(cherry) => cherry.grow(g, wood, height, foot),
            Shape::UpwardsBranching(branching) => branching.grow(g, wood, height, foot),
            Shape::Poplar {
                branches,
                above_branches,
            } => poplar(g, wood, height, foot, branches, *above_branches),
        }
    }
}

fn column<R: Region>(
    g: &mut Growth<R>,
    wood: &Wood,
    foot: Pos,
    height: i32,
) -> Result<(), FeatureError> {
    for y in 0..height {
        g.place_log(wood, shifted(foot, (0, y, 0)), None)?;
    }
    Ok(())
}

fn giant<R: Region>(
    g: &mut Growth<R>,
    wood: &Wood,
    height: i32,
    foot: Pos,
) -> Result<Vec<Attachment>, FeatureError> {
    for by in GROUND_ROWS {
        g.place_below_trunk(wood, shifted(foot, by))?;
    }
    for y in 0..height {
        let cells = if y < height - 1 { 4 } else { 1 };
        for (dx, dz) in &SQUARE[..cells] {
            g.place_log(wood, shifted(foot, (*dx, y, *dz)), None)?;
        }
    }
    Ok(vec![Attachment {
        pos: shifted(foot, (0, height, 0)),
        extra: 0,
        double: true,
    }])
}

fn mega_jungle<R: Region>(
    g: &mut Growth<R>,
    wood: &Wood,
    height: i32,
    foot: Pos,
) -> Result<Vec<Attachment>, FeatureError> {
    let mut out = giant(g, wood, height, foot)?;
    let table = sin_table();
    let mut b = height - 2 - g.rng.next_int_bounded(4);
    while b > height / 2 {
        let angle = g.rng.next_float() * TAU;
        let reach = |unit: f32, j: i32| (1.5 + unit * j as f32) as i32;
        let (mut x, mut z) = (0, 0);
        for j in 0..5 {
            x = reach(table.cos_t(angle), j);
            z = reach(table.sin_t(angle), j);
            g.place_log(wood, shifted(foot, (x, b - 3 + j / 2, z)), None)?;
        }
        out.push(Attachment {
            pos: shifted(foot, (x, b, z)),
            extra: -2,
            double: false,
        });
        b -= 2 + g.rng.next_int_bounded(4);
    }
    Ok(out)
}

fn dark_oak<R: Region>(
    g: &mut Growth<R>,
    wood: &Wood,
    height: i32,
    foot: Pos,
) -> Result<Vec<Attachment>, FeatureError> {
    for by in GROUND_ROWS {
        g.place_below_trunk(wood, shifted(foot, by))?;
    }
    let lean = g.horizontal();
    let bend = height - g.rng.next_int_bounded(4);
    let mut steps = 2 - g.rng.next_int_bounded(3);
    let mut at = foot;
    for y in 0..height {
        if y >= bend && steps > 0 {
            at = lean.from(at);
            steps -= 1;
        }
        let corner = shifted(at, (0, y, 0));
        let here = g.read(corner)?;
        if g.kinds.air.contains(here) || g.kinds.leaves.contains(here) {
            for by in GROUND_ROWS {
                g.place_log(wood, shifted(corner, by), None)?;
            }
        }
    }
    let mut out = vec![Attachment {
        pos: shifted(at, (0, height - 1, 0)),
        extra: 0,
        double: true,
    }];
    for ox in -1..=2 {
        for oz in -1..=2 {
            let inside = (0..=1).contains(&ox) && (0..=1).contains(&oz);
            if inside || g.rng.next_int_bounded(3) > 0 {
                continue;
            }
            let length = g.rng.next_int_bounded(3) + 2;
            for k in 0..length {
                g.place_log(wood, shifted(foot, (ox, height - 2 - k, oz)), None)?;
            }
            out.push(single(shifted(foot, (ox, height - 1, oz))));
        }
    }
    Ok(out)
}

fn forking<R: Region>(
    g: &mut Growth<R>,
    wood: &Wood,
    height: i32,
    foot: Pos,
) -> Result<Vec<Attachment>, FeatureError> {
    g.place_below_trunk(wood, foot)?;
    let mut out = Vec::new();
    let lean = g.horizontal();
    let bend = height - g.rng.next_int_bounded(4) - 1;
    let mut steps = 3 - g.rng.next_int_bounded(3);
    let mut at = foot;
    let mut top = None;
    for y in 0..height {
        if y >= bend && steps > 0 {
            at = lean.from(at);
            steps -= 1;
        }
        if g.place_log(wood, shifted(at, (0, y, 0)), None)? {
            top = Some(y + 1);
        }
    }
    if let Some(top) = top {
        out.push(Attachment {
            pos: shifted(at, (0, top, 0)),
            extra: 1,
            double: false,
        });
    }
    let fork = g.horizontal();
    if fork == lean {
        return Ok(out);
    }
    at = foot;
    top = None;
    let from = bend - g.rng.next_int_bounded(2) - 1;
    let steps = 1 + g.rng.next_int_bounded(3);
    for y in (from..height).take(steps as usize) {
        if y >= 1 {
            at = fork.from(at);
            if g.place_log(wood, shifted(at, (0, y, 0)), None)? {
                top = Some(y + 1);
            }
        }
    }
    if let Some(top) = top {
        out.push(single(shifted(at, (0, top, 0))));
    }
    Ok(out)
}

fn bending<R: Region>(
    g: &mut Growth<R>,
    wood: &Wood,
    height: i32,
    foot: Pos,
    min_height_for_leaves: i32,
    bend_length: &IntProvider,
) -> Result<Vec<Attachment>, FeatureError> {
    let lean = g.horizontal();
    g.place_below_trunk(wood, foot)?;
    let mut out = Vec::new();
    let mut at = foot;
    let last = height - 1;
    for i in 0..=last {
        if i + 1 >= last + g.rng.next_int_bounded(2) {
            at = lean.from(at);
        }
        g.place_log(wood, at, None)?;
        if i >= min_height_for_leaves {
            out.push(single(at));
        }
        at = above(at);
    }
    let length = bend_length.sample(g.rng);
    for _ in 0..=length {
        g.place_log(wood, at, None)?;
        out.push(single(at));
        at = lean.from(at);
    }
    Ok(out)
}

fn segment(from: Pos, to: Pos) -> impl Iterator<Item = Pos> {
    let (dx, dy, dz) = (to.0 - from.0, to.1 - from.1, to.2 - from.2);
    let steps = dx.abs().max(dy.abs()).max(dz.abs());
    let along =
        move |delta: i32, i: i32| (0.5 + i as f32 * (delta as f32 / steps as f32)).floor() as i32;
    (0..=steps).map(move |i| shifted(from, (along(dx, i), along(dy, i), along(dz, i))))
}

fn is_open<R: Region>(
    g: &Growth<R>,
    wood: &Wood,
    from: Pos,
    to: Pos,
) -> Result<bool, FeatureError> {
    if from == to {
        return Ok(true);
    }
    for pos in segment(from, to) {
        let here = g.read(pos)?;
        if !wood.free.contains(here) && !g.kinds.logs.contains(here) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn limb<R: Region>(g: &mut Growth<R>, wood: &Wood, from: Pos, to: Pos) -> Result<(), FeatureError> {
    for pos in segment(from, to) {
        let (dx, dz) = ((pos.0 - from.0).abs(), (pos.2 - from.2).abs());
        let axis = match dx.max(dz) {
            0 => "y",
            most if dx == most => "x",
            _ => "z",
        };
        g.place_log(wood, pos, Some(axis))?;
    }
    Ok(())
}

fn fancy_reach(height: i32, y: i32) -> Option<f32> {
    if (y as f32) < height as f32 * 0.3 {
        return None;
    }
    let radius = height as f32 / 2.0;
    let away = radius - y as f32;
    let reach = if away == 0.0 {
        radius
    } else if away.abs() >= radius {
        0.0
    } else {
        (radius * radius - away * away).sqrt()
    };
    Some(reach * 0.5)
}

fn fancy<R: Region>(
    g: &mut Growth<R>,
    wood: &Wood,
    height: i32,
    foot: Pos,
) -> Result<Vec<Attachment>, FeatureError> {
    let height = height + 2;
    let trunk = floor_i32(f64::from(height) * 0.618);
    g.place_below_trunk(wood, foot)?;
    let per_level = floor_i32(1.382 + (f64::from(height) / 13.0).powi(2)).min(1);
    let trunk_top = foot.1 + trunk;
    let crown = height - FANCY_CROWN;
    let mut clusters = vec![Cluster {
        pos: shifted(foot, (0, crown, 0)),
        base: trunk_top,
    }];
    for y in (0..=crown).rev() {
        let Some(reach) = fancy_reach(height, y) else {
            continue;
        };
        for _ in 0..per_level {
            let radius = f64::from(reach) * (f64::from(g.rng.next_float()) + 0.328);
            let angle = f64::from(g.rng.next_float() * 2.0) * PI;
            let x = floor_i32(radius * angle.sin() + 0.5);
            let z = floor_i32(radius * angle.cos() + 0.5);
            let pos = shifted(foot, (x, y - 1, z));
            if !is_open(g, wood, pos, shifted(pos, (0, FANCY_CROWN, 0)))? {
                continue;
            }
            let slope = f64::from(x * x + z * z).sqrt() * 0.381;
            let wanted = f64::from(pos.1) - slope;
            let base = if wanted > f64::from(trunk_top) {
                trunk_top
            } else {
                wanted as i32
            };
            if is_open(g, wood, (foot.0, base, foot.2), pos)? {
                clusters.push(Cluster { pos, base });
            }
        }
    }
    limb(g, wood, foot, shifted(foot, (0, trunk, 0)))?;
    clusters.retain(|c| f64::from(c.base - foot.1) >= f64::from(height) * 0.2);
    for cluster in &clusters {
        let base = (foot.0, cluster.base, foot.2);
        if base != cluster.pos {
            limb(g, wood, base, cluster.pos)?;
        }
    }
    Ok(clusters.iter().map(|c| single(c.pos)).collect())
}

impl Cherry {
    fn grow<R: Region>(
        &self,
        g: &mut Growth<R>,
        wood: &Wood,
        height: i32,
        foot: Pos,
    ) -> Result<Vec<Attachment>, FeatureError> {
        g.place_below_trunk(wood, foot)?;
        let (min, max) = self.start;
        let first = (height - 1 + g.rng.next_int_between(min, max)).max(0);
        let mut second = (height - 1 + g.rng.next_int_between(min, max - 1)).max(0);
        if second >= first {
            second += 1;
        }
        let count = self.count.sample(g.rng);
        let trunk = match count {
            3.. => height,
            2 => first.max(second) + 1,
            _ => first + 1,
        };
        column(g, wood, foot, trunk)?;
        let mut out = Vec::new();
        if count >= 3 {
            out.push(single(shifted(foot, (0, trunk, 0))));
        }
        let side = g.horizontal();
        out.push(self.branch(g, wood, height, foot, (side, first, trunk))?);
        if count >= 2 {
            let other = (side.opposite(), second, trunk);
            out.push(self.branch(g, wood, height, foot, other)?);
        }
        Ok(out)
    }

    fn branch<R: Region>(
        &self,
        g: &mut Growth<R>,
        wood: &Wood,
        height: i32,
        foot: Pos,
        (side, start, trunk): (Direction, i32, i32),
    ) -> Result<Attachment, FeatureError> {
        let end_height = height - 1 + self.end.sample(g.rng);
        let wide = start < trunk - 1 || end_height < start;
        let length = self.length.sample(g.rng) + i32::from(wide);
        let end = side.far_from(shifted(foot, (0, end_height, 0)), length);
        let mut at = shifted(foot, (0, start, 0));
        for _ in 0..1 + i32::from(wide) {
            at = side.from(at);
            g.place_log(wood, at, Some(side.axis()))?;
        }
        let climb = if end.1 > at.1 {
            Direction::Up
        } else {
            Direction::Down
        };
        loop {
            let left = walk(at, end);
            if left == 0 {
                return Ok(single(above(end)));
            }
            let vertical = (end.1 - at.1).abs() as f32 / left as f32;
            let next = if g.chance(vertical) { climb } else { side };
            at = next.from(at);
            g.place_log(wood, at, Some(next.axis()))?;
        }
    }
}

impl UpwardsBranching {
    fn grow<R: Region>(
        &self,
        g: &mut Growth<R>,
        wood: &Wood,
        height: i32,
        foot: Pos,
    ) -> Result<Vec<Attachment>, FeatureError> {
        let mut out = Vec::new();
        for y in 0..height {
            let at = shifted(foot, (0, y, 0));
            if g.place_log(wood, at, None)? && y < height - 1 && g.chance(self.chance) {
                self.branch(g, wood, height, at, &mut out)?;
            }
            if y == height - 1 {
                out.push(single(above(at)));
            }
        }
        Ok(out)
    }

    fn branch<R: Region>(
        &self,
        g: &mut Growth<R>,
        wood: &Wood,
        height: i32,
        from: Pos,
        out: &mut Vec<Attachment>,
    ) -> Result<(), FeatureError> {
        let side = g.horizontal();
        let length = self.length.sample(g.rng);
        let start = (length - self.length.sample(g.rng) - 1).max(0);
        let steps = self.steps.sample(g.rng);
        let mut at = from;
        let mut top = start;
        for j in (start..height).take(steps.max(0) as usize) {
            if j < 1 {
                continue;
            }
            at = side.from(at);
            let log = shifted(at, (0, j, 0));
            top = j + i32::from(g.place_log(wood, log, None)?);
            out.push(single(log));
        }
        if top > 1 {
            out.push(single(shifted(at, (0, top, 0))));
            out.push(single(shifted(at, (0, top - 2, 0))));
        }
        Ok(())
    }
}

fn poplar<R: Region>(
    g: &mut Growth<R>,
    wood: &Wood,
    height: i32,
    foot: Pos,
    branches: &IntProvider,
    above_branches: i32,
) -> Result<Vec<Attachment>, FeatureError> {
    let crown = height - above_branches;
    g.place_below_trunk(wood, foot)?;
    for y in 0..height {
        let at = shifted(foot, (0, y, 0));
        g.place_log(wood, at, None)?;
        let mut sides = Direction::ALL;
        g.rng.shuffle(&mut sides);
        if y != crown - 1 {
            continue;
        }
        let count = branches.sample(g.rng).max(0) as usize;
        let horizontal = sides.iter().filter(|d| Direction::HORIZONTAL.contains(d));
        for side in horizontal.take(count) {
            g.place_log(wood, side.from(at), Some(side.axis()))?;
        }
    }
    Ok(vec![single(shifted(foot, (0, crown, 0)))])
}

pub(crate) fn grows_through(config: &Value) -> Result<Option<StateSet>, FeatureError> {
    match config.get("can_grow_through") {
        Some(blocks) => crate::feature::lakes::block_set(blocks).map(Some),
        None => Ok(None),
    }
}
