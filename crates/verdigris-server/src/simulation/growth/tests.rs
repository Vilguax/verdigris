use std::collections::BTreeMap;

use verdigris_protocol::{AIR_STATE, BlockPos, ItemStack, WORLD_MAX_Y, World, item_name_of_id};
use verdigris_worldgen::xoroshiro::Xoroshiro;

use super::kinds::{aged, named, with};
use super::vectors::read_state;
use super::{placed_by_hand, random_tick};
use crate::loot::{block_drops, block_loot};
use crate::mining_gear::Tool;
use crate::simulation::conditions::Conditions;
use crate::simulation::level::{Effect, Level};
use crate::simulation::light::Reading;
use crate::simulation::sky::Sky;
use crate::simulation::{Outcome, Simulation, probe};
use crate::tending::Chore;

const FIELD: BlockPos = BlockPos { x: 8, y: -61, z: 8 };
const AUTHOR: i32 = 7;

struct Garden {
    world: World,
    simulation: Simulation,
    now: i64,
}

impl Garden {
    fn new() -> Garden {
        let world = World::flat().unwrap();
        for x in -2..=2 {
            for z in -2..=2 {
                world.chunk(x, z);
            }
        }
        let mut simulation = Simulation::seeded(3);
        simulation.random_tick_speed = 0;
        Garden {
            world,
            simulation,
            now: 0,
        }
    }

    fn build(&self, pos: BlockPos, state: u16) {
        self.world.set_state(pos.x, pos.y, pos.z, state);
    }

    fn place(&self, pos: BlockPos, state: u16) {
        self.world.place_state(pos, state, AUTHOR);
    }

    fn state(&self, pos: BlockPos) -> u16 {
        self.world.state_at(pos.x, pos.y, pos.z)
    }

    fn tick(&mut self, pos: BlockPos, times: usize) {
        let Simulation {
            rng,
            loot,
            sections,
            sky,
            ..
        } = &mut self.simulation;
        let conditions = Conditions::default();
        let mut level = Level::new(&self.world, &conditions, sections, rng, loot);
        level.sky = *sky;
        for _ in 0..times {
            let state = level.state(pos);
            random_tick(&mut level, pos, state);
        }
    }

    fn step(&mut self) -> Outcome {
        self.now += 1;
        self.simulation
            .advance(&self.world, self.now, &[(0, 0)], &Conditions::default())
    }
}

fn above(pos: BlockPos, dy: i32) -> BlockPos {
    pos.offset(0, dy, 0)
}

fn drops(outcome: &Outcome) -> Vec<String> {
    let dropped = outcome.effects.iter().filter_map(|effect| match effect {
        Effect::Drop {
            stack: ItemStack::Item { item, count, .. },
            ..
        } => Some(format!("{count} {}", item_name_of_id(*item).unwrap())),
        _ => None,
    });
    dropped.collect()
}

#[test]
fn a_heavy_landing_ruins_the_field_and_its_crop() {
    let mut garden = Garden::new();
    garden.build(FIELD, read_state("farmland[moisture=7]"));
    garden.build(above(FIELD, 1), named("wheat"));
    for (fall, left) in [(0.5, "farmland[moisture=7]"), (1.5, "dirt")] {
        garden.simulation.chores = vec![Chore::Trample { pos: FIELD, fall }];
        let outcome = garden.step();
        assert_eq!(garden.state(FIELD), read_state(left), "{fall}");
        let lost = drops(&outcome);
        if left == "dirt" {
            assert_eq!(garden.state(above(FIELD, 1)), AIR_STATE);
            assert_eq!(lost, ["1 minecraft:wheat_seeds"]);
        } else {
            assert!(lost.is_empty());
        }
    }
    garden.simulation.chores = vec![Chore::Trample {
        pos: FIELD,
        fall: 9.0,
    }];
    assert!(garden.step().changes.is_empty());
}

#[test]
fn a_crop_in_the_dark_falls_when_a_neighbor_changes() {
    let mut garden = Garden::new();
    let crop = above(FIELD, 1);
    garden.build(FIELD, named("farmland"));
    garden.build(crop, named("wheat"));
    for x in -9..=9 {
        for z in -9..=9 {
            garden.build(above(FIELD, 4).offset(x, 0, z), named("stone"));
        }
    }
    garden.step();
    assert_eq!(garden.state(crop), named("wheat"));
    garden.place(crop.offset(1, 0, 0), named("torch"));
    garden.step();
    assert_eq!(garden.state(crop), named("wheat"));
    garden.place(crop.offset(1, 0, 0), AIR_STATE);
    let outcome = garden.step();
    assert_eq!(garden.state(crop), AIR_STATE);
    assert_eq!(drops(&outcome), ["1 minecraft:wheat_seeds"]);
}

#[test]
fn light_bends_around_a_roof_and_dims_at_night() {
    let garden = Garden::new();
    let under = above(FIELD, 1);
    garden.build(above(FIELD, 3), named("stone"));
    garden.build(above(FIELD, 2).offset(1, 0, 0), named("water"));
    probe(&garden.world, |level| {
        assert_eq!(level.light(under, Reading::Raw, 1), 14);
        assert_eq!(level.light(FIELD, Reading::Raw, 1), 0);
        assert_eq!(level.light(under.offset(1, 0, 0), Reading::Raw, 1), 14);
        assert!(level.lit(under, Reading::Raw, 14) && !level.lit(under, Reading::Raw, 15));
        level.sky.darkness = 11;
        assert_eq!(level.light(under, Reading::Local, 1), 3);
        assert_eq!(level.light(under, Reading::Raw, 1), 14);
        assert_eq!(level.light(under, Reading::Block, 1), 0);
        let sky = above(FIELD, 0).offset(0, WORLD_MAX_Y - FIELD.y + 5, 0);
        assert_eq!(level.light(sky, Reading::Raw, 1), 15);
    });
    garden.build(under.offset(0, 0, 2), named("torch"));
    probe(&garden.world, |level| {
        assert_eq!(level.light(under, Reading::Block, 1), 12);
        level.sky.darkness = 11;
        assert_eq!(level.light(under, Reading::Local, 1), 12);
    });
}

#[test]
fn slabs_hold_light_back_on_their_flat_side() {
    let garden = Garden::new();
    let pit = above(FIELD, -1);
    garden.build(FIELD, read_state("stone_slab[type=top]"));
    garden.build(pit, AIR_STATE);
    let light = |garden: &Garden| probe(&garden.world, |level| level.light(pit, Reading::Raw, 1));
    assert_eq!(light(&garden), 0);
    garden.build(FIELD, named("oak_leaves"));
    assert_eq!(light(&garden), 13);
    garden.build(FIELD, named("glass"));
    assert_eq!(light(&garden), 15);
}

#[test]
fn leaves_fall_only_when_wild_and_far_from_a_trunk() {
    let mut garden = Garden::new();
    let leaf = above(FIELD, 3);
    for (state, left) in [
        ("oak_leaves[distance=7]", None),
        (
            "oak_leaves[distance=6]",
            Some(read_state("oak_leaves[distance=6]")),
        ),
        (
            "oak_leaves[distance=7,persistent=true]",
            Some(read_state("oak_leaves[distance=7,persistent=true]")),
        ),
    ] {
        garden.build(leaf, read_state(state));
        garden.tick(leaf, 1);
        assert_eq!(garden.state(leaf), left.unwrap_or(AIR_STATE), "{state}");
    }
    garden.build(leaf, AIR_STATE);
    garden.build(above(leaf, 1), named("oak_log"));
    let placed = probe(&garden.world, |level| {
        placed_by_hand(level, leaf, named("oak_leaves"))
    });
    assert_eq!(placed, read_state("oak_leaves[distance=1,persistent=true]"));
}

#[test]
fn turf_spreads_by_day_and_dies_in_the_dark() {
    let mut garden = Garden::new();
    let (grass, dirt) = (named("grass_block"), named("dirt"));
    for x in -1..=1 {
        for z in -1..=1 {
            garden.build(FIELD.offset(x, 0, z), dirt);
        }
    }
    garden.build(FIELD, grass);
    let bare = FIELD.offset(1, 0, 1);
    let shaded = FIELD.offset(-1, 0, 0);
    garden.build(above(shaded, 1), named("stone"));
    garden.build(above(bare, 1), named("snow"));
    garden.simulation.sky.darkness = 7;
    garden.tick(FIELD, 200);
    assert_eq!(garden.state(FIELD.offset(1, 0, 0)), dirt);
    garden.simulation.sky.darkness = 6;
    garden.tick(FIELD, 200);
    for x in -1..=1 {
        for z in -1..=1 {
            let wanted = match (x, z) {
                (1, 1) => with(grass, "snowy", "true"),
                (-1, 0) => dirt,
                _ => grass,
            };
            assert_eq!(garden.state(FIELD.offset(x, 0, z)), wanted, "{x} {z}");
        }
    }
    garden.build(above(FIELD, 1), named("stone"));
    garden.tick(FIELD, 1);
    assert_eq!(garden.state(FIELD), dirt);
}

#[test]
fn rain_wets_only_open_fields() {
    let garden = Garden::new();
    let over = above(FIELD, 1);
    let rains = |level: &mut Level<'_>| {
        level.sky = Sky {
            rain: true,
            ..Sky::default()
        };
        level.rains_on(over)
    };
    garden.build(over, named("wheat"));
    assert!(probe(&garden.world, rains));
    garden.build(above(FIELD, 9), named("glass"));
    assert!(!probe(&garden.world, rains));
}

#[test]
fn harvests_follow_the_official_tables() {
    let loot = block_loot().unwrap();
    let mut rng = Xoroshiro::from_seed(5);
    let mut harvest = |state: u16| {
        let mut counts: BTreeMap<&str, i32> = BTreeMap::new();
        for _ in 0..4_000 {
            for stack in block_drops(
                loot,
                i32::from(state),
                &Tool::default(),
                &|_| 0,
                None,
                &mut rng,
            ) {
                if let ItemStack::Item { item, count, .. } = stack {
                    let name = item_name_of_id(item).unwrap();
                    *counts
                        .entry(name.trim_start_matches("minecraft:"))
                        .or_default() += count;
                }
            }
        }
        counts
    };
    let crop = |name, age| aged(named(name), age);
    assert_eq!(harvest(crop("wheat", 6)), [("wheat_seeds", 4_000)].into());
    let wheat = harvest(crop("wheat", 7));
    assert_eq!(wheat["wheat"], 4_000);
    assert!(
        (10_600..11_100).contains(&wheat["wheat_seeds"]),
        "{wheat:?}"
    );
    let potatoes = harvest(crop("potatoes", 7));
    assert!(
        (14_600..15_100).contains(&potatoes["potato"]),
        "{potatoes:?}"
    );
    assert!(
        (50..120).contains(&potatoes["poisonous_potato"]),
        "{potatoes:?}"
    );
    assert_eq!(harvest(crop("carrots", 3)), [("carrot", 4_000)].into());
    assert_eq!(
        harvest(named("torchflower_crop")),
        [("torchflower_seeds", 4_000)].into()
    );
    let pitcher = crop("pitcher_crop", 4);
    assert_eq!(harvest(pitcher), [("pitcher_plant", 4_000)].into());
    assert!(harvest(with(pitcher, "half", "upper")).is_empty());
}
