use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use flate2::Crc;
use flate2::read::ZlibDecoder;
use serde_json::Value;

use verdigris_worldgen::biome::SearchState;
use verdigris_worldgen::feature::palette::BLOCKS_JSON;
use verdigris_worldgen::feature::{Decoration, DecorationContext, ProtoChunk, TerrainFeatureWorld};
use verdigris_worldgen::{AquiferMode, WorldGenerator};

type Place = (i32, i32);

const SHOWN: usize = 40;
const WORKERS: usize = 8;

struct Target {
    place: Place,
    crc32: u32,
    changes: Vec<(usize, u16)>,
}

struct Step {
    place: Place,
    bright: u16,
}

struct Zone {
    order: Vec<Step>,
    targets: Vec<Target>,
}

impl Zone {
    fn terrain(&self) -> impl Iterator<Item = Place> {
        self.order.iter().flat_map(|step| around(step.place))
    }
}

struct Corpus {
    seed: i64,
    min_y: i32,
    enabled: BTreeSet<String>,
    zones: Vec<Zone>,
}

#[derive(Default)]
struct Outcome {
    chunks: usize,
    identical_chunks: usize,
    expected: BTreeMap<String, usize>,
    obtained: BTreeMap<String, usize>,
    pairs: BTreeMap<(String, String), usize>,
    other_terrain: Vec<Place>,
    shown: Vec<String>,
}

fn place_of(v: &Value) -> Place {
    let at = |i: usize| v[i].as_i64().expect("coordinate") as i32;
    (at(0), at(1))
}

impl Corpus {
    fn read(name: &str) -> Self {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests-data")
            .join(name);
        let text = std::fs::read_to_string(dir.join("index.json")).expect("index.json");
        let idx: Value = serde_json::from_str(&text).expect("parse index.json");
        assert_eq!(idx["game_version"].as_str(), Some("26.3"));
        let packed = std::fs::read(dir.join("changes.bin")).expect("changes.bin");
        let mut raw = Vec::new();
        ZlibDecoder::new(&packed[..])
            .read_to_end(&mut raw)
            .expect("inflate changes.bin");
        let mut cells = raw.as_chunks::<6>().0.iter().map(|c| {
            let index = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            (index as usize, u16::from_le_bytes([c[4], c[5]]))
        });
        let zones = idx["zones"]
            .as_array()
            .expect("zones")
            .iter()
            .map(|zone| Zone {
                order: zone["order"]
                    .as_array()
                    .expect("order")
                    .iter()
                    .map(|step| Step {
                        place: place_of(step),
                        bright: step[2].as_u64().expect("mask") as u16,
                    })
                    .collect(),
                targets: zone["chunks"]
                    .as_array()
                    .expect("chunks")
                    .iter()
                    .map(|c| Target {
                        place: (
                            c["x"].as_i64().expect("x") as i32,
                            c["z"].as_i64().expect("z") as i32,
                        ),
                        crc32: c["crc32"].as_u64().expect("crc32") as u32,
                        changes: cells
                            .by_ref()
                            .take(c["changes"].as_u64().expect("changes") as usize)
                            .collect(),
                    })
                    .collect(),
            })
            .collect();
        assert!(cells.next().is_none(), "changes.bin longer than its index");
        Self {
            seed: idx["seed"].as_i64().expect("seed"),
            min_y: idx["min_y"].as_i64().expect("min_y") as i32,
            enabled: idx["enabled_placed_features"]
                .as_array()
                .expect("enabled_placed_features")
                .iter()
                .map(|v| v.as_str().expect("feature name").to_string())
                .collect(),
            zones,
        }
    }
}

fn state_name(state: u16) -> String {
    static NAMES: OnceLock<Vec<(u64, u64, String)>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        let doc: Value = serde_json::from_str(BLOCKS_JSON).expect("blocks.json");
        doc["blocks"]
            .as_array()
            .expect("blocks")
            .iter()
            .map(|b| {
                let first = b["first_state"].as_u64().expect("first_state");
                let count = b["state_count"].as_u64().expect("state_count");
                let name = b["name"].as_str().expect("name");
                (first, first + count, name.replace("minecraft:", ""))
            })
            .collect()
    });
    let state = u64::from(state);
    names
        .iter()
        .find(|(first, end, _)| (*first..*end).contains(&state))
        .map_or_else(|| state.to_string(), |(_, _, name)| name.clone())
}

fn workers(jobs: usize, run: impl Fn(usize) + Sync) {
    let next = AtomicUsize::new(0);
    let count = std::thread::available_parallelism().map_or(2, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..count.min(jobs).min(WORKERS) {
            scope.spawn(|| {
                loop {
                    let job = next.fetch_add(1, Ordering::Relaxed);
                    if job >= jobs {
                        break;
                    }
                    run(job);
                }
            });
        }
    });
}

type Terrain = HashMap<Place, Arc<ProtoChunk>>;

fn terrain(generator: &WorldGenerator, wanted: &HashSet<Place>) -> Terrain {
    static KEPT: OnceLock<Mutex<Terrain>> = OnceLock::new();
    let mut kept = KEPT.get_or_init(Mutex::default).lock().expect("terrain");
    let missing: Vec<Place> = wanted
        .iter()
        .filter(|p| !kept.contains_key(p))
        .copied()
        .collect();
    let made = Mutex::new(Vec::new());
    workers(missing.len(), |job| {
        let (cx, cz) = missing[job];
        let mut scratch = generator.terrain();
        generator
            .fill_chunk(cx, cz, &mut scratch)
            .expect("fill terrain");
        let mut search = SearchState::new();
        let proto = ProtoChunk::from_terrain(generator, cx, cz, &scratch, &mut search);
        made.lock().expect("made").push(((cx, cz), Arc::new(proto)));
    });
    kept.extend(made.into_inner().expect("made"));
    wanted.iter().map(|p| (*p, Arc::clone(&kept[p]))).collect()
}

fn around((cx, cz): Place) -> impl Iterator<Item = Place> {
    (-1..=1).flat_map(move |dz| (-1..=1).map(move |dx| (cx + dx, cz + dz)))
}

fn snapshot(world: &TerrainFeatureWorld, (cx, cz): Place) -> Vec<u16> {
    let height = world.height();
    let states = world.column_states(cx, cz).expect("target chunk");
    (0..height * 256)
        .map(|i| states[i / 256 + i % 256 * height])
        .collect()
}

pub fn check(name: &str) {
    let corpus = Corpus::read(name);
    let generator = Arc::new(
        WorldGenerator::with_options(corpus.seed, AquiferMode::Noise, true).expect("generator"),
    );
    let decoration = Decoration::embedded().expect("decoration");
    let wanted: HashSet<Place> = corpus.zones.iter().flat_map(Zone::terrain).collect();
    let bare = terrain(&generator, &wanted);

    let total = Mutex::new(Outcome::default());
    workers(corpus.zones.len(), |job| {
        let zone = &corpus.zones[job];
        let mut world = TerrainFeatureWorld::new(Arc::clone(&generator));
        for (cx, cz) in zone.terrain() {
            if !world.is_loaded(cx, cz) {
                world.insert_chunk(cx, cz, ProtoChunk::clone(&bare[&(cx, cz)]));
            }
        }
        let before: Vec<Vec<u16>> = zone
            .targets
            .iter()
            .map(|t| snapshot(&world, t.place))
            .collect();
        let mut ctx = DecorationContext::new();
        for step in &zone.order {
            let (cx, cz) = step.place;
            decoration
                .decorate_chunk_filtered(
                    &mut world.region(cx, cz).with_bright_chunks(step.bright),
                    &mut ctx,
                    corpus.seed,
                    cx,
                    cz,
                    Some(&corpus.enabled),
                )
                .unwrap_or_else(|e| panic!("decorate ({cx},{cz}): {e}"));
        }
        let mut total = total.lock().expect("outcome");
        for (target, before) in zone.targets.iter().zip(before) {
            compare(
                target,
                before,
                &snapshot(&world, target.place),
                &mut total,
                corpus.min_y,
            );
        }
    });
    report(name, &total.into_inner().expect("outcome"));
}

fn compare(target: &Target, before: Vec<u16>, obtained: &[u16], total: &mut Outcome, min_y: i32) {
    let mut expected = before.clone();
    for &(index, state) in &target.changes {
        expected[index] = state;
        *total.expected.entry(state_name(state)).or_default() += 1;
    }
    let mut crc = Crc::new();
    for state in obtained {
        crc.update(&state.to_le_bytes());
    }
    total.chunks += 1;
    total.identical_chunks += usize::from(crc.sum() == target.crc32);
    if crc.sum() != target.crc32 && obtained == expected {
        total.other_terrain.push(target.place);
    }
    for (i, &got) in obtained.iter().enumerate() {
        if got != before[i] {
            *total.obtained.entry(state_name(got)).or_default() += 1;
        }
        if got != expected[i] {
            let pair = (state_name(expected[i]), state_name(got));
            if total.shown.len() < SHOWN {
                let (cx, cz) = target.place;
                total.shown.push(format!(
                    "({}, {}, {}): attendu {} {}, obtenu {} {}",
                    cx * 16 + (i % 16) as i32,
                    min_y + (i / 256) as i32,
                    cz * 16 + (i / 16 % 16) as i32,
                    expected[i],
                    pair.0,
                    got,
                    pair.1
                ));
            }
            *total.pairs.entry(pair).or_default() += 1;
        }
    }
}

fn report(name: &str, total: &Outcome) {
    for (block, expected) in &total.expected {
        let obtained = total.obtained.get(block).copied().unwrap_or(0);
        println!("{name}: {block} attendus {expected} obtenus {obtained}");
    }
    let changes: usize = total.expected.values().sum();
    println!(
        "{name}: {}/{} chunks identiques, {changes} cases modifiees",
        total.identical_chunks, total.chunks
    );
    assert!(
        total.pairs.is_empty() && total.identical_chunks == total.chunks,
        "{name}: {}/{} chunks identiques\nterrain different: {:?}\npaires (attendu, obtenu): {:?}\n{}",
        total.identical_chunks,
        total.chunks,
        total.other_terrain,
        total.pairs,
        total.shown.join("\n")
    );
}
