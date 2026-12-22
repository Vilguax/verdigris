use serde_json::{Map, Value};

use crate::feature::engine::{DecorationContext, RunCtx};
use crate::feature::error::{FeatureError, strip_ns};
use crate::feature::features::{StateProvider, int_of};
use crate::feature::lakes::field;
use crate::feature::placement::Pos;
use crate::feature::region::{Region, WORLD_MAX_Y_EXCLUSIVE, WORLD_MIN_Y};
use crate::feature::registry::FeatureRegistry;
use crate::feature::rng::FeatureRng;
use crate::feature::states::StateSet;

mod decorators;
mod fallen;
mod foliage;
pub(crate) mod growth;
pub(crate) mod kinds;
mod leaves;
mod roots;
pub(crate) mod shape;
mod trunk;

pub(crate) use fallen::FallenTree;

use decorators::{Decorator, decorate};
use foliage::{Crown, FoliagePlacer};
use growth::{Growth, Wood};
use kinds::Kinds;
use roots::RootPlacer;
use trunk::{TrunkPlacer, grows_through};

pub(crate) fn object_of<'a>(
    config: &'a Value,
    name: &str,
) -> Result<&'a Map<String, Value>, FeatureError> {
    config
        .as_object()
        .ok_or_else(|| FeatureError::BadField(name.to_string()))
}

#[derive(Clone, Debug)]
pub(crate) struct Tree {
    trunk: TrunkPlacer,
    foliage: FoliagePlacer,
    roots: Option<RootPlacer>,
    space: Space,
    decorators: Vec<Decorator>,
    wood: Wood,
    leaves: StateProvider,
    passable: StateSet,
}

#[derive(Clone, Debug)]
struct Space {
    layers: Layers,
    min_clipped_height: Option<i32>,
}

#[derive(Clone, Copy, Debug)]
struct Layers {
    limit: i32,
    upper_limit: i32,
    lower: i32,
    middle: i32,
    upper: i32,
}

impl Space {
    fn compile(config: &Value) -> Result<Self, FeatureError> {
        let obj = object_of(config, "minimum_size")?;
        let size = |key: &str, default: i32| match obj.contains_key(key) {
            true => int_of(obj, key),
            false => Ok(default),
        };
        let upper = size("upper_size", 1)?;
        let (upper_limit, middle) = match field(config, "type")?.as_str().map(strip_ns) {
            Some("two_layers_feature_size") => (0, upper),
            Some("three_layers_feature_size") => (size("upper_limit", 1)?, size("middle_size", 1)?),
            other => {
                return Err(FeatureError::UnknownType {
                    namespace: "minimum_size".to_string(),
                    name: other.unwrap_or_default().to_string(),
                });
            }
        };
        Ok(Self {
            layers: Layers {
                limit: size("limit", 1)?,
                upper_limit,
                lower: size("lower_size", 0)?,
                middle,
                upper,
            },
            min_clipped_height: match obj.contains_key("min_clipped_height") {
                true => Some(int_of(obj, "min_clipped_height")?),
                false => None,
            },
        })
    }

    fn radius(&self, height: i32, y: i32) -> i32 {
        let layers = &self.layers;
        if y < layers.limit {
            layers.lower
        } else if y >= height - layers.upper_limit {
            layers.upper
        } else {
            layers.middle
        }
    }

    fn accepts(&self, free: i32, height: i32) -> bool {
        free >= height || self.min_clipped_height.is_some_and(|least| free >= least)
    }
}

impl Tree {
    pub(crate) fn compile(
        config: &Value,
        registry: &FeatureRegistry,
        depth: usize,
    ) -> Result<Self, FeatureError> {
        let named = &registry.providers;
        let provider = |key: &str| StateProvider::compile_named(field(config, key)?, named);
        let kinds = Kinds::get()?;
        let trunk = field(config, "trunk_placer")?;
        let free = match grows_through(trunk)? {
            Some(blocks) => blocks.or(&kinds.free),
            None => kinds.free.clone(),
        };
        let ignore_vines = config
            .get("ignore_vines")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let passable = free.clone().or(&kinds.logs);
        Ok(Self {
            trunk: TrunkPlacer::compile(trunk)?,
            foliage: FoliagePlacer::compile(field(config, "foliage_placer")?)?,
            roots: match config.get("root_placer") {
                Some(roots) => Some(RootPlacer::compile(roots, named)?),
                None => None,
            },
            space: Space::compile(field(config, "minimum_size")?)?,
            decorators: Decorator::compile_list(config, "decorators", registry, depth)?,
            wood: Wood {
                trunk: provider("trunk_provider")?,
                below_trunk: provider("below_trunk_provider")?,
                free,
            },
            leaves: provider("foliage_provider")?,
            passable: if ignore_vines {
                passable
            } else {
                passable.without(&kinds.vine)
            },
        })
    }

    pub(crate) fn run<R: Region>(
        &self,
        region: &mut R,
        rc: &RunCtx,
        rng: &mut FeatureRng,
        ctx: &mut DecorationContext,
        origin: Pos,
    ) -> Result<bool, FeatureError> {
        let mut g = Growth::new(region, rng, rc, ctx)?;
        if !self.grow(&mut g, origin)? {
            return Ok(false);
        }
        decorate(&self.decorators, &mut g)?;
        if let Some(outline) = leaves::measure(&mut g)? {
            shape::settle(g.region, &outline)?;
        }
        Ok(true)
    }

    fn grow<R: Region>(&self, g: &mut Growth<R>, origin: Pos) -> Result<bool, FeatureError> {
        let height = self.trunk.height(g.rng);
        let crown_height = self.foliage.height(g.rng, height);
        let crown = Crown {
            foliage: &self.leaves,
            trunk: &self.wood.trunk,
            height: crown_height,
            radius: self.foliage.radius(g.rng, height - crown_height),
        };
        let lift = match &self.roots {
            Some(roots) => roots.trunk_offset_y.sample(g.rng),
            None => 0,
        };
        let foot = (origin.0, origin.1 + lift, origin.2);
        if origin.1.min(foot.1) < WORLD_MIN_Y + 1
            || origin.1.max(foot.1) + height + 1 > WORLD_MAX_Y_EXCLUSIVE
        {
            return Ok(false);
        }
        let free = self.free_height(g, height, foot)?;
        if !self.space.accepts(free, height) {
            return Ok(false);
        }
        if let Some(roots) = &self.roots
            && !roots.grow(g, origin, foot)?
        {
            return Ok(false);
        }
        let attachments = self.trunk.grow(g, &self.wood, free, foot)?;
        for attachment in &attachments {
            self.foliage.grow(g, &crown, attachment)?;
        }
        Ok(!g.logs.is_empty() || !g.leaves.is_empty())
    }

    fn free_height<R: Region>(
        &self,
        g: &Growth<R>,
        height: i32,
        (x, y, z): Pos,
    ) -> Result<i32, FeatureError> {
        for up in 0..=height + 1 {
            let radius = self.space.radius(height, up);
            for dx in -radius..=radius {
                for dz in -radius..=radius {
                    if !g.holds(&self.passable, (x + dx, y + up, z + dz))? {
                        return Ok(up - 2);
                    }
                }
            }
        }
        Ok(height)
    }
}
