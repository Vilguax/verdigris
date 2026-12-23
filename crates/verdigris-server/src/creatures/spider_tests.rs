use serde_json::{Value, json};
use verdigris_protocol::EntityDataValue;

use super::arrival::tests::redraw;
use super::arrival::{Band, Setting, join};
use super::coat::Climate;
use super::creature::Creature;
use super::guise::Guise;
use super::peril::Peril;
use super::quarry::Quarry;
use super::random::Random;
use super::replay::Life;
use super::species::SPIDER;
use super::stage::{Stage, read, state_of};
use super::terrain::Terrain;
use super::zombie::tests::rows;
use crate::difficulty::Difficulty;

const BIRTHS: &str = include_str!("../../../../tests-data/spider-births.json");

const PREY: Quarry = Quarry::Player(0);

fn at_noon() -> Value {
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
fn les_60_groupes_releves_se_rejouent_jusqu_a_la_premiere_cavaliere() {
    let (mut whole, mut ridden, mut hexed, mut count) = (0, 0, 0, 0);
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
        let mut mounted = false;
        for told in group[6].as_array().unwrap() {
            let mut spider = Creature::new(&SPIDER, [0.5; 3], 0.0, Random::seeded(1));
            assert!(join(&mut spider, &mut band, &setting, &mut 1, &mut dice).is_none());
            assert_eq!(spider.marks.left_handed, told[0] == "l");
            assert_eq!(spider.range(), read::<f64>(told[1].as_str().unwrap()));
            assert_eq!(spider.dice.state(), Random::seeded(1).state());
            count += 1;
            mounted = told[3] == true;
            if mounted {
                break;
            }
        }
        ridden += usize::from(mounted);
        if mounted {
            continue;
        }
        let mut reference = Random::seeded(number(0));
        for draw in group[7].as_array().unwrap() {
            redraw(&mut reference, draw.as_str().unwrap());
        }
        assert_eq!(dice.state(), reference.state(), "{group}");
        whole += 1;
        hexed += usize::from(group[6][0][2] != "");
    }
    assert_eq!((whole, ridden, hexed, count), (56, 4, 3, 116));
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
