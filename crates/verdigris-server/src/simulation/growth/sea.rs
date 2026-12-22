use std::sync::LazyLock;

use verdigris_protocol::BlockPos;
use verdigris_protocol::collision::FluidKind;
use verdigris_protocol::mth::Direction;
use verdigris_worldgen::biome_names;

use super::bonemeal::fills_cube;
use super::kinds::{Kinds, named, with};
use super::{HORIZONTAL, meadow, survives};
use crate::simulation::level::{CLIENTS, Level, PLACE};

const TRIES: i32 = 128;
const TRIES_PER_STEP: i32 = 16;
const PICKLE_ROWS: [i32; 5] = [0, 1, 2, 1, 0];
const FULL_WATER: u8 = 8;

const WALL_CORALS: [&str; 5] = [
    "tube_coral_wall_fan",
    "brain_coral_wall_fan",
    "bubble_coral_wall_fan",
    "fire_coral_wall_fan",
    "horn_coral_wall_fan",
];

const WARM_PLANTS: [&str; 11] = [
    "seagrass",
    "tube_coral",
    "brain_coral",
    "bubble_coral",
    "fire_coral",
    "horn_coral",
    "tube_coral_fan",
    "brain_coral_fan",
    "bubble_coral_fan",
    "fire_coral_fan",
    "horn_coral_fan",
];

static WATER: LazyLock<Kinds> = LazyLock::new(|| Kinds::of(&["water"]));
static SEAGRASS: LazyLock<Kinds> = LazyLock::new(|| Kinds::of(&["seagrass"]));
static CORAL_BLOCKS: LazyLock<Kinds> = LazyLock::new(|| Kinds::of(&["#coral_blocks"]));

pub(super) fn is_coral(state: u16) -> bool {
    CORAL_BLOCKS.has(state)
}

pub(super) fn is_deep(level: &mut Level<'_>, pos: BlockPos) -> bool {
    WATER.has(level.state(pos))
        && level
            .fluid_of(pos, FluidKind::Water)
            .is_some_and(|water| water.amount == FULL_WATER)
}

fn soaked(name: &str) -> u16 {
    with(named(name), "waterlogged", "true")
}

fn is_warm(level: &mut Level<'_>, pos: BlockPos) -> bool {
    static WARM: LazyLock<Option<u16>> =
        LazyLock::new(|| biome_names().id_of("minecraft:warm_ocean"));
    *WARM == Some(level.biome(pos))
}

fn reach(level: &mut Level<'_>, start: BlockPos, steps: i32) -> Option<BlockPos> {
    let mut at = start;
    for _ in 0..steps {
        at = meadow::wander(level, at);
        if fills_cube(level.state(at)) {
            return None;
        }
    }
    Some(at)
}

fn drawn_plant(level: &mut Level<'_>, at: BlockPos, first: bool, face: Direction) -> (u16, bool) {
    let seagrass = named("seagrass");
    if !is_warm(level, at) {
        return (seagrass, false);
    }
    if first && face.is_horizontal() {
        let drawn = level.rng.next_int_bounded(WALL_CORALS.len() as i32) as usize;
        let fan = with(soaked(WALL_CORALS[drawn]), "facing", face.facing_str());
        return (fan, true);
    }
    if level.rng.next_int_bounded(4) != 0 {
        return (seagrass, false);
    }
    let choices = WARM_PLANTS.len() + WALL_CORALS.len();
    let drawn = level.rng.next_int_bounded(choices as i32) as usize;
    match drawn.checked_sub(WARM_PLANTS.len()) {
        Some(fan) => (soaked(WALL_CORALS[fan]), true),
        None => (soaked(WARM_PLANTS[drawn]), false),
    }
}

pub(super) fn fertilize(level: &mut Level<'_>, start: BlockPos, face: Direction) {
    for attempt in 0..TRIES {
        let Some(at) = reach(level, start, attempt / TRIES_PER_STEP) else {
            continue;
        };
        let (mut plant, turns) = drawn_plant(level, at, attempt == 0, face);
        for _ in 0..4 {
            if !turns || survives(level, at, plant) {
                break;
            }
            let side = HORIZONTAL[level.rng.next_int_bounded(4) as usize];
            plant = with(plant, "facing", side.facing_str());
        }
        if !survives(level, at, plant) {
            continue;
        }
        let here = level.state(at);
        if is_deep(level, at) {
            level.set_block(at, plant, PLACE);
        } else if SEAGRASS.has(here)
            && WATER.has(level.state(at.offset(0, 1, 0)))
            && level.rng.next_int_bounded(10) == 0
        {
            meadow::place_tall(level, at, "tall_seagrass");
        }
    }
}

pub(super) fn spread_pickles(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    for (dx, reach) in (-2..=2).zip(PICKLE_ROWS) {
        for dz in -reach..=reach {
            for dy in -1..=0 {
                let at = pos.offset(dx, dy, dz);
                if at == pos || level.rng.next_int_bounded(6) != 0 {
                    continue;
                }
                if WATER.has(level.state(at)) && is_coral(level.state(at.offset(0, -1, 0))) {
                    let pickles = 1 + level.rng.next_int_bounded(4);
                    let grown = with(soaked("sea_pickle"), "pickles", &pickles.to_string());
                    level.set_block(at, grown, PLACE);
                }
            }
        }
    }
    level.set_block(pos, with(state, "pickles", "4"), CLIENTS);
}
