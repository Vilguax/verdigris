use serde_json::Value;

use crate::feature::engine::{DecorationContext, RunCtx};
use crate::feature::error::FeatureError;
use crate::feature::patch::VegetationPatch;
use crate::feature::placement::Pos;
use crate::feature::region::Region;
use crate::feature::registry::FeatureRegistry;
use crate::feature::rng::FeatureRng;
use crate::feature::tree::{FallenTree, Tree};

#[derive(Clone, Debug)]
pub struct TallFeature(Kind);

#[derive(Clone, Debug)]
enum Kind {
    Tree(Box<Tree>),
    FallenTree(FallenTree),
    VegetationPatch(VegetationPatch),
}

impl TallFeature {
    pub(crate) fn compile(
        ty: &str,
        config: &Value,
        registry: &FeatureRegistry,
        depth: usize,
    ) -> Result<Option<Self>, FeatureError> {
        let kind = match ty {
            "tree" => Kind::Tree(Box::new(Tree::compile(config, registry, depth)?)),
            "fallen_tree" => Kind::FallenTree(FallenTree::compile(config, registry, depth)?),
            "vegetation_patch" | "waterlogged_vegetation_patch" => Kind::VegetationPatch(
                VegetationPatch::compile(config, registry, depth, ty != "vegetation_patch")?,
            ),
            _ => return Ok(None),
        };
        Ok(Some(Self(kind)))
    }

    pub(crate) fn is_complete(&self) -> bool {
        match &self.0 {
            Kind::VegetationPatch(patch) => patch.is_complete(),
            _ => true,
        }
    }

    pub(crate) fn run<R: Region>(
        &self,
        region: &mut R,
        rc: &RunCtx,
        rng: &mut FeatureRng,
        ctx: &mut DecorationContext,
        pos: Pos,
    ) -> Result<bool, FeatureError> {
        match &self.0 {
            Kind::Tree(tree) => tree.run(region, rc, rng, ctx, pos),
            Kind::FallenTree(tree) => tree.run(region, rc, rng, ctx, pos),
            Kind::VegetationPatch(patch) => patch.run(region, rc, rng, ctx, pos),
        }
    }
}
