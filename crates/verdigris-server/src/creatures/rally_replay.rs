use serde_json::Value;

use super::quarry::Quarry;
use super::replay::Life;

const ALARMS: &str = include_str!("../../../../tests-data/zombie-alarms.json");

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
