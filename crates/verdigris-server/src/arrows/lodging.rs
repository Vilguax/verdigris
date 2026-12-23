use std::collections::{HashMap, HashSet};

use tracing::warn;
use verdigris_protocol::{World, chunk_coord};

use super::record::{Record, stamp_of, write};
use super::{Arrows, Store};
use crate::creatures::Muster;
use crate::creatures::lodging::{ChunkPos, Lodged, Lodging, settle};
use crate::creatures::record::Stamp;

#[derive(Default)]
pub(crate) struct Claim {
    linked: HashSet<ChunkPos>,
    residents: HashMap<ChunkPos, Vec<(i32, Stamp)>>,
}

impl Store {
    fn claim(&self, world: &World, whole: bool) -> Claim {
        let mut claim = Claim::default();
        for (&id, link) in &self.arrows {
            let [x, _, z] = link.arrow.body.pos;
            let here = (chunk_coord(x), chunk_coord(z));
            let stamp = stamp_of(&link.arrow);
            link.lodging
                .claim(world, here, (&stamp, whole), &mut claim.linked);
            claim.residents.entry(here).or_default().push((id, stamp));
        }
        for (x, z) in &self.emptied {
            world.mark_dirty(*x, *z);
        }
        claim
    }
}

impl Arrows {
    pub(crate) fn adopt(&self, strays: Vec<(ChunkPos, Record)>) {
        if strays.is_empty() {
            return;
        }
        let mut store = self.lock();
        let links = store.arrows.values();
        let mut known: HashSet<u128> = links.map(|link| link.presence.uuid()).collect();
        for (home, record) in strays {
            if record.uuid.is_some_and(|uuid| !known.insert(uuid)) {
                warn!(chunk = ?home, "flèche déjà présente, écartée");
                store.emptied.insert(home);
                continue;
            }
            let stamp = stamp_of(&record.arrow);
            let Some(link) = store.add(record.arrow, record.weapon, record.owner, 0) else {
                continue;
            };
            if let Some(uuid) = record.uuid {
                link.presence.identify(uuid);
            }
            link.lodging = Lodging::at(home, stamp, record.rest);
        }
    }

    pub(crate) fn claim(&self, world: &World, whole: bool) -> Claim {
        self.lock().claim(world, whole)
    }

    pub(crate) fn lodge(&self, claim: Claim, muster: &mut Muster) {
        let store = self.lock();
        muster.linked.extend(claim.linked);
        for (x, z, column) in &mut muster.columns {
            let residents = claim.residents.get(&(*x, *z));
            for &(id, stamp) in residents.into_iter().flatten() {
                if let Some(bytes) = store.arrows.get(&id).and_then(write) {
                    column.creatures.push(bytes);
                    muster.arrows.insert(id, ((*x, *z), stamp));
                }
            }
        }
    }

    pub(crate) fn settle(&self, lodged: Lodged, written: &HashSet<ChunkPos>) {
        let mut store = self.lock();
        let Store {
            arrows, emptied, ..
        } = &mut *store;
        let guests = arrows.iter_mut().map(|(&id, link)| (id, &mut link.lodging));
        settle(guests, lodged, written, emptied);
    }
}
