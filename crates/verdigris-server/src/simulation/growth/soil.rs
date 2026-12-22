use std::sync::LazyLock;

use verdigris_protocol::BlockPos;
use verdigris_protocol::collision::FluidKind;
use verdigris_protocol::mth::Direction;
use verdigris_protocol::physics_tables::{fluid_state, light_dampening, shades_face};

use super::kinds::{Kinds, named, number, with};
use crate::simulation::level::{Level, PLACE};
use crate::simulation::light::{FULL_LIGHT, Reading};

const SPREADING_LIGHT: u8 = 9;
const SPREADS: usize = 4;
const FULL_FLUID: u8 = 8;

static SNOW: LazyLock<Kinds> = LazyLock::new(|| Kinds::of(&["snow"]));
static SNOWY: LazyLock<Kinds> = LazyLock::new(|| Kinds::of(&["snow", "snow_block"]));

fn covers(above: u16) -> bool {
    let above = i32::from(above);
    light_dampening(above) >= FULL_LIGHT || shades_face(above, Direction::Down)
}

fn turf_lives_under(above: u16) -> bool {
    if SNOW.has(above) && number(above, "layers") == 1 {
        return true;
    }
    fluid_state(i32::from(above)).is_none_or(|fluid| fluid.amount < FULL_FLUID) && !covers(above)
}

pub(super) fn dusted(state: u16, above: u16) -> u16 {
    let snowy = if SNOWY.has(above) { "true" } else { "false" };
    with(state, "snowy", snowy)
}

pub(super) fn turf_tick(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    let above = pos.offset(0, 1, 0);
    if !turf_lives_under(level.state(above)) {
        level.set_block(pos, named("dirt"), PLACE);
        return;
    }
    if !level.lit(above, Reading::Local, SPREADING_LIGHT) {
        return;
    }
    let dirt = named("dirt");
    for _ in 0..SPREADS {
        let dx = level.rng.next_int_bounded(3) - 1;
        let dy = level.rng.next_int_bounded(5) - 3;
        let dz = level.rng.next_int_bounded(3) - 1;
        let target = pos.offset(dx, dy, dz);
        let over = target.offset(0, 1, 0);
        if level.state(target) != dirt || level.fluid_of(over, FluidKind::Water).is_some() {
            continue;
        }
        let cover = level.state(over);
        if turf_lives_under(cover) {
            level.set_block(target, dusted(state, cover), PLACE);
        }
    }
}

pub(super) fn nylium_tick(level: &mut Level<'_>, pos: BlockPos) {
    if covers(level.state(pos.offset(0, 1, 0))) {
        level.set_block(pos, named("netherrack"), PLACE);
    }
}
