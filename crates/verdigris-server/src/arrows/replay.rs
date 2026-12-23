use serde_json::Value;
use verdigris_protocol::collision::Aabb;
use verdigris_protocol::{ItemStack, item_id_of_name};

use super::Shot;
use super::flight::{Arrow, Field, Ruling, SCORCH_TICKS, Sound, Strike};
use crate::creatures::stage::{Stage, numbers, point, read};
use crate::creatures::{Random, Terrain};
use crate::difficulty::Difficulty;
use crate::enchants::Enchants;
use crate::enchants::tests::enchanted;
use crate::knockback::{cosine, normalized, sine};
use crate::target::{Prey, Target};

const FLIGHTS: &str = include_str!("../../../../tests-data/arrow-flights.json");
const SHOTS: &str = include_str!("../../../../tests-data/skeleton-shots.json");
const DEVIATION: f64 = 0.0172275;
const SHOOTER: Prey = Prey::Creature(-1);
const HALF: f64 = (0.9_f32 / 2.0) as f64;
const HEIGHT: f64 = 0.9_f32 as f64;

struct Pig {
    target: Target,
    accepts: bool,
    deflects: bool,
    velocity: [f64; 3],
    burning: i32,
    arrows: i32,
}

struct Range {
    stage: Stage,
    shooter: Option<Target>,
    pigs: Vec<Pig>,
    hits: Vec<String>,
}

fn pig(prey: Prey, feet: [f64; 3]) -> Target {
    Target {
        prey,
        entity_type: 0,
        feet,
        half: HALF,
        height: HEIGHT,
        on_ground: false,
        drift: [0.0; 3],
        alive: true,
        spectator: false,
    }
}

impl Field for Range {
    fn state(&self, at: [i32; 3]) -> i32 {
        self.stage.state(at)
    }

    fn around(&self, area: &Aabb) -> Vec<Target> {
        let pigs = self.pigs.iter().map(|pig| &pig.target);
        let all = pigs.chain(&self.shooter);
        all.filter(|target| target.bounds().intersects(area))
            .cloned()
            .collect()
    }

    fn shooter(&self, prey: Prey) -> Option<Aabb> {
        let shooter = self.shooter.as_ref().filter(|shooter| shooter.prey == prey);
        shooter.map(Target::bounds)
    }

    fn strike(&mut self, strike: &Strike) -> Ruling {
        let Prey::Creature(rank) = strike.prey else {
            panic!("un cochon attendu");
        };
        self.hits.push(format!("{rank}:{:?}", strike.amount));
        let pig = &mut self.pigs[rank as usize];
        let calm = pig.burning;
        if strike.burning {
            pig.burning = pig.burning.max(SCORCH_TICKS);
        }
        if pig.accepts {
            pig.arrows += i32::from(!strike.piercing);
            if let Some(shove) = strike.shove(0.0) {
                for (speed, push) in pig.velocity.iter_mut().zip(shove) {
                    *speed += push;
                }
            }
            return Ruling::Accepted;
        }
        if !pig.deflects {
            return Ruling::Ignored;
        }
        pig.burning = calm;
        Ruling::Refused
    }

    fn play(&mut self, _at: [f64; 3], _sound: Sound) {}

    fn drop(&mut self, _at: [f64; 3], _stack: ItemStack) {}
}

fn glance(yaw: f32, pitch: f32, lift: f32) -> [f64; 3] {
    [
        f64::from(-(sine(yaw) as f32) * cosine(pitch) as f32),
        f64::from(-(sine(pitch + lift) as f32)),
        f64::from(cosine(yaw) as f32 * cosine(pitch) as f32),
    ]
}

fn launch(case: &Value, arrow: &mut Arrow) {
    let thrown = &case["thrown"];
    let words: Vec<&str> = thrown[1].as_str().unwrap().split(' ').collect();
    match thrown[0].as_str().unwrap() {
        "look" => {
            let [yaw, pitch, lift, power, spread] = numbers::<f32, 5>(&words.join(" "));
            arrow.throw(glance(yaw, pitch, lift), power, spread);
            let [x, y, z] = point(&thrown[2]);
            let y = if thrown[3] == true { 0.0 } else { y };
            for (speed, drift) in arrow.body.velocity.iter_mut().zip([x, y, z]) {
                *speed += drift;
            }
        }
        "toward" => {
            let toward = [0, 1, 2].map(|side| read(words[side]));
            arrow.throw(toward, read(words[3]), read(words[4]));
        }
        _ => arrow.body.velocity = point(&thrown[1]),
    }
}

fn arms(weapon: &Value) -> Enchants {
    let Some(name) = weapon[0].as_str() else {
        return Enchants::default();
    };
    let item = item_id_of_name(&format!("minecraft:{name}")).unwrap();
    let levels = weapon[1].as_object().unwrap().iter();
    let levels: Vec<(&str, i32)> = levels
        .map(|(name, level)| (name.as_str(), level.as_i64().unwrap() as i32))
        .collect();
    Enchants::of(Some(&enchanted(item, &levels)))
}

fn shown(arrow: &Arrow) -> String {
    let [x, y, z] = arrow.body.pos;
    let [vx, vy, vz] = arrow.body.velocity;
    let [yaw, pitch] = arrow.look;
    format!(
        "{x:?} {y:?} {z:?} {vx:?} {vy:?} {vz:?} {yaw:?} {pitch:?} {}",
        arrow.burning
    )
}

fn same(found: &str, expected: &str) -> bool {
    let bits = |text: &str| -> Vec<u64> {
        let words = text.split(' ').enumerate();
        words
            .map(|(rank, word)| match rank {
                6 | 7 => u64::from(read::<f32>(word).to_bits()),
                _ => read::<f64>(word).to_bits(),
            })
            .collect()
    };
    bits(found) == bits(expected)
}

#[test]
fn quarante_tirs_de_squelette_visent_au_bit_pres() {
    let data: Value = serde_json::from_str(SHOTS).unwrap();
    let shots = data["shots"].as_array().unwrap();
    for shot in shots {
        let difficulty = Difficulty::parse(shot[0].as_str().unwrap()).unwrap();
        let target = Target {
            height: shot[1].as_f64().unwrap(),
            ..pig(SHOOTER, point(&shot[4]))
        };
        let from = point(&shot[3]);
        let made = Shot::of_creature(1, from, &target, difficulty);
        let direction = normalized(made.toward);
        assert_eq!(direction, point(&shot[5]), "{shot}");
        let mean = 2.0 + 0.11 * f64::from(difficulty.id());
        let margin = DEVIATION * f64::from(made.spread);
        let strays = |velocity: [f64; 3]| {
            let mut sides = velocity.into_iter().zip(direction);
            sides.any(|(speed, side)| (speed / f64::from(made.power) - side).abs() > margin)
        };
        assert!(!strays(point(&shot[6])), "{shot}");
        assert!((shot[2].as_f64().unwrap() - mean).abs() < 0.57425, "{shot}");
        for seed in 0..20 {
            let ammo = made.ammo.clone();
            let mut arrow = Arrow::new(from, [0.0; 3], ammo, Random::seeded(seed));
            arrow.rage(difficulty.id());
            arrow.throw(made.toward, made.power, made.spread);
            assert!(!strays(arrow.body.velocity));
            assert!((arrow.damage - mean).abs() < 0.57425);
        }
    }
    assert_eq!(shots.len(), 40);
}

#[test]
fn vingt_sept_vols_rejoues_au_bit_pres() {
    let data: Value = serde_json::from_str(FLIGHTS).unwrap();
    let flights = data["flights"].as_array().unwrap();
    let (mut ticks, mut drawn, mut hits) = (0, 0, 0);
    let mut wrong = Vec::new();
    for (rank, case) in flights.iter().enumerate() {
        let pigs = case["targets"].as_array().unwrap().iter().enumerate();
        let mut range = Range {
            stage: Stage::new("stone", &case["blocks"]),
            shooter: case["shooter"]
                .as_str()
                .map(|feet| pig(SHOOTER, numbers(feet))),
            pigs: pigs
                .map(|(index, one)| Pig {
                    target: pig(Prey::Creature(index as i32), point(&one[0])),
                    accepts: one[1].as_bool().unwrap(),
                    deflects: one[2].as_bool().unwrap(),
                    velocity: [0.0; 3],
                    burning: 0,
                    arrows: 0,
                })
                .collect(),
            hits: Vec::new(),
        };
        let seed = case["seed"].as_i64().unwrap();
        let ammo = ItemStack::new(item_id_of_name("minecraft:arrow").unwrap(), 1);
        let dice = Random::seeded(seed);
        let mut arrow = Arrow::new(point(&case["from"]), [0.0; 3], ammo, dice.clone());
        arrow = arrow.armed(arms(&case["weapon"]));
        arrow.critical = case["critical"] == true;
        arrow.shooter = range.shooter.as_ref().map(|shooter| shooter.prey);
        launch(case, &mut arrow);
        let mut own = dice;
        own.skip(case["start"][1].as_u64().unwrap() as usize);
        assert_eq!(own.state(), arrow.dice.state(), "{rank} départ");
        let start = case["start"][0].as_str().unwrap();
        assert!(
            same(&shown(&arrow), start),
            "{rank} : {} / {start}",
            shown(&arrow)
        );
        for (tick, line) in case["ticks"].as_array().unwrap().iter().enumerate() {
            arrow.tick(&mut range);
            let flags = [arrow.gone, arrow.wet, arrow.planted].map(i32::from);
            let [gone, wet, planted] = flags;
            let found = format!("{} {gone} {wet} {planted}", shown(&arrow));
            let expected = line[0].as_str().unwrap();
            let steps = line[1].as_u64().unwrap_or_default() as usize;
            own.skip(steps);
            let struck = std::mem::take(&mut range.hits).join(" ");
            let told = line[2].as_str().unwrap_or_default();
            if !same(&found, expected) || own.state() != arrow.dice.state() || struck != told {
                wrong.push(format!(
                    "vol {rank} tick {} : tirages {}, coups {struck:?} / {told:?}\n  {found}\n  {expected}",
                    tick + 1,
                    own.state() == arrow.dice.state(),
                ));
                break;
            }
            ticks += 1;
            drawn += steps;
            hits += struck.split_whitespace().count();
        }
        let left: Vec<String> = range
            .pigs
            .iter()
            .map(|pig| {
                let [x, y, z] = pig.velocity;
                format!("{x:?} {y:?} {z:?} {} {}", pig.burning, pig.arrows)
            })
            .collect();
        let expected = case["left"].as_array().unwrap();
        if left != *expected {
            wrong.push(format!("vol {rank} cibles : {left:?} / {expected:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!((flights.len(), ticks), (27, 601));
    println!("{drawn} tirages, {hits} coups");
}
