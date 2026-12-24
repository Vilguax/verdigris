use std::collections::BTreeSet;

use verdigris_protocol::collision::{Aabb, FluidKind};
use verdigris_protocol::{AIR_STATE, BlockPos, ItemStack, block_item_of_state};

use super::explosion::{Charge, Shock, Target, Who};
use super::explosion_tests::{blast, slab};
use super::level::Effect;
use super::tests::{Scene, at, source, state};
use super::tnt;
use crate::rules::{Rule, RuleSet};

fn ruled(rule: Rule, value: i32) -> Scene {
    let mut scene = Scene::new();
    govern(&mut scene, rule, value);
    scene
}

fn govern(scene: &mut Scene, rule: Rule, value: i32) {
    scene.simulation.random_tick_speed = 0;
    scene.conditions.rules = RuleSet::default().with(rule, value);
}

fn drops(effects: &[Effect]) -> Vec<ItemStack> {
    let stack = |effect: &Effect| match effect {
        Effect::Drop { stack, .. } => Some(stack.clone()),
        _ => None,
    };
    effects.iter().filter_map(stack).collect()
}

fn shocks(effects: &[Effect]) -> Vec<&Shock> {
    let shocks = effects.iter().filter_map(|effect| match effect {
        Effect::Shock(shock) => Some(shock),
        _ => None,
    });
    shocks.collect()
}

fn item(name: &str) -> ItemStack {
    ItemStack::new(block_item_of_state(i32::from(state(name))).unwrap(), 1)
}

#[test]
fn fire_is_lively_only_within_the_radius_of_a_player() {
    let hearth = at(8, 64, 8);
    for (radius, away, lively) in [
        (128, 127.0, true),
        (128, 128.0, false),
        (0, 0.0, false),
        (3, 2.0, true),
        (-1, 5_000.0, true),
    ] {
        let mut scene = ruled(Rule::FireSpreadRadiusAroundPlayer, radius);
        scene.conditions.players = vec![[8.0 + away, -60.0, 8.0]];
        assert_eq!(
            scene.conditions.fire_spreads_at(hearth),
            lively,
            "{radius} {away}"
        );
        scene.place(hearth, state("fire"));
        for _ in 0..600 {
            scene.step();
        }
        let out = scene.state(hearth) == AIR_STATE;
        assert_eq!(out, lively, "{radius} {away}");
    }
}

#[test]
fn a_third_source_is_born_only_where_the_rule_allows_it() {
    let between = at(12, 64, 12);
    for (kind, rule) in [
        (FluidKind::Water, Rule::WaterSourceConversion),
        (FluidKind::Lava, Rule::LavaSourceConversion),
    ] {
        for allowed in [false, true] {
            let mut scene = ruled(rule, i32::from(allowed));
            for x in [11, 13] {
                scene.place(at(x, 64, 12), source(kind));
            }
            for _ in 0..40 {
                scene.step();
            }
            assert_ne!(scene.state(between), AIR_STATE);
            assert_eq!(scene.state(between) == source(kind), allowed, "{kind:?}");
        }
    }
}

#[test]
fn a_block_that_gives_way_leaves_its_item_only_with_block_drops() {
    for allowed in [true, false] {
        let mut scene = ruled(Rule::BlockDrops, i32::from(allowed));
        let ground = at(5, 63, 5);
        scene.build(at(5, 64, 5), state("dandelion"));
        scene.place(ground, AIR_STATE);
        let effects: Vec<Effect> = (0..3).flat_map(|_| scene.step().effects).collect();
        assert_eq!(scene.state(at(5, 64, 5)), AIR_STATE);
        let expected = if allowed {
            vec![item("dandelion")]
        } else {
            Vec::new()
        };
        assert_eq!(drops(&effects), expected);
    }
}

#[test]
fn falling_sand_that_breaks_leaves_its_item_only_with_entity_drops() {
    for allowed in [true, false] {
        let mut scene = ruled(Rule::EntityDrops, i32::from(allowed));
        scene.build(at(5, 64, 5), state("torch"));
        scene.place(at(5, 67, 5), state("sand"));
        let effects: Vec<Effect> = (0..40).flat_map(|_| scene.step().effects).collect();
        assert!(scene.simulation.bodies.list.is_empty());
        let expected = if allowed {
            vec![item("sand")]
        } else {
            Vec::new()
        };
        assert_eq!(drops(&effects), expected);
    }
}

#[test]
fn tnt_neither_lights_nor_chains_nor_blows_without_its_rule() {
    let spot = BlockPos { x: 8, y: 64, z: 8 };
    let beside = BlockPos { x: 9, ..spot };
    for allowed in [true, false] {
        let mut scene = slab(1);
        govern(&mut scene, Rule::TntExplodes, i32::from(allowed));
        scene.build(spot, state("tnt"));
        let effects = scene.act(|level| tnt::prime(level, spot, None));
        let lit = scene.simulation.bodies.list.len();
        assert_eq!((lit, effects.len()), if allowed { (1, 1) } else { (0, 0) });

        let mut scene = slab(1);
        govern(&mut scene, Rule::TntExplodes, i32::from(allowed));
        scene.build(beside, state("tnt"));
        scene.act(|level| {
            blast(4.0, Charge::Creature).go_off(level, &[]);
        });
        let chained = scene.simulation.bodies.list.len();
        assert_eq!(chained, usize::from(allowed));

        let mut scene = slab(1);
        scene.simulation.random_tick_speed = 0;
        scene.act(|level| tnt::prime(level, spot, None));
        govern(&mut scene, Rule::TntExplodes, i32::from(allowed));
        let effects: Vec<Effect> = (0..80).flat_map(|_| scene.step().effects).collect();
        assert!(scene.simulation.bodies.list.is_empty());
        assert_eq!(shocks(&effects).len(), usize::from(allowed));
    }
}

#[test]
fn a_blast_wears_its_loot_according_to_who_blew() {
    for (charge, rule) in [
        (Charge::Tnt, Rule::TntExplosionDropDecay),
        (Charge::Creature, Rule::MobExplosionDropDecay),
    ] {
        let left = [false, true].map(|worn| {
            let mut scene = slab(1);
            govern(&mut scene, rule, i32::from(worn));
            let effects = scene.act(|level| {
                blast(4.0, charge).go_off(level, &[]);
            });
            let counts = drops(&effects).into_iter().map(|stack| match stack {
                ItemStack::Item { count, .. } => count,
                ItemStack::Empty => 0,
            });
            counts.sum::<i32>()
        });
        assert_eq!(left, [9, 3], "{charge:?}");
    }
}

#[test]
fn a_creature_blast_spares_blocks_and_items_without_mob_griefing() {
    let crater = BlockPos { x: 8, y: 63, z: 8 };
    let feet = [10.5, 64.0, 8.5];
    let lying = Target {
        who: Who::Item(1),
        feet,
        aim: feet,
        bounds: Aabb {
            min: [10.375, 64.0, 8.375],
            max: [10.625, 64.25, 8.625],
        },
    };
    let mut seen = BTreeSet::new();
    for charge in [Charge::Tnt, Charge::Creature] {
        for allowed in [true, false] {
            let mut scene = slab(1);
            govern(&mut scene, Rule::MobGriefing, i32::from(allowed));
            scene.conditions.targets = vec![lying];
            let effects = scene.act(|level| {
                blast(4.0, charge).go_off(level, &[]);
            });
            let hits = shocks(&effects)[0].hits.len();
            let spared = charge == Charge::Creature && !allowed;
            assert_eq!(scene.state(crater) == state("stone"), spared);
            assert_eq!(hits, usize::from(!spared));
            seen.insert(spared);
        }
    }
    assert_eq!(seen.len(), 2);
}
