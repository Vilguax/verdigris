use serde_json::Value;
use verdigris_protocol::damage::{GENERIC, PLAYER_ATTACK};
use verdigris_protocol::item_id_of_name;

use super::creature::Creature;
use super::health::hurt;
use super::herd::Herd;
use super::random::Random;
use super::scene::{Passerby, Scene, Scratch};
use super::species::species_of_name;
use super::stage::{Stage, point, read};
use super::steering::Stride;
use super::step::{Fate, tick};
use crate::vitals::{Attacker, DamageSource};

const LIVES: &str = include_str!("../../../../tests-data/creature-lives.json");
const COLUMNS: usize = 26;
const EXPERIENCE_SPREAD: i32 = 3;
const CREDIT: i64 = 100;
const FIRST_ID: i64 = 1_000_000;
const EPOCH: i64 = 100_000;
const EYE_HEIGHT: f32 = 1.62;
const SAME: [&str; 2] = [".", ""];

struct Row {
    words: Vec<String>,
    nodes: String,
}

impl Row {
    fn new() -> Self {
        Row {
            words: vec![String::new(); COLUMNS],
            nodes: String::new(),
        }
    }

    fn follow(&mut self, text: &str) {
        let mut parts = text.splitn(COLUMNS, ' ');
        for word in &mut self.words[..COLUMNS - 1] {
            match parts.next() {
                None => {}
                Some(same) if SAME.contains(&same) => {}
                Some(changed) => changed.clone_into(word),
            }
        }
        let route = parts.next().unwrap_or_default();
        if SAME.contains(&route) {
            return;
        }
        let (progress, nodes) = route.split_once(' ').unwrap_or((route, ""));
        if !nodes.is_empty() {
            nodes.clone_into(&mut self.nodes);
        }
        self.words[COLUMNS - 1] = if progress == "null" {
            progress.to_owned()
        } else {
            format!("{progress} {}", self.nodes)
        };
    }

    fn normal(&self) -> Vec<String> {
        let wide = |rank: usize| matches!(rank, 0..=5 | 11);
        let narrow = |rank: usize| matches!(rank, 6..=9 | 13..=16);
        let ranked = self.words.iter().enumerate();
        ranked
            .map(|(rank, word)| {
                if wide(rank) {
                    format!("{:?}", read::<f64>(word))
                } else if narrow(rank) {
                    format!("{:?}", read::<f32>(word))
                } else {
                    word.clone()
                }
            })
            .collect()
    }
}

struct Life {
    creature: Creature,
    level: Random,
    terrain: Stage,
    herd: Herd,
    players: Vec<Passerby>,
    credit: i64,
    seeds: u64,
}

impl Life {
    fn new(life: &Value) -> Self {
        let number = |key: &str| life[key].as_i64().unwrap();
        let animal = |kind: &Value, pos: [f64; 3], yaw: f32, age: i64, love: i64| {
            let species = species_of_name(&format!("minecraft:{}", kind.as_str().unwrap()));
            let mut animal = Creature::new(species.unwrap(), pos, yaw, Random::seeded(0));
            animal.age = age as i32;
            animal.love = love as i32;
            animal
        };
        let mut creature = animal(
            &life["kind"],
            point(&life["pos"]),
            life["yaw"].as_f64().unwrap() as f32,
            number("age"),
            number("love"),
        );
        creature.dice = Random::seeded(number("seed"));
        creature.id = (FIRST_ID + number("id")) as i32;
        creature.on_ground = life["on_ground"].as_bool().unwrap();
        creature.burning = number("burning") as i32;
        creature.egg = number("egg") as i32;
        let mut herd = Herd::default();
        for (rank, other) in life["others"].as_array().unwrap().iter().enumerate() {
            let [age, love] = [2, 3].map(|column| other[column].as_i64().unwrap());
            let mut other = animal(&other[0], point(&other[1]), 0.0, age, love);
            other.id = rank as i32 + 1;
            herd.add(other);
        }
        let terrain = Stage::new(life["floor"].as_str().unwrap(), &life["blocks"]);
        Life {
            creature,
            level: Random::seeded(number("level_seed")),
            terrain: terrain.lit(&life["light"], number("darkness") as u8),
            herd,
            players: life["players"]
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
                .map(|(rank, player)| Passerby {
                    id: rank as i32,
                    pos: point(&player[0]),
                    eye_height: EYE_HEIGHT,
                    hands: [
                        player[2].as_str().map_or(0, |item| {
                            item_id_of_name(&format!("minecraft:{item}")).unwrap()
                        }),
                        0,
                    ],
                    alive: true,
                    solid: false,
                })
                .collect(),
            credit: 0,
            seeds: 1,
        }
    }

    fn reward(&mut self, was_alive: bool) {
        self.credit -= 1;
        let dies = was_alive && !self.creature.is_alive();
        if dies && self.credit > 0 && !self.creature.is_young() {
            self.creature.dice.bounded(EXPERIENCE_SPREAD);
        }
    }

    fn strike(&mut self, hit: &Value, now: i64) {
        self.creature.now = EPOCH + now;
        let amount = hit[1].as_f64().unwrap() as f32;
        let source = match hit[2].as_u64() {
            Some(player) => DamageSource {
                kind: PLAYER_ATTACK,
                cause: Some(Attacker {
                    entity_id: 0,
                    is_player: true,
                }),
                direct: Some(0),
                position: Some(self.players[player as usize].pos),
            },
            None => DamageSource::environment(GENERIC),
        };
        if source.cause.is_some() {
            self.credit = CREDIT + 1;
        }
        let was_alive = self.creature.is_alive();
        hurt(&mut self.creature, &source, amount, &mut Vec::new());
        self.reward(was_alive);
    }

    fn step(&mut self, now: i64) -> Fate {
        let was_alive = self.creature.is_alive();
        let mut notes = Vec::new();
        let mut scene = Scene {
            terrain: &self.terrain,
            dice: &mut self.level,
            players: &self.players,
            herd: &mut self.herd,
            notes: &mut notes,
            scratch: &mut Scratch::default(),
            seeds: &mut self.seeds,
            now: EPOCH + now,
        };
        let fate = tick(&mut self.creature, &mut scene);
        self.reward(was_alive);
        fate
    }

    fn row(&self) -> Vec<String> {
        let one = &self.creature;
        let flag = |on: bool| if on { '1' } else { '0' };
        let mind = one.mind.as_ref().unwrap();
        let active: Vec<String> = mind.urges.active().map(|rank| format!("o{rank}")).collect();
        let route = mind.limbs.navigator.route().map(|route| {
            let nodes: Vec<String> = route
                .steps
                .iter()
                .map(|step| step.at.map(|side| side.to_string()).join(","))
                .collect();
            let sign = if route.reached { '+' } else { '-' };
            format!("{sign}{} {}", route.next, nodes.join(" "))
        });
        let mut row: Vec<String> = Vec::new();
        row.extend(
            [one.pos, one.velocity]
                .concat()
                .iter()
                .map(|side| format!("{side:?}")),
        );
        row.extend([one.yaw, one.pitch, one.head, one.trunk].map(|angle| format!("{angle:?}")));
        row.push(
            [one.on_ground, one.bumped, one.water > 0.0]
                .map(flag)
                .iter()
                .collect(),
        );
        row.push(format!("{:?}", one.fall));
        row.push(format!("{:x}", one.dice.state()));
        row.extend(
            [one.sideways, one.forward, one.pace, one.health].map(|part| format!("{part:?}")),
        );
        row.push(one.burning.to_string());
        row.push(format!("{:x}", self.level.state()));
        row.push(one.idle.to_string());
        row.push(if active.is_empty() {
            "-".to_owned()
        } else {
            active.join(",")
        });
        row.push(
            match mind.limbs.steering.stride {
                Stride::Rest => "attente",
                Stride::Seek => "aller",
                Stride::Leap => "saut",
            }
            .to_owned(),
        );
        row.extend([one.age, one.love, one.egg].map(|count| count.to_string()));
        row.push(route.unwrap_or_else(|| "null".to_owned()));
        row
    }
}

struct Outcome {
    ticks: usize,
    gap: Option<String>,
}

fn replay(record: &Value, columns: &[String]) -> Outcome {
    let mut life = Life::new(record);
    let mut wanted = Row::new();
    let rows = record["ticks"].as_array().unwrap();
    for (index, row) in rows.iter().enumerate() {
        let now = index as i64 + 1;
        wanted.follow(row.as_str().unwrap());
        let moves = record["players"].as_array().unwrap();
        for (player, moved) in life.players.iter_mut().zip(moves) {
            let (from, by) = (point(&moved[0]), point(&moved[1]));
            player.pos = std::array::from_fn(|axis| from[axis] + by[axis] * now as f64);
        }
        let was_alive = life.creature.is_alive();
        for hit in record["hits"].as_array().unwrap() {
            if hit[0].as_i64() == Some(now) {
                life.strike(hit, now);
            }
        }
        life.step(now);
        let expected = wanted.normal();
        if was_alive && !life.creature.is_alive() {
            let seed = u64::from_str_radix(&expected[18], 16).unwrap();
            life.level = Random::seeded((seed ^ 0x5_DEEC_E66D) as i64);
        }
        let found = life.row();
        if found != expected {
            let gaps: Vec<String> = (0..COLUMNS)
                .filter(|&rank| found[rank] != expected[rank])
                .map(|rank| {
                    let name = &columns[rank];
                    format!(
                        "   {name} : attendu {}, obtenu {}",
                        expected[rank], found[rank]
                    )
                })
                .collect();
            let name = record["name"].as_str().unwrap();
            return Outcome {
                ticks: index,
                gap: Some(format!(
                    "{name} tick {now} sur {}\n{}",
                    rows.len(),
                    gaps.join("\n")
                )),
            };
        }
    }
    Outcome {
        ticks: rows.len(),
        gap: None,
    }
}

#[test]
fn chaque_tick_releve_sur_le_jeu_est_retrouve_au_bit_pres() {
    let data: Value = serde_json::from_str(LIVES).unwrap();
    let columns: Vec<String> = serde_json::from_value(data["columns"].clone()).unwrap();
    assert_eq!(columns.len(), COLUMNS);
    let lives = data["lives"].as_array().unwrap();
    let outcomes: Vec<Outcome> = lives.iter().map(|life| replay(life, &columns)).collect();
    let ticks: usize = outcomes.iter().map(|outcome| outcome.ticks).sum();
    let gaps: Vec<&str> = outcomes
        .iter()
        .filter_map(|outcome| outcome.gap.as_deref())
        .collect();
    assert!(
        gaps.is_empty(),
        "{ticks} ticks, {} vies sur {} divergent\n{}",
        gaps.len(),
        lives.len(),
        gaps.join("\n")
    );
    assert_eq!((lives.len(), ticks), (72, 11_089));
}
