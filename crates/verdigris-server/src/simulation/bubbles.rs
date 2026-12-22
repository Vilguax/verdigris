use std::sync::OnceLock;

use verdigris_protocol::mth::Direction;
use verdigris_protocol::{
    BlockPos, block_id_of_name, block_of_state, state_with, water_source_state,
};

use super::level::{CLIENTS, Level, beside};

const BASE_DELAY: i64 = 20;
const COLUMN_DELAY: i64 = 5;

struct Blocks {
    soul_sand: i32,
    magma: i32,
    column: i32,
    rising: u16,
    sinking: u16,
}

fn blocks() -> &'static Blocks {
    static BLOCKS: OnceLock<Blocks> = OnceLock::new();
    BLOCKS.get_or_init(|| {
        let id =
            |name: &str| block_id_of_name(name).unwrap_or_else(|| panic!("bloc absent {name}"));
        let column = id("minecraft:bubble_column");
        let dragging = |drag: &str| {
            state_with(column, &[("drag", drag)])
                .unwrap_or_else(|| panic!("bubble_column sans drag={drag}")) as u16
        };
        Blocks {
            soul_sand: id("minecraft:soul_sand"),
            magma: id("minecraft:magma_block"),
            column,
            rising: dragging("false"),
            sinking: dragging("true"),
        }
    })
}

fn is_base(block: i32) -> bool {
    block == blocks().soul_sand || block == blocks().magma
}

fn is_column(state: u16) -> bool {
    block_of_state(i32::from(state)) == blocks().column
}

fn is_source(state: u16) -> bool {
    i32::from(state) == water_source_state()
}

fn holds_column(state: u16) -> bool {
    is_column(state) || is_source(state)
}

fn column_above(state: u16) -> u16 {
    let block = block_of_state(i32::from(state));
    if block == blocks().column {
        state
    } else if block == blocks().soul_sand {
        blocks().rising
    } else if block == blocks().magma {
        blocks().sinking
    } else {
        water_source_state() as u16
    }
}

pub(super) fn placed(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    let block = block_of_state(i32::from(state));
    if is_base(block) {
        level.schedule_block(pos, block as u16, BASE_DELAY, 0);
    }
}

pub(super) fn reshaped(
    level: &mut Level<'_>,
    pos: BlockPos,
    state: u16,
    side: Direction,
    neighbor: u16,
) {
    let block = block_of_state(i32::from(state));
    if is_base(block) {
        if side == Direction::Up && is_source(neighbor) {
            level.schedule_block(pos, block as u16, BASE_DELAY, 0);
        }
    } else if is_source(state) {
        let base = beside(pos, Direction::Down);
        let below = block_of_state(i32::from(level.state(base)));
        if is_base(below) {
            level.schedule_block(base, below as u16, BASE_DELAY, 0);
        }
    } else if block == blocks().column {
        let below = level.state(beside(pos, Direction::Down));
        let held = is_column(below) || is_base(block_of_state(i32::from(below)));
        let grows = side == Direction::Up && !is_column(neighbor) && holds_column(neighbor);
        if !held || side == Direction::Down || grows {
            level.schedule_block(pos, block as u16, COLUMN_DELAY, 0);
        }
    }
}

pub(super) fn tick(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    let block = block_of_state(i32::from(state));
    if is_base(block) {
        refresh(level, beside(pos, Direction::Up), state);
    } else if block == blocks().column {
        let below = level.state(beside(pos, Direction::Down));
        refresh(level, pos, below);
    }
}

fn refresh(level: &mut Level<'_>, bottom: BlockPos, below: u16) {
    let column = column_above(below);
    let mut pos = bottom;
    while holds_column(level.state(pos)) && level.set_block(pos, column, CLIENTS) {
        pos = beside(pos, Direction::Up);
    }
}
