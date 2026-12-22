use serde_json::Value;

use crate::feature::directions::{Direction, above, below, shifted, walk};
use crate::feature::error::{FeatureError, strip_ns};
use crate::feature::features::{StateProvider, float_of, int_of};
use crate::feature::lakes::field;
use crate::feature::numbers::IntProvider;
use crate::feature::placement::Pos;
use crate::feature::region::Region;
use crate::feature::rng::FeatureRng;
use crate::feature::states::with_property;
use crate::feature::tree::growth::Growth;
use crate::feature::tree::object_of;
use crate::feature::tree::trunk::Attachment;

const HANGING_REACH: i32 = 7;
const MEGA_REACH: i32 = 7;
const POPLAR_LOG_COVER: i32 = 4;

#[derive(Clone, Debug)]
pub(crate) struct FoliagePlacer {
    radius: IntProvider,
    offset: IntProvider,
    shape: Shape,
}

#[derive(Clone, Debug)]
enum Shape {
    Blob(IntProvider),
    Bush(IntProvider),
    Fancy(IntProvider),
    Jungle(IntProvider),
    Pine(IntProvider),
    Spruce {
        trunk_height: IntProvider,
    },
    MegaPine {
        crown_height: IntProvider,
    },
    Acacia,
    DarkOak,
    RandomSpread {
        height: IntProvider,
        attempts: i32,
    },
    Cherry(Box<Cherry>),
    Poplar {
        height: IntProvider,
        side_hole_chance: f32,
    },
}

#[derive(Clone, Debug)]
struct Cherry {
    height: IntProvider,
    wide_bottom_layer_hole_chance: f32,
    corner_hole_chance: f32,
    hanging_leaves_chance: f32,
    hanging_leaves_extension_chance: f32,
}

pub(crate) struct Crown<'a> {
    pub(crate) foliage: &'a StateProvider,
    pub(crate) trunk: &'a StateProvider,
    pub(crate) height: i32,
    pub(crate) radius: i32,
}

#[derive(Clone, Copy)]
struct Cell {
    dx: i32,
    dz: i32,
    x: i32,
    z: i32,
    y: i32,
    radius: i32,
}

impl Cell {
    fn is_corner(&self) -> bool {
        self.x == self.radius && self.z == self.radius
    }

    fn is_edge(&self) -> bool {
        self.x == self.radius || self.z == self.radius
    }

    fn beyond_circle(&self) -> bool {
        self.x * self.x + self.z * self.z > self.radius * self.radius
    }
}

fn cells(radius: i32, y: i32, double: bool) -> impl Iterator<Item = Cell> {
    let end = radius + i32::from(double);
    let near = move |d: i32| {
        if double {
            d.abs().min((d - 1).abs())
        } else {
            d.abs()
        }
    };
    (-radius..=end).flat_map(move |dx| {
        (-radius..=end).map(move |dz| Cell {
            dx,
            dz,
            x: near(dx),
            z: near(dz),
            y,
            radius,
        })
    })
}

fn row<R: Region>(
    g: &mut Growth<R>,
    foliage: &StateProvider,
    base: &Attachment,
    radius: i32,
    y: i32,
    mut skips: impl FnMut(Cell, &mut FeatureRng) -> bool,
) -> Result<(), FeatureError> {
    for cell in cells(radius, y, base.double) {
        if !skips(cell, g.rng) {
            g.place_leaf(foliage, shifted(base.pos, (cell.dx, y, cell.dz)))?;
        }
    }
    Ok(())
}

impl FoliagePlacer {
    pub(crate) fn compile(config: &Value) -> Result<Self, FeatureError> {
        let obj = object_of(config, "foliage_placer")?;
        let provider = |key: &str| IntProvider::parse(field(config, key)?);
        let ty = field(config, "type")?.as_str().map(strip_ns);
        let shape = match ty {
            Some("blob_foliage_placer") => Shape::Blob(provider("height")?),
            Some("bush_foliage_placer") => Shape::Bush(provider("height")?),
            Some("fancy_foliage_placer") => Shape::Fancy(provider("height")?),
            Some("jungle_foliage_placer") => Shape::Jungle(provider("height")?),
            Some("pine_foliage_placer") => Shape::Pine(provider("height")?),
            Some("spruce_foliage_placer") => Shape::Spruce {
                trunk_height: provider("trunk_height")?,
            },
            Some("mega_pine_foliage_placer") => Shape::MegaPine {
                crown_height: provider("crown_height")?,
            },
            Some("acacia_foliage_placer") => Shape::Acacia,
            Some("dark_oak_foliage_placer") => Shape::DarkOak,
            Some("random_spread_foliage_placer") => Shape::RandomSpread {
                height: provider("foliage_height")?,
                attempts: int_of(obj, "leaf_placement_attempts")?,
            },
            Some("cherry_foliage_placer") => Shape::Cherry(Box::new(Cherry {
                height: provider("height")?,
                wide_bottom_layer_hole_chance: float_of(obj, "wide_bottom_layer_hole_chance")?,
                corner_hole_chance: float_of(obj, "corner_hole_chance")?,
                hanging_leaves_chance: float_of(obj, "hanging_leaves_chance")?,
                hanging_leaves_extension_chance: float_of(obj, "hanging_leaves_extension_chance")?,
            })),
            Some("poplar_foliage_placer") => Shape::Poplar {
                height: provider("height")?,
                side_hole_chance: float_of(obj, "side_hole_chance")?,
            },
            other => {
                return Err(FeatureError::UnknownType {
                    namespace: "foliage_placer".to_string(),
                    name: other.unwrap_or_default().to_string(),
                });
            }
        };
        Ok(Self {
            radius: provider("radius")?,
            offset: provider("offset")?,
            shape,
        })
    }

    pub(crate) fn height(&self, rng: &mut FeatureRng, tree_height: i32) -> i32 {
        match &self.shape {
            Shape::Blob(height)
            | Shape::Bush(height)
            | Shape::Fancy(height)
            | Shape::Jungle(height)
            | Shape::Pine(height)
            | Shape::RandomSpread { height, .. }
            | Shape::Poplar { height, .. } => height.sample(rng),
            Shape::Cherry(cherry) => cherry.height.sample(rng),
            Shape::Spruce { trunk_height } => (tree_height - trunk_height.sample(rng)).max(4),
            Shape::MegaPine { crown_height } => crown_height.sample(rng),
            Shape::Acacia => 0,
            Shape::DarkOak => 4,
        }
    }

    pub(crate) fn radius(&self, rng: &mut FeatureRng, bare_height: i32) -> i32 {
        let radius = self.radius.sample(rng);
        match self.shape {
            Shape::Pine(_) => radius + rng.next_int_bounded((bare_height + 1).max(1)),
            _ => radius,
        }
    }

    pub(crate) fn grow<R: Region>(
        &self,
        g: &mut Growth<R>,
        crown: &Crown,
        at: &Attachment,
    ) -> Result<(), FeatureError> {
        let o = self.offset.sample(g.rng);
        let leaves = crown.foliage;
        let (height, wide) = (crown.height, crown.radius + at.extra);
        let raised = Attachment {
            pos: shifted(at.pos, (0, o, 0)),
            ..*at
        };
        match &self.shape {
            Shape::Blob(_) => {
                for y in (o - height..=o).rev() {
                    row(g, leaves, at, (wide - 1 - y / 2).max(0), y, |c, rng| {
                        c.is_corner() && (rng.next_int_bounded(2) == 0 || y == 0)
                    })?;
                }
            }
            Shape::Bush(_) => {
                for y in (o - height..=o).rev() {
                    row(g, leaves, at, wide - 1 - y, y, |c, rng| {
                        c.is_corner() && rng.next_int_bounded(2) == 0
                    })?;
                }
            }
            Shape::Fancy(_) => {
                for y in (o - height..=o).rev() {
                    let end = y == o || y == o - height;
                    let radius = crown.radius + i32::from(!end);
                    row(g, leaves, at, radius, y, |c, _| {
                        let (x, z) = (c.x as f32 + 0.5, c.z as f32 + 0.5);
                        x * x + z * z > (c.radius * c.radius) as f32
                    })?;
                }
            }
            Shape::Spruce { .. } => {
                let mut radius = g.rng.next_int_bounded(2);
                let (mut most, mut least) = (1, 0);
                for y in (-height..=o).rev() {
                    row(g, leaves, at, radius, y, |c, _| {
                        c.is_corner() && c.radius > 0
                    })?;
                    if radius >= most {
                        radius = least;
                        least = 1;
                        most = (most + 1).min(wide);
                    } else {
                        radius += 1;
                    }
                }
            }
            Shape::Pine(_) => {
                let mut radius = 0;
                for y in (o - height..=o).rev() {
                    row(g, leaves, at, radius, y, |c, _| {
                        c.is_corner() && c.radius > 0
                    })?;
                    if radius >= 1 && y == o - height + 1 {
                        radius -= 1;
                    } else if radius < wide {
                        radius += 1;
                    }
                }
            }
            Shape::MegaPine { .. } => {
                let mut previous = 0;
                for y in o - height..=o {
                    let down = -y;
                    let smooth = wide + (down as f32 / height as f32 * 3.5).floor() as i32;
                    let jagged = down > 0 && smooth == previous && (at.pos.1 + y) & 1 == 0;
                    row(g, leaves, at, smooth + i32::from(jagged), y, |c, _| {
                        c.x + c.z >= MEGA_REACH || c.beyond_circle()
                    })?;
                    previous = smooth;
                }
            }
            Shape::Jungle(_) => {
                let rows = if at.double {
                    height
                } else {
                    1 + g.rng.next_int_bounded(2)
                };
                for y in (o - rows..=o).rev() {
                    row(g, leaves, at, wide + 1 - y, y, |c, _| {
                        c.x + c.z >= MEGA_REACH || c.beyond_circle()
                    })?;
                }
            }
            Shape::Acacia => {
                let skips = |c: Cell, _: &mut FeatureRng| match c.y {
                    0 => (c.x > 1 || c.z > 1) && c.x != 0 && c.z != 0,
                    _ => c.is_corner() && c.radius > 0,
                };
                row(g, leaves, &raised, wide, -1 - height, skips)?;
                row(g, leaves, &raised, crown.radius - 1, -height, skips)?;
                row(g, leaves, &raised, wide - 1, 0, skips)?;
            }
            Shape::DarkOak => dark_oak(g, leaves, &raised, crown.radius)?,
            Shape::RandomSpread { attempts, .. } => {
                for _ in 0..*attempts {
                    let mut spread = |n: i32| g.rng.next_int_bounded(n) - g.rng.next_int_bounded(n);
                    let dx = spread(crown.radius);
                    let dy = spread(height);
                    let dz = spread(crown.radius);
                    g.place_leaf(leaves, shifted(at.pos, (dx, dy, dz)))?;
                }
            }
            Shape::Cherry(cherry) => cherry.grow(g, leaves, &raised, height, wide - 1)?,
            Shape::Poplar {
                side_hole_chance, ..
            } => poplar(g, crown, &raised, wide - 1, *side_hole_chance)?,
        }
        Ok(())
    }
}

fn dark_oak<R: Region>(
    g: &mut Growth<R>,
    leaves: &StateProvider,
    at: &Attachment,
    radius: i32,
) -> Result<(), FeatureError> {
    let double = at.double;
    let outside = |d: i32, r: i32| d == -r || d >= r;
    let skips = |c: Cell, _: &mut FeatureRng| match c.y {
        0 if double => outside(c.dx, c.radius) && outside(c.dz, c.radius),
        -1 if !double => c.is_corner(),
        1 => c.x + c.z > 2 * c.radius - 2,
        _ => false,
    };
    row(g, leaves, at, radius + 2, -1, skips)?;
    if !double {
        return row(g, leaves, at, radius + 1, 0, skips);
    }
    row(g, leaves, at, radius + 3, 0, skips)?;
    row(g, leaves, at, radius + 2, 1, skips)?;
    if g.rng.next_boolean() {
        row(g, leaves, at, radius, 2, skips)?;
    }
    Ok(())
}

impl Cherry {
    fn skips(&self, c: Cell, rng: &mut FeatureRng) -> bool {
        if c.y == -1 && c.is_edge() && rng.next_float() < self.wide_bottom_layer_hole_chance {
            return true;
        }
        if c.radius > 2 {
            c.is_corner()
                || c.x + c.z > 2 * c.radius - 2 && rng.next_float() < self.corner_hole_chance
        } else {
            c.is_corner() && rng.next_float() < self.corner_hole_chance
        }
    }

    fn grow<R: Region>(
        &self,
        g: &mut Growth<R>,
        leaves: &StateProvider,
        at: &Attachment,
        height: i32,
        radius: i32,
    ) -> Result<(), FeatureError> {
        let skips = |c: Cell, rng: &mut FeatureRng| self.skips(c, rng);
        row(g, leaves, at, radius - 2, height - 3, skips)?;
        row(g, leaves, at, radius - 1, height - 4, skips)?;
        for y in (0..=height - 5).rev() {
            row(g, leaves, at, radius, y, skips)?;
        }
        for (radius, y) in [(radius, -1), (radius - 1, -2)] {
            row(g, leaves, at, radius, y, skips)?;
            self.hang(g, leaves, at, radius, y)?;
        }
        Ok(())
    }

    fn hang<R: Region>(
        &self,
        g: &mut Growth<R>,
        leaves: &StateProvider,
        at: &Attachment,
        radius: i32,
        y: i32,
    ) -> Result<(), FeatureError> {
        let end = radius + i32::from(at.double);
        let center = below(at.pos);
        for along in Direction::HORIZONTAL {
            let side = along.clockwise();
            let out = match side {
                Direction::South | Direction::East => end,
                _ => radius,
            };
            let edge = side.far_from(shifted(at.pos, (0, y - 1, 0)), out);
            for i in -radius..end {
                let pos = along.far_from(edge, i);
                if g.leaves.contains(above(pos))
                    && hang_one(g, leaves, pos, center, self.hanging_leaves_chance)?
                {
                    let chance = self.hanging_leaves_extension_chance;
                    hang_one(g, leaves, below(pos), center, chance)?;
                }
            }
        }
        Ok(())
    }
}

fn hang_one<R: Region>(
    g: &mut Growth<R>,
    leaves: &StateProvider,
    pos: Pos,
    center: Pos,
    chance: f32,
) -> Result<bool, FeatureError> {
    if walk(pos, center) >= HANGING_REACH || g.rng.next_float() > chance {
        return Ok(false);
    }
    g.place_leaf(leaves, pos)
}

fn diamond_cut(c: &Cell, same_sign: bool, narrow: bool) -> i32 {
    let long = c.dx != 0 && c.dz != 0 && (c.dx.signum() == c.dz.signum()) == same_sign;
    if long {
        c.radius - 1
    } else if narrow {
        c.radius + 1
    } else {
        c.radius
    }
}

fn poplar<R: Region>(
    g: &mut Growth<R>,
    crown: &Crown,
    at: &Attachment,
    radius: i32,
    side_hole_chance: f32,
) -> Result<(), FeatureError> {
    let (leaves, height) = (crown.foliage, crown.height);
    let same_sign = g.rng.next_boolean();
    let skips = |c: Cell, rng: &mut FeatureRng| {
        let c = Cell {
            x: c.dx.abs(),
            z: c.dz.abs(),
            ..c
        };
        let narrow = c.y == height - 1 || c.y == height - 2;
        if narrow && c.is_edge() {
            return true;
        }
        let hole = i32::from(rng.next_float() <= side_hole_chance);
        c.x + c.z > 2 * c.radius - (diamond_cut(&c, same_sign, narrow) + hole)
    };
    row(g, leaves, at, radius - 2, height - 1, skips)?;
    row(g, leaves, at, radius - 1, height - 2, skips)?;
    row(g, leaves, at, radius - 1, height - 3, skips)?;
    let logs_at = height - 4;
    for y in (1..=logs_at).rev() {
        row(g, leaves, at, radius, y, skips)?;
    }
    for c in cells(radius, logs_at, at.double) {
        let (x, z) = (c.dx.abs(), c.dz.abs());
        let covered = |across: i32, along: i32| across == 0 && radius - along >= POPLAR_LOG_COVER;
        let kept = x + z <= 2 * radius - (diamond_cut(&c, same_sign, false) + 2);
        if !kept || !(covered(z, x) || covered(x, z)) {
            continue;
        }
        let pos = shifted(at.pos, (c.dx, logs_at, c.dz));
        let leaf = g.state(leaves, pos)?;
        if g.read(pos)? != leaf {
            continue;
        }
        let log = g.state(crown.trunk, pos)?;
        let axis = if z == 0 { "x" } else { "z" };
        g.put(pos, with_property(log, "axis", axis).unwrap_or(log))?;
        g.leaves.insert(pos);
    }
    row(g, leaves, at, radius - 1, 0, skips)?;
    row(g, leaves, at, (radius - 2).clamp(1, 2), -1, skips)
}
