use flate2::Crc;
use serde_json::Value;

use verdigris_worldgen::feature::TestRegion;
use verdigris_worldgen::feature::survival::survives;

type Pos = (i32, i32, i32);

const ORIGIN: Pos = (0, 64, 0);
const STATES: u16 = 35723;

fn number(v: &Value) -> i64 {
    v.as_i64().expect("number")
}

fn slot(v: &Value) -> Pos {
    let at = |i: usize| number(&v[i]) as i32;
    (ORIGIN.0 + at(0), ORIGIN.1 + at(1), ORIGIN.2 + at(2))
}

#[test]
fn survival_matches_probe_for_every_state() {
    let doc: Value =
        serde_json::from_str(include_str!("../../../tests-data/oracle-survie/index.json"))
            .expect("index.json");
    let slots: Vec<Pos> = doc["slots"].as_array().unwrap().iter().map(slot).collect();
    let mut wrong = Vec::new();
    let cases = doc["cases"].as_array().unwrap();
    for case in cases {
        let plant = number(&case[0]) as u32;
        let mut base = TestRegion::new((0, 0));
        for placed in case[1].as_array().unwrap() {
            let (x, y, z) = slots[number(&placed[0]) as usize];
            base.set_block_preset(x, y, z, number(&placed[1]) as u16);
        }
        for (i, &(x, y, z)) in slots.iter().enumerate() {
            let expected = &doc["sets"][number(&case[2][i]) as usize];
            let kept = base.written(x, y, z).unwrap_or(0);
            let mut crc = Crc::new();
            let mut accepted = 0;
            for state in 0..STATES {
                base.set_block_preset(x, y, z, state);
                let ok = survives(&base, plant, ORIGIN).expect("rule");
                accepted += i64::from(ok);
                crc.update(&[u8::from(ok)]);
            }
            base.set_block_preset(x, y, z, kept);
            if (accepted, i64::from(crc.sum())) != (number(&expected[0]), number(&expected[1])) {
                wrong.push(format!(
                    "etat {plant}, base {}, emplacement {i}: {accepted} au lieu de {}",
                    case[1], expected[0]
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} ecarts sur {} cas\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
}
