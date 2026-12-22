use crate::feature::directions::{Direction, below};
use crate::feature::engine::{DecorationContext, RunCtx};
use crate::feature::error::FeatureError;
use crate::feature::features::StateProvider;
use crate::feature::placement::Pos;
use crate::feature::positions::PositionSet;
use crate::feature::region::Region;
use crate::feature::rng::FeatureRng;
use crate::feature::states::{StateSet, with_property};
use crate::feature::tree::kinds::Kinds;

pub(crate) struct Growth<'a, 'b, R: Region> {
    pub(crate) region: &'a mut R,
    pub(crate) rng: &'a mut FeatureRng,
    pub(crate) rc: &'a RunCtx<'b>,
    pub(crate) ctx: &'a mut DecorationContext,
    pub(crate) kinds: &'static Kinds,
    pub(crate) roots: PositionSet,
    pub(crate) logs: PositionSet,
    pub(crate) leaves: PositionSet,
    pub(crate) decorations: PositionSet,
}

impl<'a, 'b, R: Region> Growth<'a, 'b, R> {
    pub(crate) fn new(
        region: &'a mut R,
        rng: &'a mut FeatureRng,
        rc: &'a RunCtx<'b>,
        ctx: &'a mut DecorationContext,
    ) -> Result<Self, FeatureError> {
        Ok(Self {
            region,
            rng,
            rc,
            ctx,
            kinds: Kinds::get()?,
            roots: PositionSet::default(),
            logs: PositionSet::default(),
            leaves: PositionSet::default(),
            decorations: PositionSet::default(),
        })
    }

    pub(crate) fn read(&self, (x, y, z): Pos) -> Result<u32, FeatureError> {
        Ok(self.region.read_block(x, y, z)?.into())
    }

    pub(crate) fn holds(&self, states: &StateSet, pos: Pos) -> Result<bool, FeatureError> {
        Ok(states.contains(self.read(pos)?))
    }

    pub(crate) fn is_air(&self, pos: Pos) -> Result<bool, FeatureError> {
        self.holds(&self.kinds.air, pos)
    }

    pub(crate) fn put(&mut self, (x, y, z): Pos, state: u32) -> Result<(), FeatureError> {
        self.region.place_block(x, y, z, state as u16).map(|_| ())
    }

    pub(crate) fn decorate(&mut self, pos: Pos, state: u32) -> Result<(), FeatureError> {
        self.decorations.insert(pos);
        self.put(pos, state)
    }

    pub(crate) fn state(
        &mut self,
        provider: &StateProvider,
        (x, y, z): Pos,
    ) -> Result<u32, FeatureError> {
        provider.state(self.region, x, y, z, self.rng)
    }

    pub(crate) fn optional_state(
        &mut self,
        provider: &StateProvider,
        (x, y, z): Pos,
    ) -> Result<Option<u32>, FeatureError> {
        provider.optional_state(self.region, x, y, z, self.rng)
    }

    pub(crate) fn chance(&mut self, probability: f32) -> bool {
        self.rng.next_float() < probability
    }

    pub(crate) fn horizontal(&mut self) -> Direction {
        Direction::HORIZONTAL[self.rng.next_int_bounded(4) as usize]
    }

    pub(crate) fn place_log(
        &mut self,
        wood: &Wood,
        pos: Pos,
        axis: Option<&str>,
    ) -> Result<bool, FeatureError> {
        if !self.holds(&wood.free, pos)? {
            return Ok(false);
        }
        let state = self.state(&wood.trunk, pos)?;
        let state = axis
            .and_then(|axis| with_property(state, "axis", axis))
            .unwrap_or(state);
        self.put(pos, state)?;
        self.logs.insert(pos);
        Ok(true)
    }

    pub(crate) fn place_below_trunk(&mut self, wood: &Wood, foot: Pos) -> Result<(), FeatureError> {
        let ground = below(foot);
        if let Some(state) = self.optional_state(&wood.below_trunk, ground)? {
            self.put(ground, state)?;
            self.logs.insert(ground);
        }
        Ok(())
    }

    pub(crate) fn place_leaf(
        &mut self,
        foliage: &StateProvider,
        pos: Pos,
    ) -> Result<bool, FeatureError> {
        let here = self.read(pos)?;
        if self.kinds.persistent.contains(here) || !self.kinds.free.contains(here) {
            return Ok(false);
        }
        let state = self.state(foliage, pos)?;
        let state = soaked(state, self.kinds.source.contains(here));
        self.put(pos, state)?;
        self.leaves.insert(pos);
        Ok(true)
    }
}

pub(crate) fn soaked(state: u32, wet: bool) -> u32 {
    let wet = if wet { "true" } else { "false" };
    with_property(state, "waterlogged", wet).unwrap_or(state)
}

#[derive(Clone, Debug)]
pub(crate) struct Wood {
    pub(crate) trunk: StateProvider,
    pub(crate) below_trunk: StateProvider,
    pub(crate) free: StateSet,
}
