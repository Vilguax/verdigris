use std::collections::BTreeSet;

use serde_json::Value;
use verdigris_protocol::damage::PLAYER_EXPLOSION;
use verdigris_protocol::{AIR_STATE, ItemStack, World, item_id_of_name};
use verdigris_worldgen::lcg::Lcg;
use verdigris_worldgen::xoroshiro::Xoroshiro;

use super::super::coat::Attire;
use super::super::creature::Creature;
use super::super::random::Random;
use super::super::species::{Build, COW, Nature, Species, species_of_name};
use super::super::stage::{cells, numbers, point, read, state_of};
use crate::attributes::Attribute::{self, MaxHealth};
use crate::presence::scene::scene;
use crate::registry::PlayerRegistry;
use crate::simulation::explosion::Blast;
use crate::simulation::level::Effect;
use crate::simulation::{deliver, rehearse};

const BLASTS: &str = include_str!("../../../../../tests-data/creature-blasts.json");
const SCRAMBLE: i64 = 0x5_DEEC_E66D;
const CREEPER: i32 = -1;
const RAYS: usize = 1352;
const UNSUPPORTED: (usize, [i32; 3]) = (9, [-3, 65, 7]);

fn stranger(name: &str) -> &'static Species {
    let (name, [width, height], health) = match name {
        "cat" => ("minecraft:cat", [0.6, 0.7], 10.0),
        "ocelot" => ("minecraft:ocelot", [0.6, 0.7], 10.0),
        "iron_golem" => ("minecraft:iron_golem", [1.4, 2.7], 100.0),
        _ => panic!("espèce inconnue : {name}"),
    };
    let bases: &'static [(Attribute, f64)] = Box::leak(Box::new([(MaxHealth, health)]));
    let build = || Build {
        width,
        height,
        eye: height * 0.85,
    };
    Box::leak(Box::new(Species {
        name,
        adult: build(),
        young: build(),
        nature: Nature::Animal,
        undead: false,
        bases,
        volume: 1.0,
        voices: COW.voices,
        young_voice: None,
        flutters: false,
        habits: COW.habits,
        attire: Attire::Bare,
    }))
}

fn stage(world: &World, floor: &str, blocks: &Value) {
    let [stone, floor] = ["stone", floor].map(state_of);
    for x in -32..=47 {
        for z in -32..=47 {
            let near = x.max(z) <= 14 && x.min(z) >= -14;
            world.set_state(x, 63, z, if near { floor } else { stone } as u16);
        }
    }
    for (state, [x, y, z]) in cells(blocks) {
        world.set_state(x, y, z, state_of(state) as u16);
    }
}

fn standing(world: &World) -> BTreeSet<[i32; 3]> {
    let side = || -20..=20;
    let column = |x| side().flat_map(move |z| (62..=70).map(move |y| [x, y, z]));
    let solid = |&[x, y, z]: &[i32; 3]| world.state_at(x, y, z) != AIR_STATE;
    side().flat_map(column).filter(solid).collect()
}

fn settle(registry: &PlayerRegistry, kind: &str, pos: &Value) -> i32 {
    let known = species_of_name(&format!("minecraft:{kind}"));
    let species = known.unwrap_or_else(|| stranger(kind));
    let creature = Creature::new(species, point(pos), 0.0, Random::seeded(0));
    registry.creatures.lock().add(creature).unwrap()
}

fn healths(registry: &PlayerRegistry) -> Vec<f32> {
    let store = registry.creatures.lock();
    let herd = (0..store.herd.len()).filter_map(|slot| store.herd.get(slot));
    herd.map(|creature| creature.health).collect()
}

fn drawn(before: i64, cells: i32) -> Lcg {
    let mut dice = Lcg::from_seed(before ^ SCRAMBLE);
    for _ in 0..RAYS {
        dice.next_float();
    }
    for left in (2..=cells).rev() {
        dice.next_int_bounded(left);
    }
    dice
}

fn piles(mut dice: Lcg, items: &Value, left: u64) -> usize {
    let place = |item: &Value| -> [f64; 3] {
        let words: Vec<&str> = item.as_str().unwrap().split(' ').skip(2).take(3).collect();
        numbers(&words.join(" "))
    };
    let mut items: Vec<[f64; 3]> = items.as_array().unwrap().iter().map(place).collect();
    let whole = items.len();
    while dice.state() != left {
        let drawn = [0.25, 0.125, 0.25].map(|low| low + dice.next_double() * 0.5);
        let same = |pos: &[f64; 3]| {
            let near = |axis: usize| (pos[axis] - pos[axis].floor() - drawn[axis]).abs() < 1.0e-12;
            (0..3).all(near)
        };
        let found = items.iter().position(same);
        items.swap_remove(found.expect("un objet par tas"));
    }
    assert!(items.iter().all(|pos| pos[1] == 64.0), "des dépouilles");
    whole - items.len()
}

fn heads(stacks: &[ItemStack]) -> usize {
    let head = item_id_of_name("minecraft:zombie_head").unwrap();
    let is_head = |stack: &&ItemStack| **stack == ItemStack::new(head, 1);
    stacks.iter().filter(is_head).count()
}

#[test]
fn quatorze_explosions_laissent_les_voisins_et_le_cratere_du_jeu() {
    let data: Value = serde_json::from_str(BLASTS).unwrap();
    let blasts = data["blasts"].as_array().unwrap();
    let (mut neighbours, mut official) = (0, 0);
    let (mut broken, mut kept) = (0, 0);
    for (rank, case) in blasts.iter().enumerate() {
        let (registry, world, _channels) = scene(0);
        stage(&world, case[0].as_str().unwrap(), &case[1]);
        let others = case[2].as_array().unwrap();
        for other in others {
            settle(&registry, other[0].as_str().unwrap(), &other[1]);
        }
        neighbours += others.len();
        let calm = healths(&registry);
        let standing_before = standing(&world);
        let charged = case[3].as_bool().unwrap();
        let blast = Blast::of_creature(CREEPER, point(&case[4]), charged);
        let seed = |index: usize| i64::from_str_radix(case[5][index].as_str().unwrap(), 16);
        let [before, after] = [0, 1].map(|index| seed(index).unwrap());
        let mut dice = Lcg::from_seed(before ^ SCRAMBLE);
        let mut loot = Xoroshiro::from_seed(rank as i64);
        let exposed = registry.creatures.exposed();
        let effects = rehearse(&world, exposed, &mut dice, &mut loot, |level| {
            blast.go_off(level, &[]);
        });
        let left = standing(&world);
        let gone: BTreeSet<[i32; 3]> = standing_before.difference(&left).copied().collect();
        let sides: Vec<i32> = case[6].as_str().unwrap().split(' ').map(read).collect();
        let mut crater: BTreeSet<[i32; 3]> = sides.as_chunks::<3>().0.iter().copied().collect();
        if rank == UNSUPPORTED.0 {
            assert!(crater.remove(&UNSUPPORTED.1));
        }
        assert_eq!(gone, crater, "{rank}");
        let (mut cells, mut fallen) = (0, 0);
        for effect in effects {
            match &effect {
                Effect::Drop { stack, .. } => {
                    fallen += 1;
                    if let ItemStack::Item { count, .. } = stack {
                        kept += count;
                    }
                }
                Effect::Shock(shock) => {
                    cells = shock.cells;
                    assert_eq!(shock.source.kind, PLAYER_EXPLOSION);
                    deliver(&registry, effect);
                }
                _ => {}
            }
        }
        let shuffled = drawn(before, cells);
        official += piles(shuffled.clone(), &case[7], after as u64);
        let mut own = shuffled;
        broken += gone.len() as i32;
        own.consume(fallen * 6);
        assert_eq!(dice.state(), own.state(), "{rank} tirages");
        let expected = others.iter().zip(calm);
        let expected = expected.map(|(other, calm)| {
            let left = other[2].as_f64();
            left.map_or(calm, |health| health as f32)
        });
        assert_eq!(
            healths(&registry),
            expected.collect::<Vec<_>>(),
            "{rank} santés"
        );
        let killed = |other: &&Value| other[0] == "zombie" && other[2] == 0.0;
        let trophies = usize::from(charged && others.iter().any(|other| killed(&other)));
        assert_eq!(heads(&registry.items.stacks()), trophies, "{rank} têtes");
        assert_eq!(registry.orbs.points(), 0);
    }
    assert_eq!((blasts.len(), neighbours, official), (14, 42, 35));
    assert!(kept > 0 && kept * 2 < broken, "{kept} sur {broken}");
}
