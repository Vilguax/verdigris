use serde_json::Value;
use verdigris_protocol::collision::Aabb;
use verdigris_protocol::{
    AIR_STATE, BlockPos, ItemStack, block_id_of_name, block_item_of_state, state_with,
};
use verdigris_worldgen::lcg::Lcg;

use super::Simulation;
use super::explosion::{Blast, Charge, Shock, Target, Who, exposure};
use super::level::Effect;
use super::tests::{Scene, state};
use super::tnt::{self, Primer};
use crate::creatures::stage::point;
use crate::presence::scene::scene;
use crate::ray::tests::{RAYS, terrain};
use crate::rules::{Rule, RuleSet};
use crate::sequences::sequence;
use crate::surroundings::{Posture, Stance};
use crate::vitals::Attacker;

const CENTER: [f64; 3] = [8.5, 64.06125, 8.5];

fn block(x: i32, y: i32, z: i32) -> BlockPos {
    BlockPos { x, y, z }
}

pub(super) fn blast(power: f32, charge: Charge) -> Blast {
    Blast {
        center: CENTER,
        power,
        fire: false,
        charge,
        by: None,
        cause: None,
        beheads: false,
    }
}

pub(super) fn slab(seed: i64) -> Scene {
    let mut scene = Scene::new();
    let stone = state("stone");
    for x in -6..=22 {
        for z in -6..=22 {
            for y in 55..=63 {
                scene.build(block(x, y, z), stone);
            }
        }
    }
    scene.simulation.random_tick_speed = 0;
    scene.simulation.rng = Lcg::from_seed(seed);
    scene.simulation.loot = sequence("minecraft:blocks/stone", 1);
    scene
}

fn shock(effects: &[Effect]) -> &Shock {
    let mut shocks = effects.iter().filter_map(|effect| match effect {
        Effect::Shock(shock) => Some(shock),
        _ => None,
    });
    let first = shocks.next().expect("une explosion");
    assert!(shocks.next().is_none(), "une seule explosion");
    first
}

fn drops(effects: &[Effect]) -> Vec<(ItemStack, [f64; 3])> {
    let drop = |effect: &Effect| match effect {
        Effect::Drop { stack, at } => Some((stack.clone(), *at)),
        _ => None,
    };
    effects.iter().filter_map(drop).collect()
}

fn cobblestone(count: i32) -> ItemStack {
    let item = block_item_of_state(i32::from(state("cobblestone"))).unwrap();
    ItemStack::new(item, count)
}

#[test]
fn the_reference_sequence_draws_the_official_numbers() {
    let mut stone = sequence("minecraft:blocks/stone", 1);
    let drawn: [f32; 3] = std::array::from_fn(|_| stone.next_float());
    assert_eq!(drawn, [0.7517286, 0.19731998, 0.33715928]);
    assert_eq!(stone.next_int_bounded(5), 3);
    assert_eq!(stone.next_long(), -5664133971646810956);
}

#[test]
fn a_crater_matches_the_official_server_draw_for_draw() {
    let whole = [7.557868704683974, 63.500935278645336, 7.675706545441895];
    let worn = [9.557868704683974, 63.500935278645336, 8.675706545441896];
    for (charge, count, at) in [(Charge::Tnt, 9, whole), (Charge::Creature, 3, worn)] {
        let mut scene = slab(1);
        let effects = scene.act(|level| {
            blast(4.0, charge).go_off(level, &[]);
        });
        assert_eq!(shock(&effects).cells, 596);
        assert_eq!(drops(&effects), [(cobblestone(count), at)]);
        for x in 5..=11 {
            for z in 5..=11 {
                let gone = (7..=9).contains(&x) && (7..=9).contains(&z);
                assert_eq!(scene.state(block(x, 63, z)) == AIR_STATE, gone, "{x} {z}");
                assert_eq!(scene.state(block(x, 62, z)), state("stone"));
            }
        }
    }
}

#[test]
fn a_burning_blast_lights_the_official_number_of_cells() {
    let mut scene = slab(2);
    let fiery = Blast {
        fire: true,
        ..blast(4.0, Charge::Tnt)
    };
    let effects = scene.act(|level| {
        fiery.go_off(level, &[]);
    });
    assert_eq!(shock(&effects).cells, 590);
    let mut changed = 0;
    for x in -4..=20 {
        for z in -4..=20 {
            for y in 60..=72 {
                let before = if y <= 63 { state("stone") } else { AIR_STATE };
                changed += i32::from(scene.state(block(x, y, z)) != before);
            }
        }
    }
    assert_eq!(changed, 55);
}

fn player(uuid: u128, feet: [f64; 3]) -> Target {
    let stance = Stance {
        feet,
        posture: Posture::Standing,
    };
    Target {
        who: Who::Player(uuid),
        feet,
        aim: stance.eye(),
        bounds: stance.bounds(),
    }
}

#[test]
fn shelter_from_a_blast_is_the_official_share_even_along_block_edges() {
    let data: Value = serde_json::from_str(RAYS).unwrap();
    let state = terrain(&data);
    let shares = data["shares"].as_array().unwrap();
    for case in shares {
        let [center, min, max] = [0, 1, 2].map(|rank| point(&case[rank]));
        let share: f32 = case[3].as_str().unwrap().parse().unwrap();
        assert_eq!(
            exposure(&state, center, &Aabb { min, max }),
            share,
            "{case}"
        );
    }
    assert_eq!(shares.len(), 150);
}

#[test]
fn a_blast_hurts_by_distance_and_sight() {
    let mut scene = slab(1);
    for y in 64..=70 {
        for z in 4..=13 {
            scene.build(block(4, y, z), state("obsidian"));
        }
    }
    let hidden = [2.5, 64.0, 8.5];
    let open = [14.5, 64.0, 8.5];
    let far = [17.5, 64.0, 8.5];
    scene.conditions.targets = vec![player(1, hidden), player(2, open), player(3, far)];
    scene.conditions.rules = RuleSet::default().with(Rule::MobGriefing, 0);
    let effects = scene.act(|level| {
        blast(4.0, Charge::Creature).go_off(level, &[]);
    });
    let hits = &shock(&effects).hits;
    assert_eq!(hits.len(), 2, "le troisieme est hors de portee");
    assert_eq!((hits[0].who, hits[0].amount), (Who::Player(1), 1.0));
    assert_eq!(hits[0].push, [0.0; 3]);
    let away = (6.0f64 * 6.0 + 0.06125 * 0.06125).sqrt() / 8.0;
    let force = 1.0 - away;
    let amount = ((force * force + force) / 2.0 * 7.0 * 8.0 + 1.0) as f32;
    assert_eq!((hits[1].who, hits[1].amount), (Who::Player(2), amount));
    let push = hits[1].push.iter().map(|part| part * part).sum::<f64>();
    assert!((push.sqrt() - force).abs() < 1e-12);
    assert!(hits[1].push[0] > 0.0 && hits[1].push[1] > 0.0);
    assert_eq!(scene.state(block(8, 63, 8)), state("stone"));
    assert!(drops(&effects).is_empty());
}

#[test]
fn lit_tnt_hops_and_blows_on_the_official_tick() {
    let mut scene = Scene::new();
    scene.simulation.random_tick_speed = 0;
    scene.simulation.rng = Lcg::from_seed(1);
    for x in 3..=8 {
        for z in 3..=8 {
            scene.build(block(x, 62, z), state("obsidian"));
        }
    }
    scene.build(block(5, 64, 5), state("obsidian"));
    let effects = scene.act(|level| tnt::prime(level, block(5, 63, 5), None));
    assert!(matches!(&effects[..], [Effect::Sound(_)]));
    let resting = [5.580845049800483, 63.0, 5.509760196678856];
    for tick in 1..=80 {
        let effects = scene.step().effects;
        let expected = match tick {
            1 => Some([5.519855823560843, 63.019999980926514, 5.502397138027038]),
            2 => Some([5.53931453102919, 63.0, 5.504746333339257]),
            12..80 => Some(resting),
            _ => None,
        };
        if let Some(expected) = expected {
            let pos = scene.simulation.bodies.list[0].body.pos;
            for axis in 0..3 {
                assert!((pos[axis] - expected[axis]).abs() < 1e-14, "{tick} {pos:?}");
            }
        }
        if tick == 80 {
            let center = shock(&effects).center;
            assert!((center[1] - 63.06125).abs() < 1e-7);
            assert!(scene.simulation.bodies.list.is_empty());
        } else {
            assert_eq!(effects, []);
        }
    }
}

#[test]
fn a_player_is_paid_for_what_his_tnt_kills() {
    for (author, paid) in [(1, true), (99, false)] {
        let (registry, world, _channels) = scene(1);
        let spawn = |x| registry.spawn_creature("minecraft:cow", [x, -60.0, 8.5]);
        let [near, far] = [10.5, 15.0].map(|x| spawn(x).unwrap());
        registry.primers.lock().unwrap().push(Primer {
            at: block(8, -60, 8),
            by: Attacker {
                entity_id: author,
                is_player: true,
            },
        });
        let mut simulation = Simulation::seeded(1);
        let mut ticks = 0;
        while registry.creatures.target(near).unwrap().alive {
            registry.tick_time();
            simulation.tick(&registry, &world);
            ticks += 1;
            assert!(ticks <= 80);
        }
        assert_eq!(ticks, 80);
        assert!(registry.creatures.target(far).unwrap().alive);
        assert_eq!(registry.orbs.points() > 0, paid);
    }
}

#[test]
fn a_creature_blast_spares_its_source_and_waits_one_tick() {
    let (registry, world, _channels) = scene(0);
    let spawn = |x| registry.spawn_creature("minecraft:cow", [x, -60.0, 8.5]);
    let [first, second] = [8.5, 9.5].map(|x| spawn(x).unwrap());
    let at = registry.creatures.target(first).unwrap().feet;
    let mut scene = Scene::new();
    scene.conditions.targets = registry.creatures.exposed();
    assert_eq!(scene.conditions.targets.len(), 2);
    let effects = scene.act(|level| {
        Blast::of_creature(first, at, 3.0, false).go_off(level, &[]);
    });
    let hits = &shock(&effects).hits;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].who, Who::Creature(second));
    assert!(registry.detonate(first, false));
    assert!(registry.creatures.target(second).unwrap().alive);
    Simulation::seeded(1).tick(&registry, &world);
    assert!(!registry.creatures.target(second).unwrap().alive);
    assert!(registry.blasts.lock().unwrap().is_empty());
}

#[test]
fn neighboring_tnt_chains_with_a_short_fuse_and_never_drops() {
    let mut scene = slab(3);
    let near = [block(9, 64, 8), block(8, 64, 9), block(7, 64, 8)];
    for pos in near {
        scene.build(pos, state("tnt"));
    }
    let effects = scene.act(|level| {
        blast(4.0, Charge::Tnt).go_off(level, &[]);
    });
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Sound(_)))
    );
    for pos in near {
        assert_eq!(scene.state(pos), AIR_STATE);
    }
    let tnt = block_item_of_state(i32::from(state("tnt"))).unwrap();
    let named = |stack: &ItemStack| matches!(stack, ItemStack::Item { item, .. } if *item == tnt);
    assert!(!drops(&effects).iter().any(|(stack, _)| named(stack)));
    assert_eq!(scene.simulation.bodies.list.len(), 3);
    let mut blown = Vec::new();
    while !scene.simulation.bodies.list.is_empty() {
        let effects = scene.step().effects;
        let shocks = effects.iter().filter(|e| matches!(e, Effect::Shock(_)));
        blown.extend(shocks.map(|_| scene.now));
        assert!(scene.now < 40);
    }
    assert_eq!(blown.len(), 3);
    assert!(
        blown.iter().all(|tick| (10..=29).contains(tick)),
        "{blown:?}"
    );
}

#[test]
fn a_full_chest_spills_what_it_holds() {
    let mut scene = slab(1);
    let chest = block(10, 64, 8);
    scene.build(chest, state("chest"));
    let filled = [cobblestone(40), cobblestone(1)];
    for (slot, stack) in filled.iter().enumerate() {
        let stack = stack.clone();
        assert!(
            scene
                .world
                .set_block_entity_slot(10, 64, 8, slot * 9, stack)
        );
    }
    let effects = scene.act(|level| {
        blast(4.0, Charge::Tnt).go_off(level, &[]);
    });
    assert_eq!(scene.state(chest), AIR_STATE);
    let spilled: Vec<ItemStack> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Spill { from, stack } if *from == chest => Some(stack.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(spilled, filled);
    assert!(scene.world.open_container(chest).is_none());
}

#[test]
fn a_blown_up_shulker_box_keeps_what_it_holds() {
    let mut scene = slab(1);
    let place = block(10, 64, 8);
    let shulker = state("shulker_box");
    scene.build(place, shulker);
    assert!(
        scene
            .world
            .set_block_entity_slot(10, 64, 8, 9, cobblestone(40))
    );
    let held = scene.world.block_entity(place).unwrap().components();
    assert!(!held.is_empty());
    let effects = scene.act(|level| {
        blast(4.0, Charge::Creature).go_off(level, &[]);
    });
    assert_eq!(scene.state(place), AIR_STATE);
    let item = block_item_of_state(i32::from(shulker)).unwrap();
    let full = ItemStack::with_components(item, 1, held);
    let boxes = drops(&effects)
        .into_iter()
        .filter(|(stack, _)| *stack == full);
    assert_eq!(boxes.count(), 1);
    let spilled = |effect: &Effect| matches!(effect, Effect::Spill { .. });
    assert!(!effects.iter().any(spilled));
}

#[test]
fn a_door_loses_both_halves_and_drops_once() {
    let mut scene = slab(1);
    let door = block_id_of_name("minecraft:oak_door").unwrap();
    let half = |half| state_with(door, &[("half", half)]).unwrap() as u16;
    scene.build(block(10, 64, 8), half("lower"));
    scene.build(block(10, 65, 8), half("upper"));
    let effects = scene.act(|level| {
        blast(4.0, Charge::Tnt).go_off(level, &[]);
    });
    assert_eq!(scene.state(block(10, 64, 8)), AIR_STATE);
    assert_eq!(scene.state(block(10, 65, 8)), AIR_STATE);
    let item = block_item_of_state(i32::from(half("lower"))).unwrap();
    let doors = drops(&effects)
        .into_iter()
        .filter(|(stack, _)| *stack == ItemStack::new(item, 1));
    assert_eq!(doors.count(), 1);
}

#[test]
fn a_blast_against_the_floor_of_the_world_and_unloaded_chunks_is_harmless() {
    let mut scene = Scene::new();
    for center in [[5.5, -62.5, 5.5], [47.9, -60.0, 5.5], [5.5, 319.5, 5.5]] {
        let edge = Blast {
            center,
            ..blast(4.0, Charge::Tnt)
        };
        let effects = scene.act(|level| {
            edge.go_off(level, &[]);
        });
        assert!(shock(&effects).cells > 0);
    }
    scene.step();
}
