use std::collections::BTreeSet;

use verdigris_protocol::spawns::{BiomeSpawns, SpawnGroup, biome_spawns};
use verdigris_protocol::{BlockPos, WORLD_MIN_Y, World, chebyshev, chunk_coord};

use super::super::arrival::{Band, Moment, join};
use super::super::creature::{Creature, wrap};
use super::super::habitat::{choose, has_room, head_count, is_dark, is_pasture};
use super::super::random::Random;
use super::super::species::{Nature, Species, species_of_name};
use super::super::terrain::{Ground, Terrain, is_clear, is_dry, traits, unlit};
use super::lodging::ChunkPos;
use super::{Creatures, Store};
use crate::difficulty::Difficulty;
use crate::presence::distance_squared;
use crate::registry::PlayerRegistry;
use crate::rules::Rule;
use crate::simulation::level::Level;
use crate::teleport::next_rand;

const NEIGHBORHOOD: i32 = 8;
const LONE_NEIGHBORHOOD: usize = 289;
const HOSTING: f64 = 128.0;
const TOO_CLOSE: f64 = 24.0;
const GROUPS: usize = 3;
const CLUSTER: usize = 4;
const STEP: i32 = 6;
const WRITTEN_EVERY: i64 = 6000;

struct Category {
    cap: usize,
    period: i64,
    reach: f64,
    nature: Nature,
    groups: fn(&'static BiomeSpawns) -> &'static [SpawnGroup],
}

static MONSTERS: Category = Category {
    cap: 70,
    period: 1,
    reach: 128.0,
    nature: Nature::Monster,
    groups: |spawns| &spawns.monster,
};

static ANIMALS: Category = Category {
    cap: 10,
    period: 400,
    reach: 128.0,
    nature: Nature::Animal,
    groups: |spawns| &spawns.creature,
};

static CATEGORIES: [&Category; 2] = [&MONSTERS, &ANIMALS];

impl Category {
    fn is_due(&self, time: i64, moment: &Moment) -> bool {
        let allowed = match self.nature {
            Nature::Animal => moment.rules.allows(Rule::SpawnMobs),
            Nature::Monster => {
                moment.rules.spawns_monsters() && moment.difficulty != Difficulty::Peaceful
            }
        };
        time % self.period == 0 && allowed
    }

    fn suits(&self, site: &mut Site<'_, '_>, feet: BlockPos, dice: &mut Random) -> bool {
        match self.nature {
            Nature::Animal => is_pasture(site.level, feet),
            Nature::Monster => is_dark(site.level, feet, site.moment.gloom, dice),
        }
    }
}

struct Onlooker {
    pos: [f64; 3],
    simulation: i32,
}

impl Onlooker {
    fn chunk(&self) -> ChunkPos {
        chunk_of(self.pos)
    }

    fn hosts(&self, chunk: ChunkPos) -> bool {
        let away = [(chunk.0, self.pos[0]), (chunk.1, self.pos[2])]
            .map(|(side, pos)| f64::from(side * 16 + 8) - pos);
        away[0] * away[0] + away[1] * away[1] < HOSTING * HOSTING
    }
}

struct Crowd {
    onlookers: Vec<Onlooker>,
    view: i32,
    respawn: Option<[f64; 3]>,
}

impl Crowd {
    fn neighborhood(&self) -> BTreeSet<ChunkPos> {
        let mut chunks = BTreeSet::new();
        for (x, z) in self.onlookers.iter().map(Onlooker::chunk) {
            for near in x - NEIGHBORHOOD..=x + NEIGHBORHOOD {
                chunks.extend((z - NEIGHBORHOOD..=z + NEIGHBORHOOD).map(|z| (near, z)));
            }
        }
        chunks
    }

    fn hosted(&self, world: &World, around: &BTreeSet<ChunkPos>) -> Vec<ChunkPos> {
        let near = around.iter().copied();
        near.filter(|chunk| self.onlookers.iter().any(|it| it.hosts(*chunk)))
            .filter(|chunk| self.simulates(*chunk) && world.is_chunk_loaded(chunk.0, chunk.1))
            .collect()
    }

    fn simulates(&self, chunk: ChunkPos) -> bool {
        self.onlookers
            .iter()
            .any(|onlooker| chebyshev(onlooker.chunk(), chunk) <= onlooker.simulation)
    }

    fn sees(&self, chunk: ChunkPos) -> bool {
        self.onlookers
            .iter()
            .any(|onlooker| chebyshev(onlooker.chunk(), chunk) <= self.view)
    }

    fn has_quota(&self, chunk: ChunkPos, cap: usize, tally: &[usize]) -> bool {
        let shares = self.onlookers.iter().zip(tally);
        shares
            .filter(|(onlooker, _)| onlooker.hosts(chunk))
            .any(|(_, count)| *count < cap)
    }

    fn record(&self, chunk: ChunkPos, tally: &mut [usize]) {
        for (onlooker, count) in self.onlookers.iter().zip(tally) {
            *count += usize::from(onlooker.hosts(chunk));
        }
    }
}

struct Site<'a, 'w> {
    world: &'w World,
    level: &'a mut Level<'w>,
    ground: Ground<'w>,
    crowd: &'a Crowd,
    moment: Moment,
}

impl Site<'_, '_> {
    fn distance(&self, pos: [f64; 3]) -> Option<f64> {
        let away = self.crowd.onlookers.iter();
        let nearest = away
            .map(|onlooker| distance_squared(onlooker.pos, pos))
            .reduce(f64::min)?;
        let at_respawn = self
            .crowd
            .respawn
            .is_some_and(|at| distance_squared(at, pos) < TOO_CLOSE * TOO_CLOSE);
        let chunk = chunk_of(pos);
        let open = nearest > TOO_CLOSE * TOO_CLOSE
            && !at_respawn
            && self.crowd.simulates(chunk)
            && self.world.is_chunk_loaded(chunk.0, chunk.1);
        open.then_some(nearest)
    }
}

fn chunk_of(pos: [f64; 3]) -> ChunkPos {
    (chunk_coord(pos[0]), chunk_coord(pos[2]))
}

fn inhabit(world: &World, chunks: &[ChunkPos]) {
    for (x, z) in chunks {
        let Some(column) = world.loaded_chunk(*x, *z) else {
            continue;
        };
        let mut column = column.lock().unwrap();
        column.inhabited = column.inhabited.saturating_add(1);
        let shift = i64::from(x.wrapping_mul(31).wrapping_add(*z));
        let due = column.inhabited.wrapping_add(shift) % WRITTEN_EVERY == 0;
        drop(column);
        if due {
            world.mark_dirty(*x, *z);
        }
    }
}

impl Store {
    fn homes(&self, category: &Category) -> Vec<ChunkPos> {
        (0..self.herd.len())
            .filter_map(|slot| self.herd.get(slot))
            .filter(|creature| !creature.care.kept)
            .filter(|creature| creature.species.nature == category.nature)
            .map(|creature| chunk_of(creature.pos))
            .collect()
    }

    fn populate(
        &mut self,
        level: &mut Level<'_>,
        crowd: &Crowd,
        categories: &[&'static Category],
        time: i64,
        moment: Moment,
    ) {
        let world = level.world();
        let around = crowd.neighborhood();
        let mut chunks = crowd.hosted(world, &around);
        inhabit(world, &chunks);
        let mut due = Vec::new();
        let timely = categories.iter().copied();
        for category in timely.filter(|it| self.wild && it.is_due(time, &moment)) {
            let homes = self.homes(category);
            let loaded = homes.iter().filter(|home| crowd.sees(**home)).count();
            if loaded < category.cap * around.len() / LONE_NEIGHBORHOOD {
                let mut tally = vec![0; crowd.onlookers.len()];
                for home in homes {
                    crowd.record(home, &mut tally);
                }
                due.push((category, tally));
            }
        }
        if due.is_empty() {
            return;
        }
        for last in (2..=chunks.len()).rev() {
            chunks.swap(last - 1, self.dice.bounded(last as i32) as usize);
        }
        let mut site = Site {
            world,
            ground: Ground::new(world, &unlit),
            level,
            crowd,
            moment,
        };
        for chunk in chunks {
            for (category, tally) in &mut due {
                if crowd.has_quota(chunk, category.cap, tally) {
                    self.attempt(&mut site, category, tally, chunk);
                }
            }
        }
    }

    fn attempt(
        &mut self,
        site: &mut Site<'_, '_>,
        category: &Category,
        tally: &mut [usize],
        chunk: ChunkPos,
    ) {
        let x = chunk.0 * 16 + self.dice.bounded(16);
        let z = chunk.1 * 16 + self.dice.bounded(16);
        let Some(top) = site.level.surface(x, z) else {
            return;
        };
        let y = WORLD_MIN_Y + self.dice.bounded(top - WORLD_MIN_Y + 1);
        if y == WORLD_MIN_Y || traits(site.ground.state([x, y, z])).stifling {
            return;
        }
        let mut born = 0;
        for _ in 0..GROUPS {
            born += self.gather(site, category, tally, [x, y, z], CLUSTER - born);
            if born == CLUSTER {
                return;
            }
        }
    }

    fn gather(
        &mut self,
        site: &mut Site<'_, '_>,
        category: &Category,
        tally: &mut [usize],
        [mut x, y, mut z]: [i32; 3],
        room: usize,
    ) -> usize {
        let mut wanted = (self.dice.float() * 4.0).ceil() as i32;
        let (mut tried, mut born) = (0, 0);
        let mut elected = None;
        let mut band = Band::default();
        while tried < wanted && born < room {
            tried += 1;
            x += self.dice.bounded(STEP) - self.dice.bounded(STEP);
            z += self.dice.bounded(STEP) - self.dice.bounded(STEP);
            let pos = [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5];
            let Some(distance) = site.distance(pos) else {
                continue;
            };
            let feet = BlockPos { x, y, z };
            let species = match elected {
                Some(species) => species,
                None => {
                    let spawns = biome_spawns(site.level.biome(feet));
                    let groups = spawns.map_or(&[][..], category.groups);
                    let Some(group) = choose(groups, &mut self.dice) else {
                        break;
                    };
                    wanted = head_count(group, &mut self.dice);
                    let Some(species) = species_of_name(&group.entity) else {
                        break;
                    };
                    elected = Some(species);
                    species
                }
            };
            if distance > category.reach * category.reach
                || !has_room(site.level, feet)
                || !category.suits(site, feet, &mut self.dice)
            {
                continue;
            }
            if self.bear(site, species, pos, &mut band) {
                site.crowd.record(chunk_of(pos), tally);
                born += 1;
            }
        }
        born
    }

    fn bear(
        &mut self,
        site: &mut Site<'_, '_>,
        species: &'static Species,
        pos: [f64; 3],
        band: &mut Band,
    ) -> bool {
        let own = Random::seeded(next_rand(&mut self.rng) as i64);
        let mut creature = Creature::new(species, pos, 0.0, own);
        let bounds = creature.bounds();
        if !is_clear(&site.ground, &bounds) {
            return false;
        }
        creature.turn(wrap(self.dice.float() * 360.0));
        if !is_dry(&site.ground, &bounds) {
            return false;
        }
        let mut touched = Vec::new();
        self.herd.around(&bounds, &mut touched);
        if !touched.is_empty() {
            return false;
        }
        let feet @ [x, y, z] = creature.feet();
        let biome = site.level.biome(BlockPos { x, y, z });
        let setting = site.moment.setting(site.world, feet, biome);
        let partner = join(&mut creature, band, &setting, &mut self.rng, &mut self.dice);
        self.enter(creature, partner).is_some()
    }
}

impl Creatures {
    pub(super) fn populate(
        &self,
        registry: &PlayerRegistry,
        level: &mut Level<'_>,
        moment: Moment,
    ) {
        let onlookers: Vec<Onlooker> = registry.with_watchers(|watchers| {
            let present = watchers.iter().filter(|watcher| watcher.attracts_orbs);
            present
                .map(|watcher| Onlooker {
                    pos: [watcher.x, watcher.y, watcher.z],
                    simulation: watcher.simulation_distance,
                })
                .collect()
        });
        if onlookers.is_empty() {
            return;
        }
        let world = level.world();
        let settled = registry.known_spawn().or_else(|| {
            let ready = world.is_chunk_loaded(0, 0);
            ready.then(|| registry.world_spawn(world))
        });
        let crowd = Crowd {
            onlookers,
            view: registry.distances().view,
            respawn: settled.map(|point| point.middle()),
        };
        let time = registry.time_snapshot().0;
        self.lock()
            .populate(level, &crowd, &CATEGORIES, time, moment);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashSet};
    use std::sync::{Arc, LazyLock};
    use std::time::Instant;

    use serde_json::Value;
    use verdigris_protocol::{default_state_of_name, plains_biome_id};
    use verdigris_worldgen::WorldGenerator;

    use super::*;
    use crate::creatures::species::{CREEPER, SKELETON, SPIDER, ZOMBIE};
    use crate::decoration::DecoratedGenerator;
    use crate::generator::{DEFAULT_SEED, GenMetrics};
    use crate::presence::scene::scene;
    use crate::simulation::{TickingSections, probe, probe_with};
    use crate::weather::Sort;

    const FAR: i32 = 10;
    const NIGHTS: &str = include_str!("../../../../../tests-data/creature-nights.json");
    const SPIDER_NIGHTS: &str = include_str!("../../../../../tests-data/spider-nights.json");
    const SKELETON_NIGHTS: &str = include_str!("../../../../../tests-data/skeleton-nights.json");
    const CREEPER_NIGHTS: &str = include_str!("../../../../../tests-data/creeper-nights.json");
    const WATCHER: [f64; 3] = [40.5, -60.0, 8.5];

    fn wild(places: &[[f64; 3]]) -> (PlayerRegistry, World) {
        let (mut registry, world, _channels) = scene(places.len() as i32);
        registry.creatures.go_wild();
        let mut store = registry.creatures.lock();
        (store.dice, store.rng) = (Random::seeded(5), 5);
        drop(store);
        for (index, [x, y, z]) in places.iter().enumerate() {
            registry.set_position(index as u128 + 1, *x, *y, *z, true);
            let middle = chunk_of([*x, *y, *z]);
            for dx in -FAR..=FAR {
                for dz in -FAR..=FAR {
                    world.chunk(middle.0 + dx, middle.1 + dz);
                }
            }
        }
        (registry, world)
    }

    fn herd(registry: &PlayerRegistry) -> Vec<Creature> {
        let store = registry.creatures.lock();
        let slots = 0..store.herd.len();
        slots
            .filter_map(|slot| store.herd.get(slot).cloned())
            .collect()
    }

    fn clear(registry: &PlayerRegistry) {
        let mut store = registry.creatures.lock();
        store.herd.retain(|_| false);
        store.links.clear();
    }

    fn rounds(registry: &PlayerRegistry, world: &World, count: usize) -> Vec<Creature> {
        for _ in 0..count {
            let moment = Moment::now(registry);
            probe(world, |level| {
                level.sky = moment.sky;
                registry.creatures.populate(registry, level, moment);
            });
        }
        herd(registry)
    }

    const MIDDLE: [f64; 3] = [0.5, -60.0, 0.5];

    #[test]
    fn la_plaine_se_peuple_jusqu_au_plafond() {
        let (registry, world) = wild(&[MIDDLE]);
        let born = rounds(&registry, &world, 40);
        assert!((10..=13).contains(&born.len()), "{}", born.len());
        assert_eq!(rounds(&registry, &world, 20).len(), born.len());
        let mut cells = HashSet::new();
        for creature in &born {
            let [x, y, z] = creature.pos;
            assert_eq!((x.rem_euclid(1.0), y, z.rem_euclid(1.0)), (0.5, -60.0, 0.5));
            let away = distance_squared(creature.pos, MIDDLE);
            assert!(away > 24.0 * 24.0 && away <= 128.0 * 128.0, "{away}");
            assert!(creature.stretched().is_some());
            assert!(cells.insert(creature.feet()));
        }
        let kinds: HashSet<&str> = born.iter().map(|creature| creature.species.name).collect();
        assert!(kinds.len() > 1, "{kinds:?}");
    }

    #[test]
    fn un_animal_retenu_ne_compte_pas_dans_le_plafond() {
        let (registry, _world) = wild(&[MIDDLE]);
        for x in [1.5, 4.5] {
            let pos = [x, -60.0, 0.5];
            registry.creatures.spawn("minecraft:cow", pos).unwrap();
        }
        let mut store = registry.creatures.lock();
        assert_eq!(store.homes(&ANIMALS).len(), 2);
        assert_eq!(store.homes(&MONSTERS), []);
        store.herd.get_mut(0).unwrap().care.kept = true;
        assert_eq!(store.homes(&ANIMALS), [(0, 0)]);
    }

    #[test]
    fn le_temps_habite_se_compte_dans_les_memes_chunks_que_le_jar() {
        let nights: Value = serde_json::from_str(NIGHTS).unwrap();
        let mut total = 0;
        for case in nights["homes"].as_array().unwrap() {
            let player = &case["players"][0];
            let [x, z] = [0, 1].map(|side| player[side].as_f64().unwrap());
            let (registry, world) = wild(&[[x, -60.0, z]]);
            if player[2].as_bool().unwrap() {
                registry.set_gamemode(1, 3);
            }
            rounds(&registry, &world, 3);
            let from = case["from"].as_i64().unwrap() as i32;
            let rows = case["rows"].as_str().unwrap().split(' ');
            let mut lived = BTreeSet::new();
            for (row, z) in rows.zip(from..) {
                let marks = row.chars().zip(from..);
                lived.extend(marks.filter(|(mark, _)| *mark == '#').map(|(_, x)| (x, z)));
            }
            let whole = (-15..=15).flat_map(|x| (-15..=15).map(move |z| (x, z)));
            let counted = whole.filter(|(x, z)| {
                let column = world.loaded_chunk(*x, *z);
                let time = column.map_or(0, |column| column.lock().unwrap().inhabited);
                assert!(time == 0 || time == 3, "{time}");
                time == 3
            });
            assert_eq!(counted.collect::<BTreeSet<_>>(), lived, "{case}");
            total += lived.len();
        }
        assert_eq!(total, 796);
    }

    #[test]
    fn le_temps_habite_s_ecrit_toutes_les_cinq_minutes_sans_a_coup() {
        let world = World::flat().unwrap();
        let chunks: Vec<ChunkPos> = (-8..=8)
            .flat_map(|x| (-8..=8).map(move |z| (x, z)))
            .collect();
        for (x, z) in &chunks {
            world.chunk(*x, *z);
        }
        world.take_dirty();
        let mut written = Vec::new();
        for _ in 0..WRITTEN_EVERY {
            inhabit(&world, &chunks);
            let saved = world.take_dirty();
            assert!(saved.len() <= 1, "{}", saved.len());
            written.extend(saved.into_iter().map(|(x, z, _)| (x, z)));
        }
        written.sort();
        assert_eq!(written, chunks);
    }

    #[test]
    fn un_essai_tous_les_quatre_cents_ticks() {
        let (registry, world) = wild(&[MIDDLE]);
        for time in 1..=800 {
            assert_eq!(registry.tick_time().0, time);
            let before = herd(&registry).len();
            let after = rounds(&registry, &world, 1).len();
            assert!(after == before || time % 400 == 0, "tick {time}");
        }
        assert!(!herd(&registry).is_empty());
    }

    #[test]
    fn deux_joueurs_eloignes_ont_chacun_leur_part() {
        let there = [1000.5, -60.0, 0.5];
        let (registry, world) = wild(&[MIDDLE, there]);
        let born = rounds(&registry, &world, 40);
        assert!(born.len() >= 20, "{}", born.len());
        assert_eq!(rounds(&registry, &world, 20).len(), born.len());
        for pos in [MIDDLE, there] {
            let onlooker = Onlooker {
                pos,
                simulation: 10,
            };
            let hosted = born.iter().filter(|it| onlooker.hosts(chunk_of(it.pos)));
            let hosted = hosted.count();
            assert!((7..=13).contains(&hosted), "{hosted}");
        }
    }

    #[test]
    fn un_spectateur_ou_un_monde_sans_reglage_ne_fait_rien_naitre() {
        let (registry, world) = wild(&[MIDDLE]);
        registry.set_gamemode(1, 3);
        assert!(rounds(&registry, &world, 40).is_empty());
        let (registry, world, _channels) = scene(1);
        assert!(rounds(&registry, &world, 40).is_empty());
    }

    #[test]
    fn les_monstres_viennent_la_nuit_sauf_en_paisible() {
        for (value, some) in [(Difficulty::Easy, true), (Difficulty::Peaceful, false)] {
            let (registry, world) = wild(&[MIDDLE]);
            registry.set_overworld_time(18_000);
            registry.update_difficulty(|state| {
                state.value = value;
                true
            });
            let born = rounds(&registry, &world, 5);
            let monsters = born.iter().any(|it| it.species.nature == Nature::Monster);
            assert_eq!(monsters, some, "{value:?}");
        }
    }

    #[test]
    fn chaque_regle_d_apparition_retient_les_siens() {
        for (rule, expected) in [
            (None, [true, true]),
            (Some(Rule::SpawnMonsters), [true, false]),
            (Some(Rule::SpawnMobs), [false, false]),
        ] {
            let (registry, world) = wild(&[MIDDLE]);
            registry.set_overworld_time(18_000);
            if let Some(rule) = rule {
                registry.rules.set(rule, 0);
            }
            let born = rounds(&registry, &world, 20);
            let of = |nature| born.iter().any(|born| born.species.nature == nature);
            assert_eq!([Nature::Animal, Nature::Monster].map(of), expected);
        }
    }

    #[test]
    fn il_faut_de_l_herbe_de_la_lumiere_et_de_la_place() {
        let block = |name: &str| default_state_of_name(name).unwrap() as u16;
        for (height, name) in [
            (-61, "minecraft:stone"),
            (-60, "minecraft:poppy"),
            (-60, "minecraft:rail"),
            (-60, "minecraft:water"),
            (-58, "minecraft:stone"),
        ] {
            let (registry, world) = wild(&[MIDDLE]);
            for x in -FAR * 16..(FAR + 1) * 16 {
                for z in -FAR * 16..(FAR + 1) * 16 {
                    world.place_state(BlockPos { x, y: height, z }, block(name), 0);
                }
            }
            let born = rounds(&registry, &world, 10);
            let of = |nature| born.iter().any(|born| born.species.nature == nature);
            let [animals, monsters] = [Nature::Animal, Nature::Monster].map(of);
            assert_eq!(animals, name == "minecraft:poppy", "{height} {name}");
            assert_eq!(monsters, height == -58, "{height} {name}");
        }
    }

    fn only(species: &Species) -> Vec<SpawnGroup> {
        let spawns = biome_spawns(plains_biome_id().unwrap() as u16).unwrap();
        let mut groups = spawns.monster.clone();
        groups.retain(|group| group.entity == species.name);
        groups
    }

    static ZOMBIES: LazyLock<Vec<SpawnGroup>> = LazyLock::new(|| only(&ZOMBIE));
    static SPIDERS: LazyLock<Vec<SpawnGroup>> = LazyLock::new(|| only(&SPIDER));
    static SKELETONS: LazyLock<Vec<SpawnGroup>> = LazyLock::new(|| only(&SKELETON));
    static CREEPERS: LazyLock<Vec<SpawnGroup>> = LazyLock::new(|| only(&CREEPER));

    static ONLY_ZOMBIES: Category = Category {
        groups: |_| &ZOMBIES,
        ..MONSTERS
    };

    static ONLY_SPIDERS: Category = Category {
        groups: |_| &SPIDERS,
        ..MONSTERS
    };

    static ONLY_SKELETONS: Category = Category {
        groups: |_| &SKELETONS,
        ..MONSTERS
    };

    static ONLY_CREEPERS: Category = Category {
        groups: |_| &CREEPERS,
        ..MONSTERS
    };

    fn lamps(world: &World) {
        let state = |name: &str| default_state_of_name(name).unwrap() as u16;
        let (glowstone, stone) = (state("minecraft:glowstone"), state("minecraft:stone"));
        for (x, z) in (-140..=220_i32).flat_map(|x| (-170..=190_i32).map(move |z| (x, z))) {
            if x.rem_euclid(20) == 0 && z.rem_euclid(20) == 0 {
                world.place_state(BlockPos { x, y: -61, z }, glowstone, 0);
            } else if x.rem_euclid(20) == 10 && z.rem_euclid(5) != 0 {
                for y in -60..=-58 {
                    world.place_state(BlockPos { x, y, z }, stone, 0);
                }
            }
        }
    }

    fn spread(counts: &str) -> BTreeMap<i32, f64> {
        let pairs = counts.split_terminator(' ');
        let pairs = pairs.map(|pair| pair.split_once(':').unwrap());
        pairs
            .map(|(key, count)| (key.parse().unwrap(), count.parse().unwrap()))
            .collect()
    }

    fn moments(spread: &BTreeMap<i32, f64>) -> [f64; 2] {
        let whole: f64 = spread.values().sum();
        let mean = |of: &dyn Fn(f64) -> f64| {
            let parts = spread
                .iter()
                .map(|(&key, count)| of(f64::from(key)) * count);
            parts.sum::<f64>() / whole
        };
        let middle = mean(&|key| key);
        [middle, mean(&|key| (key - middle).powi(2)).sqrt()]
    }

    fn assert_alike(name: &str, ours: &BTreeMap<i32, f64>, theirs: &BTreeMap<i32, f64>) {
        let [mine, whole] = [ours, theirs].map(|spread| spread.values().sum::<f64>());
        for key in ours.keys().chain(theirs.keys()) {
            let [mine_at, whole_at] = [ours, theirs].map(|spread| spread.get(key).unwrap_or(&0.0));
            let part = (mine_at + whole_at) / (mine + whole);
            let slack = 5.0 * (part * (1.0 / mine + 1.0 / whole)).sqrt() + 1.0 / mine;
            let away = (mine_at / mine - whole_at / whole).abs();
            assert!(away <= slack, "{name} {key} : {mine_at} contre {whole_at}");
        }
    }

    fn broods(
        registry: &PlayerRegistry,
        world: &World,
        category: &'static Category,
        ticks: usize,
        mut each: impl FnMut(&[Creature]),
    ) {
        let moment = Moment::now(registry);
        let crowd = Crowd {
            onlookers: vec![Onlooker {
                pos: WATCHER,
                simulation: FAR,
            }],
            view: FAR,
            respawn: Some([0.5, -59.5, 0.5]),
        };
        let kinds = (category.groups)(biome_spawns(plains_biome_id().unwrap() as u16).unwrap());
        let probed = |one: &&Creature| kinds.iter().any(|kind| kind.entity == one.species.name);
        let store = &mut *registry.creatures.lock();
        for _ in 0..ticks {
            probe(world, |level| {
                level.sky = moment.sky;
                store.populate(level, &crowd, &[category], 1, moment);
            });
            let born: Vec<Creature> = (0..store.herd.len())
                .filter_map(|slot| store.herd.get(slot).filter(probed).cloned())
                .collect();
            each(&born);
            store.herd.retain(|_| false);
            store.links.clear();
        }
    }

    fn compare_nights(source: &str, category: &'static Category, ticks: usize) {
        let nights: Value = serde_json::from_str(source).unwrap();
        for night in nights["scenes"].as_array().unwrap() {
            let name = night["name"].as_str().unwrap();
            let (registry, world) = wild(&[WATCHER]);
            registry.set_overworld_time(night["clock"].as_i64().unwrap());
            if night["thunder"] == true {
                registry.settle_weather(Sort::Thunder);
            }
            if name == "lampes" {
                lamps(&world);
            }
            let moment = Moment::now(&registry);
            assert_eq!(u64::from(moment.sky.darkness), night["darkness"]);
            let [mut distance, mut height, mut crowds] = [(); 3].map(|()| BTreeMap::new());
            broods(&registry, &world, category, ticks, |born| {
                let monsters = born
                    .iter()
                    .filter(|it| it.species.nature == category.nature);
                let mut count = 0;
                for monster in monsters {
                    let away = distance_squared(monster.pos, WATCHER).sqrt() as i32;
                    *distance.entry(away / 8 * 8).or_default() += 1.0;
                    *height.entry(monster.feet()[1]).or_default() += 1.0;
                    count += 1;
                }
                *crowds.entry(count).or_default() += 1.0;
            });
            let told = |key: &str| spread(night[key].as_str().unwrap());
            let theirs = told("per_tick");
            let ([mean, wide], [wanted, wanted_wide]) = (moments(&crowds), moments(&theirs));
            println!("{name} : {mean:.2} ± {wide:.2}, jar {wanted:.2} ± {wanted_wide:.2}");
            let slack = 4.0 * wanted_wide / (ticks as f64).sqrt();
            assert!((mean - wanted).abs() <= slack, "{name} {mean} {wanted}");
            assert!((wide - wanted_wide).abs() <= 2.0 * slack, "{name} {wide}");
            if wanted > 0.0 {
                assert_alike(name, &distance, &told("distance"));
                assert_alike(name, &height, &told("height"));
            }
        }
    }

    #[test]
    fn les_nuits_ressemblent_a_celles_du_jar() {
        compare_nights(NIGHTS, &ONLY_ZOMBIES, 60);
        compare_nights(SPIDER_NIGHTS, &ONLY_SPIDERS, 60);
        compare_nights(SKELETON_NIGHTS, &ONLY_SKELETONS, 60);
        compare_nights(CREEPER_NIGHTS, &ONLY_CREEPERS, 60);
    }

    #[test]
    #[ignore = "4 000 ticks par nuit comme sur le jar, a lancer en release"]
    fn les_nuits_ressemblent_a_celles_du_jar_sur_4000_ticks() {
        compare_nights(NIGHTS, &ONLY_ZOMBIES, 4000);
        compare_nights(SPIDER_NIGHTS, &ONLY_SPIDERS, 4000);
        compare_nights(SKELETON_NIGHTS, &ONLY_SKELETONS, 4000);
        compare_nights(CREEPER_NIGHTS, &ONLY_CREEPERS, 4000);
    }

    fn compare_ponds(source: &str, category: &'static Category) -> [usize; 2] {
        let told: Value = serde_json::from_str(source).unwrap();
        let ponds = &told["ponds"];
        let rows: Vec<Vec<u32>> = serde_json::from_value(ponds["around"].clone()).unwrap();
        let step = rows.len() as i32;
        let (registry, world) = wild(&[WATCHER]);
        registry.set_overworld_time(18_000);
        let water = default_state_of_name("minecraft:water").unwrap() as u16;
        for (x, z) in (-90..=170_i32).flat_map(|x| (-122..=138_i32).map(move |z| (x, z))) {
            if x.rem_euclid(step) == 0 && z.rem_euclid(step) == 0 {
                world.place_state(BlockPos { x, y: -60, z }, water, 0);
            }
        }
        let mut around = vec![vec![0; rows.len()]; rows.len()];
        let (mut together, mut count, mut ridden) = (0, 0, 0);
        broods(&registry, &world, category, 60, |born| {
            count += born.len();
            ridden += born.iter().filter(|one| one.is_ridden()).count();
            for one in born {
                let [x, _, z] = one.feet().map(|side| side.rem_euclid(step) as usize);
                around[z][x] += 1;
                let touches = |other: &&Creature| other.bounds().intersects(&one.bounds());
                together += born.iter().filter(touches).count() - 1;
            }
        });
        assert_eq!(together, ponds["overlapping"]);
        let bare = |rows: &[Vec<u32>]| -> Vec<Vec<bool>> {
            let row = |row: &Vec<u32>| row.iter().map(|count| *count == 0).collect();
            rows.iter().map(row).collect()
        };
        assert_eq!(bare(&around), bare(&rows), "{around:?}");
        [count, ridden]
    }

    #[test]
    fn un_monstre_ne_nait_ni_dans_l_eau_ni_contre_un_autre() {
        let [spiders, ridden] = compare_ponds(SPIDER_NIGHTS, &ONLY_SPIDERS);
        assert!(
            spiders > 2_000 && (15..=80).contains(&ridden),
            "{ridden} sur {spiders}"
        );
        assert_eq!(compare_ponds(SKELETON_NIGHTS, &ONLY_SKELETONS)[1], 0);
        assert_eq!(compare_ponds(CREEPER_NIGHTS, &ONLY_CREEPERS)[1], 0);
    }

    fn measured(world: &World, registry: &PlayerRegistry, sections: &mut TickingSections) {
        const TICKS: usize = 600;
        for (name, clock) in [("nuit", 18_000), ("jour", 6_000)] {
            registry.set_overworld_time(clock);
            for _ in 0..200 {
                registry.tick_time();
                registry.creatures.tick(registry, world, sections);
            }
            let [mut births, mut whole] = [Vec::new(), Vec::new()];
            for _ in 0..TICKS {
                registry.tick_time();
                let moment = Moment::now(registry);
                let start = Instant::now();
                probe_with(world, sections, |level| {
                    level.sky = moment.sky;
                    registry.creatures.populate(registry, level, moment);
                });
                births.push(start.elapsed().as_secs_f64() * 1000.0);
                let start = Instant::now();
                registry.creatures.tick(registry, world, sections);
                whole.push(start.elapsed().as_secs_f64() * 1000.0);
            }
            let there = herd(registry).len();
            for (part, mut costs) in [("naissances", births), ("tick entier", whole)] {
                costs.sort_by(f64::total_cmp);
                println!(
                    "  {name}, {there} creatures, {part} : moyenne {:.3} ms, mediane {:.3} ms, 99e centile {:.3} ms",
                    costs.iter().sum::<f64>() / TICKS as f64,
                    costs[TICKS / 2],
                    costs[TICKS * 99 / 100]
                );
            }
        }
    }

    #[test]
    #[ignore = "mesure de temps, a lancer en release"]
    fn cout_des_naissances() {
        for players in [1, 10] {
            for generated in [false, true] {
                let (mut registry, flat, _channels) = scene(players);
                registry.creatures.go_wild();
                let world = if generated {
                    let generator = Arc::new(WorldGenerator::new(DEFAULT_SEED).unwrap());
                    let metrics = Arc::new(GenMetrics::default());
                    let decorated = DecoratedGenerator::new(generator, DEFAULT_SEED, metrics);
                    World::new(Box::new(decorated.unwrap()))
                } else {
                    flat
                };
                let mut sections = TickingSections::default();
                for index in 0..players {
                    let [x, z] = [index % 4 * 160 + 200, index / 4 * 160 + 200];
                    let middle = (x >> 4, z >> 4);
                    for dx in -FAR..=FAR {
                        for dz in -FAR..=FAR {
                            let chunk = (middle.0 + dx, middle.1 + dz);
                            let column = world.chunk(chunk.0, chunk.1);
                            sections.survey(chunk, &column.lock().unwrap());
                        }
                    }
                    let top = probe(&world, |level| level.surface(x, z)).unwrap();
                    let [x, y, z] = [x, top, z].map(f64::from);
                    registry.set_position(index as u128 + 1, x + 0.5, y, z + 0.5, true);
                }
                println!("{players} joueur(s), terrain genere {generated}");
                measured(&world, &registry, &mut sections);
            }
        }
    }

    #[test]
    fn la_reapparition_du_monde_reste_degagee() {
        let (registry, world) = wild(&[[60.5, -60.0, 0.5]]);
        registry.set_overworld_time(18_000);
        for _ in 0..5 {
            let born = rounds(&registry, &world, 8);
            assert!(born.len() >= MONSTERS.cap, "{}", born.len());
            for creature in born {
                let away = distance_squared(creature.pos, [0.5, -59.5, 0.5]);
                assert!(away >= 24.0 * 24.0, "{:?}", creature.pos);
            }
            clear(&registry);
        }
    }

    #[test]
    fn un_monstre_loin_de_tous_mais_en_vue_compte_dans_le_plafond_global() {
        for (others, some) in [(MONSTERS.cap - 1, true), (MONSTERS.cap, false)] {
            let (registry, world) = wild(&[MIDDLE]);
            registry.set_overworld_time(18_000);
            for z in 0..others {
                let pos = [150.5, -60.0, z as f64 - 35.5];
                registry.creatures.spawn(ZOMBIE.name, pos).unwrap();
            }
            rounds(&registry, &world, 1);
            let count = registry.creatures.lock().homes(&MONSTERS).len();
            assert_eq!(count > others, some, "{others} {count}");
        }
    }
}
