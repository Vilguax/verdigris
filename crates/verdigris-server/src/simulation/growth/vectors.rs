use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use verdigris_protocol::mth::Direction;
use verdigris_protocol::{
    AIR_STATE, BlockPos, ChunkColumn, ChunkGenerator, ItemStack, World, block_id_of_name,
    block_index, block_of_state, item_name_of_id, state_with,
};
use verdigris_worldgen::biome_names;
use verdigris_worldgen::lcg::Lcg;
use verdigris_worldgen::xoroshiro::Xoroshiro;

use super::{bonemeal, farmland, sea};
use crate::simulation::conditions::Conditions;
use crate::simulation::level::{Effect, Level, PLACE};
use crate::simulation::light::{Given, Reading};
use crate::simulation::reactions;
use crate::simulation::sky::Sky;
use crate::simulation::ticking::TickingSections;

const EMPTY: [u16; 4096] = [AIR_STATE; 4096];
const CHUNKS: std::ops::Range<i32> = -2..2;

const UNTOLD: [&str; 28] = [
    "bambou",
    "bambou_bm",
    "canne",
    "champ",
    "chor",
    "corail plante tick",
    "corail sec, voisin",
    "corail tick",
    "froid",
    "glace givree age 3",
    "glace givree entouree",
    "glace givree entouree 1",
    "glace givree posee",
    "glace givree seule",
    "glace givree tick",
    "liane",
    "oeil ferme rtick",
    "oeil ouvert entoure",
    "oeil ouvert rtick",
    "prec",
    "precf",
    "precf5",
    "simple",
    "simple_bm",
    "tete",
    "tete_bm",
    "tige",
    "tige_bm",
];

const FRESHLY_LIT: [&str; 9] = [
    "chor",
    "culture",
    "culture_bm",
    "farm",
    "froid",
    "simple",
    "simple_bm",
    "tige",
    "tige_bm",
];

type Cells = BTreeMap<(i32, i32, i32), u16>;

struct Void(u16);

impl ChunkGenerator for Void {
    fn generate(&self, _chunk_x: i32, _chunk_z: i32) -> ChunkColumn {
        ChunkColumn::empty(self.0)
    }
}

pub(super) fn read_state(text: &str) -> u16 {
    let (name, properties) = text
        .strip_suffix(']')
        .and_then(|text| text.split_once('['))
        .unwrap_or((text, ""));
    let block = block_id_of_name(&format!("minecraft:{name}")).unwrap();
    let properties: Vec<(&str, &str)> = properties
        .split(',')
        .filter_map(|property| property.split_once('='))
        .collect();
    state_with(block, &properties).unwrap_or_else(|| panic!("etat inconnu : {text}")) as u16
}

fn numbers(value: &Value) -> Vec<i32> {
    let list = value.as_array().unwrap().iter();
    list.map(|number| number.as_i64().unwrap() as i32).collect()
}

fn biome_of(family: &str) -> &'static str {
    match family {
        "eherbe_forest" => "minecraft:forest",
        "eherbe_birch" => "minecraft:birch_forest",
        "precf" | "precf5" => "minecraft:snowy_plains",
        "eauc" => "minecraft:warm_ocean",
        _ => "minecraft:plains",
    }
}

fn read_all() -> Vec<Value> {
    let text = include_str!("../../../../../tests-data/growth.json");
    serde_json::from_str(text).unwrap()
}

struct Stage {
    world: World,
    before: Cells,
}

impl Stage {
    fn of(vector: &Value) -> Stage {
        let biome = biome_of(vector["family"].as_str().unwrap());
        let world = World::new(Box::new(Void(biome_names().id_of(biome).unwrap())));
        for x in CHUNKS {
            for z in CHUNKS {
                world.chunk(x, z);
            }
        }
        for (state, boxes) in vector["blocks"].as_object().unwrap() {
            let state = read_state(state);
            for cells in boxes.as_array().unwrap().iter().map(numbers) {
                let end = cells.get(3..).filter(|end| !end.is_empty());
                let end = end.unwrap_or(&cells[..3]);
                for x in cells[0]..=end[0] {
                    for y in cells[1]..=end[1] {
                        for z in cells[2]..=end[2] {
                            world.set_state(x, y, z, state);
                        }
                    }
                }
            }
        }
        let before = cells(&world);
        Stage { world, before }
    }

    fn changes(&self) -> BTreeSet<(i32, i32, i32, String)> {
        let after = cells(&self.world);
        let mut changes = BTreeSet::new();
        for (&(x, y, z), &state) in &after {
            if self.before.get(&(x, y, z)) != Some(&state) {
                changes.insert((x, y, z, state.to_string()));
            }
        }
        for &(x, y, z) in self.before.keys() {
            if !after.contains_key(&(x, y, z)) {
                changes.insert((x, y, z, AIR_STATE.to_string()));
            }
        }
        for cx in CHUNKS {
            for cz in CHUNKS {
                for tick in self.world.ticks().save((cx, cz)).blocks {
                    let (x, z) = (cx * 16 + i32::from(tick.x), cz * 16 + i32::from(tick.z));
                    let delay = format!("TICK {}", tick.delay);
                    changes.insert((x, i32::from(tick.y), z, delay));
                }
            }
        }
        changes
    }
}

fn cells(world: &World) -> Cells {
    let mut cells = Cells::new();
    for cx in CHUNKS {
        for cz in CHUNKS {
            let chunk = world.chunk(cx, cz);
            let column = chunk.lock().unwrap();
            let sections = column.sections.iter().enumerate();
            for (index, section) in sections.filter(|(_, section)| section.states != EMPTY) {
                for y in 0..16 {
                    for z in 0..16 {
                        for x in 0..16 {
                            let state = section.states[block_index(x, y, z)];
                            let y = index as i32 * 16 + y as i32 - 64;
                            let at = (cx * 16 + x as i32, y, cz * 16 + z as i32);
                            if state != AIR_STATE {
                                cells.insert(at, state);
                            }
                        }
                    }
                }
            }
        }
    }
    cells
}

fn dropped(level: &Level<'_>) -> Vec<String> {
    let drops = level.effects.iter().filter_map(|effect| match effect {
        Effect::Drop { stack, .. } => Some(stack),
        _ => None,
    });
    drops
        .map(|stack| match stack {
            ItemStack::Item { item, count, .. } => {
                let name = item_name_of_id(*item).unwrap();
                format!("{count} {}", name.trim_start_matches("minecraft:"))
            }
            ItemStack::Empty => String::new(),
        })
        .collect()
}

fn expected(vector: &Value) -> BTreeSet<(i32, i32, i32, String)> {
    let diff = vector["diff"].as_array().unwrap().iter();
    diff.map(|entry| {
        let mut parts = entry.as_str().unwrap().splitn(4, ',');
        let mut number = || parts.next().unwrap().parse::<i32>().unwrap();
        let (x, y, z) = (number(), number(), number());
        let found = parts.next().unwrap();
        let found = if found.starts_with("TICK") {
            found.to_string()
        } else {
            read_state(found).to_string()
        };
        (x, y, z, found)
    })
    .collect()
}

fn steps_taken(seed: i64, reached: &Lcg) -> Option<u64> {
    let mut rng = Lcg::from_seed(seed);
    (0..50_000).find(|_| {
        let arrived = rng == *reached;
        rng.consume(1);
        arrived
    })
}

fn act(level: &mut Level<'_>, vector: &Value, pos: BlockPos) -> Option<bool> {
    let state = level.state(pos);
    match vector["action"].as_str().unwrap() {
        "bm" => return Some(bonemeal::fertilize(level, pos)),
        "water" => {
            let face = match vector["face"].as_str().unwrap() {
                "up" => Direction::Up,
                "down" => Direction::Down,
                "north" => Direction::North,
                "south" => Direction::South,
                "west" => Direction::West,
                "east" => Direction::East,
                other => panic!("face inconnue : {other}"),
            };
            sea::fertilize(level, pos, face);
        }
        "rtick" => reactions::random_tick(level, pos, state),
        "tick" => reactions::block_tick(level, pos, state),
        "set" => {
            level.set_block(pos, read_state(vector["put"].as_str().unwrap()), PLACE);
        }
        "fall" => {
            let tramples = vector["faller"] == "zombie";
            farmland::trample(level, pos, vector["fall"].as_f64().unwrap(), tramples);
        }
        other => panic!("action inconnue : {other}"),
    }
    None
}

fn replay(vector: &Value) -> Result<(), String> {
    let stage = Stage::of(vector);
    let seed = vector["seed"].as_i64().unwrap();
    let at = numbers(&vector["pos"]);
    let pos = BlockPos {
        x: at[0],
        y: at[1],
        z: at[2],
    };
    let light: Vec<u8> = numbers(&vector["light"])
        .into_iter()
        .map(|light| light as u8)
        .collect();
    let mut rng = Lcg::from_seed(seed);
    let mut loot = Xoroshiro::from_seed(seed);
    let mut sections = TickingSections::default();
    let conditions = Conditions::default();
    let mut level = Level::new(
        &stage.world,
        &conditions,
        &mut sections,
        &mut rng,
        &mut loot,
    );
    level.sky = Sky {
        darkness: vector["darkness"].as_u64().unwrap_or(0) as u8,
        rain: vector["rain"] == true,
        ..Sky::default()
    };
    level.given_light = Some(Given {
        pos,
        raw: light[0],
        raw_above: light[1],
        block: light[2],
    });
    let accepted = act(&mut level, vector, pos);
    let drops = dropped(&level);
    if let Some(accepted) = accepted
        && vector["accepted"] != accepted
    {
        return Err(format!("retour {accepted}"));
    }
    if let Some(wanted) = vector["drops"].as_array()
        && *wanted != drops
    {
        return Err(format!("butin {drops:?} au lieu de {wanted:?}"));
    }
    let (found, wanted) = (stage.changes(), expected(vector));
    let differs = if vector["cut_diff"] == true {
        !wanted.is_subset(&found)
    } else {
        wanted != found
    };
    if differs {
        let missing: Vec<_> = wanted.difference(&found).take(6).collect();
        let extra: Vec<_> = found.difference(&wanted).take(6).collect();
        return Err(format!("manque {missing:?}, en trop {extra:?}"));
    }
    let (steps, wanted) = (steps_taken(seed, &rng), vector["steps"].as_u64());
    if steps != wanted {
        return Err(format!("{steps:?} pas de tirage au lieu de {wanted:?}"));
    }
    Ok(())
}

fn is_known(vector: &Value) -> bool {
    !UNTOLD.contains(&vector["family"].as_str().unwrap())
}

#[test]
fn official_cases_replay() {
    let vectors = read_all();
    let known: Vec<&Value> = vectors.iter().filter(|vector| is_known(vector)).collect();
    let failures: Vec<String> = known
        .iter()
        .filter_map(|vector| {
            let error = replay(vector).err()?;
            let blocks = vector["blocks"].to_string();
            let blocks: String = blocks.chars().take(300).collect();
            Some(format!(
                "{} {} graine {} : {error}\n    {blocks}",
                vector["family"], vector["action"], vector["seed"]
            ))
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} echecs sur {}\n{}",
        failures.len(),
        known.len(),
        failures.join("\n")
    );
    assert_eq!(known.len(), 219);
}

#[test]
fn computed_light_matches_the_official_one() {
    let mut settled = 0;
    for vector in read_all() {
        let stage = Stage::of(&vector);
        let at = numbers(&vector["pos"]);
        let pos = BlockPos {
            x: at[0],
            y: at[1],
            z: at[2],
        };
        let (mut rng, mut loot) = (Lcg::from_seed(0), Xoroshiro::from_seed(0));
        let mut sections = TickingSections::default();
        let conditions = Conditions::default();
        let mut level = Level::new(
            &stage.world,
            &conditions,
            &mut sections,
            &mut rng,
            &mut loot,
        );
        let found = [
            level.light(pos, Reading::Raw, 1),
            level.light(pos.offset(0, 1, 0), Reading::Raw, 1),
            level.light(pos, Reading::Block, 1),
        ];
        let wanted: Vec<u8> = numbers(&vector["light"]).iter().map(|&l| l as u8).collect();
        let family = vector["family"].as_str().unwrap();
        assert_eq!(found[2], wanted[2], "{family}");
        if FRESHLY_LIT.contains(&family) {
            assert_eq!(found[..], wanted[..], "{family}");
            settled += 1;
        }
    }
    assert_eq!(settled, 110);
}

#[test]
fn every_state_is_read() {
    let wheat = read_state("wheat[age=4]");
    assert_eq!(super::kinds::number(wheat, "age"), 4);
    assert_eq!(
        block_of_state(i32::from(wheat)),
        block_id_of_name("minecraft:wheat").unwrap()
    );
}
