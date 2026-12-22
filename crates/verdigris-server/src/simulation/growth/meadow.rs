use std::sync::LazyLock;

use verdigris_protocol::BlockPos;
use verdigris_worldgen::biome_names;

use super::bonemeal::fills_cube;
use super::kinds::{Kinds, named, with};
use super::{empty, features, survives};
use crate::simulation::level::{CLIENTS, Level};

const TRIES: i32 = 128;
const TRIES_PER_STEP: i32 = 16;
const TALL_ODDS: f32 = 0.1;
const FLOWER_ODDS: f32 = 0.125;

type Flowers = &'static [&'static str];

const FLOWERLESS_OR_RARE: [(&str, Flowers); 11] = [
    ("birch_forest", &["wildflower", "flower_default"]),
    ("cherry_grove", &["flower_cherry"]),
    ("deep_dark", &["flower_plain"]),
    ("dripstone_caves", &["flower_plain"]),
    ("flower_forest", &["flower_flower_forest"]),
    ("meadow", &["flower_meadow", "wildflower"]),
    ("old_growth_birch_forest", &["wildflower", "flower_default"]),
    ("pale_garden", &["flower_pale_garden"]),
    ("plains", &["flower_plain"]),
    ("sunflower_plains", &["flower_plain"]),
    ("swamp", &["flower_swamp"]),
];

const ORDINARY: [&str; 32] = [
    "bamboo_jungle",
    "beach",
    "cold_ocean",
    "dark_forest",
    "deep_cold_ocean",
    "deep_frozen_ocean",
    "deep_lukewarm_ocean",
    "deep_ocean",
    "desert",
    "forest",
    "frozen_ocean",
    "frozen_river",
    "ice_spikes",
    "jungle",
    "lukewarm_ocean",
    "ocean",
    "old_growth_pine_taiga",
    "old_growth_spruce_taiga",
    "river",
    "savanna",
    "savanna_plateau",
    "snowy_beach",
    "snowy_plains",
    "snowy_taiga",
    "sparse_jungle",
    "stony_shore",
    "taiga",
    "warm_ocean",
    "windswept_forest",
    "windswept_gravelly_hills",
    "windswept_hills",
    "windswept_savanna",
];

static GRASS: LazyLock<Kinds> = LazyLock::new(|| Kinds::of(&["grass_block"]));

fn flowers_of(biome: u16) -> Flowers {
    static FLOWERS: LazyLock<Vec<Flowers>> = LazyLock::new(|| {
        let names = biome_names();
        let mut flowers: Vec<Flowers> = Vec::new();
        let ordinary = ORDINARY.map(|name| (name, &["flower_default"] as Flowers));
        for (name, list) in FLOWERLESS_OR_RARE.into_iter().chain(ordinary) {
            if let Some(id) = names.id_of(&format!("minecraft:{name}")) {
                let id = usize::from(id);
                flowers.resize(flowers.len().max(id + 1), &[]);
                flowers[id] = list;
            }
        }
        flowers
    });
    FLOWERS.get(usize::from(biome)).copied().unwrap_or(&[])
}

pub(super) fn wander(level: &mut Level<'_>, pos: BlockPos) -> BlockPos {
    let dx = level.rng.next_int_bounded(3) - 1;
    let dy = (level.rng.next_int_bounded(3) - 1) * level.rng.next_int_bounded(3) / 2;
    let dz = level.rng.next_int_bounded(3) - 1;
    pos.offset(dx, dy, dz)
}

fn reach(level: &mut Level<'_>, start: BlockPos, steps: i32) -> Option<BlockPos> {
    let mut at = start;
    for _ in 0..steps {
        at = wander(level, at);
        if !GRASS.has(level.state(at.offset(0, -1, 0))) || fills_cube(level.state(at)) {
            return None;
        }
    }
    Some(at)
}

pub(super) fn fertilize(level: &mut Level<'_>, start: BlockPos) {
    let short = named("short_grass");
    for attempt in 0..TRIES {
        let Some(at) = reach(level, start, attempt / TRIES_PER_STEP) else {
            continue;
        };
        let here = level.state(at);
        if here == short
            && level.rng.next_float() < TALL_ODDS
            && empty(level.state(at.offset(0, 1, 0)))
        {
            place_tall(level, at, "tall_grass");
        }
        if !empty(here) {
            continue;
        }
        if level.rng.next_float() < FLOWER_ODDS {
            let flowers = flowers_of(level.biome(at));
            if !flowers.is_empty() {
                let drawn = level.rng.next_int_bounded(flowers.len() as i32) as usize;
                features::place(level, flowers[drawn], at, CLIENTS);
            }
        } else if survives(level, at, short) {
            level.set_block(at, short, CLIENTS);
        }
    }
}

pub(super) fn place_tall(level: &mut Level<'_>, pos: BlockPos, name: &str) {
    for (up, half) in [(0, "lower"), (1, "upper")] {
        let half = with(named(name), "half", half);
        level.set_block(pos.offset(0, up, 0), half, CLIENTS);
    }
}
