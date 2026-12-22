use serde_json::Value;

use crate::feature::directions::{Direction, shifted};
use crate::feature::engine::{
    CompiledPlaced, DecorationContext, RunCtx, compile_placed_value, run_placed,
};
use crate::feature::error::FeatureError;
use crate::feature::features::{StateProvider, float_of, int_of};
use crate::feature::lakes::{block_set, field};
use crate::feature::numbers::IntProvider;
use crate::feature::palette::{block_id_of_state, physics_of_state};
use crate::feature::placement::Pos;
use crate::feature::positions::PositionSet;
use crate::feature::region::Region;
use crate::feature::registry::FeatureRegistry;
use crate::feature::rng::FeatureRng;
use crate::feature::states::{StateSet, property, with_property};
use crate::feature::tree::kinds::{Kinds, named_state};
use crate::feature::tree::object_of;

const AROUND: [Direction; 5] = [
    Direction::North,
    Direction::East,
    Direction::South,
    Direction::West,
    Direction::Down,
];

#[derive(Clone, Debug)]
pub(crate) struct VegetationPatch {
    replaceable: StateSet,
    ground: StateProvider,
    vegetation: CompiledPlaced,
    inwards: Direction,
    depth: IntProvider,
    extra_bottom_block_chance: f32,
    vertical_range: i32,
    vegetation_chance: f32,
    radius: IntProvider,
    extra_edge_column_chance: f32,
    flooded_with: Option<u32>,
}

impl VegetationPatch {
    pub(crate) fn compile(
        config: &Value,
        registry: &FeatureRegistry,
        depth: usize,
        flooded: bool,
    ) -> Result<Self, FeatureError> {
        let obj = object_of(config, "vegetation_patch")?;
        Ok(Self {
            replaceable: block_set(field(config, "replaceable")?)?,
            ground: StateProvider::compile_named(
                field(config, "ground_state")?,
                &registry.providers,
            )?,
            vegetation: compile_placed_value(
                registry,
                field(config, "vegetation_feature")?,
                depth,
            )?,
            inwards: match field(config, "surface")?.as_str() {
                Some("floor") => Direction::Down,
                Some("ceiling") => Direction::Up,
                _ => return Err(FeatureError::BadField("surface".to_string())),
            },
            depth: IntProvider::parse(field(config, "depth")?)?,
            extra_bottom_block_chance: float_of(obj, "extra_bottom_block_chance")?,
            vertical_range: int_of(obj, "vertical_range")?,
            vegetation_chance: float_of(obj, "vegetation_chance")?,
            radius: IntProvider::parse(field(config, "xz_radius")?)?,
            extra_edge_column_chance: float_of(obj, "extra_edge_column_chance")?,
            flooded_with: match flooded {
                true => Some(named_state("water")?),
                false => None,
            },
        })
    }

    pub(crate) fn is_complete(&self) -> bool {
        self.vegetation.is_complete()
    }

    pub(crate) fn run<R: Region>(
        &self,
        region: &mut R,
        rc: &RunCtx,
        rng: &mut FeatureRng,
        ctx: &mut DecorationContext,
        pos: Pos,
    ) -> Result<bool, FeatureError> {
        let mut ground = self.lay_ground(region, rng, pos)?;
        if let Some(water) = self.flooded_with {
            ground = flood(region, &ground, water)?;
        }
        let nested = rc.nested();
        for spot in ground.iter() {
            if self.vegetation_chance <= 0.0 || rng.next_float() >= self.vegetation_chance {
                continue;
            }
            let from = match self.flooded_with {
                Some(_) => Direction::Down.from(spot),
                None => spot,
            };
            let at = self.inwards.opposite().from(from);
            let grown = run_placed(&self.vegetation, region, &nested, rng, ctx, at)?;
            if grown && self.flooded_with.is_some() {
                let state = read(region, spot)?;
                if property(state, "waterlogged") == Some("false")
                    && let Some(wet) = with_property(state, "waterlogged", "true")
                {
                    place(region, spot, wet)?;
                }
            }
        }
        Ok(!ground.is_empty())
    }

    fn lay_ground<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        pos: Pos,
    ) -> Result<PositionSet, FeatureError> {
        let rx = self.radius.sample(rng) + 1;
        let rz = self.radius.sample(rng) + 1;
        let mut ground = PositionSet::default();
        for dx in -rx..=rx {
            for dz in -rz..=rz {
                let edges = i32::from(dx.abs() == rx) + i32::from(dz.abs() == rz);
                let kept = match edges {
                    0 => true,
                    1 if self.extra_edge_column_chance != 0.0 => {
                        rng.next_float() <= self.extra_edge_column_chance
                    }
                    _ => false,
                };
                if !kept {
                    continue;
                }
                if let Some(top) = self.surface_near(region, shifted(pos, (dx, 0, dz)))? {
                    let extra = self.extra_bottom_block_chance;
                    let mut depth = self.depth.sample(rng);
                    if extra > 0.0 && rng.next_float() < extra {
                        depth += 1;
                    }
                    if self.cover(region, rng, top, depth)? {
                        ground.insert(top);
                    }
                }
            }
        }
        Ok(ground)
    }

    fn surface_near<R: Region>(&self, region: &R, from: Pos) -> Result<Option<Pos>, FeatureError> {
        let air = &Kinds::get()?.air;
        let outwards = self.inwards.opposite();
        let mut at = from;
        for (step, through_air) in [(self.inwards, true), (outwards, false)] {
            for _ in 0..self.vertical_range {
                if air.contains(read(region, at)?) != through_air {
                    break;
                }
                at = step.from(at);
            }
        }
        let ground = self.inwards.from(at);
        let holds = air.contains(read(region, at)?)
            && physics_of_state(read(region, ground)?).sturdy_full(outwards.name());
        Ok(holds.then_some(ground))
    }

    fn cover<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        top: Pos,
        depth: i32,
    ) -> Result<bool, FeatureError> {
        let mut at = top;
        for i in 0..depth {
            let state = self.ground.state(region, at.0, at.1, at.2, rng)?;
            let here = read(region, at)?;
            if block_id_of_state(state) == block_id_of_state(here) {
                continue;
            }
            if !self.replaceable.contains(here) {
                return Ok(i != 0);
            }
            place(region, at, state)?;
            at = self.inwards.from(at);
        }
        Ok(true)
    }
}

fn flood<R: Region>(
    region: &mut R,
    ground: &PositionSet,
    water: u32,
) -> Result<PositionSet, FeatureError> {
    let mut pool = PositionSet::default();
    for spot in ground.iter() {
        let mut closed = true;
        for side in AROUND {
            let wall = physics_of_state(read(region, side.from(spot))?);
            if !wall.sturdy_full(side.opposite().name()) {
                closed = false;
                break;
            }
        }
        if closed {
            pool.insert(spot);
        }
    }
    for spot in pool.iter() {
        place(region, spot, water)?;
    }
    Ok(pool)
}

fn read<R: Region>(region: &R, (x, y, z): Pos) -> Result<u32, FeatureError> {
    Ok(region.read_block(x, y, z)?.into())
}

fn place<R: Region>(region: &mut R, (x, y, z): Pos, state: u32) -> Result<(), FeatureError> {
    region.place_block(x, y, z, state as u16).map(|_| ())
}
