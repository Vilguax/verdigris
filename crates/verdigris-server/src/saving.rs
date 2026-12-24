use std::collections::HashSet;
use std::io;
use std::sync::Arc;

use tokio::task::{JoinHandle, spawn_blocking};
use tracing::{error, info, warn};
use verdigris_protocol::World;

use crate::arrows::Arrows;
use crate::creatures::{Creatures, Muster};
use crate::registry::PlayerRegistry;
use crate::storage::ChunkStore;

pub(crate) fn write_out(
    world: &World,
    store: &ChunkStore,
    homes: Option<(&Creatures, &Arrows)>,
    mut muster: Muster,
) -> (usize, usize) {
    let mut written = HashSet::new();
    let mut failed = 0;
    let mut settle = |batch: &[(i32, i32, _)], saved: io::Result<()>| {
        for (x, z, _) in batch {
            match &saved {
                Ok(()) => {
                    written.insert((*x, *z));
                }
                Err(err) => {
                    error!(x, z, erreur = %err, "écriture de chunk échouée, remis en attente");
                    world.mark_dirty(*x, *z);
                    failed += 1;
                }
            }
        }
    };
    let columns = std::mem::take(&mut muster.columns);
    if let Err(err) = store.finish_lot() {
        settle(&columns, Err(err));
        return (0, failed.max(1));
    }
    let (lot, alone): (Vec<_>, Vec<_>) = columns
        .into_iter()
        .partition(|(x, z, _)| muster.linked.contains(&(*x, *z)));
    if !lot.is_empty() {
        settle(&lot, store.save_lot(&lot));
    }
    for (x, z, column) in alone {
        let saved = store.save_chunk(x, z, &column);
        settle(&[(x, z, column)], saved);
    }
    if let Some((creatures, arrows)) = homes {
        arrows.settle(std::mem::take(&mut muster.arrows), &written);
        creatures.settle(muster, &written);
    }
    info!(chunks_ecrits = written.len(), "flush");
    (written.len(), failed)
}

impl PlayerRegistry {
    fn save_ledgers(&self) -> usize {
        let saved = [
            ("séquences aléatoires", self.sequences.save()),
            ("règles", self.rules.save()),
            ("météo", self.save_weather()),
            ("heure", self.save_clocks()),
            ("niveau", self.save_level()),
        ];
        let failed = saved.into_iter().filter_map(|(what, saved)| {
            let err = saved.err()?;
            error!(quoi = what, erreur = %err, "écriture des données du monde échouée");
            Some(())
        });
        failed.count()
    }
}

pub(crate) struct Saver {
    world: Arc<World>,
    store: Arc<ChunkStore>,
    players: Arc<PlayerRegistry>,
    running: Option<JoinHandle<usize>>,
}

impl Saver {
    pub(crate) fn new(
        world: &Arc<World>,
        store: &Arc<ChunkStore>,
        players: &Arc<PlayerRegistry>,
    ) -> Self {
        Saver {
            world: Arc::clone(world),
            store: Arc::clone(store),
            players: Arc::clone(players),
            running: None,
        }
    }

    fn write(&self, whole: bool) -> JoinHandle<usize> {
        let (world, store) = (Arc::clone(&self.world), Arc::clone(&self.store));
        let players = Arc::clone(&self.players);
        let claim = players.arrows.claim(&world, whole);
        let mut muster = players.creatures.muster(&world, whole);
        players.arrows.lodge(claim, &mut muster);
        spawn_blocking(move || {
            let homes = Some((&players.creatures, &players.arrows));
            let failed = write_out(&world, &store, homes, muster).1;
            failed + players.save_ledgers()
        })
    }

    pub(crate) fn start(&mut self) {
        if self.running.as_ref().is_some_and(|run| !run.is_finished()) {
            warn!("écriture des chunks encore en cours, tour sauté");
            return;
        }
        self.running = Some(self.write(false));
    }

    pub(crate) async fn save_all(&mut self) -> bool {
        if let Some(running) = self.running.take()
            && let Err(err) = running.await
        {
            error!(erreur = %err, "écriture des chunks interrompue");
        }
        match self.write(true).await {
            Ok(failed) => failed == 0,
            Err(err) => {
                error!(erreur = %err, "écriture des chunks interrompue");
                false
            }
        }
    }
}
