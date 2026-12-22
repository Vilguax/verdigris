use std::sync::LazyLock;

use verdigris_protocol::{AIR_STATE, BlockPos};

use super::kinds::{Kinds, number, text, with};
use crate::simulation::level::{Level, NEIGHBOR_ORDER, PLACE, beside};

const FAR: i32 = 7;

static LEAVES: LazyLock<Kinds> = LazyLock::new(|| Kinds::of(&["#leaves"]));
static ROOTS: LazyLock<Kinds> = LazyLock::new(|| Kinds::of(&["#prevents_nearby_leaf_decay"]));

fn distance_through(neighbor: u16) -> i32 {
    if ROOTS.has(neighbor) {
        1
    } else if LEAVES.has(neighbor) {
        number(neighbor, "distance") + 1
    } else {
        FAR
    }
}

fn settled(level: &mut Level<'_>, pos: BlockPos, state: u16) -> u16 {
    let nearest = NEIGHBOR_ORDER
        .into_iter()
        .map(|side| distance_through(level.state(beside(pos, side))))
        .fold(FAR, i32::min);
    with(state, "distance", &nearest.to_string())
}

pub(super) fn random_tick(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    if number(state, "distance") == FAR && text(state, "persistent") == "false" {
        level.drop_loot(pos, state);
        level.set_block(pos, AIR_STATE, PLACE);
    }
}

pub(super) fn block_tick(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    let settled = settled(level, pos, state);
    level.set_block(pos, settled, PLACE);
}

pub(super) fn reshaped(level: &mut Level<'_>, pos: BlockPos, state: u16, neighbor: u16) {
    if distance_through(neighbor) != 1 || number(state, "distance") != 1 {
        level.schedule_now(pos, state);
    }
}

pub(super) fn noticed(level: &mut Level<'_>, pos: BlockPos, state: u16, neighbor: u16) {
    if LEAVES.has(state) {
        reshaped(level, pos, state, neighbor);
    }
}

pub(super) fn placed_by_hand(level: &mut Level<'_>, pos: BlockPos, state: u16) -> u16 {
    settled(level, pos, with(state, "persistent", "true"))
}
