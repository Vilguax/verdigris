use serde_json::Value;

use crate::feature::directions::{Direction, above, below, shifted};
use crate::feature::engine::{
    CompiledPlaced, DecorationContext, RunCtx, compile_placed_value, run_placed,
};
use crate::feature::error::FeatureError;
use crate::feature::features::{StateProvider, int_of};
use crate::feature::lakes::{block_set, field};
use crate::feature::palette::{fluid_ids, physics_of_state};
use crate::feature::placement::{BlockPredicate, Pos};
use crate::feature::region::{Heightmap, Region};
use crate::feature::registry::FeatureRegistry;
use crate::feature::rng::FeatureRng;
use crate::feature::states::StateSet;
use crate::feature::survival::{has_survival_rule, survives};
use crate::feature::tree::kinds::Kinds;
use crate::feature::tree::object_of;

const LEVEL_SIDES: [Direction; 4] = [
    Direction::South,
    Direction::West,
    Direction::North,
    Direction::East,
];

#[derive(Clone, Debug)]
pub(crate) struct RootSystem {
    feature: CompiledPlaced,
    allowed_tree_position: BlockPredicate,
    column_max_height: i32,
    vertical_space: i32,
    vertical_water: i32,
    level_test_distance: i32,
    max_level_deviation: i32,
    root: StateProvider,
    root_replaceable: StateSet,
    root_radius: i32,
    root_attempts: i32,
    hanging_root: StateProvider,
    hanging_radius: i32,
    hanging_span: i32,
    hanging_attempts: i32,
    unsteady: StateSet,
}

impl RootSystem {
    pub(crate) fn compile(
        config: &Value,
        registry: &FeatureRegistry,
        depth: usize,
    ) -> Result<Option<Self>, FeatureError> {
        let obj = object_of(config, "root_system")?;
        let int = |key: &str| int_of(obj, key);
        let provider =
            |key: &str| StateProvider::compile_named(field(config, key)?, &registry.providers);
        let feature = compile_placed_value(registry, field(config, "feature")?, depth)?;
        if !feature.is_complete() {
            return Ok(None);
        }
        let hanging_root = provider("hanging_root_state_provider")?;
        for state in hanging_root.possible_states() {
            has_survival_rule(state)?;
        }
        let lava = fluid_ids("minecraft:lava");
        Ok(Some(Self {
            feature,
            allowed_tree_position: BlockPredicate::compile(field(
                config,
                "allowed_tree_position",
            )?)?,
            column_max_height: int("root_column_max_height")?,
            vertical_space: int("required_vertical_space_for_tree")?,
            vertical_water: int("allowed_vertical_water_for_tree")?,
            level_test_distance: int("level_test_distance")?,
            max_level_deviation: int("max_level_deviation")?,
            root: provider("root_state_provider")?,
            root_replaceable: block_set(field(config, "root_replaceable")?)?,
            root_radius: int("root_radius")?,
            root_attempts: int("root_placement_attempts")?,
            hanging_root,
            hanging_radius: int("hanging_root_radius")?,
            hanging_span: int("hanging_roots_vertical_span")?,
            hanging_attempts: int("hanging_root_placement_attempts")?,
            unsteady: StateSet::of(|s| {
                let physics = physics_of_state(s);
                lava.contains(&physics.fluid) || !physics.is_legacy_solid()
            }),
        }))
    }

    pub(crate) fn run<R: Region>(
        &self,
        region: &mut R,
        rc: &RunCtx,
        rng: &mut FeatureRng,
        ctx: &mut DecorationContext,
        origin: Pos,
    ) -> Result<bool, FeatureError> {
        let air = &Kinds::get()?.air;
        if !air.contains(read(region, origin)?) {
            return Ok(false);
        }
        if self.climb(region, rc, rng, ctx, origin)? {
            self.hang_roots(region, rng, origin)?;
        }
        Ok(true)
    }

    fn climb<R: Region>(
        &self,
        region: &mut R,
        rc: &RunCtx,
        rng: &mut FeatureRng,
        ctx: &mut DecorationContext,
        origin: Pos,
    ) -> Result<bool, FeatureError> {
        let nested = rc.nested();
        for i in 0..self.column_max_height {
            let pos = shifted(origin, (0, i + 1, 0));
            if region.read_heightmap(Heightmap::WorldSurface, pos.0, pos.2)? < pos.1 {
                return Ok(false);
            }
            let (x, y, z) = pos;
            if !self.allowed_tree_position.test(region, x, y, z)? || !self.has_room(region, pos)? {
                continue;
            }
            if self.unsteady.contains(read(region, below(pos))?) {
                return Ok(false);
            }
            if run_placed(&self.feature, region, &nested, rng, ctx, pos)? {
                self.fill_roots(region, rng, origin, i)?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn has_room<R: Region>(&self, region: &R, pos: Pos) -> Result<bool, FeatureError> {
        let kinds = Kinds::get()?;
        for j in 1..=self.vertical_space {
            let here = read(region, shifted(pos, (0, j, 0)))?;
            let in_water = kinds.wet.contains(here) && j < self.vertical_water;
            if !kinds.air.contains(here) && !in_water {
                return Ok(false);
            }
        }
        if self.level_test_distance > 0 {
            for side in LEVEL_SIDES {
                let at = side.far_from(pos, self.level_test_distance);
                let low = read(region, shifted(at, (0, -self.max_level_deviation, 0)))?;
                let high = read(region, shifted(at, (0, self.max_level_deviation, 0)))?;
                if kinds.air.contains(low) || !kinds.air.contains(high) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn fill_roots<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        origin: Pos,
        height: i32,
    ) -> Result<(), FeatureError> {
        for y in 0..height {
            for _ in 0..self.root_attempts {
                let dx = spread(rng, self.root_radius);
                let dz = spread(rng, self.root_radius);
                let pos = shifted(origin, (dx, y, dz));
                if self.root_replaceable.contains(read(region, pos)?) {
                    let state = self.root.state(region, pos.0, pos.1, pos.2, rng)?;
                    region.place_block(pos.0, pos.1, pos.2, state as u16)?;
                }
            }
        }
        Ok(())
    }

    fn hang_roots<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        origin: Pos,
    ) -> Result<(), FeatureError> {
        let air = &Kinds::get()?.air;
        for _ in 0..self.hanging_attempts {
            let dx = spread(rng, self.hanging_radius);
            let dy = spread(rng, self.hanging_span);
            let dz = spread(rng, self.hanging_radius);
            let pos = shifted(origin, (dx, dy, dz));
            if !air.contains(read(region, pos)?) {
                continue;
            }
            let state = self.hanging_root.state(region, pos.0, pos.1, pos.2, rng)?;
            let ceiling = physics_of_state(read(region, above(pos))?);
            if survives(region, state, pos)? && ceiling.sturdy_full("down") {
                region.place_block(pos.0, pos.1, pos.2, state as u16)?;
            }
        }
        Ok(())
    }
}

fn spread(rng: &mut FeatureRng, radius: i32) -> i32 {
    rng.next_int_bounded(radius) - rng.next_int_bounded(radius)
}

fn read<R: Region>(region: &R, (x, y, z): Pos) -> Result<u32, FeatureError> {
    Ok(region.read_block(x, y, z)?.into())
}
