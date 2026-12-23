use std::collections::BTreeSet;

use verdigris_protocol::spawns::{BiomeSpawns, SpawnGroup, biome_spawns};
use verdigris_protocol::{BlockPos, WORLD_MIN_Y, World, chebyshev, chunk_coord, surface_height};

use super::super::arrival::{Band, Moment, join};
use super::super::creature::{Creature, wrap};
use super::super::habitat::{choose, has_room, head_count, is_pasture};
use super::super::random::Random;
use super::super::species::{CHICKEN, COW, PIG, SHEEP, Species};
use super::super::terrain::{Ground, Terrain, is_clear, traits};
use super::lodging::ChunkPos;
use super::{Creatures, Store};
use crate::presence::distance_squared;
use crate::registry::PlayerRegistry;
use crate::simulation::level::Level;
use crate::simulation::probe;
use crate::simulation::sky::Sky;
use crate::spawn_position;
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
    members: &'static [&'static Species],
    groups: fn(&BiomeSpawns) -> &[SpawnGroup],
    suits: fn(&mut Level<'_>, BlockPos, &mut Random) -> bool,
}

static CATEGORIES: [Category; 1] = [Category {
    cap: 10,
    period: 400,
    reach: 128.0,
    members: &[&COW, &PIG, &SHEEP, &CHICKEN],
    groups: |spawns| &spawns.creature,
    suits: |level, feet, _| is_pasture(level, feet),
}];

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
    respawn: Option<[f64; 3]>,
    moment: Moment,
}

impl Site<'_, '_> {
    fn distance(&self, pos: [f64; 3]) -> Option<f64> {
        let away = self.crowd.onlookers.iter();
        let nearest = away
            .map(|onlooker| distance_squared(onlooker.pos, pos))
            .reduce(f64::min)?;
        let at_respawn = self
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
            .filter(|creature| category.members.contains(&creature.species))
            .map(|creature| chunk_of(creature.pos))
            .collect()
    }

    fn populate(&mut self, world: &World, crowd: &Crowd, time: i64, moment: Moment) {
        let around = crowd.neighborhood();
        let mut chunks = crowd.hosted(world, &around);
        inhabit(world, &chunks);
        let mut due = Vec::new();
        let timely = CATEGORIES.iter().filter(|it| time % it.period == 0);
        for category in timely.filter(|_| self.wild) {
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
        let respawn = world.is_chunk_loaded(0, 0).then(|| {
            let [x, y, z] = spawn_position(world);
            [x, y + 0.5, z]
        });
        probe(world, |level| {
            let mut site = Site {
                world: level.world(),
                ground: Ground::new(level.world(), Sky::default()),
                level,
                crowd,
                respawn,
                moment,
            };
            for chunk in chunks {
                for (category, tally) in &mut due {
                    if crowd.has_quota(chunk, category.cap, tally) {
                        self.attempt(&mut site, category, tally, chunk);
                    }
                }
            }
        });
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
        let Some(column) = site.world.loaded_chunk(chunk.0, chunk.1) else {
            return;
        };
        let top = surface_height(
            &column.lock().unwrap(),
            (x & 15) as usize,
            (z & 15) as usize,
        );
        let y = WORLD_MIN_Y + self.dice.bounded(i32::from(top) + 1);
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
                    let mut members = category.members.iter().copied();
                    let Some(species) = members.find(|member| member.name == group.entity) else {
                        break;
                    };
                    elected = Some(species);
                    species
                }
            };
            if distance > category.reach * category.reach
                || !has_room(site.level, feet)
                || !(category.suits)(site.level, feet, &mut self.dice)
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
        let mut touched = Vec::new();
        self.herd.around(&bounds, &mut touched);
        if !touched.is_empty() {
            return false;
        }
        let feet @ [x, y, z] = creature.feet();
        let biome = site.level.biome(BlockPos { x, y, z });
        let setting = site.moment.setting(site.world, feet, biome);
        let mount = join(&mut creature, band, &setting, &mut self.rng, &mut self.dice);
        let added = self.add(creature).is_some();
        if let Some(mount) = mount {
            self.add(mount);
        }
        added
    }
}

impl Creatures {
    pub(super) fn populate(&self, registry: &PlayerRegistry, world: &World) {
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
        let crowd = Crowd {
            onlookers,
            view: registry.distances().view,
        };
        let time = registry.time_snapshot().0;
        let moment = Moment::now(registry);
        self.lock().populate(world, &crowd, time, moment);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use serde_json::Value;
    use verdigris_protocol::default_state_of_name;

    use super::*;
    use crate::presence::scene::scene;

    const FAR: i32 = 10;
    const NIGHTS: &str = include_str!("../../../../../tests-data/creature-nights.json");

    fn wild(places: &[[f64; 3]]) -> (PlayerRegistry, World) {
        let (mut registry, world, _channels) = scene(places.len() as i32);
        registry.creatures.go_wild();
        registry.creatures.lock().dice = Random::seeded(5);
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

    fn rounds(registry: &PlayerRegistry, world: &World, count: usize) -> Vec<Creature> {
        for _ in 0..count {
            registry.creatures.populate(registry, world);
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
        assert_eq!(store.homes(&CATEGORIES[0]).len(), 2);
        store.herd.get_mut(0).unwrap().care.kept = true;
        assert_eq!(store.homes(&CATEGORIES[0]), [(0, 0)]);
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
            assert_eq!(
                born.is_empty(),
                name != "minecraft:poppy",
                "{height} {name}"
            );
        }
    }

    #[test]
    fn la_reapparition_du_monde_reste_degagee() {
        let (registry, world) = wild(&[[60.5, -60.0, 0.5]]);
        for creature in rounds(&registry, &world, 40) {
            let away = distance_squared(creature.pos, [0.5, -59.5, 0.5]);
            assert!(away >= 24.0 * 24.0, "{:?}", creature.pos);
        }
        assert!(!herd(&registry).is_empty());
    }
}
