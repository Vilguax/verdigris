use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use crate::carver::sincos::tests::sha256;
use crate::feature::engine::{
    CompiledFeature, DecorationContext, RunCtx, compile_named_feature, place_feature,
};
use crate::feature::error::{FeatureError, strip_ns};
use crate::feature::heightmaps::LiveHeightmaps;
use crate::feature::palette::{block_defs, default_state_id};
use crate::feature::placement::Pos;
use crate::feature::region::{Heightmap, Region};
use crate::feature::registry::FeatureRegistry;
use crate::feature::rng::FeatureRng;
use crate::feature::states::{block_name, property, with_property};
use crate::xoroshiro::mix13;

const TABLE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests-data/vecteurs-arbres.txt"
));
const SEEDS: i64 = 50;
const PROBE: i32 = 1 << 30;

const FIRST: i32 = -48;
const SPAN: usize = 112;
const HEIGHT: usize = 128;

fn named(name: &str, properties: &[(&str, &str)]) -> u16 {
    let state = default_state_id(name).unwrap();
    properties.iter().fold(state, |s, (key, value)| {
        with_property(s, key, value).unwrap()
    }) as u16
}

struct World {
    pristine: Vec<u16>,
    blocks: Vec<u16>,
    touched: BTreeSet<Pos>,
    below: u16,
}

impl World {
    fn layered(layers: &[(&str, std::ops::Range<i32>)]) -> Self {
        let mut column = vec![0u16; HEIGHT];
        for (block, range) in layers {
            for y in range.clone() {
                column[y as usize] = named(block, &[]);
            }
        }
        let blocks = column.repeat(SPAN * SPAN);
        Self {
            pristine: blocks.clone(),
            blocks,
            touched: BTreeSet::new(),
            below: named("stone", &[]),
        }
    }

    fn numbered(name: &str, seed: i64) -> (Self, Pos) {
        let meadow = [("stone", 0..60), ("dirt", 60..63), ("grass_block", 63..64)];
        match name {
            "M0" => (Self::layered(&meadow), (0, 64, 0)),
            "M1" => {
                let mut world = Self::layered(&meadow);
                world.sow(seed);
                (world, (0, 64, 0))
            }
            "M2" => (
                Self::layered(&[("stone", 0..41), ("water", 41..63)]),
                (0, 41, 0),
            ),
            "M3" => (
                Self::layered(&[
                    ("stone", 0..21),
                    ("stone", 28..60),
                    ("dirt", 60..63),
                    ("grass_block", 63..64),
                ]),
                (0, 27, 0),
            ),
            other => panic!("world {other}"),
        }
    }

    fn sow(&mut self, seed: i64) {
        let kept = ("persistent", "true");
        let far = ("distance", "7");
        let obstacles = [
            named("stone", &[]),
            named("oak_log", &[("axis", "y")]),
            named("oak_leaves", &[far]),
            named("vine", &[]),
            named("spruce_leaves", &[("distance", "3")]),
            named("water", &[]),
            named("oak_leaves", &[far, kept]),
            named("short_grass", &[]),
            named("birch_log", &[("axis", "y")]),
            0,
            named("snow", &[("layers", "1")]),
            named(
                "leaf_litter",
                &[("facing", "north"), ("segment_amount", "1")],
            ),
        ];
        let step = |state: u64, next: i32| {
            mix13(state.wrapping_mul(31).wrapping_add(i64::from(next) as u64))
        };
        let last = FIRST + SPAN as i32;
        for x in FIRST..last {
            let column = mix13((7 * seed + 1 + i64::from(x)) as u64);
            for y in 63..=90 {
                let row = step(column, y);
                for z in FIRST..last {
                    let v = step(row, z);
                    if v % 1000 < 4 {
                        let index = Self::index((x, y, z)).unwrap();
                        self.pristine[index] = obstacles[(v >> 20) as usize % obstacles.len()];
                    }
                }
            }
        }
        self.blocks.clone_from(&self.pristine);
    }

    fn index((x, y, z): Pos) -> Option<usize> {
        let (x, z) = ((x - FIRST) as usize, (z - FIRST) as usize);
        assert!(x < SPAN && z < SPAN, "outside the simulated region");
        (0..HEIGHT as i32)
            .contains(&y)
            .then(|| (x * SPAN + z) * HEIGHT + y as usize)
    }

    fn changes(&self) -> Vec<(Pos, u16)> {
        let mut changed: Vec<(Pos, u16)> = self
            .touched
            .iter()
            .filter_map(|pos| {
                let index = Self::index(*pos).unwrap();
                let now = self.blocks[index];
                (now != self.pristine[index]).then_some((*pos, now))
            })
            .collect();
        changed.sort_by_key(|((x, y, z), _)| (*y, *x, *z));
        changed
    }

    fn restore(&mut self) {
        for pos in std::mem::take(&mut self.touched) {
            let index = Self::index(pos).unwrap();
            self.blocks[index] = self.pristine[index];
        }
    }
}

impl Region for World {
    fn center(&self) -> (i32, i32) {
        (0, 0)
    }

    fn read_block(&self, x: i32, y: i32, z: i32) -> Result<u16, FeatureError> {
        Ok(match Self::index((x, y, z)) {
            Some(index) => self.blocks[index],
            None if y < 0 => self.below,
            None => 0,
        })
    }

    fn read_heightmap(&self, map: Heightmap, x: i32, z: i32) -> Result<i32, FeatureError> {
        let start = Self::index((x, 0, z)).unwrap();
        let column = &self.blocks[start..start + HEIGHT];
        Ok(LiveHeightmaps::scan(column, 0, HEIGHT).values(map)[0])
    }

    fn read_biome(&self, _x: i32, _y: i32, _z: i32) -> Result<u16, FeatureError> {
        Ok(0)
    }

    fn write_block(&mut self, x: i32, y: i32, z: i32, state: u16) -> Result<bool, FeatureError> {
        let index = Self::index((x, y, z)).unwrap();
        self.blocks[index] = state;
        self.touched.insert((x, y, z));
        Ok(true)
    }
}

fn described(state: u16) -> String {
    let name = block_name(state.into());
    let mut out = strip_ns(name).to_string();
    let mut properties: Vec<String> = block_defs()[name]
        .properties
        .iter()
        .map(|(key, _)| format!("{key}={}", property(state.into(), key).unwrap()))
        .collect();
    if !properties.is_empty() {
        properties.sort();
        write!(out, "[{}]", properties.join(",")).unwrap();
    }
    out
}

struct Bench {
    registry: FeatureRegistry,
}

impl Bench {
    fn new() -> Self {
        Self {
            registry: FeatureRegistry::embedded().unwrap(),
        }
    }

    fn feature(&self, name: &str) -> CompiledFeature {
        compile_named_feature(&self.registry, &format!("minecraft:{name}"), 0).unwrap()
    }
}

fn grow(feature: &CompiledFeature, world: &mut World, seed: i64, origin: Pos) -> (bool, i32) {
    let rc = RunCtx {
        level_seed: 0,
        zoom_seed: 0,
        top_feature: None,
    };
    let mut rng = FeatureRng::new(0);
    rng.set_seed(seed);
    let mut ctx = DecorationContext::new();
    let placed = place_feature(feature, world, &rc, &mut rng, &mut ctx, origin).unwrap();
    assert_eq!(ctx.unimplemented_hits(), 0);
    (placed, rng.next_int_bounded(PROBE))
}

struct Row<'a> {
    name: &'a str,
    world: &'a str,
    first_blocks: usize,
    first_next: i32,
    all_blocks: usize,
    digest: &'a str,
}

fn rows() -> Vec<Row<'static>> {
    TABLE
        .lines()
        .map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            Row {
                name: fields[0],
                world: fields[1],
                first_blocks: fields[2].parse().unwrap(),
                first_next: fields[3].parse().unwrap(),
                all_blocks: fields[4].parse().unwrap(),
                digest: fields[5],
            }
        })
        .collect()
}

#[test]
fn every_feature_matches_its_fingerprint() {
    let bench = Bench::new();
    let rows = rows();
    let features: Vec<CompiledFeature> = rows.iter().map(|r| bench.feature(r.name)).collect();
    let mut texts = vec![String::new(); rows.len()];
    let mut blocks = vec![0; rows.len()];
    let mut wrong = BTreeMap::new();
    for seed in 1..=SEEDS {
        let mut worlds: BTreeMap<&str, (World, Pos)> = BTreeMap::new();
        for (i, row) in rows.iter().enumerate() {
            let (world, origin) = worlds
                .entry(row.world)
                .or_insert_with(|| World::numbered(row.world, seed));
            let (placed, next) = grow(&features[i], world, seed, *origin);
            let changes = world.changes();
            world.restore();
            if seed == 1 && (changes.len(), next) != (row.first_blocks, row.first_next) {
                wrong.insert(i, format!("seed 1: {} blocks, next {next}", changes.len()));
            }
            blocks[i] += changes.len();
            let text = &mut texts[i];
            writeln!(text, "{seed} {} {next}", i32::from(placed)).unwrap();
            for ((x, y, z), state) in changes {
                writeln!(text, "{x} {y} {z} {}", described(state)).unwrap();
            }
        }
    }
    for (i, row) in rows.iter().enumerate() {
        let digest = sha256(texts[i].as_bytes());
        let digest: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
        if digest != row.digest {
            let first = wrong.remove(&i).unwrap_or_else(|| "seed 1 is right".into());
            wrong.insert(
                i,
                format!("{first}; {} blocks of {}", blocks[i], row.all_blocks),
            );
        }
    }
    let report: Vec<String> = wrong
        .iter()
        .map(|(i, why)| format!("{} {}: {why}", rows[*i].name, rows[*i].world))
        .collect();
    assert!(
        report.is_empty(),
        "{} wrong\n{}",
        report.len(),
        report.join("\n")
    );
}

const TWO_BIRCHES: [&str; 8] = [
    "........ ..2..... .212.... ..2..... ........",
    "........ .21..2.. .1T1212. ..12.2.. ........",
    ".4344... 432331.. 32T21T1. 4323312. 54343...",
    "43253244 32232234 22T22T23 33243234 54344345",
    "....433. ...43123 ..T31T23 ...32234 ....3345",
    "........ ........ ..T..T.. ........ ........",
    "........ ........ ..T..T.. ........ ........",
    "........ ........ ..s..s.. ........ ........",
];

#[test]
fn a_second_tree_measures_the_leaves_of_the_first() {
    let birch = Bench::new().feature("birch");
    let (mut world, origin) = World::numbered("M0", 1);
    grow(&birch, &mut world, 1, origin);
    grow(&birch, &mut world, 2, (3, 64, 0));
    let drawn = |state: u16| match strip_ns(block_name(state.into())) {
        "birch_log" => "T",
        "dirt" => "s",
        "birch_leaves" => property(state.into(), "distance").unwrap(),
        _ => ".",
    };
    for (row, y) in TWO_BIRCHES.iter().zip((63..=70).rev()) {
        let read: Vec<String> = (-2..=2)
            .map(|z| {
                (-2..=5)
                    .map(|x| drawn(world.read_block(x, y, z).unwrap()))
                    .collect()
            })
            .collect();
        assert_eq!(read.join(" "), *row, "y {y}");
    }
}
