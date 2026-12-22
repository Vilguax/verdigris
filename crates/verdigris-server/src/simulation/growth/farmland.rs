use std::sync::LazyLock;

use verdigris_protocol::BlockPos;
use verdigris_protocol::collision::FluidKind;
use verdigris_protocol::mth::Direction;
use verdigris_protocol::physics_tables::is_legacy_solid;

use super::kinds::{Kinds, named, number, with};
use crate::simulation::level::{CLIENTS, Level, PLACE};

const WET: i32 = 7;
const WATER_REACH: i32 = 4;
const SAFE_FALL: f64 = 0.5;

static MAINTAINS: LazyLock<Kinds> = LazyLock::new(|| Kinds::of(&["#maintains_farmland"]));

fn is_watered(level: &mut Level<'_>, pos: BlockPos) -> bool {
    let near = -WATER_REACH..=WATER_REACH;
    (0..=1).any(|dy| {
        near.clone().any(|dz| {
            near.clone().any(|dx| {
                level
                    .fluid_of(pos.offset(dx, dy, dz), FluidKind::Water)
                    .is_some()
            })
        })
    })
}

fn moistened(state: u16, moisture: i32) -> u16 {
    with(state, "moisture", &moisture.to_string())
}

pub(super) fn random_tick(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    let above = pos.offset(0, 1, 0);
    let moisture = number(state, "moisture");
    if is_watered(level, pos) || level.rains_on(above) {
        if moisture < WET {
            level.set_block(pos, moistened(state, WET), CLIENTS);
        }
    } else if moisture > 0 {
        level.set_block(pos, moistened(state, moisture - 1), CLIENTS);
    } else if !MAINTAINS.has(level.state(above)) {
        turn_to_dirt(level, pos);
    }
}

fn smothers(state: u16) -> bool {
    is_legacy_solid(i32::from(state)) && !MAINTAINS.has(state)
}

pub(super) fn is_smothered(level: &mut Level<'_>, pos: BlockPos) -> bool {
    smothers(level.state(pos.offset(0, 1, 0)))
}

pub(super) fn reshaped(
    level: &mut Level<'_>,
    pos: BlockPos,
    state: u16,
    side: Direction,
    neighbor: u16,
) {
    if side == Direction::Up && smothers(neighbor) {
        level.schedule_now(pos, state);
    }
}

pub(super) fn block_tick(level: &mut Level<'_>, pos: BlockPos) {
    if is_smothered(level, pos) {
        turn_to_dirt(level, pos);
    }
}

fn turn_to_dirt(level: &mut Level<'_>, pos: BlockPos) {
    level.set_block(pos, named("dirt"), PLACE);
}

pub(crate) fn trample(level: &mut Level<'_>, pos: BlockPos, fall: f64, tramples: bool) {
    let luck = level.rng.next_float();
    if f64::from(luck) < fall - SAFE_FALL && tramples {
        turn_to_dirt(level, pos);
    }
}
