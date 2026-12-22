pub(crate) mod bonemeal;
mod crops;
mod farmland;
mod features;
mod frost;
pub(crate) mod kinds;
mod leaves;
mod meadow;
mod saplings;
mod sea;
mod soil;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod vectors;

use std::sync::LazyLock;

use verdigris_protocol::mth::Direction;
use verdigris_protocol::{AIR_STATE, BlockPos, blocks_data, is_air};
use verdigris_worldgen::feature::living::{after_change, has_needs, reacts, stands};

use self::crops::Crop;
use self::features::{LevelRegion, cell};
use self::saplings::Sapling;
use super::level::{CLIENTS, Level};
use crate::tending::Chore;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grower {
    Crop(Crop),
    Farmland,
    Ice,
    Leaves,
    Nylium,
    Plant,
    Sapling(&'static Sapling),
    Snow,
    Turf,
}

fn grower_named(name: &str) -> Option<Grower> {
    Some(match name {
        "crimson_nylium" | "warped_nylium" => Grower::Nylium,
        "farmland" => Grower::Farmland,
        "grass_block" | "mycelium" => Grower::Turf,
        "ice" => Grower::Ice,
        "snow" => Grower::Snow,
        _ if name.ends_with("_leaves") => Grower::Leaves,
        _ => match (Crop::named(name), Sapling::named(name)) {
            (Some(crop), _) => Grower::Crop(crop),
            (None, sapling) => Grower::Sapling(sapling?),
        },
    })
}

const HORIZONTAL: [Direction; 4] = [
    Direction::North,
    Direction::East,
    Direction::South,
    Direction::West,
];

fn by_state<T: Copy>(named: impl Fn(&str) -> Option<T>) -> Vec<Option<T>> {
    let data = blocks_data();
    let mut found = vec![None; data.state_count as usize];
    for block in &data.blocks {
        let first = block.first_state as usize;
        found[first..first + block.state_count as usize]
            .fill(named(block.name.trim_start_matches("minecraft:")));
    }
    found
}

fn grower(state: u16) -> Option<Grower> {
    static GROWERS: LazyLock<Vec<Option<Grower>>> = LazyLock::new(|| {
        let mut growers = by_state(grower_named);
        for (state, grower) in growers.iter_mut().enumerate() {
            if grower.is_none() && reacts(state as u16) {
                *grower = Some(Grower::Plant);
            }
        }
        growers
    });
    GROWERS.get(usize::from(state)).copied().flatten()
}

pub(super) fn prepare() {
    features::prepare();
}

pub(super) fn random_tick(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    match grower(state) {
        Some(Grower::Crop(crop)) => crop.random_tick(level, pos, state),
        Some(Grower::Farmland) => farmland::random_tick(level, pos, state),
        Some(Grower::Ice) => frost::ice_tick(level, pos),
        Some(Grower::Leaves) => leaves::random_tick(level, pos, state),
        Some(Grower::Nylium) => soil::nylium_tick(level, pos),
        Some(Grower::Sapling(sapling)) => sapling.random_tick(level, pos, state),
        Some(Grower::Snow) => frost::snow_tick(level, pos),
        Some(Grower::Turf) => soil::turf_tick(level, pos, state),
        Some(Grower::Plant) | None => {}
    }
}

pub(super) fn block_tick(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    match grower(state) {
        Some(Grower::Farmland) => farmland::block_tick(level, pos),
        Some(Grower::Leaves) => leaves::block_tick(level, pos, state),
        _ => {}
    }
}

pub(super) fn reshaped(
    level: &mut Level<'_>,
    pos: BlockPos,
    state: u16,
    side: Direction,
    neighbor: u16,
) -> u16 {
    match grower(state) {
        Some(Grower::Crop(crop)) => crop.reshaped(level, pos, state, side, neighbor),
        Some(Grower::Farmland) => {
            farmland::reshaped(level, pos, state, side, neighbor);
            state
        }
        Some(Grower::Leaves) => {
            leaves::reshaped(level, pos, state, neighbor);
            state
        }
        Some(Grower::Plant | Grower::Sapling(_) | Grower::Snow | Grower::Turf) => {
            let region = LevelRegion::around(level, pos, CLIENTS);
            after_change(&region, state, cell(pos), side as usize).unwrap_or(state)
        }
        Some(Grower::Ice | Grower::Nylium) | None => state,
    }
}

pub(super) fn perform(level: &mut Level<'_>, chore: Chore) {
    match chore {
        Chore::Trample { pos, fall } => {
            if grower(level.state(pos)) == Some(Grower::Farmland) {
                farmland::trample(level, pos, fall, true);
            }
        }
        Chore::Fertilize { pos, face } => bonemeal::apply(level, pos, face),
    }
}

pub(crate) fn survives(level: &mut Level<'_>, pos: BlockPos, state: u16) -> bool {
    match grower(state) {
        Some(Grower::Crop(crop)) => crop.survives(level, pos, state),
        Some(Grower::Farmland) => !farmland::is_smothered(level, pos),
        _ if has_needs(state) => {
            let region = LevelRegion::around(level, pos, CLIENTS);
            stands(&region, state, cell(pos)).unwrap_or(true)
        }
        _ => true,
    }
}

pub(crate) fn placed_by_hand(level: &mut Level<'_>, pos: BlockPos, state: u16) -> u16 {
    let state = match grower(state) {
        Some(Grower::Leaves) => leaves::placed_by_hand(level, pos, state),
        _ => state,
    };
    if survives(level, pos, state) {
        state
    } else if grower(state) == Some(Grower::Farmland) {
        kinds::named("dirt")
    } else {
        AIR_STATE
    }
}

fn empty(state: u16) -> bool {
    is_air(i32::from(state))
}
