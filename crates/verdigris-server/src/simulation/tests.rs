use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use verdigris_protocol::collision::FluidKind;
use verdigris_protocol::physics_tables::FluidState;
use verdigris_protocol::ticks::Tick;
use verdigris_protocol::{
    AIR_STATE, BlockPos, ChunkColumn, ChunkLoader, FlatGenerator, World, decode_chunk,
    default_state_of_name, encode_chunk,
};

use super::conditions::Conditions;
use super::level::{Effect, Level, SectionChanges};
use super::{Outcome, Simulation, simulated_chunks};

const HERE: [(i32, i32); 1] = [(0, 0)];
const SOURCE: BlockPos = at(12, 64, 12);
const AUTHOR: i32 = 7;
const WATER: FluidKind = FluidKind::Water;
const LAVA: FluidKind = FluidKind::Lava;

pub(super) const fn at(x: i32, y: i32, z: i32) -> BlockPos {
    BlockPos { x, y: y - 124, z }
}

pub(super) fn state(name: &str) -> u16 {
    default_state_of_name(&format!("minecraft:{name}")).unwrap() as u16
}

pub(super) fn source(kind: FluidKind) -> u16 {
    FluidState::source(kind).block_state()
}

fn flowing(kind: FluidKind, level: u8) -> u16 {
    if level == 8 {
        FluidState::falling(kind).block_state()
    } else {
        FluidState::flowing(kind, 8 - level).block_state()
    }
}

pub(super) struct Scene {
    pub(super) world: World,
    pub(super) simulation: Simulation,
    pub(super) conditions: Conditions,
    pub(super) now: i64,
}

impl Scene {
    pub(super) fn new() -> Scene {
        Scene::on(World::flat().unwrap())
    }

    fn on(world: World) -> Scene {
        for x in -2..=2 {
            for z in -2..=2 {
                world.chunk(x, z);
            }
        }
        Scene {
            world,
            simulation: Simulation::seeded(1),
            conditions: Conditions {
                players: vec![[8.0, -60.0, 8.0]],
                raining: false,
                difficulty: 2,
                ..Conditions::default()
            },
            now: 0,
        }
    }

    pub(super) fn build(&self, pos: BlockPos, state: u16) {
        self.world.set_state(pos.x, pos.y, pos.z, state);
    }

    pub(super) fn place(&self, pos: BlockPos, state: u16) {
        self.world.place_state(pos, state, AUTHOR);
    }

    pub(super) fn act(&mut self, act: impl FnOnce(&mut Level<'_>)) -> Vec<Effect> {
        let Simulation {
            rng,
            loot,
            sections,
            bodies,
            ..
        } = &mut self.simulation;
        let mut level = Level::new(&self.world, &self.conditions, sections, rng, loot);
        act(&mut level);
        bodies.welcome(std::mem::take(&mut level.arrivals));
        level.effects
    }

    fn command(&mut self, pos: BlockPos, state: u16) {
        let Simulation {
            rng,
            loot,
            sections,
            ..
        } = &mut self.simulation;
        let conditions = &self.conditions;
        Level::new(&self.world, conditions, sections, rng, loot).command(pos, state);
    }

    pub(super) fn state(&self, pos: BlockPos) -> u16 {
        self.world.state_at(pos.x, pos.y, pos.z)
    }

    pub(super) fn step(&mut self) -> Outcome {
        self.now += 1;
        self.simulation
            .advance(&self.world, self.now, &HERE, &self.conditions)
    }

    pub(super) fn changes(&mut self) -> BTreeMap<(i32, i32, i32), u16> {
        self.step()
            .changes
            .into_iter()
            .flat_map(|((x, y, z), blocks)| {
                blocks.into_keys().map(move |local| {
                    let local = i32::from(local);
                    (
                        x * 16 + (local >> 8),
                        y * 16 + (local & 15) + 124,
                        z * 16 + (local >> 4 & 15),
                    )
                })
            })
            .map(|(x, y, z)| ((x, y, z), self.state(at(x, y, z))))
            .collect()
    }

    fn history(&mut self, ticks: i64) -> BTreeMap<i64, BTreeMap<(i32, i32, i32), u16>> {
        (0..ticks)
            .map(|_| {
                let changes = self.changes();
                (self.now, changes)
            })
            .filter(|(_, changes)| !changes.is_empty())
            .collect()
    }

    pub(super) fn planned(&self) -> usize {
        let ticks = self.world.ticks();
        ticks.fluids.len() + ticks.blocks.len()
    }
}

struct Arena {
    corner: Vec<i64>,
    cells: Vec<i64>,
    edits: Vec<Vec<i64>>,
    changes: Vec<Vec<i64>>,
}

fn numbers(value: &Value) -> Vec<i64> {
    let list = value.as_array().unwrap().iter();
    list.map(|number| number.as_i64().unwrap()).collect()
}

fn lists(value: &Value) -> Vec<Vec<i64>> {
    value.as_array().unwrap().iter().map(numbers).collect()
}

fn play(size: &[i64], snapshots: &[i64], arena: &Arena) -> Result<(), String> {
    let mut scene = Scene::new();
    scene.simulation.random_tick_speed = 0;
    let size: Vec<i32> = size.iter().map(|&side| side as i32).collect();
    let corner: Vec<i32> = arena.corner.iter().map(|&at| at as i32).collect();
    let [cx, cy, cz] = [corner[0] & 15, corner[1], corner[2] & 15];
    let cell = |index: usize| {
        let index = index as i32;
        BlockPos {
            x: cx + index % size[0],
            y: cy + index / (size[0] * size[2]),
            z: cz + index / size[0] % size[2],
        }
    };
    let stone = state("stone");
    for x in -1..=size[0] {
        for y in -1..size[1] {
            for z in -1..=size[2] {
                let shell = [x, z].contains(&-1) || y < 0 || x == size[0] || z == size[2];
                if shell {
                    let pos = BlockPos {
                        x: cx + x,
                        y: cy + y,
                        z: cz + z,
                    };
                    scene.build(pos, stone);
                }
            }
        }
    }
    let mut expected: Vec<u16> = arena
        .cells
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|&[state, count]| std::iter::repeat_n(state as u16, count as usize))
        .collect();
    for (index, &state) in expected.iter().enumerate() {
        scene.build(cell(index), state);
    }
    let edit = |scene: &mut Scene, now: i64| {
        for edit in arena.edits.iter().filter(|edit| edit[0] == now) {
            let pos = BlockPos {
                x: cx + edit[1] as i32,
                y: cy + edit[2] as i32,
                z: cz + edit[3] as i32,
            };
            scene.command(pos, edit[4] as u16);
        }
    };
    edit(&mut scene, 0);
    for (&until, changes) in snapshots.iter().zip(&arena.changes) {
        while scene.now < until {
            scene.step();
        }
        for &[index, state] in changes.as_chunks::<2>().0 {
            expected[index as usize] = state as u16;
        }
        for (index, &state) in expected.iter().enumerate() {
            let found = scene.state(cell(index));
            if found != state {
                let at = cell(index);
                return Err(format!(
                    "tick {until} ({}, {}, {}) : {found} au lieu de {state}",
                    at.x - cx,
                    at.y - cy,
                    at.z - cz
                ));
            }
        }
        edit(&mut scene, until);
    }
    Ok(())
}

#[test]
fn random_arenas_flow_like_the_official_server() {
    let oracle: Value =
        serde_json::from_str(include_str!("../../../../tests-data/fluids.json")).unwrap();
    let (size, snapshots) = (numbers(&oracle["size"]), numbers(&oracle["snapshots"]));
    let arenas = oracle["arenas"].as_array().unwrap();
    let failures: Vec<String> = arenas
        .iter()
        .enumerate()
        .filter_map(|(index, arena)| {
            let arena = Arena {
                corner: numbers(&arena["corner"]),
                cells: numbers(&arena["cells"]),
                edits: lists(&arena["edits"]),
                changes: lists(&arena["changes"]),
            };
            let result = play(&size, &snapshots, &arena);
            result.err().map(|error| format!("arene {index} : {error}"))
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} arenes sur {}\n{}",
        failures.len(),
        arenas.len(),
        failures.join("\n")
    );
}

fn ring(radius: i32) -> impl Iterator<Item = (i32, i32, i32)> {
    (-radius..=radius).flat_map(move |dx| {
        let rest = radius - dx.abs();
        [rest, -rest]
            .into_iter()
            .take(if rest == 0 { 1 } else { 2 })
            .map(move |dz| (12 + dx, 64, 12 + dz))
    })
}

#[test]
fn water_on_a_flat_floor_grows_one_ring_every_five_ticks() {
    let mut scene = Scene::new();
    scene.place(SOURCE, source(WATER));
    let mut expected: BTreeMap<i64, BTreeMap<_, _>> = (1..=7u8)
        .map(|n| {
            let cells = ring(i32::from(n)).map(|cell| (cell, flowing(WATER, n)));
            (i64::from(n) * 5, cells.collect())
        })
        .collect();
    expected.insert(1, BTreeMap::from([((12, 64, 12), source(WATER))]));
    assert_eq!(scene.history(60), expected);
    assert_eq!(scene.planned(), 0);
}

#[test]
fn water_runs_straight_to_a_hole() {
    let mut scene = Scene::new();
    for depth in 61..=63 {
        scene.build(at(15, depth, 12), AIR_STATE);
    }
    scene.place(SOURCE, source(WATER));
    let history = scene.history(25);
    let expected = [
        (1, (12, 64, 12), source(WATER)),
        (5, (13, 64, 12), flowing(WATER, 1)),
        (10, (14, 64, 12), flowing(WATER, 2)),
        (15, (15, 64, 12), flowing(WATER, 3)),
        (20, (15, 63, 12), flowing(WATER, 8)),
        (25, (15, 62, 12), flowing(WATER, 8)),
    ];
    assert_eq!(
        history,
        BTreeMap::from(expected.map(|(tick, cell, state)| (tick, BTreeMap::from([(cell, state)]))))
    );
}

#[test]
fn a_hole_pulls_water_from_five_blocks_but_not_from_six() {
    for (distance, sides) in [(5, 1), (6, 4)] {
        let mut scene = Scene::new();
        scene.build(at(12 + distance, 63, 12), AIR_STATE);
        scene.place(SOURCE, source(WATER));
        let first = scene.history(5).remove(&5).unwrap();
        assert_eq!(first.len(), sides, "trou a {distance} blocs");
        assert_eq!(first[&(13, 64, 12)], flowing(WATER, 1));
    }
}

#[test]
fn two_sources_make_a_third() {
    let mut scene = Scene::new();
    scene.place(at(11, 64, 12), source(WATER));
    scene.place(at(13, 64, 12), source(WATER));
    let history = scene.history(10);
    let mut first: BTreeMap<_, _> = [(10, 12), (11, 11), (11, 13), (13, 11), (13, 13), (14, 12)]
        .map(|(x, z)| ((x, 64, z), flowing(WATER, 1)))
        .into();
    first.insert((12, 64, 12), source(WATER));
    assert_eq!(history[&5], first);
    assert_eq!(history[&10][&(12, 64, 11)], flowing(WATER, 1));
    assert_eq!(history[&10][&(12, 64, 13)], flowing(WATER, 1));
}

#[test]
fn a_drained_puddle_dries_in_alternating_rings() {
    let mut scene = Scene::new();
    scene.place(SOURCE, source(WATER));
    scene.history(60);
    let start = scene.now;
    scene.place(SOURCE, AIR_STATE);
    let history = scene.history(60);
    let center = |tick: i64| history[&(start + tick)].get(&(12, 64, 12)).copied();
    let beside = |tick: i64| history[&(start + tick)].get(&(13, 64, 12)).copied();
    assert_eq!(center(5), Some(flowing(WATER, 2)));
    assert_eq!(beside(5), Some(flowing(WATER, 3)));
    assert_eq!(center(10), Some(flowing(WATER, 4)));
    assert_eq!(beside(15), Some(flowing(WATER, 5)));
    assert_eq!(center(20), Some(flowing(WATER, 6)));
    assert_eq!(center(30), Some(AIR_STATE));
    assert_eq!(history.keys().max(), Some(&(start + 35)));
    for x in 0..24 {
        for z in 0..24 {
            assert_eq!(scene.state(at(x, 64, z)), AIR_STATE, "{x} {z}");
        }
    }
    assert_eq!(scene.planned(), 0);
}

fn waiting(scene: &Scene, now: i64) -> Vec<Tick> {
    let mut ticks = scene.world.ticks();
    ticks.fluids.collect(now, 1000, &HERE)
}

#[test]
fn a_change_reaches_its_neighbors_west_east_down_up_north_south() {
    let mut scene = Scene::new();
    let around = [
        (11, 80, 12),
        (13, 80, 12),
        (12, 79, 12),
        (12, 81, 12),
        (12, 80, 11),
        (12, 80, 13),
    ];
    for (x, y, z) in around {
        scene.build(at(x, y, z), source(WATER));
    }
    scene.place(at(12, 80, 12), state("stone"));
    scene.step();
    let order = waiting(&scene, scene.now + 5);
    assert_eq!(
        order.iter().map(|tick| tick.pos).collect::<Vec<_>>(),
        around.map(|(x, y, z)| at(x, y, z))
    );
}

#[test]
fn a_block_edited_twice_reacts_in_the_order_of_the_edits() {
    let mut scene = Scene::new();
    scene.place(SOURCE, source(WATER));
    scene.place(SOURCE, state("stone"));
    let changes = scene.changes();
    assert_eq!(changes, BTreeMap::from([((12, 64, 12), state("stone"))]));
    assert!(scene.history(20).is_empty());
    assert_eq!(scene.planned(), 0);
}

#[test]
fn edges_of_the_world_and_missing_chunks_stop_every_reaction() {
    let mut scene = Scene::new();
    let loaded = scene.world.loaded_len();
    for (x, y) in [(47, -60), (46, 319), (45, -64), (44, 320), (43, -65)] {
        for z in [-32, 0, 47] {
            for kind in [WATER, LAVA] {
                scene.place(BlockPos { x, y, z }, source(kind));
            }
        }
    }
    let everywhere: Vec<(i32, i32)> = (-3..=3)
        .flat_map(|x| (-3..=3).map(move |z| (x, z)))
        .collect();
    for now in 1..=200 {
        let Scene {
            simulation,
            world,
            conditions,
            ..
        } = &mut scene;
        simulation.advance(world, now, &everywhere, conditions);
    }
    assert_eq!(scene.world.loaded_len(), loaded);
    assert_eq!(scene.world.state_at(44, 320, 0), AIR_STATE);
    let far = BlockPos {
        x: 5000,
        y: -60,
        z: 5000,
    };
    let Simulation {
        rng,
        loot,
        sections,
        ..
    } = &mut scene.simulation;
    let mut level = Level::new(&scene.world, &scene.conditions, sections, rng, loot);
    assert!(!level.set_block(far, source(WATER), 3));
    assert_eq!(level.state(far), AIR_STATE);
    level.schedule_block(far, 1, 1, 0);
    level.schedule_fluid(far, FluidState::source(WATER), 1);
    assert_eq!(scene.world.loaded_len(), loaded);
    assert!(scene.world.loaded_chunk(312, 312).is_none());
}

#[test]
fn planned_ticks_run_one_chunk_past_the_simulation_distance() {
    let world = World::flat().unwrap();
    for x in -1..=8 {
        for z in -1..=1 {
            world.chunk(x, z);
        }
    }
    let mut scene = Scene::on(world);
    scene.simulation.distance = 5;
    let inside = |chunk| at(chunk * 16 + 8, 80, 8);
    for chunk in [5, 6, 7] {
        scene.place(inside(chunk), source(WATER));
    }
    scene.history(10);
    let flowed = [5, 6, 7].map(|chunk| scene.state(inside(chunk).offset(0, -1, 0)) != AIR_STATE);
    assert_eq!(flowed, [true, true, false]);
}

#[test]
fn random_ticks_stop_at_the_simulation_distance() {
    let chunks = simulated_chunks(&[(0, 0), (20, -3)], 5);
    assert_eq!(chunks.len(), 2 * 11 * 11);
    for chunk in [(5, 5), (-5, 0), (15, -8)] {
        assert!(chunks.contains(&chunk));
    }
    for chunk in [(6, 0), (0, -6), (14, -3)] {
        assert!(!chunks.contains(&chunk));
    }
    assert_eq!(simulated_chunks(&[(4, 4)], 0), BTreeSet::from([(4, 4)]));
    assert!(simulated_chunks(&[(4, 4)], -2).is_empty());
}

struct Saved(BTreeMap<(i32, i32), Vec<u8>>);

impl ChunkLoader for Saved {
    fn load(&self, x: i32, z: i32) -> Option<ChunkColumn> {
        self.0
            .get(&(x, z))
            .map(|bytes| decode_chunk(bytes).unwrap())
    }
}

#[test]
fn a_saved_flow_resumes_where_it_stopped() {
    let mut witness = Scene::new();
    witness.place(SOURCE, source(WATER));
    witness.history(12);
    let mut stopped = Scene::new();
    stopped.place(SOURCE, source(WATER));
    stopped.history(12);
    let files = stopped
        .world
        .take_dirty()
        .into_iter()
        .map(|(x, z, column)| ((x, z), encode_chunk(&column)))
        .collect();
    let generator = Box::new(FlatGenerator::new().unwrap());
    let mut resumed = Scene::on(World::with_loader(generator, Box::new(Saved(files))));
    assert_eq!(resumed.planned(), witness.planned());
    resumed.now = 500;
    let shift = |history: BTreeMap<i64, _>, start: i64| {
        let moved = history
            .into_iter()
            .map(|(tick, cells)| (tick - start, cells));
        moved.collect::<BTreeMap<_, _>>()
    };
    let expected = shift(witness.history(40), 12);
    assert_eq!(*expected.keys().next().unwrap(), 3);
    assert_eq!(shift(resumed.history(40), 501), expected);
}

fn authors(changes: SectionChanges) -> Vec<Option<i32>> {
    changes
        .into_values()
        .flat_map(BTreeMap::into_values)
        .collect()
}

#[test]
fn an_author_hears_of_a_block_only_when_something_else_changed_it() {
    let mut scene = Scene::new();
    scene.place(SOURCE, state("stone"));
    scene.place(SOURCE, state("dirt"));
    assert_eq!(authors(scene.step().changes), [Some(AUTHOR)]);
    scene.place(SOURCE, state("stone"));
    scene.world.place_state(SOURCE, state("dirt"), AUTHOR + 1);
    assert_eq!(authors(scene.step().changes), [None]);
    scene.place(SOURCE, state("stone"));
    assert_eq!(authors(scene.step().changes), [None]);
    scene.history(40);
    scene.place(SOURCE, state("dirt"));
    assert_eq!(authors(scene.step().changes), [Some(AUTHOR)]);

    scene.build(at(12, 64, 13), source(WATER));
    scene.place(SOURCE, source(LAVA));
    assert_eq!(authors(scene.step().changes), [None]);
    assert_eq!(scene.state(SOURCE), state("obsidian"));
}

#[test]
fn still_water_and_lava_sleep_until_something_touches_them() {
    let mut scene = Scene::new();
    for x in 0..8 {
        for z in 0..8 {
            scene.build(at(x, 63, z), state("stone"));
            scene.build(at(x, 64, z), source(if x < 4 { WATER } else { LAVA }));
        }
    }
    assert!(scene.history(100).is_empty());
    assert_eq!(scene.planned(), 0);
    scene.place(at(7, 64, 7), AIR_STATE);
    assert!(!scene.history(100).is_empty());
}
