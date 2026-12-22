use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::OnceLock;

use serde_json::Value;

use crate::carver::sincos::tests::sha256;
use crate::feature::engine::{CompiledFeature, DecorationContext};
use crate::feature::error::{FeatureError, strip_ns};
use crate::feature::ground::{ground, state_named};
use crate::feature::palette::{block_defs, physics_of_state};
use crate::feature::placement::Pos;
use crate::feature::region::{
    Heightmap, Region, VOID_AIR, WORLD_MAX_Y_EXCLUSIVE, WORLD_MIN_Y, WRITE_RADIUS, chunk_distance,
};
use crate::feature::registry::{FEATURES_JSON, FeatureRegistry};
use crate::feature::rng::FeatureRng;
use crate::feature::states::{block_name, property};
use crate::xoroshiro::mix13;

const LOW: i32 = -16;
const SIDE: i32 = 48;
const HEIGHT: i32 = WORLD_MAX_Y_EXCLUSIVE - WORLD_MIN_Y;
const PLAINS: &str = "minecraft:plains";
const AFTER: i32 = 1_073_741_824;

const ORDINARY: &[&str] = &[
    "water",
    "lava",
    "dripstone_block",
    "air",
    "deepslate",
    "gravel",
    "calcite",
    "bedrock",
    "sulfur",
    "granite",
    "cave_air",
    "dirt",
];

struct Box48 {
    blocks: Vec<u16>,
    before: Vec<u16>,
    surface: Vec<i32>,
    floor: Vec<i32>,
    biome: u16,
}

fn cell((x, y, z): Pos) -> Option<usize> {
    let (dx, dy, dz) = (x - LOW, y - WORLD_MIN_Y, z - LOW);
    let inside = (0..SIDE).contains(&dx) && (0..HEIGHT).contains(&dy) && (0..SIDE).contains(&dz);
    inside.then(|| ((dy * SIDE + dx) * SIDE + dz) as usize)
}

impl Box48 {
    fn new(layers: &[(&str, i32)], extra: &[(Pos, &str)]) -> Self {
        let mut blocks = vec![0u16; (SIDE * SIDE * HEIGHT) as usize];
        let mut from = WORLD_MIN_Y;
        for (name, to) in layers {
            let state = state_named(name).unwrap() as u16;
            for y in from..=*to {
                let start = ((y - WORLD_MIN_Y) * SIDE * SIDE) as usize;
                blocks[start..start + (SIDE * SIDE) as usize].fill(state);
            }
            from = to + 1;
        }
        for (at, name) in extra {
            blocks[cell(*at).unwrap()] = state_named(name).unwrap() as u16;
        }
        Self {
            before: Vec::new(),
            surface: Vec::new(),
            floor: Vec::new(),
            biome: crate::biome::biome_names().id_of(PLAINS).unwrap(),
            blocks,
        }
    }

    fn scatter(&mut self, seed: i64, obstacles: &Obstacles) {
        let states: Vec<u16> = obstacles
            .palette
            .iter()
            .map(|name| state_named(name).unwrap() as u16)
            .collect();
        let mix = |v: i64| mix13(v as u64) as i64;
        for x in LOW..LOW + SIDE {
            for z in LOW..LOW + SIDE {
                for y in obstacles.from..=obstacles.to {
                    let v = mix(7 * seed + 1 + i64::from(x));
                    let v = mix(v.wrapping_mul(31).wrapping_add(i64::from(y)));
                    let v = mix(v.wrapping_mul(31).wrapping_add(i64::from(z))) as u64;
                    if v % 1000 < obstacles.density {
                        let pick = (v >> 20) % states.len() as u64;
                        self.blocks[cell((x, y, z)).unwrap()] = states[pick as usize];
                    }
                }
            }
        }
    }

    fn settle(&mut self) {
        let columns = || (LOW..LOW + SIDE).flat_map(|x| (LOW..LOW + SIDE).map(move |z| (x, z)));
        self.surface = columns()
            .map(|(x, z)| self.top(x, z, |s| !physics_of_state(s).is_air()))
            .collect();
        self.floor = columns()
            .map(|(x, z)| self.top(x, z, |s| physics_of_state(s).blocks_motion()))
            .collect();
        self.before = self.blocks.clone();
    }

    fn top(&self, x: i32, z: i32, stops: impl Fn(u32) -> bool) -> i32 {
        (WORLD_MIN_Y..WORLD_MAX_Y_EXCLUSIVE)
            .rev()
            .find(|&y| cell((x, y, z)).is_some_and(|i| stops(self.blocks[i].into())))
            .map_or(WORLD_MIN_Y, |y| y + 1)
    }

    fn changes(&self) -> BTreeMap<Pos, u32> {
        let mut out = BTreeMap::new();
        for y in WORLD_MIN_Y..WORLD_MAX_Y_EXCLUSIVE {
            for x in LOW..LOW + SIDE {
                for z in LOW..LOW + SIDE {
                    let i = cell((x, y, z)).unwrap();
                    if self.blocks[i] != self.before[i] {
                        out.insert((y, x, z), self.blocks[i].into());
                    }
                }
            }
        }
        out
    }
}

impl Region for Box48 {
    fn center(&self) -> (i32, i32) {
        (0, 0)
    }

    fn read_block(&self, x: i32, y: i32, z: i32) -> Result<u16, FeatureError> {
        if !(WORLD_MIN_Y..WORLD_MAX_Y_EXCLUSIVE).contains(&y) {
            return Ok(VOID_AIR);
        }
        cell((x, y, z))
            .map(|i| self.blocks[i])
            .ok_or_else(|| FeatureError::Region(format!("read at {x} {y} {z}")))
    }

    fn read_heightmap(&self, map: Heightmap, x: i32, z: i32) -> Result<i32, FeatureError> {
        let column = ((x - LOW) * SIDE + z - LOW) as usize;
        let wet = ground()?;
        Ok(match map {
            Heightmap::WorldSurfaceWg => self.surface[column],
            Heightmap::OceanFloorWg => self.floor[column],
            Heightmap::WorldSurface => self.top(x, z, |s| !physics_of_state(s).is_air()),
            Heightmap::OceanFloor => self.top(x, z, |s| physics_of_state(s).blocks_motion()),
            Heightmap::MotionBlocking | Heightmap::MotionBlockingNoLeaves => self.top(x, z, |s| {
                physics_of_state(s).blocks_motion() || wet.wet.contains(s)
            }),
        })
    }

    fn read_biome(&self, _x: i32, _y: i32, _z: i32) -> Result<u16, FeatureError> {
        Ok(self.biome)
    }

    fn write_block(&mut self, x: i32, y: i32, z: i32, state: u16) -> Result<bool, FeatureError> {
        if chunk_distance((0, 0), x, z) > WRITE_RADIUS {
            return Ok(false);
        }
        let Some(i) = cell((x, y, z)) else {
            return Ok(false);
        };
        self.blocks[i] = state;
        Ok(true)
    }
}

struct Obstacles {
    density: u64,
    from: i32,
    to: i32,
    palette: &'static [&'static str],
}

struct World {
    layers: &'static [(&'static str, i32)],
    extra: &'static [(Pos, &'static str)],
    obstacles: Option<Obstacles>,
    origin: Pos,
}

const fn plain(layers: &'static [(&'static str, i32)], y: i32) -> World {
    World {
        layers,
        extra: &[],
        obstacles: None,
        origin: (0, y, 0),
    }
}

const fn littered(
    layers: &'static [(&'static str, i32)],
    y: i32,
    (density, from, to): (u64, i32, i32),
) -> World {
    World {
        layers,
        extra: &[],
        obstacles: Some(Obstacles {
            density,
            from,
            to,
            palette: ORDINARY,
        }),
        origin: (0, y, 0),
    }
}

const P: &[(&str, i32)] = &[("stone", 100)];
const C: &[(&str, i32)] = &[("stone", 20), ("air", 45), ("stone", 100)];
const D: &[(&str, i32)] = &[("stone", 20), ("air", 30), ("stone", 100)];
const S: &[(&str, i32)] = &[("sulfur", 20), ("air", 30), ("sulfur", 100)];
const E: &[(&str, i32)] = &[("stone", 20), ("air", 23), ("stone", 100)];
const LOW_E: &[(&str, i32)] = &[("stone", 20), ("air", 21), ("stone", 100)];

fn world(name: &str) -> World {
    match name {
        "P0" => plain(P, 20),
        "P1" => littered(P, 20, (100, 0, 50)),
        "C0" => plain(C, 30),
        "C1" => littered(C, 30, (20, 0, 70)),
        "D0" => plain(D, 25),
        "D1" => littered(D, 25, (20, 0, 70)),
        "S0" => plain(S, 25),
        "S1" => littered(S, 25, (20, 0, 70)),
        "E0" => plain(E, 21),
        "E1" => plain(LOW_E, 21),
        _ => panic!("unknown world {name}"),
    }
}

fn registry() -> &'static FeatureRegistry {
    static R: OnceLock<FeatureRegistry> = OnceLock::new();
    R.get_or_init(|| {
        let root: Value = serde_json::from_str(FEATURES_JSON).unwrap();
        FeatureRegistry::from_value(&root).unwrap()
    })
}

fn describe(state: u32) -> String {
    let name = block_name(state);
    let mut properties: Vec<&str> = block_defs()[name]
        .properties
        .iter()
        .map(|(property, _)| property.as_str())
        .collect();
    properties.sort_unstable();
    let values: Vec<String> = properties
        .iter()
        .map(|p| format!("{p}={}", property(state, p).unwrap()))
        .collect();
    match values.as_slice() {
        [] => strip_ns(name).to_string(),
        values => format!("{}[{}]", strip_ns(name), values.join(",")),
    }
}

struct Run {
    result: bool,
    after: i32,
    changes: BTreeMap<Pos, u32>,
}

fn run(feature: &str, on: &str, level_seed: i64, seed: i64) -> Run {
    let world = world(on);
    let mut region = Box48::new(world.layers, world.extra);
    if let Some(obstacles) = &world.obstacles {
        region.scatter(seed, obstacles);
    }
    region.settle();
    let mut rng = FeatureRng::new(seed);
    let mut ctx = DecorationContext::new();
    let result = CompiledFeature::named(registry(), feature)
        .unwrap()
        .run(&mut region, &mut rng, &mut ctx, level_seed, world.origin)
        .unwrap();
    assert_eq!(ctx.unimplemented_hits(), 0, "{feature}");
    Run {
        result,
        after: rng.next_int_bounded(AFTER),
        changes: region.changes(),
    }
}

fn counts(run: &Run) -> String {
    let mut blocks: BTreeMap<&str, usize> = BTreeMap::new();
    for state in run.changes.values() {
        *blocks.entry(strip_ns(block_name(*state))).or_default() += 1;
    }
    let mut sorted: Vec<_> = blocks.into_iter().collect();
    sorted.sort_by_key(|(name, count)| (std::cmp::Reverse(*count), *name));
    let parts: Vec<String> = sorted.iter().map(|(n, c)| format!("{n} {c}")).collect();
    parts.join(", ")
}

fn heights(run: &Run) -> String {
    let mut by_y: BTreeMap<i32, usize> = BTreeMap::new();
    for (y, ..) in run.changes.keys() {
        *by_y.entry(*y).or_default() += 1;
    }
    let parts: Vec<String> = by_y.iter().map(|(y, n)| format!("{y}:{n}")).collect();
    parts.join(" ")
}

fn fingerprint(feature: &str, on: &str) -> (usize, usize, String) {
    let mut text = String::new();
    let (mut successes, mut blocks) = (0, 0);
    for seed in 1..=50 {
        let run = run(feature, on, 0, seed);
        writeln!(text, "{seed} {} {}", u8::from(run.result), run.after).unwrap();
        for ((y, x, z), state) in &run.changes {
            writeln!(text, "{x} {y} {z} {}", describe(*state)).unwrap();
        }
        successes += usize::from(run.result);
        blocks += run.changes.len();
    }
    let digest = sha256(text.as_bytes());
    let hex = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    (successes, blocks, hex)
}

fn check(rows: &[(&str, &str, usize, usize, &str)]) {
    let wrong: Vec<String> = rows
        .iter()
        .filter_map(|&(feature, on, successes, blocks, hex)| {
            let found = fingerprint(feature, on);
            let same = found == (successes, blocks, hex.to_string());
            (!same)
                .then(|| format!("{feature} {on}: {found:?}, expected {successes} {blocks} {hex}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn geodes_match_the_reference_game() {
    let first = run("amethyst_geode", "P0", 0, 1);
    assert_eq!(first.after, 672_896_250);
    assert_eq!(
        counts(&first),
        "smooth_basalt 795, air 731, calcite 683, amethyst_block 570, budding_amethyst 55, \
         amethyst_cluster 1, large_amethyst_bud 1, small_amethyst_bud 1"
    );
    let elsewhere = run("amethyst_geode", "P0", 12_345, 1);
    assert_eq!(elsewhere.after, 189_748_894);
    assert_eq!(
        counts(&elsewhere),
        "air 1061, smooth_basalt 782, calcite 761, amethyst_block 717, budding_amethyst 63, \
         amethyst_cluster 5, large_amethyst_bud 3, small_amethyst_bud 2, medium_amethyst_bud 1"
    );
    check(&[
        ("amethyst_geode", "P0", 50, 101_678, "85f80da10ceaf7b6"),
        ("amethyst_geode", "P1", 50, 100_363, "0349ecb0752bce26"),
    ]);
}

#[test]
fn large_dripstones_match_the_reference_game() {
    let windy = run("large_dripstone", "C0", 0, 8);
    assert_eq!(windy.after, 775_779_763);
    assert_eq!(
        heights(&windy),
        "21:23 22:11 23:7 24:1 41:1 42:3 43:9 44:18 45:29"
    );
    check(&[
        ("large_dripstone", "C0", 50, 28_875, "6817744b08e3b432"),
        ("large_dripstone", "C1", 43, 21_912, "8b0c1fd015d2cf48"),
    ]);
}

#[test]
fn speleothems_match_the_reference_game() {
    check(&[
        ("dripstone_cluster", "D0", 50, 22_767, "e411f721eb95743a"),
        ("dripstone_cluster", "D1", 50, 20_731, "aa2794e787f7f9de"),
        ("sulfur_spike_cluster", "S0", 50, 3_569, "db0dc1abff4d813a"),
        ("sulfur_spike_cluster", "S1", 50, 3_237, "f4a2d7a45a748990"),
        ("pointed_dripstone", "E0", 50, 318, "00f4b0810ee959fd"),
        ("pointed_dripstone", "E1", 50, 301, "c91a3cef4be93c17"),
    ]);
}
