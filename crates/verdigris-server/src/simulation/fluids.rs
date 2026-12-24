use std::sync::OnceLock;

use verdigris_protocol::collision::FluidKind;
use verdigris_protocol::mth::Direction;
use verdigris_protocol::physics_tables::{
    FluidState, block_has_tag, fluid_state, is_legacy_solid, wall_blocks,
};
use verdigris_protocol::{
    AIR_STATE, BlockPos, SlabType, block_id_of_name, block_of_state, blocks_data,
    default_state_of_name, is_air, is_liquid_block, is_waterloggable, slab_type, with_property,
};

use super::level::{Level, PLACE, beside};
use crate::rules::Rule;

const FIZZ_EVENT: i32 = 1501;
const FAR: i32 = 1000;
const SHALLOW_LAVA: f32 = 0.444_444_45;

const SIDES: [Direction; 4] = [
    Direction::North,
    Direction::East,
    Direction::South,
    Direction::West,
];
const POURING_ORDER: [Direction; 4] = [
    Direction::North,
    Direction::South,
    Direction::West,
    Direction::East,
];
const CONTACT_ORDER: [Direction; 5] = [
    Direction::Up,
    Direction::North,
    Direction::South,
    Direction::West,
    Direction::East,
];

struct Traits {
    delay: i64,
    loss: u8,
    reach: i32,
    endless: Rule,
}

fn traits(kind: FluidKind) -> Traits {
    match kind {
        FluidKind::Water => Traits {
            delay: 5,
            loss: 1,
            reach: 4,
            endless: Rule::WaterSourceConversion,
        },
        FluidKind::Lava => Traits {
            delay: 30,
            loss: 2,
            reach: 2,
            endless: Rule::LavaSourceConversion,
        },
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Room {
    Shut,
    Open,
    Vessel,
}

struct Blocks {
    rooms: Vec<Room>,
    soul_soil: i32,
    blue_ice: i32,
    stone: u16,
    cobblestone: u16,
    obsidian: u16,
    basalt: u16,
}

const ALWAYS_FULL: [&str; 4] = [
    "minecraft:kelp",
    "minecraft:kelp_plant",
    "minecraft:seagrass",
    "minecraft:tall_seagrass",
];

fn blocks() -> &'static Blocks {
    static BLOCKS: OnceLock<Blocks> = OnceLock::new();
    BLOCKS.get_or_init(|| {
        let id =
            |name: &str| block_id_of_name(name).unwrap_or_else(|| panic!("bloc absent {name}"));
        let state = |name: &str| {
            default_state_of_name(name).unwrap_or_else(|| panic!("bloc absent {name}")) as u16
        };
        let rooms = blocks_data()
            .blocks
            .iter()
            .map(|block| {
                if is_waterloggable(block.default_state) || ALWAYS_FULL.contains(&&*block.name) {
                    Room::Vessel
                } else if block_has_tag(block.id, "minecraft:washed_away_by_fluids") {
                    Room::Open
                } else {
                    Room::Shut
                }
            })
            .collect();
        Blocks {
            rooms,
            soul_soil: id("minecraft:soul_soil"),
            blue_ice: id("minecraft:blue_ice"),
            stone: state("minecraft:stone"),
            cobblestone: state("minecraft:cobblestone"),
            obsidian: state("minecraft:obsidian"),
            basalt: state("minecraft:basalt"),
        }
    })
}

fn room(state: u16) -> Room {
    let block = block_of_state(i32::from(state)) as usize;
    blocks().rooms.get(block).copied().unwrap_or(Room::Shut)
}

fn wet(state: u16) -> Option<u16> {
    let state = i32::from(state);
    if slab_type(state) == Some(SlabType::Double) || fluid_state(state).is_some() {
        return None;
    }
    with_property(state, "waterlogged", "true").map(|state| state as u16)
}

fn accepts(state: u16, fluid: FluidState) -> bool {
    room(state) != Room::Vessel
        || (fluid == FluidState::source(FluidKind::Water) && wet(state).is_some())
}

pub(super) fn became_wet(before: u16, after: u16) -> bool {
    wet(before) == Some(after)
}

pub(super) fn schedule(level: &mut Level<'_>, pos: BlockPos, fluid: FluidState) {
    level.schedule_fluid(pos, fluid, traits(fluid.kind).delay);
}

pub(super) fn disturbed(level: &mut Level<'_>, pos: BlockPos, fluid: FluidState) {
    if fluid.kind == FluidKind::Lava
        && let Some(rock) = solidified(level, pos, fluid)
    {
        level.set_block(pos, rock, PLACE);
        level.level_event(FIZZ_EVENT, pos, 0);
        return;
    }
    schedule(level, pos, fluid);
}

fn solidified(level: &mut Level<'_>, pos: BlockPos, lava: FluidState) -> Option<u16> {
    let below = level.state(beside(pos, Direction::Down));
    let on_soul_soil = block_of_state(i32::from(below)) == blocks().soul_soil;
    for side in CONTACT_ORDER {
        let near = level.state(beside(pos, side));
        if fluid_state(i32::from(near)).is_some_and(|fluid| fluid.kind == FluidKind::Water) {
            return Some(if lava.source {
                blocks().obsidian
            } else {
                blocks().cobblestone
            });
        }
        if on_soul_soil && block_of_state(i32::from(near)) == blocks().blue_ice {
            return Some(blocks().basalt);
        }
    }
    None
}

pub(super) fn tick(level: &mut Level<'_>, pos: BlockPos, fluid: FluidState) {
    let mut fluid = fluid;
    if !fluid.source {
        let state = level.state(pos);
        let Some(next) = settled(level, pos, state, fluid.kind) else {
            level.set_block(pos, AIR_STATE, PLACE);
            return;
        };
        if next != fluid {
            let rises = !fluid.is_falling() && next.own_height() > fluid.own_height();
            if fluid.kind == FluidKind::Lava && rises {
                level.rng.next_int_bounded(4);
            }
            level.set_block(pos, next.block_state(), PLACE);
            schedule(level, pos, next);
            fluid = next;
        }
    }
    spread(level, pos, fluid);
}

fn settled(
    level: &mut Level<'_>,
    pos: BlockPos,
    state: u16,
    kind: FluidKind,
) -> Option<FluidState> {
    let mut strongest = 0;
    let mut sources = 0;
    for side in SIDES {
        let near = level.state(beside(pos, side));
        let Some(fluid) = same_fluid(near, kind) else {
            continue;
        };
        if wall_blocks(i32::from(state), side, i32::from(near)) {
            continue;
        }
        sources += u8::from(fluid.source);
        strongest = strongest.max(fluid.amount);
    }
    let traits = traits(kind);
    if sources >= 2 && level.allows(traits.endless) {
        let below = level.state(beside(pos, Direction::Down));
        if is_legacy_solid(i32::from(below)) || is_source_of(below, kind) {
            return Some(FluidState::source(kind));
        }
    }
    let above = level.state(beside(pos, Direction::Up));
    if same_fluid(above, kind).is_some()
        && !wall_blocks(i32::from(state), Direction::Up, i32::from(above))
    {
        return Some(FluidState::falling(kind));
    }
    let amount = strongest.saturating_sub(traits.loss);
    (amount > 0).then(|| FluidState::flowing(kind, amount))
}

fn same_fluid(state: u16, kind: FluidKind) -> Option<FluidState> {
    fluid_state(i32::from(state)).filter(|fluid| fluid.kind == kind)
}

fn is_source_of(state: u16, kind: FluidKind) -> bool {
    same_fluid(state, kind).is_some_and(|fluid| fluid.source)
}

fn enters(from: u16, side: Direction, to: u16, kind: FluidKind) -> bool {
    !is_source_of(to, kind)
        && room(to) != Room::Shut
        && !wall_blocks(i32::from(from), side, i32::from(to))
}

fn is_hole(level: &mut Level<'_>, pos: BlockPos, state: u16, kind: FluidKind) -> bool {
    let below = level.state(beside(pos, Direction::Down));
    if wall_blocks(i32::from(state), Direction::Down, i32::from(below)) {
        return false;
    }
    same_fluid(below, kind).is_some() || room(below) == Room::Open
}

fn yields(
    level: &mut Level<'_>,
    pos: BlockPos,
    state: u16,
    by: FluidKind,
    side: Direction,
) -> bool {
    match fluid_state(i32::from(state)) {
        None => true,
        Some(fluid) if fluid.kind == FluidKind::Water => {
            side == Direction::Down && by != FluidKind::Water
        }
        Some(fluid) => {
            let covered = level.fluid_of(beside(pos, Direction::Up), fluid.kind);
            let height = covered.map_or(fluid.own_height(), |_| 1.0);
            by == FluidKind::Water && height >= SHALLOW_LAVA
        }
    }
}

fn spread(level: &mut Level<'_>, pos: BlockPos, fluid: FluidState) {
    let state = level.state(pos);
    let below = beside(pos, Direction::Down);
    let under = level.state(below);
    if enters(state, Direction::Down, under, fluid.kind)
        && let Some(poured) = settled(level, below, under, fluid.kind)
        && yields(level, below, under, fluid.kind, Direction::Down)
        && accepts(under, poured)
    {
        pour(level, below, under, Direction::Down, poured);
        let sources = SIDES
            .into_iter()
            .filter(|&side| {
                let near = level.state(beside(pos, side));
                is_source_of(near, fluid.kind)
            })
            .count();
        if sources >= 3 {
            spread_aside(level, pos, state, fluid);
        }
    } else if fluid.source || !is_hole(level, pos, state, fluid.kind) {
        spread_aside(level, pos, state, fluid);
    }
}

fn spread_aside(level: &mut Level<'_>, pos: BlockPos, state: u16, fluid: FluidState) {
    if !fluid.is_falling() && fluid.amount <= traits(fluid.kind).loss {
        return;
    }
    let targets = lowest_sides(level, pos, state, fluid.kind);
    for side in POURING_ORDER {
        if let Some(poured) = targets[side as usize] {
            let near = beside(pos, side);
            let state = level.state(near);
            pour(level, near, state, side, poured);
        }
    }
}

fn lowest_sides(
    level: &mut Level<'_>,
    pos: BlockPos,
    state: u16,
    kind: FluidKind,
) -> [Option<FluidState>; 6] {
    let mut best = FAR;
    let mut targets = [None; 6];
    for side in SIDES {
        let near = beside(pos, side);
        let there = level.state(near);
        if !enters(state, side, there, kind) {
            continue;
        }
        let Some(poured) = settled(level, near, there, kind) else {
            continue;
        };
        if !accepts(there, poured) {
            continue;
        }
        let distance = if is_hole(level, near, there, kind) {
            0
        } else {
            slope(level, near, there, kind, side.opposite(), 1)
        };
        if distance < best {
            targets = [None; 6];
        }
        if distance <= best {
            if yields(level, near, there, kind, side) {
                targets[side as usize] = Some(poured);
            }
            best = distance;
        }
    }
    targets
}

fn slope(
    level: &mut Level<'_>,
    pos: BlockPos,
    state: u16,
    kind: FluidKind,
    back: Direction,
    walked: i32,
) -> i32 {
    let mut best = FAR;
    for side in SIDES {
        if side == back {
            continue;
        }
        let near = beside(pos, side);
        let there = level.state(near);
        if room(there) != Room::Open || !enters(state, side, there, kind) {
            continue;
        }
        if is_hole(level, near, there, kind) {
            return walked;
        }
        if walked < traits(kind).reach {
            best = best.min(slope(level, near, there, kind, side.opposite(), walked + 1));
        }
    }
    best
}

fn pour(level: &mut Level<'_>, pos: BlockPos, state: u16, side: Direction, fluid: FluidState) {
    let lava = fluid.kind == FluidKind::Lava;
    if lava && side == Direction::Down && level.fluid_of(pos, FluidKind::Water).is_some() {
        if is_liquid_block(i32::from(state)) {
            level.set_block(pos, blocks().stone, PLACE);
        }
        level.level_event(FIZZ_EVENT, pos, 0);
        return;
    }
    if room(state) == Room::Vessel {
        if let Some(wet) = wet(state) {
            level.set_block(pos, wet, PLACE);
        }
        return;
    }
    if !is_air(i32::from(state)) {
        if lava {
            level.level_event(FIZZ_EVENT, pos, 0);
        } else {
            level.drop_loot(pos, state);
        }
    }
    level.set_block(pos, fluid.block_state(), PLACE);
}
