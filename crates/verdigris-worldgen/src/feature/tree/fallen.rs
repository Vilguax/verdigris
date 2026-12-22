use serde_json::Value;

use crate::feature::directions::{above, below};
use crate::feature::engine::{DecorationContext, RunCtx};
use crate::feature::error::FeatureError;
use crate::feature::features::StateProvider;
use crate::feature::lakes::field;
use crate::feature::numbers::IntProvider;
use crate::feature::placement::Pos;
use crate::feature::region::Region;
use crate::feature::registry::FeatureRegistry;
use crate::feature::rng::FeatureRng;
use crate::feature::states::with_property;
use crate::feature::tree::decorators::{Decorator, decorate};
use crate::feature::tree::growth::Growth;

const STUMP_AND_GAP: i32 = 2;
const DROP: usize = 6;
const LONGEST_GAP: i32 = 2;

#[derive(Clone, Debug)]
pub(crate) struct FallenTree {
    trunk: StateProvider,
    log_length: IntProvider,
    stump_decorators: Vec<Decorator>,
    log_decorators: Vec<Decorator>,
}

impl FallenTree {
    pub(crate) fn compile(
        config: &Value,
        registry: &FeatureRegistry,
        depth: usize,
    ) -> Result<Self, FeatureError> {
        let decorators = |key: &str| Decorator::compile_list(config, key, registry, depth);
        Ok(Self {
            trunk: StateProvider::compile_named(
                field(config, "trunk_provider")?,
                &registry.providers,
            )?,
            log_length: IntProvider::parse(field(config, "log_length")?)?,
            stump_decorators: decorators("stump_decorators")?,
            log_decorators: decorators("log_decorators")?,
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
        let mut stump = Growth::new(region, rng, rc, ctx)?;
        self.place(&mut stump, origin, None)?;
        decorate(&self.stump_decorators, &mut stump)?;

        let mut fallen = Growth::new(region, rng, rc, ctx)?;
        let side = fallen.horizontal();
        let length = self.log_length.sample(fallen.rng) - STUMP_AND_GAP;
        let gap = STUMP_AND_GAP + fallen.rng.next_int_bounded(2);
        let mut start = above(side.far_from(origin, gap));
        for _ in 0..DROP {
            if fallen.holds(&fallen.kinds.free, start)? && rests(&fallen, start)? {
                break;
            }
            start = below(start);
        }
        let mut hanging = 0;
        for i in 0..length {
            let pos = side.far_from(start, i);
            if !fallen.holds(&fallen.kinds.free, pos)? {
                return Ok(true);
            }
            hanging = if rests(&fallen, pos)? { 0 } else { hanging + 1 };
            if hanging > LONGEST_GAP {
                return Ok(true);
            }
        }
        for i in 0..length {
            self.place(&mut fallen, side.far_from(start, i), Some(side.axis()))?;
        }
        decorate(&self.log_decorators, &mut fallen)?;
        Ok(true)
    }

    fn place<R: Region>(
        &self,
        g: &mut Growth<R>,
        pos: Pos,
        axis: Option<&str>,
    ) -> Result<(), FeatureError> {
        let state = g.state(&self.trunk, pos)?;
        let turned = axis.and_then(|axis| with_property(state, "axis", axis));
        g.put(pos, turned.unwrap_or(state))?;
        g.logs.insert(pos);
        Ok(())
    }
}

fn rests<R: Region>(g: &Growth<R>, pos: Pos) -> Result<bool, FeatureError> {
    g.holds(&g.kinds.sturdy_top, below(pos))
}
