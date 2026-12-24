use serde_json::{Value, json};
use verdigris_protocol::damage::{GENERIC, PLAYER_ATTACK};
use verdigris_protocol::item_id_of_name;
use verdigris_worldgen::lcg::Lcg;
use verdigris_worldgen::xoroshiro::Xoroshiro;

use super::arrival::Moment;
use super::blow::Strife;
use super::creature::{Creature, Note};
use super::gear::{HEAD, MAIN_HAND, Piece};
use super::health::{Hit, hurt};
use super::herd::Herd;
use super::quarry::Quarry;
use super::random::Random;
use super::roster::blasted_replay::{SCRAMBLE, drawn, piles, stage};
use super::scene::{Passerby, Scene, Scratch};
use super::species::{SKELETON, ZOMBIE};
use super::spoils::Toll;
use super::stage::{Stage, cells, point, read};
use super::steering::Stride;
use super::step::{Fate, tick};
use super::strangers::anyone;
use super::terrain::Terrain;
use crate::attributes::Attribute;
use crate::difficulty::Difficulty;
use crate::item_entity::ItemEntities;
use crate::player::ItemSlot;
use crate::presence::scene::scene;
use crate::sequences::Sequences;
use crate::simulation::explosion::Blast;
use crate::simulation::level::Effect;
use crate::simulation::rehearse;
use crate::surroundings::Posture;

const LIVES: &str = include_str!("../../../../tests-data/creature-lives.json");
const HUNTS: &str = include_str!("../../../../tests-data/creature-hunts.json");
const PROWLS: &str = include_str!("../../../../tests-data/spider-hunts.json");
const FUSES: &str = include_str!("../../../../tests-data/creeper-hunts.json");
const CHILLS: &str = include_str!("../../../../tests-data/creature-frost.json");
const VOLLEYS: &str = include_str!("../../../../tests-data/skeleton-hunts.json");
const SHARED_COLUMNS: usize = 22;
const ZOMBIE_RANKS: [usize; 7] = [0, 1, 2, 3, 4, 6, 7];
const SKELETON_RANKS: [usize; 8] = [0, 1, 2, 3, 4, 5, 6, 6];
pub(crate) const FIRST_ID: i64 = 1_000_000;
pub(crate) const EPOCH: i64 = 100_000;
const SAME: [&str; 2] = [".", ""];
const SOAKED: i32 = 600;
const FROZEN: i32 = 140;
pub(crate) const UNKNOWN: &str = "?";
const LEVEL_SEED: usize = 18;

pub(crate) fn item(name: &str) -> i32 {
    item_id_of_name(&format!("minecraft:{name}")).unwrap()
}

pub(crate) fn recorded(name: &str) -> Value {
    let data: Value = serde_json::from_str(HUNTS).unwrap();
    let mut lives = data["lives"].as_array().unwrap().iter();
    lives.find(|life| life["name"] == name).unwrap().clone()
}

pub(crate) struct Row {
    words: Vec<String>,
    nodes: String,
}

impl Row {
    pub(crate) fn new(columns: usize) -> Self {
        let mut words = vec![String::new(); columns];
        UNKNOWN.clone_into(&mut words[columns - 1]);
        Row {
            words,
            nodes: String::new(),
        }
    }

    pub(crate) fn follow(&mut self, text: &str) {
        let last = self.words.len() - 1;
        let mut parts = text.splitn(last + 1, ' ');
        for word in &mut self.words[..last] {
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
        self.words[last] = if progress == "null" {
            progress.to_owned()
        } else {
            format!("{progress} {}", self.nodes)
        };
    }

    pub(crate) fn normal(&self) -> Vec<String> {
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

pub(crate) struct Life<T> {
    pub(crate) now: i64,
    pub(crate) moment: Moment,
    pub(crate) creature: Creature,
    pub(crate) level: Random,
    pub(crate) terrain: T,
    pub(crate) herd: Herd,
    pub(crate) players: Vec<Passerby>,
    seeds: u64,
    sequences: Sequences,
    pub(crate) notes: Vec<Note>,
    pub(crate) strife: Strife,
    scratch: Scratch,
    pub(crate) litter: ItemEntities,
}

impl Life<Stage> {
    pub(crate) fn bare(kind: &str, pos: [f64; 3]) -> Self {
        let creature = Creature::new(anyone(kind), pos, 0.0, Random::seeded(0));
        Life::of(creature, Stage::new("stone", &json!({})))
    }

    pub(crate) fn staged(life: &Value) -> Self {
        let number = |key: &str| life[key].as_i64().unwrap();
        let terrain = Stage::new(life["floor"].as_str().unwrap(), &life["blocks"]);
        let mut terrain = terrain.lit(
            life.get("light").unwrap_or(&life["sky"]),
            number("darkness") as u8,
        );
        if let Some(glow) = life.get("glow") {
            terrain = terrain.glowing(glow);
        }
        Life::new(life, terrain)
    }
}

impl<T: Terrain> Life<T> {
    fn of(creature: Creature, terrain: T) -> Self {
        Life {
            now: EPOCH,
            moment: Moment::calm(Difficulty::Normal, 0),
            creature,
            level: Random::seeded(0),
            terrain,
            herd: Herd::default(),
            players: Vec::new(),
            seeds: 1,
            sequences: Sequences::default(),
            notes: Vec::new(),
            strife: Strife::default(),
            scratch: Scratch::default(),
            litter: ItemEntities::new(),
        }
    }

    pub(crate) fn new(life: &Value, terrain: T) -> Self {
        let number = |key: &str| life[key].as_i64().unwrap();
        let maybe = |key: &str| life[key].as_i64().unwrap_or(0) as i32;
        let someone = |kind: &Value, pos: [f64; 3], yaw: f32| {
            let species = anyone(kind.as_str().unwrap());
            Creature::new(species, pos, yaw, Random::seeded(0))
        };
        let yaw = life["yaw"].as_f64().unwrap() as f32;
        let mut creature = someone(&life["kind"], point(&life["pos"]), yaw);
        creature.age = maybe("age");
        creature.love = maybe("love");
        creature.idle = maybe("idle");
        creature.set_small(life["small"] == true);
        for (place, key) in [(MAIN_HAND, "held"), (HEAD, "helmet")] {
            let item = life[key].as_str().map(|name| ItemSlot::new(item(name), 1));
            creature.wear(place, item.map(Piece::usual));
        }
        if let Some(health) = life["health"].as_f64() {
            creature.health = health as f32;
        }
        if let Some(calls) = life["calls"].as_f64() {
            let attributes = &mut creature.attributes;
            attributes.set_base(Attribute::SpawnReinforcements, calls);
        }
        creature.fiend.breaks_doors = life["doors"] == true;
        creature.dice = Random::seeded(number("seed"));
        creature.id = (FIRST_ID + number("id")) as i32;
        creature.on_ground = life["on_ground"].as_bool().unwrap();
        creature.burning = number("burning") as i32;
        creature.frost = maybe("frozen");
        creature.egg = maybe("egg");
        creature.fuse.lit = life["lit"] == true;
        let mut herd = Herd::default();
        for (rank, other) in life["others"].as_array().unwrap().iter().enumerate() {
            let mut one = someone(&other[0], point(&other[1]), 0.0);
            one.age = other[2].as_i64().unwrap() as i32;
            match one.species.name {
                "minecraft:cow" | "minecraft:pig" | "minecraft:sheep" | "minecraft:chicken" => {
                    one.love = other[3].as_i64().unwrap() as i32;
                }
                _ => one.health = other[3].as_f64().map_or(one.health, |health| health as f32),
            }
            one.id = rank as i32 + 1;
            herd.add(one);
        }
        let difficulty = life["difficulty"].as_str().and_then(Difficulty::parse);
        Life {
            moment: Moment::calm(
                difficulty.unwrap_or(Difficulty::Normal),
                life["hour"].as_i64().unwrap_or(0),
            ),
            level: Random::seeded(number("level_seed")),
            herd,
            players: life["players"]
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
                .map(|(rank, player)| Passerby {
                    id: rank as i32,
                    who: rank as u128,
                    pos: point(&player[0]),
                    posture: Posture::Standing,
                    hands: [player[2].as_str().map_or(0, item), 0],
                    alive: true,
                    solid: false,
                    hunted: player[3] != "creative",
                    discreet: false,
                    drift: [0.0; 3],
                })
                .collect(),
            ..Life::of(creature, terrain)
        }
    }

    fn strike(&mut self, hit: &Value) {
        self.creature.now = self.now;
        self.creature.difficulty = self.moment.difficulty;
        let amount = hit[1].as_f64().unwrap() as f32;
        let hit = match hit[2].as_u64() {
            Some(player) => Hit {
                origin: Some(self.players[player as usize].pos),
                by: Some(Quarry::Player(u128::from(player))),
                ..Hit::of(PLAYER_ATTACK, amount)
            },
            None => Hit::of(GENERIC, amount),
        };
        let mut toll = Toll {
            notes: &mut Vec::new(),
            dice: &mut self.level,
            sequences: &self.sequences,
            yields: true,
        };
        hurt(&mut self.creature, &hit, &mut toll);
    }

    pub(crate) fn advance(&mut self, record: &Value, now: i64) -> Fate {
        self.now = EPOCH + now;
        let moves = record["players"].as_array().unwrap();
        for (player, moved) in self.players.iter_mut().zip(moves) {
            let (from, by) = (point(&moved[0]), point(&moved[1]));
            player.pos = std::array::from_fn(|axis| from[axis] + by[axis] * now as f64);
        }
        self.players.retain(|player| {
            let left = moves[player.id as usize][2].as_i64();
            left.is_none_or(|left| now < left)
        });
        for hit in record["hits"].as_array().unwrap() {
            if hit[0].as_i64() == Some(now) {
                self.strike(hit);
            }
        }
        self.step()
    }

    pub(crate) fn on_scene<R>(
        &mut self,
        act: impl FnOnce(&mut Creature, &mut Scene<'_, T>) -> R,
    ) -> R {
        let mut scene = Scene {
            terrain: &self.terrain,
            dice: &mut self.level,
            players: &self.players,
            herd: &mut self.herd,
            notes: &mut self.notes,
            strife: &mut self.strife,
            scratch: &mut self.scratch,
            seeds: &mut self.seeds,
            sequences: &self.sequences,
            difficulty: self.moment.difficulty,
            now: self.now,
            moment: &self.moment,
            litter: &self.litter,
        };
        act(&mut self.creature, &mut scene)
    }

    fn step(&mut self) -> Fate {
        self.on_scene(tick)
    }

    pub(crate) fn pass(&mut self) -> Fate {
        self.now += 1;
        self.step()
    }

    pub(crate) fn glean(&mut self) {
        self.on_scene(Creature::glean);
    }

    fn own(&self, column: &str) -> String {
        let one = &self.creature;
        let or_dash = |text: Option<String>| text.unwrap_or_else(|| "-".to_owned());
        match column {
            "age" => one.age.to_string(),
            "monture" => or_dash(one.saddle.mount.map(|slot| slot.to_string())),
            "amour" => one.love.to_string(),
            "oeuf" => one.egg.to_string(),
            "gel" => one.frost.to_string(),
            "allure" => format!("{:?}", one.speed()),
            "gonflement" => format!("{}/{}", one.fuse.swelling, one.fuse.trend),
            "cible" => or_dash(one.hunt.quarry.map(|quarry| match quarry {
                Quarry::Player(who) => format!("J{who}"),
                Quarry::Beast(kin) => (kin.id - 1).to_string(),
            })),
            "agressif" => i32::from(one.hunt.fierce).to_string(),
            "tire" => {
                let lance = one.hunt.lance.as_ref().map(|lance| lance.ticks);
                or_dash(one.hunt.drawn.or(lance).map(|ticks| ticks.to_string()))
            }
            "voisins" => {
                let others = (0..self.herd.len()).filter_map(|slot| self.herd.get(slot));
                let hurt =
                    others.filter(|other| other.health != other.most_health() || other.burning > 0);
                let told: Vec<String> = hurt
                    .map(|other| format!("{}:{:?}:{}", other.id - 1, other.health, other.burning))
                    .collect();
                or_dash((!told.is_empty()).then(|| told.join(",")))
            }
            "converti" => {
                let most = if one.species.habits.freezes {
                    FROZEN
                } else {
                    SOAKED
                };
                i32::from(one.fiend.wet >= most && !one.fiend.is_turning()).to_string()
            }
            other => panic!("{other}"),
        }
    }

    fn burst(&self, record: &Value, left: &str) {
        let (_, world, _channels) = scene(0);
        stage(&world, record["floor"].as_str().unwrap(), &record["blocks"]);
        let Creature { id, pos, fuse, .. } = self.creature;
        let blast = Blast::of_creature(id, pos, fuse.power(), fuse.charged);
        let before = self.level.state() as i64;
        let mut dice = Lcg::from_seed(before ^ SCRAMBLE);
        let mut loot = Xoroshiro::from_seed(before);
        let effects = rehearse(&world, Vec::new(), &mut dice, &mut loot, |level| {
            blast.go_off(level, &[]);
        });
        let cells = effects.iter().find_map(|effect| match effect {
            Effect::Shock(shock) => Some(shock.cells),
            _ => None,
        });
        let left = u64::from_str_radix(left, 16).unwrap();
        piles(drawn(before, cells.unwrap()), &record["left"], left);
    }

    pub(crate) fn row(&self, columns: &[String]) -> Vec<String> {
        let one = &self.creature;
        let flag = |on: bool| if on { '1' } else { '0' };
        let mind = one.mind.as_ref().unwrap();
        let targets = mind.targets.active().map(|rank| format!("c{rank}"));
        let official = |rank: usize| {
            if *one.species == ZOMBIE {
                ZOMBIE_RANKS[rank]
            } else if *one.species == SKELETON {
                SKELETON_RANKS[rank]
            } else {
                rank
            }
        };
        let urges = mind
            .urges
            .active()
            .map(|rank| format!("o{}", official(rank)));
        let active: Vec<String> = targets.chain(urges).collect();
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
                Stride::Sidle => "cote",
                Stride::Leap => "saut",
            }
            .to_owned(),
        );
        row.extend(
            columns[SHARED_COLUMNS..columns.len() - 1]
                .iter()
                .map(|column| self.own(column)),
        );
        row.push(route.unwrap_or_else(|| "null".to_owned()));
        row
    }
}

struct Outcome {
    ticks: usize,
    gap: Option<String>,
}

fn replay(record: &Value, columns: &[String]) -> Outcome {
    let mut life = Life::staged(record);
    let mut wanted = Row::new(columns.len());
    let rows = record["ticks"].as_array().unwrap();
    let turns = record["turns"].as_array();
    let turns = turns.map(|turns| [0, 1].map(|rank| turns[rank].as_i64().unwrap()));
    let unseen = turns.map_or(0, |[_, left]| left - 1);
    for now in 1..=unseen {
        assert_eq!(life.advance(record, now), Fate::Stays);
        let turning = turns.is_some_and(|[began, _]| now >= began);
        assert_eq!(life.creature.fiend.is_turning(), turning, "tick {now}");
    }
    for (index, row) in rows.iter().enumerate() {
        let now = unseen + index as i64 + 1;
        wanted.follow(row.as_str().unwrap());
        let fate = life.advance(record, now);
        assert!(turns.is_none() || fate == Fate::Leaves, "tick {now}");
        let bursts = index + 1 == rows.len() && record["left"].is_array();
        assert_eq!(fate == Fate::Bursts, bursts, "tick {now}");
        let mut expected = wanted.normal();
        if bursts {
            let left = std::mem::replace(&mut expected[LEVEL_SEED], UNKNOWN.to_owned());
            life.burst(record, &left);
        }
        let found = life.row(columns);
        let told = expected.iter().zip(&found);
        if told
            .into_iter()
            .any(|(told, found)| told != UNKNOWN && told != found)
        {
            let gaps: Vec<String> = (0..columns.len())
                .filter(|&rank| expected[rank] != UNKNOWN && found[rank] != expected[rank])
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
    if let Some(gone) = record["gone"].as_str() {
        let left = |at: [i32; 3]| life.terrain.state(at);
        let melted = cells(&record["blocks"]).filter(|&(_, at)| left(at) == 0);
        let melted: Vec<String> = melted
            .map(|(_, [x, y, z])| format!("{x} {y} {z}"))
            .collect();
        assert_eq!(melted.join(" "), gone, "{}", record["name"]);
    }
    Outcome {
        ticks: rows.len(),
        gap: None,
    }
}

fn replay_all(records: &str) -> (usize, usize) {
    let data: Value = serde_json::from_str(records).unwrap();
    let columns: Vec<String> = serde_json::from_value(data["columns"].clone()).unwrap();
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
    (lives.len(), ticks)
}

#[test]
fn chaque_tick_releve_sur_le_jeu_est_retrouve_au_bit_pres() {
    assert_eq!(replay_all(LIVES), (72, 11_089));
}

#[test]
fn chaque_tick_d_un_zombie_en_chasse_est_retrouve_au_bit_pres() {
    assert_eq!(replay_all(HUNTS), (17, 3_494));
}

#[test]
fn chaque_tick_d_une_araignee_est_retrouve_au_bit_pres() {
    assert_eq!(replay_all(PROWLS), (12, 2_490));
}

#[test]
fn chaque_tick_d_un_creeper_est_retrouve_au_bit_pres_jusqu_a_son_explosion() {
    assert_eq!(replay_all(FUSES), (12, 1_441));
}

#[test]
fn chaque_tick_d_un_squelette_est_retrouve_au_bit_pres() {
    assert_eq!(replay_all(VOLLEYS), (14, 2_455));
}

#[test]
fn chaque_tick_d_une_creature_qui_gele_est_retrouve_au_bit_pres() {
    assert_eq!(replay_all(CHILLS), (34, 4_802));
}
