mod crops;
mod farmland;
mod frost;
pub(crate) mod kinds;
mod soil;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod vectors;

use std::sync::LazyLock;

use verdigris_protocol::mth::Direction;
use verdigris_protocol::{BlockPos, blocks_data, is_air};

use self::crops::Crop;
use super::level::Level;
use crate::tending::Chore;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grower {
    Crop(Crop),
    Farmland,
    Ice,
    Nylium,
    Podzol,
    Snow,
    Turf,
}

fn grower_named(name: &str) -> Option<Grower> {
    Some(match name {
        "crimson_nylium" | "warped_nylium" => Grower::Nylium,
        "farmland" => Grower::Farmland,
        "grass_block" | "mycelium" => Grower::Turf,
        "ice" => Grower::Ice,
        "podzol" => Grower::Podzol,
        "snow" => Grower::Snow,
        _ => Grower::Crop(Crop::named(name)?),
    })
}

fn grower(state: u16) -> Option<Grower> {
    static GROWERS: LazyLock<Vec<Option<Grower>>> = LazyLock::new(|| {
        let data = blocks_data();
        let mut growers = vec![None; data.state_count as usize];
        for block in &data.blocks {
            let name = block.name.trim_start_matches("minecraft:");
            let first = block.first_state as usize;
            growers[first..first + block.state_count as usize].fill(grower_named(name));
        }
        growers
    });
    GROWERS.get(usize::from(state)).copied().flatten()
}

pub(super) fn random_tick(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    match grower(state) {
        Some(Grower::Crop(crop)) => crop.random_tick(level, pos, state),
        Some(Grower::Farmland) => farmland::random_tick(level, pos, state),
        Some(Grower::Ice) => frost::ice_tick(level, pos),
        Some(Grower::Nylium) => soil::nylium_tick(level, pos),
        Some(Grower::Snow) => frost::snow_tick(level, pos),
        Some(Grower::Turf) => soil::turf_tick(level, pos, state),
        Some(Grower::Podzol) | None => {}
    }
}

pub(super) fn block_tick(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    if grower(state) == Some(Grower::Farmland) {
        farmland::block_tick(level, pos);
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
        Some(Grower::Podzol | Grower::Turf) if side == Direction::Up => {
            soil::dusted(state, neighbor)
        }
        _ => state,
    }
}

pub(super) fn perform(level: &mut Level<'_>, chore: Chore) {
    match chore {
        Chore::Trample { pos, fall } => {
            if grower(level.state(pos)) == Some(Grower::Farmland) {
                farmland::trample(level, pos, fall, true);
            }
        }
    }
}

pub(crate) fn survives(level: &mut Level<'_>, pos: BlockPos, state: u16) -> bool {
    match grower(state) {
        Some(Grower::Crop(crop)) => crop.survives(level, pos, state),
        Some(Grower::Farmland) => !farmland::is_smothered(level, pos),
        _ => true,
    }
}

fn empty(state: u16) -> bool {
    is_air(i32::from(state))
}
