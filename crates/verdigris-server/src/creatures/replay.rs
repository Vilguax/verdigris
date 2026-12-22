use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Debug;
use std::str::FromStr;

use serde_json::Value;
use verdigris_protocol::{block_of_state, default_state_of_name, state_with};

use super::creature::{Creature, Note};
use super::health::hurt;
use super::herd::Herd;
use super::random::Random;
use super::scene::{Passerby, Scene, Scratch};
use super::species::species_of_name;
use super::step::{Fate, tick};
use super::terrain::Terrain;
use crate::vitals::{Attacker, DamageSource};

const LIVES: &str = include_str!("../../../../tests-data/creature-lives.json");
const LONGEST_THOUGHT: u32 = 4000;
const PARENT_AGE: i32 = 6000;
const NEWBORN_AGE: i32 = -24000;
const PLAYER_ATTACK: i32 = 34;
const EXPERIENCE_SPREAD: i32 = 3;
const CREDIT: i64 = 100;
const LAYING: u32 = 3;
const HEART_PERIOD: i64 = 10;
const LONGEST_COURTSHIP: u32 = 400;

#[derive(Clone)]
struct Stage {
    floor: i32,
    stone: i32,
    blocks: HashMap<[i32; 3], i32>,
    changed: RefCell<HashMap<[i32; 3], i32>>,
}

impl Terrain for Stage {
    fn state(&self, at: [i32; 3]) -> i32 {
        if let Some(&state) = self.changed.borrow().get(&at) {
            return state;
        }
        if let Some(&state) = self.blocks.get(&at) {
            return state;
        }
        let [x, y, z] = at;
        let within = |side: i32, low: i32, high: i32| (low..=high).contains(&side);
        if y != 63 || !within(x, -40, 55) || !within(z, -40, 55) {
            0
        } else if within(x, -14, 14) && within(z, -14, 14) {
            self.floor
        } else {
            self.stone
        }
    }

    fn place(&self, at: [i32; 3], state: i32) {
        self.changed.borrow_mut().insert(at, state);
    }
}

fn state_of(text: &str) -> i32 {
    let (name, properties) = text.split_once('[').unwrap_or((text, "]"));
    let state = default_state_of_name(&format!("minecraft:{name}")).expect(text);
    let properties: Vec<(&str, &str)> = properties
        .trim_end_matches(']')
        .split(',')
        .filter_map(|property| property.split_once('='))
        .collect();
    if properties.is_empty() {
        state
    } else {
        state_with(block_of_state(state), &properties).expect(text)
    }
}

fn words(value: &Value) -> Vec<&str> {
    value.as_str().unwrap().split(' ').collect()
}

fn read<T: FromStr<Err: Debug>>(word: &str) -> T {
    word.parse().unwrap()
}

fn point(value: &Value) -> [f64; 3] {
    let words = words(value);
    std::array::from_fn(|axis| read(words[axis]))
}

#[derive(Debug, Clone, PartialEq)]
struct Snapshot {
    pos: [f64; 3],
    velocity: [f64; 3],
    trunk: f32,
    contact: String,
    fall: f64,
    seed: u64,
    health: f32,
    burning: i64,
    level_seed: u64,
    idle: i64,
    age: i64,
    love: i64,
}

struct Orders {
    yaw: f32,
    pitch: f32,
    head: f32,
    sideways: f32,
    forward: f32,
    pace: f32,
    age: i32,
    last: bool,
}

fn seed(word: &str) -> u64 {
    u64::from_str_radix(word, 16).unwrap()
}

fn float(value: &Value) -> f32 {
    value.as_f64().unwrap() as f32
}

impl Snapshot {
    fn read(row: &[&str]) -> Self {
        Snapshot {
            pos: std::array::from_fn(|axis| read(row[axis])),
            velocity: std::array::from_fn(|axis| read(row[3 + axis])),
            trunk: read(row[9]),
            contact: row[10].to_owned(),
            fall: read(row[11]),
            seed: seed(row[12]),
            health: read(row[16]),
            burning: read(row[17]),
            level_seed: seed(row[18]),
            idle: read(row[19]),
            age: read(row[20]),
            love: read(row[21]),
        }
    }

    fn of(creature: &Creature, level: &Random) -> Self {
        let flag = |on: bool| if on { '1' } else { '0' };
        Snapshot {
            pos: creature.pos,
            velocity: creature.velocity,
            trunk: creature.trunk,
            contact: [creature.on_ground, creature.bumped, creature.water > 0.0]
                .map(flag)
                .iter()
                .collect(),
            fall: creature.fall,
            seed: creature.dice.state(),
            health: creature.health,
            burning: i64::from(creature.burning),
            level_seed: level.state(),
            idle: i64::from(creature.idle),
            age: i64::from(creature.age),
            love: i64::from(creature.love),
        }
    }
}

impl Orders {
    fn read(row: &[&str]) -> Self {
        Orders {
            yaw: read(row[6]),
            pitch: read(row[7]),
            head: read(row[8]),
            sideways: read(row[13]),
            forward: read(row[14]),
            pace: read(row[15]),
            age: read(row[20]),
            last: read::<f32>(row[16]) <= 0.0,
        }
    }
}

#[derive(Clone)]
struct Life {
    creature: Creature,
    level: Random,
    terrain: Stage,
    herd: Herd,
    players: Vec<Passerby>,
    credit: i64,
}

fn birth(creature: &mut Creature, herd: &mut Herd) {
    if let Some(mut partner) = herd.take(0) {
        partner.age = PARENT_AGE;
        herd.put_back(0, partner);
    }
    let mut newborn = Creature::new(creature.species, creature.pos, 0.0, Random::seeded(0));
    newborn.age = NEWBORN_AGE;
    herd.add(newborn);
    creature.age = PARENT_AGE;
    creature.love = 0;
}

impl Life {
    fn new(life: &Value) -> Self {
        let number = |key: &str| life[key].as_i64().unwrap();
        let stone = state_of("stone");
        let palette: Vec<i32> = life["palette"]
            .as_array()
            .unwrap()
            .iter()
            .map(|state| state_of(state.as_str().unwrap()))
            .collect();
        let blocks = life["blocks"].as_array().unwrap().iter().map(|block| {
            let side = |axis: usize| block[axis].as_i64().unwrap() as i32;
            ([side(0), side(1), side(2)], palette[side(3) as usize])
        });
        let animal = |kind: &Value, pos: [f64; 3], yaw: f32, seed: i64, age: i64| {
            let species = species_of_name(&format!("minecraft:{}", kind.as_str().unwrap()));
            let mut animal = Creature::new(species.unwrap(), pos, yaw, Random::seeded(seed));
            animal.age = age as i32;
            animal
        };
        let mut creature = animal(
            &life["kind"],
            point(&life["pos"]),
            float(&life["yaw"]),
            number("seed"),
            number("age"),
        );
        creature.on_ground = life["on_ground"].as_bool().unwrap();
        creature.love = number("love") as i32;
        creature.burning = number("burning") as i32;
        let mut herd = Herd::default();
        for other in life["others"].as_array().unwrap() {
            let age = other[2].as_i64().unwrap();
            herd.add(animal(&other[0], point(&other[1]), 0.0, 0, age));
        }
        Life {
            creature,
            level: Random::seeded(number("level_seed")),
            terrain: Stage {
                floor: life["floor"].as_str().map_or(stone, state_of),
                stone,
                blocks: blocks.collect(),
                changed: RefCell::default(),
            },
            herd,
            players: life["players"]
                .as_array()
                .unwrap()
                .iter()
                .map(|player| Passerby {
                    pos: point(&player[0]),
                    solid: false,
                })
                .collect(),
            credit: 0,
        }
    }

    fn reward(&mut self, was_alive: bool) {
        self.credit -= 1;
        let dies = was_alive && !self.creature.is_alive();
        if dies && self.credit > 0 && !self.creature.is_young() {
            self.creature.dice.bounded(EXPERIENCE_SPREAD);
        }
    }

    fn step(&mut self, orders: &Orders, thought: u32, jumping: bool) -> (Fate, Vec<Note>) {
        let mut notes = Vec::new();
        let mut scene = Scene {
            terrain: &self.terrain,
            dice: &mut self.level,
            players: &self.players,
            herd: &mut self.herd,
            notes: &mut notes,
            scratch: &mut Scratch::default(),
        };
        let fate = tick(&mut self.creature, &mut scene, |creature, scene| {
            creature.idle += 1;
            creature.dice.skip(thought);
            creature.yaw = orders.yaw;
            creature.pitch = orders.pitch;
            creature.head = orders.head;
            creature.sideways = orders.sideways;
            creature.forward = orders.forward;
            creature.pace = orders.pace;
            creature.jumping = jumping;
            let natural = creature.age - creature.age.signum();
            if creature.age == 0 && orders.age >= PARENT_AGE - 1 {
                birth(creature, scene.herd);
            } else if natural != orders.age && !orders.last {
                creature.set_age(creature.age + orders.age - natural, scene.terrain);
            }
        });
        (fate, notes)
    }
}

fn thought_between(from: u64, to: u64) -> Option<u32> {
    let mut dice = Random::seeded((from ^ 0x5_DEEC_E66D) as i64);
    (0..LONGEST_THOUGHT).find(|&count| {
        if count > 0 {
            dice.skip(1);
        }
        dice.state() == to
    })
}

fn attempt(life: &Life, orders: &Orders, wanted: &Snapshot, jumping: bool) -> (Life, Snapshot) {
    let after = |thought: u32, laid: u32| {
        let mut next = life.clone();
        next.step(orders, thought, jumping);
        next.creature.dice.skip(laid);
        next.reward(life.creature.is_alive());
        next
    };
    let first = after(0, 0);
    let courting = wanted.love > 0 && wanted.love % HEART_PERIOD == 0;
    let thoughts = if courting {
        0..=LONGEST_COURTSHIP
    } else {
        let thought = thought_between(first.creature.dice.state(), wanted.seed).unwrap_or(0);
        thought..=thought
    };
    let next = thoughts
        .flat_map(|thought| [0, LAYING].map(|laid| after(thought, laid)))
        .find(|next| next.creature.dice.state() == wanted.seed)
        .unwrap_or(first);
    let found = Snapshot::of(&next.creature, &next.level);
    (next, found)
}

struct Outcome {
    ticks: usize,
    gap: Option<String>,
}

fn replay(record: &Value) -> Outcome {
    let mut life = Life::new(record);
    let rows = record["ticks"].as_array().unwrap();
    for (index, row) in rows.iter().enumerate() {
        let was_alive = life.creature.is_alive();
        let now = index as i64 + 1;
        let row = words(row);
        let wanted = Snapshot::read(&row);
        let orders = Orders::read(&row);
        for (player, moved) in life
            .players
            .iter_mut()
            .zip(record["players"].as_array().unwrap())
        {
            let by = point(&moved[1]);
            let from = point(&moved[0]);
            player.pos = std::array::from_fn(|axis| from[axis] + by[axis] * now as f64);
        }
        for hit in record["hits"].as_array().unwrap() {
            if hit[0].as_i64() == Some(now) {
                let amount = float(&hit[1]);
                let source = match hit[2].as_u64() {
                    Some(player) => DamageSource {
                        kind: PLAYER_ATTACK,
                        cause: Some(Attacker {
                            entity_id: 0,
                            is_player: true,
                        }),
                        direct: Some(0),
                        position: Some(life.players[player as usize].pos),
                    },
                    None => DamageSource::environment(verdigris_protocol::damage::GENERIC),
                };
                if source.cause.is_some() {
                    life.credit = CREDIT + 1;
                }
                let was_alive = life.creature.is_alive();
                hurt(&mut life.creature, &source, amount, &mut Vec::new());
                life.reward(was_alive);
            }
        }
        let mut closest = None;
        for jumping in [false, true] {
            let (next, mut found) = attempt(&life, &orders, &wanted, jumping);
            let dies = was_alive && wanted.health <= 0.0;
            if dies || wanted.age == i64::from(PARENT_AGE) - 1 {
                found.level_seed = wanted.level_seed;
            }
            if found == wanted {
                closest = None;
                life = next;
                if found.level_seed != life.level.state() {
                    life.level = Random::seeded((wanted.level_seed ^ 0x5_DEEC_E66D) as i64);
                }
                break;
            }
            closest.get_or_insert(found);
        }
        if let Some(found) = closest {
            return Outcome {
                ticks: index,
                gap: Some(format!(
                    "{} tick {now}\n   attendu {wanted:?}\n   obtenu  {found:?}",
                    record["name"].as_str().unwrap()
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
    let lives = data["lives"].as_array().unwrap();
    let outcomes: Vec<Outcome> = lives.iter().map(replay).collect();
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
}
