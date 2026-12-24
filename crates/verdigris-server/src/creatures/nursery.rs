use std::sync::Arc;

use verdigris_protocol::nbtfile::Compound;
use verdigris_protocol::spawns::{SpawnGroup, biome_spawns, highest_spawn_chance};
use verdigris_protocol::{
    BlockPos, ChunkColumn, ChunkGenerator, WORLD_MAX_Y, WORLD_MIN_Y, World, ground_height,
};
use verdigris_worldgen::lcg::Lcg;
use verdigris_worldgen::xoroshiro::Xoroshiro;

use super::arrival::arrive;
use super::coat::Climate;
use super::creature::{Creature, wrap};
use super::habitat::{choose, has_room, head_count, is_pasture};
use super::random::Random;
use super::record::write;
use super::species::{COW, species_of_name};
use super::terrain::{Ground, is_clear, unlit};
use crate::item_physics::cell;
use crate::rules::{GameRules, Rule};
use crate::simulation::level::Level;
use crate::simulation::probe;

const TRIES: usize = 4;
const STRAY: i32 = 5;
const REGION_DICE: &str = "minecraft:worldgen_region_random";

pub(crate) struct Peopled {
    pub(crate) generator: Box<dyn ChunkGenerator>,
    pub(crate) rules: Arc<GameRules>,
}

impl ChunkGenerator for Peopled {
    fn generate(&self, x: i32, z: i32) -> ChunkColumn {
        let mut column = self.generator.generate(x, z);
        if !self.rules.allows(Rule::SpawnMobs) {
            column.creatures.clear();
        }
        column
    }
}

struct Alone(ChunkColumn);

impl ChunkGenerator for Alone {
    fn generate(&self, _: i32, _: i32) -> ChunkColumn {
        self.0.clone()
    }
}

struct Nursery<'a, 'w, B> {
    column: &'a ChunkColumn,
    level: &'a mut Level<'w>,
    ground: Ground<'w>,
    corner: [i32; 2],
    biome: B,
    dice: Random,
    birth: Xoroshiro,
    born: Vec<Creature>,
}

fn chunk_dice(seed: i64, corner: [i32; 2]) -> Random {
    let mut source = Lcg::from_seed(seed);
    let [across, along] = corner.map(|side| i64::from(side).wrapping_mul(source.next_long() | 1));
    Random::seeded(across.wrapping_add(along) ^ seed)
}

fn birth_dice(seed: i64, [x, z]: [i32; 2]) -> Xoroshiro {
    Xoroshiro::from_seed(seed)
        .fork_positional()
        .from_hash_of(REGION_DICE)
        .fork_positional()
        .at(x, 0, z)
}

impl<B: Fn(BlockPos) -> u16> Nursery<'_, '_, B> {
    fn astray(&mut self, from: [i32; 2]) -> [i32; 2] {
        from.map(|side| side + self.dice.bounded(STRAY) - self.dice.bounded(STRAY))
    }

    fn inside(&self, place: [i32; 2]) -> bool {
        (0..2).all(|axis| (0..16).contains(&(place[axis] - self.corner[axis])))
    }

    fn rear(&mut self, group: &SpawnGroup) {
        let count = head_count(group, &mut self.dice);
        let start = self.corner.map(|side| side + self.dice.bounded(16));
        let mut place = start;
        let mut first = true;
        for _ in 0..count {
            for _ in 0..TRIES {
                let [x, z] = place.map(|side| (side & 15) as usize);
                let y = WORLD_MIN_Y + i32::from(ground_height(self.column, x, z));
                let [x, z] = place;
                let settled = if has_room(self.level, BlockPos { x, y, z }) {
                    if !self.settle(group, [x, y, z], first) {
                        continue;
                    }
                    first = false;
                    true
                } else {
                    false
                };
                place = self.astray(place);
                while !self.inside(place) {
                    place = self.astray(start);
                }
                if settled {
                    break;
                }
            }
        }
    }

    fn settle(&mut self, group: &SpawnGroup, [x, y, z]: [i32; 3], first: bool) -> bool {
        let known = species_of_name(&group.entity);
        let species = known.unwrap_or(&COW);
        let width = f64::from(species.adult.width);
        let held = |side: i32, corner: i32| {
            f64::from(side).clamp(f64::from(corner) + width, f64::from(corner + 16) - width)
        };
        let pos = [
            held(x, self.corner[0]),
            f64::from(y),
            held(z, self.corner[1]),
        ];
        let mut creature = Creature::new(species, pos, 0.0, Random::seeded(0));
        let feet = BlockPos {
            x: cell(pos[0]),
            y,
            z: cell(pos[2]),
        };
        if !is_clear(&self.ground, &creature.bounds()) || !is_pasture(self.level, feet) {
            return false;
        }
        creature.turn(wrap(self.dice.float() * 360.0));
        if known.is_some() {
            let climate = Climate::of((self.biome)(feet));
            arrive(&mut creature, climate, first, &mut self.birth);
            self.born.push(creature);
        }
        true
    }
}

pub(crate) fn populate(
    column: &mut ChunkColumn,
    seed: i64,
    chunk: (i32, i32),
    biome: impl Fn(BlockPos) -> u16,
) {
    let corner = [chunk.0 << 4, chunk.1 << 4];
    let mut dice = chunk_dice(seed, corner);
    let mut roll = dice.float();
    if roll >= highest_spawn_chance() {
        return;
    }
    let [x, z] = corner;
    let home = biome(BlockPos {
        x,
        y: WORLD_MAX_Y,
        z,
    });
    let Some(spawns) = biome_spawns(home).filter(|spawns| !spawns.creature.is_empty()) else {
        return;
    };
    let world = World::new(Box::new(Alone(column.clone())));
    world.chunk(chunk.0, chunk.1);
    let born = probe(&world, |level| {
        let mut nursery = Nursery {
            column,
            ground: Ground::new(level.world(), &unlit),
            level,
            corner,
            biome,
            dice,
            birth: birth_dice(seed, corner),
            born: Vec::new(),
        };
        while roll < spawns.chance {
            if let Some(group) = choose(&spawns.creature, &mut nursery.dice) {
                nursery.rear(group);
            }
            roll = nursery.dice.float();
        }
        nursery.born
    });
    let written = born
        .iter()
        .filter_map(|creature| write(creature, None, &Compound::new()));
    column.creatures.extend(written);
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use verdigris_worldgen::WorldGenerator;

    use super::super::coat::{Attire, SKINS};
    use super::super::record::read;
    use super::*;
    use crate::decoration::DecoratedGenerator;
    use crate::generator::GenMetrics;
    use crate::storage::{ChunkStore, DiskLoader};

    const NURSERIES: &str = include_str!("../../../../tests-data/creature-nurseries.json");

    const OTHER_PLANTS: [(i32, i32); 6] = [
        (-28, 154),
        (-27, 155),
        (201, 356),
        (217, 84),
        (238, 339),
        (331, -269),
    ];
    const OTHER_SPECIES: [(i32, i32); 2] = [(-161, 203), (91, 42)];

    #[derive(Debug, PartialEq)]
    struct Newborn {
        name: String,
        pos: [f64; 3],
        yaw: f32,
        skin: Option<String>,
        tone: Option<String>,
        wool: Option<i64>,
        age: i64,
        left_handed: bool,
        reach: f64,
    }

    impl Newborn {
        fn expected(row: &Value) -> Self {
            let number = |at: usize| row[at].as_str().unwrap().parse::<f64>().unwrap();
            let text = |at: usize| {
                let text = row[at].as_str().unwrap();
                (!text.is_empty()).then(|| text.to_owned())
            };
            Newborn {
                name: text(0).unwrap(),
                pos: [number(1), number(2), number(3)],
                yaw: wrap(number(4) as f32),
                skin: text(5),
                tone: text(6),
                wool: row[7].as_i64(),
                age: row[8].as_i64().unwrap(),
                left_handed: row[9] == 1,
                reach: number(10),
            }
        }

        fn found(bytes: &[u8]) -> Self {
            let record = read(bytes, Random::seeded(0)).unwrap();
            assert_eq!(record.uuid, None);
            let creature = record.creature;
            let coat = creature.marks.coat;
            let (skin, tone, wool) = match &creature.species.attire {
                Attire::Skinned { tones, .. } => (
                    Some(SKINS[usize::from(coat.skin)].to_owned()),
                    Some(tones[usize::from(coat.tone)].to_owned()),
                    None,
                ),
                Attire::Woolly => (None, None, Some(i64::from(coat.wool))),
                Attire::Bare => (None, None, None),
            };
            Newborn {
                name: creature.species.name.replace("minecraft:", ""),
                pos: creature.pos,
                yaw: creature.yaw,
                skin,
                tone,
                wool,
                age: i64::from(creature.age),
                left_handed: creature.marks.left_handed,
                reach: creature.stretched().unwrap(),
            }
        }
    }

    fn place(value: &Value) -> (i32, i32) {
        let side = |at: usize| value[at].as_i64().unwrap() as i32;
        (side(0), side(1))
    }

    fn sorted(mut born: Vec<Newborn>) -> Vec<Newborn> {
        born.sort_by(|one, other| one.reach.total_cmp(&other.reach));
        born
    }

    fn decorated(seed: i64) -> DecoratedGenerator {
        let generator = Arc::new(WorldGenerator::new(seed).unwrap());
        let metrics = Arc::new(GenMetrics::default());
        DecoratedGenerator::new(generator, seed, metrics).unwrap()
    }

    fn strays(wanted: impl Fn((i32, i32)) -> bool) -> (usize, Vec<(i32, i32)>) {
        let truth: Value = serde_json::from_str(NURSERIES).unwrap();
        let seed = truth["seed"].as_i64().unwrap();
        let generator = decorated(seed);
        let peopled = truth["peopled"].as_array().unwrap().iter();
        let peopled = peopled.map(|entry| {
            let creatures = entry["creatures"].as_array().unwrap();
            let creatures = creatures.iter().map(Newborn::expected).collect();
            (place(&entry["chunk"]), sorted(creatures))
        });
        let others = truth["others"].as_array().unwrap().iter();
        let others = others.map(|chunk| (place(chunk), Vec::new()));
        let mut seen = 0;
        let mut strays = Vec::new();
        for (chunk, expected) in peopled.chain(others).filter(|(chunk, _)| wanted(*chunk)) {
            let column = generator.generate(chunk.0, chunk.1);
            let found = column.creatures.iter();
            let found = sorted(found.map(|bytes| Newborn::found(bytes)).collect());
            seen += found.len();
            if found != expected {
                strays.push(chunk);
            }
        }
        (seen, strays)
    }

    #[test]
    fn les_troupeaux_de_vanilla_naissent_aux_memes_endroits() {
        let some = [(-177, -88), (-176, -90), (90, 42), (216, 86), (-176, -89)];
        assert_eq!(strays(|chunk| some.contains(&chunk)), (16, Vec::new()));
    }

    #[test]
    fn un_chunk_deja_sur_le_disque_ne_recoit_pas_de_troupeau() {
        const PASTURE: (i32, i32) = (90, 42);
        let name = format!("verdigris-nursery-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let store = Arc::new(ChunkStore::new(&dir));
        for expected in [4, 0] {
            let loader = DiskLoader::new(Arc::clone(&store));
            let generator = decorated(crate::generator::DEFAULT_SEED);
            let world = World::with_loader(Box::new(generator), Box::new(loader));
            let column = world.chunk(PASTURE.0, PASTURE.1);
            let settlers = world.settlers().get(&PASTURE).map_or(0, Vec::len);
            assert_eq!(settlers, expected);
            let column = column.lock().unwrap();
            store.save_chunk(PASTURE.0, PASTURE.1, &column).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[ignore = "plus de mille chunks : lancer avec --ignored"]
    fn les_troupeaux_de_vanilla_sont_tous_la() {
        let (seen, mut strays) = strays(|_| true);
        strays.sort_unstable();
        let mut known = [&OTHER_PLANTS[..], &OTHER_SPECIES[..]].concat();
        known.sort_unstable();
        assert_eq!((seen, strays), (79, known));
    }

    #[test]
    fn un_chunk_neuf_reste_desert_sans_la_regle_des_apparitions() {
        let mut column = ChunkColumn::empty(0);
        column.creatures.push(vec![1]);
        for allowed in [true, false] {
            let rules = Arc::new(GameRules::default());
            rules.set(Rule::SpawnMobs, allowed.into());
            let generator = Box::new(Alone(column.clone()));
            let peopled = Peopled { generator, rules };
            assert_eq!(peopled.generate(0, 0).creatures.is_empty(), !allowed);
        }
    }
}
