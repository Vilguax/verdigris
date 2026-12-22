use serde_json::Value;

use crate::feature::directions::{Direction, above};
use crate::feature::engine::{
    CompiledPlaced, DecorationContext, RunCtx, compile_placed_value, run_placed,
};
use crate::feature::error::FeatureError;
use crate::feature::lakes::field;
use crate::feature::placement::Pos;
use crate::feature::region::Region;
use crate::feature::registry::FeatureRegistry;
use crate::feature::rng::FeatureRng;

const TURN: f32 = 0.25;

#[derive(Clone, Copy, Debug)]
pub(crate) enum CoralShape {
    Tree,
    Claw,
}

#[derive(Clone, Debug)]
pub(crate) struct Coral {
    shape: CoralShape,
    block: CompiledPlaced,
}

struct Growing<'a, 'b, R: Region> {
    block: &'a CompiledPlaced,
    region: &'a mut R,
    rc: &'a RunCtx<'b>,
    rng: &'a mut FeatureRng,
    ctx: &'a mut DecorationContext,
}

impl<R: Region> Growing<'_, '_, R> {
    fn put(&mut self, pos: Pos) -> Result<bool, FeatureError> {
        run_placed(self.block, self.region, self.rc, self.rng, self.ctx, pos)
    }
}

impl Coral {
    pub(crate) fn compile(
        config: &Value,
        registry: &FeatureRegistry,
        depth: usize,
        shape: CoralShape,
    ) -> Result<Self, FeatureError> {
        Ok(Self {
            shape,
            block: compile_placed_value(registry, field(config, "feature")?, depth)?,
        })
    }

    pub(crate) fn is_complete(&self) -> bool {
        self.block.is_complete()
    }

    pub(crate) fn run<R: Region>(
        &self,
        region: &mut R,
        rc: &RunCtx,
        rng: &mut FeatureRng,
        ctx: &mut DecorationContext,
        origin: Pos,
    ) -> Result<bool, FeatureError> {
        let mut coral = Growing {
            block: &self.block,
            region,
            rc: &rc.nested(),
            rng,
            ctx,
        };
        match self.shape {
            CoralShape::Tree => tree(&mut coral, origin).map(|()| true),
            CoralShape::Claw => claw(&mut coral, origin),
        }
    }
}

fn tree<R: Region>(coral: &mut Growing<R>, origin: Pos) -> Result<(), FeatureError> {
    let height = coral.rng.next_int_bounded(3) + 1;
    let mut top = origin;
    for _ in 0..height {
        if !coral.put(top)? {
            return Ok(());
        }
        top = above(top);
    }
    let branches = coral.rng.next_int_bounded(3) + 2;
    let mut sides = Direction::HORIZONTAL;
    coral.rng.shuffle(&mut sides);
    for side in sides.into_iter().take(branches as usize) {
        let mut at = side.from(top);
        let length = coral.rng.next_int_bounded(5) + 2;
        let mut climbed = 0;
        for j in 0..length {
            if !coral.put(at)? {
                break;
            }
            climbed += 1;
            at = above(at);
            if j == 0 || climbed >= 2 && coral.rng.next_float() < TURN {
                at = side.from(at);
                climbed = 0;
            }
        }
    }
    Ok(())
}

fn claw<R: Region>(coral: &mut Growing<R>, origin: Pos) -> Result<bool, FeatureError> {
    if !coral.put(origin)? {
        return Ok(false);
    }
    let front = Direction::HORIZONTAL[coral.rng.next_int_bounded(4) as usize];
    let fingers = coral.rng.next_int_bounded(2) + 2;
    let mut sides = [front, front.clockwise(), front.clockwise().opposite()];
    coral.rng.shuffle(&mut sides);
    for side in sides.into_iter().take(fingers as usize) {
        let base = coral.rng.next_int_bounded(2) + 1;
        let mut at = side.from(origin);
        let (along, reach) = if side == front {
            (front, coral.rng.next_int_bounded(3) + 2)
        } else {
            at = above(at);
            let along = [side, Direction::Up][coral.rng.next_int_bounded(2) as usize];
            (along, coral.rng.next_int_bounded(3) + 3)
        };
        for _ in 0..base {
            if !coral.put(at)? {
                break;
            }
            at = along.from(at);
        }
        at = above(along.opposite().from(at));
        for _ in 0..reach {
            at = front.from(at);
            if !coral.put(at)? {
                break;
            }
            if coral.rng.next_float() < TURN {
                at = above(at);
            }
        }
    }
    Ok(true)
}
