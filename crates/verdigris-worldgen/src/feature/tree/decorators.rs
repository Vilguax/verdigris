use serde_json::Value;

use crate::feature::directions::{Direction, above, below, shifted};
use crate::feature::engine::{CompiledFeature, compile_named_feature, place_feature};
use crate::feature::error::{FeatureError, strip_ns};
use crate::feature::features::{NamedProviders, StateProvider, float_of, int_of};
use crate::feature::lakes::field;
use crate::feature::placement::Pos;
use crate::feature::region::{Heightmap, Region};
use crate::feature::registry::FeatureRegistry;
use crate::feature::states::with_property;
use crate::feature::tree::growth::Growth;
use crate::feature::tree::kinds::named_state;
use crate::feature::tree::object_of;

const AROUND_LOGS: [Direction; 4] = [
    Direction::West,
    Direction::East,
    Direction::North,
    Direction::South,
];
const NEST_SIDES: [Direction; 3] = [Direction::East, Direction::South, Direction::West];
const NEST_AGE_LIMIT: i32 = 599;
const HANGING_VINES: usize = 4;
const SPROUT_CHANCE: f32 = 0.25;
const COCOA_LEVELS: i32 = 2;
const SHELF_LEVELS: std::ops::RangeInclusive<i32> = 1..=4;
const GROUND_REACH: std::ops::RangeInclusive<i32> = -3..=2;
const GROUND_PATCHES: [(i32, i32); 4] = [(-1, -1), (2, -1), (-1, 2), (2, 2)];
const MOSS_ENDS: f32 = 0.5;
const MOSS_PATCH: &str = "minecraft:pale_moss_patch";

#[derive(Clone, Debug)]
pub(crate) enum Decorator {
    TrunkVine(Vines),
    LeaveVine {
        vines: Vines,
        probability: f32,
    },
    Beehive {
        nest: u32,
        probability: f32,
    },
    PlaceOnGround {
        provider: StateProvider,
        tries: i32,
        radius: i32,
        height: i32,
    },
    AlterGround(StateProvider),
    Cocoa {
        pod: u32,
        probability: f32,
    },
    AttachedToLeaves {
        provider: StateProvider,
        directions: Vec<Direction>,
        probability: f32,
        exclusion_radius_xz: i32,
        exclusion_radius_y: i32,
        required_empty_blocks: i32,
    },
    AttachedToLogs {
        provider: StateProvider,
        directions: Vec<Direction>,
        probability: f32,
    },
    ShelfMushroom {
        shelf: u32,
        probability: f32,
    },
    PaleMoss(Box<PaleMoss>),
    CreakingHeart {
        heart: u32,
        probability: f32,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct PaleMoss {
    leaves_probability: f32,
    trunk_probability: f32,
    ground_probability: f32,
    patch: CompiledFeature,
    strand: u32,
    tip: u32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Vines([u32; 4]);

impl Vines {
    fn new() -> Result<Self, FeatureError> {
        let bare = named_state("vine")?;
        let mut faced = [bare; 4];
        for (state, side) in faced.iter_mut().zip(AROUND_LOGS) {
            *state = with(bare, side.opposite().name(), "true")?;
        }
        Ok(Self(faced))
    }

    fn around(self) -> impl Iterator<Item = (Direction, u32)> {
        AROUND_LOGS.into_iter().zip(self.0)
    }
}

fn with(state: u32, property: &str, value: &str) -> Result<u32, FeatureError> {
    with_property(state, property, value)
        .ok_or_else(|| FeatureError::UnknownState(format!("{property}={value}")))
}

#[derive(Debug, Default)]
pub(crate) struct Lists {
    roots: Vec<Pos>,
    logs: Vec<Pos>,
    leaves: Vec<Pos>,
}

impl Lists {
    fn freeze<R: Region>(g: &Growth<R>) -> Self {
        Self {
            roots: g.roots.by_height(),
            logs: g.logs.by_height(),
            leaves: g.leaves.by_height(),
        }
    }

    fn base(&self) -> Vec<Pos> {
        let mut base = match (self.roots.first(), self.logs.first()) {
            (None, _) => self.logs.clone(),
            (Some(root), Some(log)) if root.1 == log.1 => {
                self.logs.iter().chain(&self.roots).copied().collect()
            }
            _ => self.roots.clone(),
        };
        if let Some(lowest) = base.first().map(|p| p.1) {
            base.retain(|p| p.1 == lowest);
        }
        base
    }
}

pub(crate) fn decorate<R: Region>(
    decorators: &[Decorator],
    g: &mut Growth<R>,
) -> Result<(), FeatureError> {
    if decorators.is_empty() {
        return Ok(());
    }
    let lists = Lists::freeze(g);
    for decorator in decorators {
        decorator.run(g, &lists)?;
    }
    Ok(())
}

fn directions(config: &Value) -> Result<Vec<Direction>, FeatureError> {
    field(config, "directions")?
        .as_array()
        .and_then(|names| {
            names
                .iter()
                .map(|name| name.as_str().and_then(Direction::parse))
                .collect()
        })
        .ok_or_else(|| FeatureError::BadField("directions".to_string()))
}

impl Decorator {
    pub(crate) fn compile_list(
        config: &Value,
        key: &str,
        registry: &FeatureRegistry,
        depth: usize,
    ) -> Result<Vec<Self>, FeatureError> {
        field(config, key)?
            .as_array()
            .ok_or_else(|| FeatureError::BadField(key.to_string()))?
            .iter()
            .map(|decorator| Self::compile(decorator, registry, depth))
            .collect()
    }

    fn compile(
        config: &Value,
        registry: &FeatureRegistry,
        depth: usize,
    ) -> Result<Self, FeatureError> {
        let obj = object_of(config, "decorator")?;
        let named: &NamedProviders = &registry.providers;
        let provider = |key: &str| StateProvider::compile_named(field(config, key)?, named);
        let chance = |key: &str| float_of(obj, key);
        let or_default = |key: &str, default: i32| match obj.contains_key(key) {
            true => int_of(obj, key),
            false => Ok(default),
        };
        Ok(match field(config, "type")?.as_str().map(strip_ns) {
            Some("trunk_vine") => Self::TrunkVine(Vines::new()?),
            Some("leave_vine") => Self::LeaveVine {
                vines: Vines::new()?,
                probability: chance("probability")?,
            },
            Some("beehive") => Self::Beehive {
                nest: with(named_state("bee_nest")?, "facing", "south")?,
                probability: chance("probability")?,
            },
            Some("place_on_ground") => Self::PlaceOnGround {
                provider: provider("block_state_provider")?,
                tries: or_default("tries", 128)?,
                radius: or_default("radius", 2)?,
                height: or_default("height", 1)?,
            },
            Some("alter_ground") => Self::AlterGround(provider("provider")?),
            Some("cocoa") => Self::Cocoa {
                pod: named_state("cocoa")?,
                probability: chance("probability")?,
            },
            Some("attached_to_leaves") => Self::AttachedToLeaves {
                provider: provider("block_provider")?,
                directions: directions(config)?,
                probability: chance("probability")?,
                exclusion_radius_xz: int_of(obj, "exclusion_radius_xz")?,
                exclusion_radius_y: int_of(obj, "exclusion_radius_y")?,
                required_empty_blocks: int_of(obj, "required_empty_blocks")?,
            },
            Some("attached_to_logs") => Self::AttachedToLogs {
                provider: provider("block_provider")?,
                directions: directions(config)?,
                probability: chance("probability")?,
            },
            Some("shelf_mushroom") => Self::ShelfMushroom {
                shelf: named_state("shelf_mushroom")?,
                probability: chance("probability")?,
            },
            Some("pale_moss") => {
                let moss = named_state("pale_hanging_moss")?;
                Self::PaleMoss(Box::new(PaleMoss {
                    leaves_probability: chance("leaves_probability")?,
                    trunk_probability: chance("trunk_probability")?,
                    ground_probability: chance("ground_probability")?,
                    patch: compile_named_feature(registry, MOSS_PATCH, depth)?,
                    strand: with(moss, "tip", "false")?,
                    tip: with(moss, "tip", "true")?,
                }))
            }
            Some("creaking_heart") => {
                let heart = with(named_state("creaking_heart")?, "axis", "y")?;
                let heart = with(heart, "creaking_heart_state", "dormant")?;
                Self::CreakingHeart {
                    heart: with(heart, "natural", "true")?,
                    probability: chance("probability")?,
                }
            }
            other => {
                return Err(FeatureError::UnknownType {
                    namespace: "decorator".to_string(),
                    name: other.unwrap_or_default().to_string(),
                });
            }
        })
    }

    fn run<R: Region>(&self, g: &mut Growth<R>, lists: &Lists) -> Result<(), FeatureError> {
        match self {
            Self::TrunkVine(vines) => {
                for log in &lists.logs {
                    for (side, vine) in vines.around() {
                        let pos = side.from(*log);
                        if g.rng.next_int_bounded(3) > 0 && g.is_air(pos)? {
                            g.decorate(pos, vine)?;
                        }
                    }
                }
                Ok(())
            }
            Self::LeaveVine { vines, probability } => {
                for leaf in &lists.leaves {
                    for (side, vine) in vines.around() {
                        let mut pos = side.from(*leaf);
                        if !g.chance(*probability) || !g.is_air(pos)? {
                            continue;
                        }
                        for _ in 0..=HANGING_VINES {
                            g.decorate(pos, vine)?;
                            pos = below(pos);
                            if !g.is_air(pos)? {
                                break;
                            }
                        }
                    }
                }
                Ok(())
            }
            Self::Beehive { nest, probability } => beehive(g, lists, *nest, *probability),
            Self::PlaceOnGround {
                provider,
                tries,
                radius,
                height,
            } => place_on_ground(g, lists, provider, *tries, *radius, *height),
            Self::AlterGround(provider) => {
                for (x, y, z) in lists.base() {
                    for (dx, dz) in GROUND_PATCHES {
                        ground_circle(g, provider, (x + dx, y, z + dz))?;
                    }
                    for _ in 0..5 {
                        let k = g.rng.next_int_bounded(64);
                        let (a, b) = (k % 8, k / 8);
                        if matches!(a, 0 | 7) || matches!(b, 0 | 7) {
                            ground_circle(g, provider, (x + a - 3, y, z + b - 3))?;
                        }
                    }
                }
                Ok(())
            }
            Self::Cocoa { pod, probability } => {
                if !g.chance(*probability) {
                    return Ok(());
                }
                for log in &lists.logs {
                    if log.1 - lists.logs[0].1 > COCOA_LEVELS {
                        break;
                    }
                    for side in Direction::HORIZONTAL {
                        let pos = side.opposite().from(*log);
                        if g.rng.next_float() <= SPROUT_CHANCE && g.is_air(pos)? {
                            let age = g.rng.next_int_bounded(3).to_string();
                            let pod = with(*pod, "age", &age)?;
                            g.decorate(pos, with(pod, "facing", side.name())?)?;
                        }
                    }
                }
                Ok(())
            }
            Self::AttachedToLeaves {
                provider,
                directions,
                probability,
                exclusion_radius_xz,
                exclusion_radius_y,
                required_empty_blocks,
            } => {
                let mut leaves = lists.leaves.clone();
                g.rng.shuffle(&mut leaves);
                let mut taken: Vec<Pos> = Vec::new();
                for leaf in leaves {
                    let side = pick(g, directions);
                    let pos = side.from(leaf);
                    let excluded = taken.iter().any(|t| {
                        (t.0 - pos.0).abs() <= *exclusion_radius_xz
                            && (t.2 - pos.2).abs() <= *exclusion_radius_xz
                            && (t.1 - pos.1).abs() <= *exclusion_radius_y
                    });
                    if excluded || !g.chance(*probability) {
                        continue;
                    }
                    if !all_air(g, leaf, side, *required_empty_blocks)? {
                        continue;
                    }
                    taken.push(pos);
                    let state = g.state(provider, pos)?;
                    g.decorate(pos, state)?;
                }
                Ok(())
            }
            Self::AttachedToLogs {
                provider,
                directions,
                probability,
            } => {
                let mut logs = lists.logs.clone();
                g.rng.shuffle(&mut logs);
                for log in logs {
                    let pos = pick(g, directions).from(log);
                    if g.rng.next_float() <= *probability && g.is_air(pos)? {
                        let state = g.state(provider, pos)?;
                        g.decorate(pos, state)?;
                    }
                }
                Ok(())
            }
            Self::ShelfMushroom { shelf, probability } => {
                shelf_mushrooms(g, &lists.logs, *shelf, *probability)
            }
            Self::PaleMoss(moss) => moss.run(g, lists),
            Self::CreakingHeart { heart, probability } => {
                if lists.logs.is_empty() || !g.chance(*probability) {
                    return Ok(());
                }
                let mut logs = lists.logs.clone();
                g.rng.shuffle(&mut logs);
                for log in logs {
                    if has_logs_around(g, log)? {
                        return g.decorate(log, *heart);
                    }
                }
                Ok(())
            }
        }
    }
}

fn pick<R: Region>(g: &mut Growth<R>, directions: &[Direction]) -> Direction {
    let index = g.rng.next_int_bounded(directions.len() as i32) as usize;
    directions.get(index).copied().unwrap_or(Direction::Down)
}

fn all_air<R: Region>(
    g: &Growth<R>,
    leaf: Pos,
    side: Direction,
    count: i32,
) -> Result<bool, FeatureError> {
    for i in 1..=count {
        if !g.is_air(side.far_from(leaf, i))? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn has_logs_around<R: Region>(g: &Growth<R>, pos: Pos) -> Result<bool, FeatureError> {
    for side in Direction::ALL {
        if !g.holds(&g.kinds.logs, side.from(pos))? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn beehive<R: Region>(
    g: &mut Growth<R>,
    lists: &Lists,
    nest: u32,
    probability: f32,
) -> Result<(), FeatureError> {
    let (Some(first), Some(last)) = (lists.logs.first(), lists.logs.last()) else {
        return Ok(());
    };
    if !g.chance(probability) {
        return Ok(());
    }
    let level = match lists.leaves.first() {
        Some(leaf) => (leaf.1 - 1).max(first.1 + 1),
        None => (first.1 + 1 + g.rng.next_int_bounded(3)).min(last.1),
    };
    let mut candidates: Vec<Pos> = lists
        .logs
        .iter()
        .filter(|log| log.1 == level)
        .flat_map(|log| NEST_SIDES.map(|side| side.from(*log)))
        .collect();
    if candidates.is_empty() {
        return Ok(());
    }
    g.rng.shuffle(&mut candidates);
    for pos in candidates {
        if g.is_air(pos)? && g.is_air(Direction::South.from(pos))? {
            g.decorate(pos, nest)?;
            let bees = 2 + g.rng.next_int_bounded(2);
            for _ in 0..bees {
                g.rng.next_int_bounded(NEST_AGE_LIMIT);
            }
            return Ok(());
        }
    }
    Ok(())
}

fn place_on_ground<R: Region>(
    g: &mut Growth<R>,
    lists: &Lists,
    provider: &StateProvider,
    tries: i32,
    radius: i32,
    height: i32,
) -> Result<(), FeatureError> {
    let base = lists.base();
    let Some((mut min_x, y, mut min_z)) = base.first().copied() else {
        return Ok(());
    };
    let (mut max_x, mut max_z) = (min_x, min_z);
    for (x, _, z) in &base {
        (min_x, max_x) = (min_x.min(*x), max_x.max(*x));
        (min_z, max_z) = (min_z.min(*z), max_z.max(*z));
    }
    for _ in 0..tries {
        let ground = (
            g.rng.next_int_between(min_x - radius, max_x + radius),
            g.rng.next_int_between(y - height, y + height),
            g.rng.next_int_between(min_z - radius, max_z + radius),
        );
        let pos = above(ground);
        let here = g.read(pos)?;
        if !g.kinds.air.contains(here) && !g.kinds.vine.contains(here) {
            continue;
        }
        if !g.holds(&g.kinds.solid_render, ground)? {
            continue;
        }
        let map = Heightmap::MotionBlockingNoLeaves;
        if g.region.read_heightmap(map, pos.0, pos.2)? <= pos.1 {
            let state = g.state(provider, pos)?;
            g.decorate(pos, state)?;
        }
    }
    Ok(())
}

fn ground_circle<R: Region>(
    g: &mut Growth<R>,
    provider: &StateProvider,
    center: Pos,
) -> Result<(), FeatureError> {
    for dx in -2..=2i32 {
        for dz in -2..=2i32 {
            if dx.abs() == 2 && dz.abs() == 2 {
                continue;
            }
            for dy in GROUND_REACH.rev() {
                let pos = shifted(center, (dx, dy, dz));
                if let Some(state) = g.optional_state(provider, pos)? {
                    g.decorate(pos, state)?;
                    break;
                }
                if dy < 0 && !g.is_air(pos)? {
                    break;
                }
            }
        }
    }
    Ok(())
}

fn touches<R: Region>(
    g: &Growth<R>,
    states: &crate::feature::states::StateSet,
    pos: Pos,
) -> Result<bool, FeatureError> {
    for side in Direction::HORIZONTAL {
        if g.holds(states, side.from(pos))? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn suits_shelf<R: Region>(g: &Growth<R>, pos: Pos) -> Result<bool, FeatureError> {
    Ok(g.holds(&g.kinds.replaceable, pos)?
        && !g.holds(&g.kinds.water, pos)?
        && !touches(g, &g.kinds.water, pos)?)
}

fn place_shelf<R: Region>(
    g: &mut Growth<R>,
    shelf: u32,
    pos: Pos,
    side: Direction,
) -> Result<(), FeatureError> {
    let age = g.rng.next_int_bounded(2).to_string();
    let shelf = with(shelf, "age", &age)?;
    g.decorate(pos, with(shelf, "facing", side.name())?)
}

fn shelf_mushrooms<R: Region>(
    g: &mut Growth<R>,
    logs: &[Pos],
    shelf: u32,
    probability: f32,
) -> Result<(), FeatureError> {
    if !g.chance(probability) {
        return Ok(());
    }
    let (Some(first), Some(last)) = (logs.first(), logs.last()) else {
        return Ok(());
    };
    let kinds = g.kinds;
    if first.1 == last.1 {
        let sides = if first.0 != last.0 {
            [Direction::North, Direction::South]
        } else {
            [Direction::East, Direction::West]
        };
        for log in logs {
            for side in sides {
                let pos = side.from(*log);
                if g.rng.next_float() <= SPROUT_CHANCE
                    && suits_shelf(g, pos)?
                    && !touches(g, &kinds.shelf_mushroom, pos)?
                    && !touches(g, &kinds.shelf_mushroom, *log)?
                {
                    place_shelf(g, shelf, pos, side)?;
                }
            }
        }
        return Ok(());
    }
    let side = g.horizontal();
    for log in logs
        .iter()
        .filter(|p| SHELF_LEVELS.contains(&(p.1 - first.1)))
    {
        for side in [side, side.clockwise()] {
            let pos = side.from(*log);
            if g.rng.next_float() <= SPROUT_CHANCE
                && suits_shelf(g, pos)?
                && !g.holds(&kinds.shelf_mushroom, below(pos))?
            {
                place_shelf(g, shelf, pos, side)?;
                break;
            }
        }
    }
    Ok(())
}

impl PaleMoss {
    fn run<R: Region>(&self, g: &mut Growth<R>, lists: &Lists) -> Result<(), FeatureError> {
        let mut logs = lists.logs.clone();
        g.rng.shuffle(&mut logs);
        let Some(origin) = logs.iter().min_by_key(|p| p.1).copied() else {
            return Ok(());
        };
        if g.chance(self.ground_probability) {
            place_feature(&self.patch, g.region, g.rc, g.rng, g.ctx, above(origin))?;
        }
        for (list, probability) in [
            (&lists.logs, self.trunk_probability),
            (&lists.leaves, self.leaves_probability),
        ] {
            for pos in list {
                let pos = below(*pos);
                if g.chance(probability) && g.is_air(pos)? {
                    self.hang(g, pos)?;
                }
            }
        }
        Ok(())
    }

    fn hang<R: Region>(&self, g: &mut Growth<R>, mut pos: Pos) -> Result<(), FeatureError> {
        while g.is_air(below(pos))? && g.rng.next_float() >= MOSS_ENDS {
            g.decorate(pos, self.strand)?;
            pos = below(pos);
        }
        g.decorate(pos, self.tip)
    }
}
