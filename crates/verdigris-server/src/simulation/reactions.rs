use verdigris_protocol::collision::FluidKind;
use verdigris_protocol::mth::Direction;
use verdigris_protocol::physics_tables::{FluidState, fluid_state};
use verdigris_protocol::{BlockPos, is_liquid_block};

use super::level::Level;
use super::{bubbles, falling, fire, fluids, growth};

fn liquid(state: u16) -> Option<FluidState> {
    fluid_state(i32::from(state)).filter(|_| is_liquid_block(i32::from(state)))
}

pub(super) fn placed(level: &mut Level<'_>, pos: BlockPos, before: u16, state: u16) {
    if let Some(fluid) = liquid(state) {
        fluids::disturbed(level, pos, fluid);
    } else if fluids::became_wet(before, state) {
        fluids::schedule(level, pos, FluidState::source(FluidKind::Water));
    }
    bubbles::placed(level, pos, state);
    fire::placed(level, pos, before, state);
    falling::placed(level, pos, before, state);
}

pub(super) fn neighbor_changed(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    if let Some(fluid) = liquid(state) {
        fluids::disturbed(level, pos, fluid);
    }
}

pub(super) fn reshaped(
    level: &mut Level<'_>,
    pos: BlockPos,
    state: u16,
    side: Direction,
    neighbor: u16,
) -> u16 {
    match (fluid_state(i32::from(state)), liquid(state)) {
        (_, Some(fluid)) => {
            let near = fluid_state(i32::from(neighbor));
            if fluid.source || near.is_some_and(|near| near.source) {
                fluids::schedule(level, pos, fluid);
            }
        }
        (Some(fluid), None) => fluids::schedule(level, pos, fluid),
        (None, None) => {}
    }
    bubbles::reshaped(level, pos, state, side, neighbor);
    if fire::is_fire(state) {
        return fire::reshaped(level, pos, state);
    }
    let settled = falling::reshaped(level, pos, state, side);
    if settled != state {
        return settled;
    }
    growth::reshaped(level, pos, state, side, neighbor)
}

pub(super) fn block_tick(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    bubbles::tick(level, pos, state);
    fire::tick(level, pos, state);
    falling::tick(level, pos, state);
    growth::block_tick(level, pos, state);
}

pub(super) fn random_tick(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    if liquid(state).is_some_and(|fluid| fluid.kind == FluidKind::Lava) {
        fire::lava_tick(level, pos);
        fire::lava_tick(level, pos);
    }
    growth::random_tick(level, pos, state);
}
