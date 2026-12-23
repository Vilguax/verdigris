use serde_json::Value;
use verdigris_protocol::{BlockPos, World};

use super::quarry::Quarry;
use super::replay::Life;
use super::stage::{numbers, point, state_of};
use super::terrain::Ground;
use crate::attributes::Attribute;
use crate::simulation::light::Reading;
use crate::simulation::under;

const ALARMS: &str = include_str!("../../../../tests-data/zombie-alarms.json");
const CALLS: &str = include_str!("../../../../tests-data/zombie-calls.json");
const FLOOR: i32 = 63;

fn cases(data: &str, name: &str) -> Vec<Value> {
    let mut data: Value = serde_json::from_str(data).unwrap();
    serde_json::from_value(data[name].take()).unwrap()
}

#[test]
fn les_10_alertes_relevees_touchent_les_memes_voisins_au_meme_tick() {
    let records = cases(ALARMS, "alarms");
    for record in &records {
        let mut life = Life::staged(record);
        let warned = (1..=record["last"].as_i64().unwrap()).find_map(|now| {
            life.advance(record, now);
            let others = 0..life.herd.len();
            let warned = others.filter(|&slot| {
                let quarry = life.herd.get(slot).unwrap().hunt.quarry;
                quarry == Some(Quarry::Player(0))
            });
            let warned: Vec<String> = warned.map(|slot| slot.to_string()).collect();
            (!warned.is_empty()).then(|| (now, warned.join(",")))
        });
        let wanted: Option<(i64, String)> =
            serde_json::from_value(record["alarm"].clone()).unwrap();
        assert_eq!(warned, wanted, "{}", record["name"]);
    }
    assert_eq!(records.len(), 10);
}

fn platform() -> World {
    let world = World::flat().unwrap();
    let [grass, stone] = ["grass_block", "stone"].map(|name| state_of(name) as u16);
    for x in -40..=55 {
        for z in -40..=55 {
            let inner = (-14..=14).contains(&x) && (-14..=14).contains(&z);
            let state = if inner { grass } else { stone };
            world.place_state(BlockPos { x, y: FLOOR, z }, state, 0);
        }
    }
    world
}

#[test]
fn les_30_appels_de_renforts_releves_donnent_le_meme_renfort() {
    let world = platform();
    let records = cases(CALLS, "calls");
    let mut answered = 0;
    for record in &records {
        let sky = Life::staged(record).moment.sky;
        let lamp = |[x, y, z]: [i32; 3], least| {
            under(&world, sky, |level| {
                level.light(BlockPos { x, y, z }, Reading::Local, least)
            })
        };
        let mut life = Life::new(record, Ground::new(&world, &lamp));
        for now in 1..=record["last"].as_i64().unwrap() {
            life.advance(record, now);
        }
        let odds = Attribute::SpawnReinforcements;
        let caller = life.creature.attributes.value(odds);
        assert_eq!(
            caller,
            record["caller"].as_f64().unwrap(),
            "{}",
            record["name"]
        );
        let ally = life.herd.get_mut(0);
        let told = record["ally"].as_array();
        assert_eq!(ally.is_some(), told.is_some(), "{}", record["name"]);
        let Some((ally, told)) = ally.zip(told) else {
            continue;
        };
        let [left, base]: [f64; 2] = numbers(told[1].as_str().unwrap());
        assert!((0.0..=0.1_f32.into()).contains(&ally.attributes.base(odds)));
        ally.attributes.set_base(odds, base);
        assert_eq!(ally.attributes.value(odds), left, "{}", record["name"]);
        assert_eq!(ally.pos, point(&told[0]), "{}", record["name"]);
        assert_eq!(ally.hunt.quarry, Some(Quarry::Player(0)));
        answered += 1;
    }
    assert_eq!((records.len(), answered), (30, 17));
}
