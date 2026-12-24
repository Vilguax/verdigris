use serde_json::Value;
use verdigris_protocol::damage::{GENERIC, PLAYER_ATTACK};

use super::arrival::Moment;
use super::carried::{Gait, turn};
use super::creature::Creature;
use super::gear::{MAIN_HAND, Piece};
use super::health::{Hit, hurt};
use super::herd::Herd;
use super::quarry::Quarry;
use super::random::Random;
use super::replay::{EPOCH, FIRST_ID, Life, Row, UNKNOWN, item};
use super::scene::{Passerby, Scene};
use super::spoils::Toll;
use super::stage::{Stage, point};
use super::step::Fate;
use super::strangers::anyone;
use crate::difficulty::Difficulty;
use crate::player::ItemSlot;
use crate::sequences::Sequences;
use crate::surroundings::Posture;

const RIDES: &str = include_str!("../../../../tests-data/mount-rides.json");
const LAYING: i32 = 9000;

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn whole(value: &Value) -> i64 {
    value.as_i64().unwrap()
}

struct Troop {
    life: Life<Stage>,
    left: Vec<i64>,
    known: Vec<usize>,
}

fn beast(told: &Value) -> Creature {
    let yaw = told["yaw"].as_f64().unwrap() as f32;
    let dice = Random::seeded(0);
    let mut one = Creature::new(anyone(text(&told["kind"])), point(&told["pos"]), yaw, dice);
    if told["small"] == true {
        one.set_small(true);
    }
    one.age = whole(&told["age"]) as i32;
    one.egg = if one.species.habits.lays { LAYING } else { 0 };
    if let Some(name) = told["held"].as_str() {
        arm(&mut one, name);
    }
    if let Some(health) = told["health"].as_f64() {
        one.health = health as f32;
    }
    one.dice = Random::seeded(whole(&told["seed"]));
    one.id = (FIRST_ID + whole(&told["id"])) as i32;
    one
}

fn arm(one: &mut Creature, name: &str) {
    one.wear(MAIN_HAND, Some(Piece::usual(ItemSlot::new(item(name), 1))));
}

fn board(herd: &mut Herd, rider: usize, mount: usize) {
    herd.seat(rider, mount);
    let under = herd.get_mut(mount).unwrap();
    under.lasting &= !under.species.habits.lays;
}

impl Troop {
    fn new(record: &Value) -> Self {
        let terrain = Stage::new(text(&record["floor"]), &record["blocks"]);
        let terrain = terrain
            .on_bedrock()
            .lit(&record["sky"], whole(&record["darkness"]) as u8);
        let mut herd = Herd::default();
        let beasts = record["herd"].as_array().unwrap();
        for (slot, told) in beasts.iter().enumerate() {
            herd.add(beast(told));
            if let Some(mount) = told["on"].as_u64()
                && record["boards"] == 0
            {
                board(&mut herd, slot, mount as usize);
            }
        }
        let mode = text(&record["player"][2]);
        let mut life = Life::bare("cow", [0.0; 3]);
        life.terrain = terrain.glowing(&record["glow"]);
        life.herd = herd;
        life.level = Random::seeded(whole(&record["level_seed"]));
        let difficulty = Difficulty::parse(text(&record["difficulty"])).unwrap();
        life.moment = Moment::calm(difficulty, whole(&record["hour"]));
        life.players = vec![Passerby {
            id: 0,
            who: 0,
            pos: [0.0; 3],
            posture: Posture::Standing,
            hands: [0; 2],
            alive: true,
            solid: true,
            hunted: mode == "survival",
            discreet: false,
            drift: [0.0; 3],
        }];
        Troop {
            life,
            left: vec![0; beasts.len()],
            known: (0..beasts.len()).collect(),
        }
    }

    fn strike(&mut self, hit: &Value) {
        let life = &mut self.life;
        let slot = whole(&hit[1]) as usize;
        let slot = self.known.iter().position(|&one| one == slot).unwrap();
        let victim = life.herd.get_mut(slot).unwrap();
        victim.now = life.now;
        victim.difficulty = life.moment.difficulty;
        let amount = hit[2].as_f64().unwrap() as f32;
        let hit = if hit[3] == true {
            Hit {
                origin: Some(life.players[0].pos),
                by: Some(Quarry::Player(0)),
                ..Hit::of(PLAYER_ATTACK, amount)
            }
        } else {
            Hit::of(GENERIC, amount)
        };
        let mut toll = Toll {
            notes: &mut Vec::new(),
            dice: &mut life.level,
            sequences: &Sequences::default(),
            yields: true,
        };
        hurt(victim, &hit, &mut toll);
    }

    fn with<R>(
        &mut self,
        slot: usize,
        act: impl FnOnce(&mut Creature, &mut Scene<'_, Stage>) -> R,
    ) -> R {
        let life = &mut self.life;
        let mut creature = life.herd.take(slot).unwrap();
        std::mem::swap(&mut life.creature, &mut creature);
        let outcome = life.on_scene(act);
        std::mem::swap(&mut life.creature, &mut creature);
        life.herd.put_back(slot, creature);
        outcome
    }

    fn step(&mut self, slot: usize, gait: Gait) -> Fate {
        let fate = self.with(slot, |creature, scene| turn(creature, gait, scene));
        if fate != Fate::Stays {
            self.life.herd.unseat(slot);
        }
        fate
    }

    fn advance(&mut self, record: &Value, now: i64) {
        let (from, by) = (point(&record["player"][0]), point(&record["player"][1]));
        self.life.now = EPOCH + now;
        self.life.players[0].pos = std::array::from_fn(|axis| from[axis] + by[axis] * now as f64);
        for hit in record["hits"].as_array().unwrap() {
            if whole(&hit[0]) == now {
                self.strike(hit);
            }
        }
        for swap in record["swaps"].as_array().unwrap() {
            if whole(&swap[0]) == now {
                self.with(whole(&swap[1]) as usize, |creature, scene| {
                    arm(creature, text(&swap[2]));
                    creature.rearm(scene);
                });
            }
        }
        if record["boards"] == now {
            board(&mut self.life.herd, 1, 0);
        }
        let mut gone = Vec::new();
        self.life.strife.shots.clear();
        for slot in 0..self.life.herd.len() {
            let mut next = Some((slot, self.life.herd.gait(slot)));
            while let Some((slot, gait)) = next {
                if gone.contains(&slot) {
                    break;
                }
                if self.step(slot, gait) != Fate::Stays {
                    gone.push(slot);
                }
                next = self.life.herd.after(slot, gait);
            }
        }
        for &slot in &gone {
            self.left[self.known[slot]] = now;
        }
        self.life.herd.retain(|slot| !gone.contains(&slot));
        let mut slot = 0;
        self.known.retain(|_| {
            slot += 1;
            !gone.contains(&(slot - 1))
        });
    }

    fn told(&mut self, slot: usize, columns: &[String]) -> Vec<String> {
        let life = &mut self.life;
        let mut creature = life.herd.take(slot).unwrap();
        std::mem::swap(&mut life.creature, &mut creature);
        let mut row = life.row(columns);
        std::mem::swap(&mut life.creature, &mut creature);
        life.herd.put_back(slot, creature);
        let mount = columns.iter().position(|name| name == "monture").unwrap();
        if let Ok(slot) = row[mount].parse::<usize>() {
            row[mount] = self.known[slot].to_string();
        }
        row
    }
}

fn gaps(columns: &[String], expected: &[String], found: &[String]) -> Vec<String> {
    let mut gaps = Vec::new();
    for (rank, name) in columns.iter().enumerate() {
        if expected[rank] != UNKNOWN && expected[rank] != found[rank] {
            let (told, found) = (&expected[rank], &found[rank]);
            gaps.push(format!("   {name} : attendu {told}, obtenu {found}"));
        }
    }
    gaps
}

fn replay(record: &Value, columns: &[String]) -> Result<usize, String> {
    let mut troop = Troop::new(record);
    let rows = record["ticks"].as_array().unwrap();
    let mut wanted: Vec<Row> = rows.iter().map(|_| Row::new(columns.len())).collect();
    for now in 1..=whole(&record["length"]) {
        troop.advance(record, now);
        let here = |what: &str| format!("{} tick {now} : {what}", text(&record["name"]));
        let shots = record["shots"].as_array().unwrap().iter();
        let wanted_shots: Vec<[f64; 3]> = shots
            .filter(|shot| whole(&shot[0]) == now)
            .map(|shot| point(&shot[1]))
            .collect();
        let shots = troop.life.strife.shots.iter().map(|shot| shot.from);
        let shots: Vec<[f64; 3]> = shots.collect();
        if shots != wanted_shots {
            return Err(here(&format!("tirs {wanted_shots:?}, obtenu {shots:?}")));
        }
        for (beast, wanted) in wanted.iter_mut().enumerate() {
            let line = rows[beast].get(now as usize - 1);
            let slot = troop.known.iter().position(|&one| one == beast);
            let (Some(line), Some(slot)) = (line, slot) else {
                if line.is_some() != slot.is_some() {
                    return Err(here(&format!("{beast} part ou reste")));
                }
                continue;
            };
            wanted.follow(text(line));
            let found = troop.told(slot, columns);
            let gaps = gaps(columns, &wanted.normal(), &found);
            if !gaps.is_empty() {
                return Err(here(&format!("{beast}\n{}", gaps.join("\n"))));
            }
        }
    }
    let left: Vec<i64> = serde_json::from_value(record["left"].clone()).unwrap();
    assert_eq!(troop.left, left, "{}", record["name"]);
    Ok(whole(&record["length"]) as usize)
}

#[test]
fn chaque_tick_d_un_couple_monte_est_retrouve_au_bit_pres() {
    let data: Value = serde_json::from_str(RIDES).unwrap();
    let columns: Vec<String> = serde_json::from_value(data["columns"].clone()).unwrap();
    let lives = data["lives"].as_array().unwrap();
    let outcomes: Vec<Result<usize, String>> =
        lives.iter().map(|life| replay(life, &columns)).collect();
    let wrong: Vec<&str> = outcomes
        .iter()
        .filter_map(|outcome| outcome.as_ref().err().map(String::as_str))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let ticks: usize = outcomes.iter().flatten().sum();
    assert_eq!((lives.len(), ticks), (28, 6_070));
}
