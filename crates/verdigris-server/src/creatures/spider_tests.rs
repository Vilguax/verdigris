use std::f32::consts::TAU;

use serde_json::{Value, json};
use verdigris_protocol::{EntityDataValue, item_name_of_id};

use super::arrival::tests::redraw;
use super::arrival::{Band, Setting, join};
use super::coat::Climate;
use super::creature::Creature;
use super::gear::MAIN_HAND;
use super::guise::Guise;
use super::peril::Peril;
use super::quarry::Quarry;
use super::random::Random;
use super::replay::Life;
use super::saddle::Partner;
use super::species::SPIDER;
use super::stage::{Stage, read, state_of};
use super::terrain::Terrain;
use super::zombie::tests::{assert_told, rows, setting, stood};
use crate::difficulty::Difficulty;

const BIRTHS: &str = include_str!("../../../../tests-data/spider-births.json");

const RISINGS: &str = include_str!("../../../../tests-data/spider-risings.json");

const PREY: Quarry = Quarry::Player(0);

fn rider_of(partner: Option<Partner>) -> Option<Creature> {
    match partner {
        Some(Partner::Rider(rider)) => Some(*rider),
        Some(_) => panic!("une araignée ne monte rien"),
        None => None,
    }
}

pub(super) fn at_noon() -> Value {
    json!({
        "kind": "spider", "id": 4, "pos": "0.5 64.0 -1.0272832221535806", "yaw": -90, "on_ground": true,
        "seed": 1_023_263_621_787_i64, "level_seed": 1_003_785_938_260_i64, "burning": 0,
        "difficulty": "normal", "hour": 6000, "darkness": 0, "sky": {}, "floor": "grass_block", "blocks": {},
        "players": [["-0.782561557278342 64.0 9.04409035085138", "0.0 0.0 -0.03902633972065396", null]],
        "others": [], "hits": [[158, 3, 0]],
    })
}

#[test]
fn au_jour_la_bete_se_lasse_puis_la_rancune_la_ramene() {
    let record = at_noon();
    let mut life = Life::<Stage>::staged(&record);
    let mut hunted = Vec::new();
    let mut brawled = Vec::new();
    for now in 1..=400 {
        life.advance(&record, now);
        let spider = &life.creature;
        let state = format!("{:012x}", spider.dice.state());
        match now {
            244 => assert_eq!(state, "0dae7d26fd02"),
            264 => assert_eq!(state, "9bc4936b5bd9"),
            _ => {}
        }
        for (spans, on) in [
            (&mut hunted, spider.hunt.quarry == Some(PREY)),
            (&mut brawled, spider.hunt.fierce),
        ] {
            if on != (spans.len() % 2 == 1) {
                spans.push(now);
            }
        }
    }
    assert_eq!(hunted[..3], [158, 244, 246]);
    assert_eq!(brawled[..5], [182, 204, 216, 244, 264]);
}

#[test]
fn les_60_groupes_releves_se_rejouent_cavalieres_comprises() {
    let (mut ridden, mut hexed, mut count) = (0, 0, 0);
    for group in rows(BIRTHS, "births") {
        let word = |rank: usize| group[rank].as_str().unwrap();
        let number = |rank: usize| group[rank].as_i64().unwrap();
        let difficulty = Difficulty::parse(word(1)).unwrap();
        let setting = Setting {
            climate: Climate::Temperate,
            peril: Peril::under(difficulty, number(3), number(4), read(word(5))),
            festive: false,
        };
        assert_eq!(setting.peril.special(), read::<f32>(word(2)));
        let (mut dice, mut band) = (Random::seeded(number(0)), Band::default());
        for told in group[6].as_array().unwrap() {
            let mut spider = Creature::new(&SPIDER, [0.5; 3], 0.0, Random::seeded(1));
            let rider = rider_of(join(&mut spider, &mut band, &setting, &mut 1, &mut dice));
            let seen = rider.iter().map(|rider| {
                let bow = rider.gear.at(MAIN_HAND).unwrap().item.item;
                let hand = if rider.marks.left_handed { "l" } else { "" };
                [rider.species.name, hand, item_name_of_id(bow).unwrap()]
                    .map(|name| name.trim_start_matches("minecraft:").to_owned())
            });
            assert_eq!(json!(seen.collect::<Vec<_>>()), told[3]);
            assert_eq!(spider.marks.left_handed, told[0] == "l");
            assert_eq!(spider.range(), read::<f64>(told[1].as_str().unwrap()));
            assert_eq!(spider.dice.state(), Random::seeded(1).state());
            count += 1;
            ridden += usize::from(rider.is_some());
        }
        let mut reference = Random::seeded(number(0));
        for draw in group[7].as_array().unwrap() {
            redraw(&mut reference, draw.as_str().unwrap());
        }
        assert_eq!(dice.state(), reference.state(), "{group}");
        hexed += usize::from(group[6][0][2] != "");
    }
    assert_eq!((ridden, hexed, count), (4, 3, 120));
}

#[test]
fn les_cavalieres_de_12_000_groupes_naissent_armees_comme_sur_le_jeu() {
    let (mut count, mut armored, mut enchanted, mut pairs) = (0, 0, 0, 0);
    for group in rows(RISINGS, "births") {
        let seed = group[0].as_i64().unwrap();
        let setting = setting(&group[1], &group[3], &group[4], &group[5]);
        let (mut dice, mut band) = (Random::seeded(seed), Band::default());
        let mut riders = 0;
        for (rank, told) in group[7].as_array().unwrap().iter().enumerate() {
            let mut spider = stood(&SPIDER, !seed + rank as i64);
            let rider = rider_of(join(&mut spider, &mut band, &setting, &mut 7, &mut dice));
            assert_told(&spider, told, true);
            let own = told[3].as_str().unwrap().parse::<i64>().unwrap();
            assert_eq!(spider.dice.long(), own);
            assert_eq!(rider.is_some(), !told[4].is_null(), "{group}");
            let Some(rider) = rider else {
                continue;
            };
            let sheet = Value::from(&told.as_array().unwrap()[4..]);
            assert_told(&rider, &sheet, true);
            assert_eq!((rider.pos, rider.yaw), (spider.pos, spider.yaw));
            assert_eq!((rider.pitch, rider.trunk), (0.0, 0.0));
            assert!(rider.head > 0.0 && rider.head < TAU);
            assert!(!rider.lasting && !spider.lasting);
            armored += usize::from((2..6).any(|place| rider.gear.at(place).is_some()));
            enchanted += usize::from(told[6].as_str().unwrap().contains(':'));
            riders += 1;
        }
        let after = group[8].as_str().unwrap().parse::<i64>().unwrap();
        assert_eq!(dice.long(), after, "{group}");
        count += riders;
        pairs += usize::from(riders > 1);
    }
    assert_eq!((count, armored, enchanted, pairs), (299, 37, 63, 5));
}

#[test]
fn chaque_cavaliere_a_son_propre_alea() {
    let setting = Setting {
        climate: Climate::Temperate,
        peril: Peril::under(Difficulty::Normal, 0, 0, 0.0),
        festive: false,
    };
    let (mut seeds, mut dice) = (1, Random::seeded(1));
    let mut riders = Vec::new();
    while riders.len() < 20 {
        let (mut spider, mut band) = (stood(&SPIDER, 1), Band::default());
        let partner = join(&mut spider, &mut band, &setting, &mut seeds, &mut dice);
        riders.extend(rider_of(partner));
    }
    let mut states: Vec<_> = riders.iter().map(|rider| rider.dice.state()).collect();
    states.sort_unstable();
    states.dedup();
    assert_eq!(states.len(), 20);
}

#[test]
fn la_toile_ne_retient_que_les_autres() {
    let fallen = |kind: &str, block: &str| {
        let mut life = Life::bare(kind, [0.5, 68.0, 0.5]);
        for (x, z) in (-1..=1).flat_map(|x| (-1..=1).map(move |z| (x, z))) {
            for y in 64..=68 {
                life.terrain.place([x, y, z], state_of(block));
            }
        }
        for _ in 0..8 {
            life.pass();
        }
        (life.creature.pos[1], life.creature.fall)
    };
    assert_eq!(fallen("spider", "cobweb"), fallen("spider", "air"));
    assert!(fallen("zombie", "cobweb").0 > fallen("zombie", "air").0 + 1.0);
}

#[test]
fn le_contact_d_un_mur_se_montre_et_se_retire() {
    let mut life = Life::bare("spider", [0.5, 64.0, 0.5]);
    for y in 64..=66 {
        for z in -1..=1 {
            life.terrain.place([2, y, z], state_of("stone"));
        }
    }
    life.pass();
    let calm = Guise::of(&life.creature);
    life.creature.velocity[0] = 0.9;
    life.pass();
    let held = Guise::of(&life.creature);
    let byte = |value| (16, EntityDataValue::Byte(value));
    assert!(held.changes(&calm).contains(&byte(1)));
    assert!(calm.changes(&held).contains(&byte(0)));
}
