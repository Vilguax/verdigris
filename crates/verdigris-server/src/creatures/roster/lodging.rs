use std::collections::{HashMap, HashSet};

use tracing::warn;
use verdigris_protocol::nbtfile::Compound;
use verdigris_protocol::{ChunkColumn, World, chunk_coord};

use super::super::random::Random;
use super::super::record::{Record, Stamp, read, write};
use super::{Creatures, Link, Store};
use crate::arrows;
use crate::teleport::next_rand;

pub(crate) type ChunkPos = (i32, i32);

pub(crate) type Lodged = HashMap<i32, (ChunkPos, Stamp)>;

#[derive(Debug, Default)]
pub(crate) struct Lodging {
    home: Option<ChunkPos>,
    stamp: Stamp,
    pub(crate) rest: Compound,
}

impl Lodging {
    pub(crate) fn at(home: ChunkPos, stamp: Stamp, rest: Compound) -> Self {
        Lodging {
            home: Some(home),
            stamp,
            rest,
        }
    }

    pub(crate) fn home(&self) -> Option<ChunkPos> {
        self.home
    }

    pub(crate) fn claim(
        &self,
        world: &World,
        here: ChunkPos,
        (stamp, whole): (&Stamp, bool),
        linked: &mut HashSet<ChunkPos>,
    ) {
        if !world.is_chunk_loaded(here.0, here.1) {
            world.chunk(here.0, here.1);
        }
        match self.home {
            Some(home) if home == here => {
                if !self.stamp.matches(stamp, whole) {
                    world.mark_dirty(here.0, here.1);
                }
            }
            Some(home) => {
                linked.extend([home, here]);
                world.mark_dirty(home.0, home.1);
                world.mark_dirty(here.0, here.1);
            }
            None => world.mark_dirty(here.0, here.1),
        }
    }
}

pub(crate) fn settle<'a>(
    guests: impl Iterator<Item = (i32, &'a mut Lodging)>,
    mut lodged: Lodged,
    written: &HashSet<ChunkPos>,
    emptied: &mut HashSet<ChunkPos>,
) {
    lodged.retain(|_, (home, _)| written.contains(home));
    emptied.retain(|chunk| !written.contains(chunk));
    for (id, lodging) in guests {
        if let Some((home, stamp)) = lodged.remove(&id) {
            lodging.home = Some(home);
            lodging.stamp = stamp;
        }
    }
    emptied.extend(lodged.into_values().map(|(home, _)| home));
}

#[derive(Default)]
pub(crate) struct Muster {
    pub(crate) columns: Vec<(i32, i32, ChunkColumn)>,
    pub(crate) linked: HashSet<ChunkPos>,
    pub(crate) arrows: Lodged,
    lodged: Lodged,
}

impl Muster {
    pub(crate) fn of_blocks(world: &World) -> Self {
        Muster {
            columns: world.take_dirty(),
            ..Muster::default()
        }
    }
}

impl Store {
    pub(super) fn adopt(&mut self, world: &World) -> Vec<(ChunkPos, arrows::Record)> {
        let mut strays = Vec::new();
        let mut arrivals: Vec<(ChunkPos, Vec<Vec<u8>>)> = world.settlers().drain().collect();
        if arrivals.is_empty() {
            return strays;
        }
        arrivals.sort_unstable_by_key(|(home, _)| *home);
        let mut known: HashSet<u128> = self.links.iter().map(|link| link.presence.uuid()).collect();
        for (home, creatures) in arrivals {
            for bytes in creatures {
                let dice = Random::seeded(next_rand(&mut self.rng) as i64);
                let Some(record) = read(&bytes, dice.clone()) else {
                    if let Some(arrow) = arrows::read(&bytes, dice) {
                        strays.push((home, arrow));
                        continue;
                    }
                    warn!(chunk = ?home, "créature illisible, écartée");
                    self.emptied.insert(home);
                    continue;
                };
                if record.uuid.is_some_and(|uuid| known.contains(&uuid)) {
                    warn!(chunk = ?home, "créature déjà présente, écartée");
                    self.emptied.insert(home);
                    continue;
                }
                let Record {
                    creature,
                    uuid,
                    rest,
                } = record;
                let stamp = Stamp::of(&creature);
                if self.add(creature).is_none() {
                    continue;
                }
                if let Some(link) = self.links.last_mut() {
                    if let Some(uuid) = uuid {
                        link.presence.identify(uuid);
                    }
                    known.insert(link.presence.uuid());
                    link.lodging = Lodging::at(home, stamp, rest);
                }
            }
        }
        strays
    }

    pub(super) fn part_with_the_gone(&mut self) {
        let gone = self.links.iter().filter(|link| link.gone);
        self.emptied
            .extend(gone.filter_map(|link| link.lodging.home));
    }

    fn muster(&mut self, world: &World, whole: bool) -> Muster {
        let mut linked = HashSet::new();
        let mut lodged = HashMap::new();
        let mut residents: HashMap<ChunkPos, Vec<(usize, Stamp)>> = HashMap::new();
        for (slot, link) in self.links.iter().enumerate() {
            let Some(creature) = self.herd.get(slot) else {
                continue;
            };
            let here = (chunk_coord(creature.pos[0]), chunk_coord(creature.pos[2]));
            let stamp = Stamp::of(creature);
            residents.entry(here).or_default().push((slot, stamp));
            link.lodging
                .claim(world, here, (&stamp, whole), &mut linked);
        }
        for (x, z) in &self.emptied {
            world.mark_dirty(*x, *z);
        }
        let mut columns = world.take_dirty();
        for (x, z, column) in &mut columns {
            for &(slot, stamp) in residents.get(&(*x, *z)).into_iter().flatten() {
                let Some(Link {
                    presence, lodging, ..
                }) = self.links.get(slot)
                else {
                    continue;
                };
                let bytes = self
                    .herd
                    .get(slot)
                    .and_then(|creature| write(creature, Some(presence.uuid()), &lodging.rest));
                if let Some(bytes) = bytes {
                    column.creatures.push(bytes);
                    lodged.insert(presence.id(), ((*x, *z), stamp));
                }
            }
        }
        Muster {
            columns,
            linked,
            lodged,
            ..Muster::default()
        }
    }
}

impl Creatures {
    pub(crate) fn muster(&self, world: &World, whole: bool) -> Muster {
        self.lock().muster(world, whole)
    }

    pub(crate) fn settle(&self, muster: Muster, written: &HashSet<ChunkPos>) {
        let mut store = self.lock();
        let Store { links, emptied, .. } = &mut *store;
        let guests = links
            .iter_mut()
            .map(|link| (link.presence.id(), &mut link.lodging));
        settle(guests, muster.lodged, written, emptied);
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use verdigris_protocol::FlatGenerator;

    use super::*;
    use crate::arrows::Arrows;
    use crate::saving::write_out;
    use crate::storage::{ChunkStore, DiskLoader};

    const EAST_EDGE: [f64; 3] = [15.5, -60.0, 0.5];
    const NEXT_DOOR: [f64; 3] = [17.25, -60.0, 0.5];

    fn folder() -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "verdigris-lodging-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    struct House {
        store: Arc<ChunkStore>,
        world: World,
        creatures: Creatures,
        arrows: Arrows,
    }

    impl House {
        fn open(dir: &Path) -> Self {
            let store = Arc::new(ChunkStore::new(dir));
            store.finish_lot().unwrap();
            let loader = DiskLoader::new(Arc::clone(&store));
            let generator = FlatGenerator::new().unwrap();
            House {
                store,
                world: World::with_loader(Box::new(generator), Box::new(loader)),
                creatures: Creatures::new(),
                arrows: Arrows::new(),
            }
        }

        fn wake(&self, chunks: &[ChunkPos]) -> Vec<(u128, [f64; 3])> {
            for (x, z) in chunks {
                self.world.chunk(*x, *z);
            }
            self.creatures.lock().adopt(&self.world);
            self.inhabitants()
        }

        fn inhabitants(&self) -> Vec<(u128, [f64; 3])> {
            let store = self.creatures.lock();
            let links = store.links.iter().enumerate();
            links
                .map(|(slot, link)| (link.presence.uuid(), store.herd.get(slot).unwrap().pos))
                .collect()
        }

        fn alter(&self, act: impl FnOnce(&mut super::super::Creature)) {
            act(self.creatures.lock().herd.get_mut(0).unwrap());
        }

        fn save(&self, whole: bool) -> (usize, usize) {
            let muster = self.creatures.muster(&self.world, whole);
            let homes = Some((&self.creatures, &self.arrows));
            write_out(&self.world, &self.store, homes, muster)
        }

        fn drop_all(&self) {
            let mut store = self.creatures.lock();
            for link in &mut store.links {
                link.gone = true;
            }
            store.part_with_the_gone();
            store.herd.retain(|_| false);
            store.links.clear();
        }
    }

    #[test]
    fn une_creature_revient_au_meme_endroit_avec_le_meme_identifiant() {
        let dir = folder();
        let house = House::open(&dir);
        house.wake(&[(0, 0)]);
        house.creatures.spawn("minecraft:cow", EAST_EDGE).unwrap();
        house.alter(|cow| cow.marks.coat.skin = 0);
        let before = house.inhabitants();
        assert_eq!(house.save(true), (1, 0));
        let house = House::open(&dir);
        assert_eq!(house.wake(&[(0, 0)]), before);
        house.alter(|cow| assert_eq!(cow.marks.coat.skin, 0));
    }

    #[test]
    fn passer_d_un_chunk_a_l_autre_ne_perd_ni_ne_double() {
        let dir = folder();
        let house = House::open(&dir);
        house.wake(&[(0, 0), (1, 0)]);
        house.creatures.spawn("minecraft:pig", EAST_EDGE).unwrap();
        assert_eq!(house.save(false), (1, 0));
        house.alter(|pig| pig.pos = NEXT_DOOR);
        assert_eq!(house.save(false), (2, 0));
        let uuid = house.inhabitants()[0].0;
        assert!(House::open(&dir).wake(&[(0, 0)]).is_empty());
        let reopened = House::open(&dir).wake(&[(0, 0), (1, 0)]);
        assert_eq!(reopened, [(uuid, NEXT_DOOR)]);
        house.alter(|pig| pig.pos = EAST_EDGE);
        assert_eq!(house.save(false), (2, 0));
        let reopened = House::open(&dir).wake(&[(0, 0), (1, 0)]);
        assert_eq!(reopened, [(uuid, EAST_EDGE)]);
    }

    #[test]
    fn une_creature_immobile_ne_fait_rien_ecrire_avant_l_arret() {
        let dir = folder();
        let house = House::open(&dir);
        house.creatures.spawn("minecraft:cow", EAST_EDGE).unwrap();
        assert_eq!(house.save(false), (1, 0));
        house.alter(|cow| cow.age = -3);
        assert_eq!(house.save(false), (1, 0));
        house.alter(|cow| cow.age = -2);
        assert_eq!(house.save(false), (0, 0));
        assert_eq!(house.save(true), (1, 0));
        assert_eq!(house.save(true), (0, 0));
        let house = House::open(&dir);
        house.wake(&[(0, 0)]);
        house.alter(|cow| assert_eq!(cow.age, -2));
        assert_eq!(house.save(true), (0, 0));
    }

    #[test]
    fn une_creature_partie_ne_revient_pas() {
        let dir = folder();
        let house = House::open(&dir);
        house.creatures.spawn("minecraft:cow", EAST_EDGE).unwrap();
        house.save(false);
        house.drop_all();
        assert_eq!(house.save(false), (1, 0));
        assert_eq!(house.save(true), (0, 0));
        assert!(House::open(&dir).wake(&[(0, 0)]).is_empty());
    }

    #[test]
    fn une_creature_partie_pendant_l_ecriture_est_effacee_au_tour_suivant() {
        let dir = folder();
        let house = House::open(&dir);
        house.creatures.spawn("minecraft:cow", EAST_EDGE).unwrap();
        let muster = house.creatures.muster(&house.world, false);
        house.drop_all();
        let homes = Some((&house.creatures, &house.arrows));
        let written = write_out(&house.world, &house.store, homes, muster);
        assert_eq!(written, (1, 0));
        assert_eq!(house.save(false), (1, 0));
        assert!(House::open(&dir).wake(&[(0, 0)]).is_empty());
    }

    #[test]
    fn des_creatures_pas_encore_adoptees_restent_dans_leur_chunk() {
        let dir = folder();
        let house = House::open(&dir);
        house.creatures.spawn("minecraft:cow", EAST_EDGE).unwrap();
        let before = house.inhabitants();
        house.save(false);
        let house = House::open(&dir);
        house.world.set_state(3, -60, 3, 1);
        assert_eq!(house.save(false), (1, 0));
        assert_eq!(House::open(&dir).wake(&[(0, 0)]), before);
        assert_eq!(crate::flush_dirty(&house.world, &house.store), 0);
        house.world.set_state(3, -60, 3, 0);
        assert_eq!(crate::flush_dirty(&house.world, &house.store), 1);
        assert_eq!(House::open(&dir).wake(&[(0, 0)]), before);
    }

    #[test]
    fn un_identifiant_deja_present_n_entre_qu_une_fois() {
        let dir = folder();
        let house = House::open(&dir);
        house.creatures.spawn("minecraft:cow", EAST_EDGE).unwrap();
        let muster = house.creatures.muster(&house.world, false);
        let (_, _, column) = &muster.columns[0];
        house.store.save_chunk(0, 0, column).unwrap();
        house.store.save_chunk(1, 0, column).unwrap();
        let house = House::open(&dir);
        assert_eq!(house.wake(&[(0, 0), (1, 0)]).len(), 1);
        assert_eq!(house.save(false), (1, 0));
        assert!(House::open(&dir).wake(&[(1, 0)]).is_empty());
        assert_eq!(House::open(&dir).wake(&[(0, 0)]).len(), 1);
    }

    #[test]
    fn un_disque_en_panne_garde_tout_pour_le_tour_suivant() {
        let dir = folder();
        let house = House::open(&dir);
        house.wake(&[(0, 0), (1, 0)]);
        house.creatures.spawn("minecraft:pig", EAST_EDGE).unwrap();
        house.save(false);
        house.alter(|pig| pig.pos = NEXT_DOOR);
        let wall = house.store.chunk_path(1, 0);
        std::fs::create_dir_all(wall.join("bouchon")).unwrap();
        assert_eq!(house.save(false), (2, 0));
        assert!(dir.join("chunks.lot").exists());
        house.alter(|pig| pig.pos[1] = -59.5);
        assert_eq!(house.save(false), (0, 1));
        std::fs::remove_dir_all(&wall).unwrap();
        assert_eq!(house.save(false), (1, 0));
        assert!(!dir.join("chunks.lot").exists());
        let found = House::open(&dir).wake(&[(0, 0), (1, 0)]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, [NEXT_DOOR[0], -59.5, NEXT_DOOR[2]]);
    }
}
