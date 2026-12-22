use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::LazyLock;

use tracing::warn;
use verdigris_protocol::{BlockPos, WORLD_MIN_Y};
use verdigris_worldgen::feature::engine::CompiledFeature;
use verdigris_worldgen::feature::living::stops_column;
use verdigris_worldgen::feature::{
    DecorationContext, FeatureError, FeatureRegistry, FeatureRng, Heightmap, Region,
};

use super::leaves;
use crate::simulation::level::{CLIENTS, FIXED_SHAPES, Level, PLACE};
use crate::simulation::light::Reading;

pub(super) const AS_TREE: u16 = PLACE | FIXED_SHAPES;

type Cell = (i32, i32, i32);

const NAMES: [&str; 37] = [
    "acacia",
    "azalea_tree",
    "birch",
    "birch_bees_005",
    "cherry",
    "cherry_bees_005",
    "crimson_fungus_planted",
    "dark_oak",
    "fancy_oak",
    "fancy_oak_bees_005",
    "flower_cherry",
    "flower_default",
    "flower_flower_forest",
    "flower_meadow",
    "flower_pale_garden",
    "flower_plain",
    "flower_swamp",
    "huge_brown_mushroom",
    "huge_red_mushroom",
    "jungle_tree_no_vine",
    "mangrove",
    "mega_jungle_tree",
    "mega_pine",
    "mega_spruce",
    "moss_patch_bonemeal",
    "nylium_bonemeal",
    "oak",
    "oak_bees_005",
    "orange_poplar",
    "pale_moss_patch_bonemeal",
    "pale_oak_bonemeal",
    "red_poplar",
    "spruce",
    "tall_mangrove",
    "warped_fungus_planted",
    "wildflower",
    "yellow_poplar",
];

static FEATURES: LazyLock<HashMap<&str, CompiledFeature>> = LazyLock::new(|| {
    let compile = || -> Result<_, FeatureError> {
        let registry = FeatureRegistry::embedded()?;
        let named = |name| Ok((name, CompiledFeature::named(&registry, name)?));
        NAMES.into_iter().map(named).collect()
    };
    compile().unwrap_or_else(|error| {
        warn!("arbres et plaques indisponibles : {error}");
        HashMap::new()
    })
});

pub(super) fn prepare() {
    LazyLock::force(&FEATURES);
}

pub(super) struct LevelRegion<'l, 'w> {
    level: RefCell<&'l mut Level<'w>>,
    center: (i32, i32),
    flags: u16,
}

impl<'l, 'w> LevelRegion<'l, 'w> {
    pub(super) fn around(level: &'l mut Level<'w>, pos: BlockPos, flags: u16) -> Self {
        LevelRegion {
            level: RefCell::new(level),
            center: (pos.x >> 4, pos.z >> 4),
            flags,
        }
    }

    fn put(&self, (x, y, z): Cell, state: u16, flags: u16) -> bool {
        self.level
            .borrow_mut()
            .set_block(BlockPos { x, y, z }, state, flags)
    }
}

impl Region for LevelRegion<'_, '_> {
    fn center(&self) -> (i32, i32) {
        self.center
    }

    fn read_block(&self, x: i32, y: i32, z: i32) -> Result<u16, FeatureError> {
        Ok(self.level.borrow_mut().state(BlockPos { x, y, z }))
    }

    fn read_heightmap(&self, map: Heightmap, x: i32, z: i32) -> Result<i32, FeatureError> {
        let mut free = WORLD_MIN_Y;
        self.level.borrow_mut().descend(x, z, |y, state| {
            let stops = stops_column(map, state);
            if stops {
                free = y + 1;
            }
            !stops
        });
        Ok(free)
    }

    fn read_biome(&self, x: i32, y: i32, z: i32) -> Result<u16, FeatureError> {
        Ok(self.level.borrow_mut().biome(BlockPos { x, y, z }))
    }

    fn stored_biome(&self, x: i32, y: i32, z: i32) -> Result<u16, FeatureError> {
        let stored = self.level.borrow_mut().stored_biome(x, y, z);
        Ok(stored.unwrap_or_default())
    }

    fn brightness(&self, x: i32, y: i32, z: i32) -> u8 {
        let pos = BlockPos { x, y, z };
        self.level.borrow_mut().light(pos, Reading::Raw, 1)
    }

    fn write_block(&mut self, x: i32, y: i32, z: i32, state: u16) -> Result<bool, FeatureError> {
        Ok(self.put((x, y, z), state, self.flags))
    }

    fn settle_block(&mut self, x: i32, y: i32, z: i32, state: u16) -> Result<bool, FeatureError> {
        Ok(self.put((x, y, z), state, CLIENTS))
    }

    fn schedule_tick(&mut self, x: i32, y: i32, z: i32, state: u16) {
        let pos = BlockPos { x, y, z };
        self.level.borrow_mut().schedule_now(pos, state);
    }

    fn note_change_beside(&mut self, (x, y, z): Cell, state: u16, neighbor: u16) {
        let pos = BlockPos { x, y, z };
        leaves::noticed(&mut self.level.borrow_mut(), pos, state, neighbor);
    }
}

pub(super) fn cell(pos: BlockPos) -> Cell {
    (pos.x, pos.y, pos.z)
}

pub(super) fn with_lent_rng<'w>(
    level: &mut Level<'w>,
    pos: BlockPos,
    flags: u16,
    run: impl FnOnce(&mut LevelRegion<'_, 'w>, &mut FeatureRng) -> Result<bool, FeatureError>,
) -> bool {
    let mut rng = FeatureRng::of_level(level.rng.clone());
    let done = run(&mut LevelRegion::around(level, pos, flags), &mut rng);
    if let Some(rng) = rng.into_level() {
        *level.rng = rng;
    }
    done.unwrap_or_else(|error| {
        warn!("pousse abandonnee en {pos:?} : {error}");
        false
    })
}

pub(super) fn place(level: &mut Level<'_>, name: &str, pos: BlockPos, flags: u16) -> bool {
    let Some(feature) = FEATURES.get(name) else {
        return false;
    };
    let seed = level.seed();
    with_lent_rng(level, pos, flags, |region, rng| {
        let mut context = DecorationContext::in_level();
        feature.run(region, rng, &mut context, seed, cell(pos))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_named_feature_is_compiled() {
        assert_eq!(FEATURES.len(), NAMES.len());
    }
}
