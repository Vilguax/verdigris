use verdigris_protocol::{AIR_STATE, BlockPos};

use super::kinds::named;
use crate::simulation::level::{Level, PLACE};
use crate::simulation::light::Reading;

const ICE_MELTS: u8 = 11;
const SNOW_MELTS: u8 = 12;

pub(super) fn ice_tick(level: &mut Level<'_>, pos: BlockPos) {
    if level.lit(pos, Reading::Block, ICE_MELTS) {
        level.set_block(pos, named("water"), PLACE);
    }
}

pub(super) fn snow_tick(level: &mut Level<'_>, pos: BlockPos) {
    if level.lit(pos, Reading::Block, SNOW_MELTS) {
        level.set_block(pos, AIR_STATE, PLACE);
    }
}
