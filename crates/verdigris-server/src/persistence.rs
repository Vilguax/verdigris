use std::io;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::task::spawn_blocking;
use tokio::time::{Instant, timeout, timeout_at};
use tracing::{error, info, warn};
use verdigris_protocol::Component;
use verdigris_protocol::nbtfile::Compound;

use crate::experience::Experience;
use crate::player::PlayerState;
use crate::playerdata::{PlayerStore, restore_player, write_experience, write_player};
use crate::registry::{ControlMsg, Outbound, PlayerRegistry};

const SAVE_BUDGET: Duration = Duration::from_secs(10);
const SHUTDOWN_BUDGET: Duration = Duration::from_secs(5);
const DISCONNECT_SERVER_SHUTDOWN: &str = "multiplayer.disconnect.server_shutdown";

pub(crate) struct PlayerSave {
    store: Arc<PlayerStore>,
    uuid: u128,
    root: Compound,
    pub(crate) position: Option<(f64, f64, f64)>,
    pub(crate) experience: Experience,
}

pub(crate) async fn open(
    store: Option<Arc<PlayerStore>>,
    uuid: u128,
    player: &mut PlayerState,
) -> io::Result<()> {
    let Some(store) = store else {
        return Ok(());
    };
    let reader = Arc::clone(&store);
    let loaded = spawn_blocking(move || reader.load(uuid))
        .await
        .map_err(io::Error::other)??;
    let (mut position, mut experience) = (None, Experience::default());
    if let Some(saved) = loaded.saved {
        restore_player(&saved, player);
        (position, experience) = (saved.position, saved.experience);
    }
    player.save = Some(PlayerSave {
        store,
        uuid,
        position,
        experience,
        root: loaded.root,
    });
    Ok(())
}

pub(crate) fn portray(registry: &PlayerRegistry, uuid: u128, player: &PlayerState) -> Compound {
    let save = player.save.as_ref();
    let mut root = save.map_or_else(Compound::new, |save| save.root.clone());
    write_player(&mut root, uuid, player);
    registry.with_experience(uuid, |xp| write_experience(&mut root, xp));
    root
}

pub(crate) async fn persist(registry: &PlayerRegistry, player: &mut PlayerState) -> bool {
    let Some(mut save) = player.save.take() else {
        return true;
    };
    write_player(&mut save.root, save.uuid, player);
    registry.with_experience(save.uuid, |xp| write_experience(&mut save.root, xp));
    let (store, uuid, root) = (Arc::clone(&save.store), save.uuid, save.root.clone());
    player.save = Some(save);
    let written = spawn_blocking(move || store.save(uuid, &root))
        .await
        .map_err(io::Error::other)
        .and_then(|written| written);
    if let Err(err) = &written {
        error!(joueur = %player.name, erreur = %err, "écriture du fichier joueur échouée");
    }
    written.is_ok()
}

pub(crate) struct SaveWave {
    results: UnboundedReceiver<bool>,
    asked: usize,
}

pub(crate) fn request_saves(registry: &PlayerRegistry) -> SaveWave {
    let (done, results) = unbounded_channel();
    let senders = match registry.player_store() {
        Some(_) => registry.chat_targets(),
        None => Vec::new(),
    };
    for sender in &senders {
        let _ = sender.send(Outbound::Control(ControlMsg::Save { done: done.clone() }));
    }
    SaveWave {
        results,
        asked: senders.len(),
    }
}

impl SaveWave {
    pub(crate) async fn finish(mut self) -> bool {
        let deadline = Instant::now() + SAVE_BUDGET;
        let (mut written, mut failed) = (0, 0);
        loop {
            match timeout_at(deadline, self.results.recv()).await {
                Ok(Some(true)) => written += 1,
                Ok(Some(false)) => failed += 1,
                Ok(None) => break,
                Err(_) => {
                    warn!("sauvegarde des joueurs trop longue, attente abandonnée");
                    return false;
                }
            }
        }
        if self.asked > 0 {
            info!(
                joueurs = written,
                echecs = failed,
                "fichiers joueurs écrits"
            );
        }
        failed == 0
    }
}

pub(crate) async fn disconnect_all(registry: &PlayerRegistry) {
    let reason = Box::new(Component::translate(DISCONNECT_SERVER_SHUTDOWN));
    for sender in registry.chat_targets() {
        let _ = sender.send(Outbound::Control(ControlMsg::Disconnect {
            reason: reason.clone(),
        }));
    }
    if timeout(SHUTDOWN_BUDGET, registry.wait_empty())
        .await
        .is_err()
    {
        warn!(
            joueurs = registry.count(),
            "arrêt sans attendre des joueurs qui ne répondent plus"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tokio::sync::mpsc::unbounded_channel;
    use verdigris_protocol::GameMode;

    fn world(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "verdigris-persistance-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn registry(dir: &std::path::Path) -> PlayerRegistry {
        PlayerRegistry::with_permissions("motd", 20, Vec::new(), 0)
            .with_player_store(PlayerStore::new(dir))
    }

    fn register(registry: &PlayerRegistry, uuid: u128) -> UnboundedReceiver<Outbound> {
        let (tx, rx) = unbounded_channel();
        registry.register(
            uuid,
            uuid as i32,
            (0.0, 0.0, 0.0),
            format!("J{uuid}"),
            0,
            0,
            tx,
        );
        rx
    }

    #[tokio::test]
    async fn a_wave_asks_every_player_and_counts_the_answers() {
        let dir = world("vague");
        let registry = registry(&dir);
        let mut first = register(&registry, 1);
        let mut second = register(&registry, 2);
        let wave = request_saves(&registry);
        for (rx, uuid) in [(&mut first, 1), (&mut second, 2)] {
            let Some(Outbound::Control(ControlMsg::Save { done })) = rx.recv().await else {
                panic!("demande de sauvegarde attendue");
            };
            let mut player = PlayerState::with_mode("Verdi", GameMode::Survival);
            open(registry.player_store(), uuid, &mut player)
                .await
                .unwrap();
            player.pos = (uuid as f64, 2.0, 3.0);
            registry.with_experience(uuid, |xp| xp.give_points(100 * uuid as i32));
            done.send(persist(&registry, &mut player).await).unwrap();
        }
        assert!(wave.finish().await);
        let store = PlayerStore::new(&dir);
        for uuid in [1, 2] {
            let saved = store.load(uuid).unwrap().saved.unwrap();
            assert_eq!(saved.position, Some((uuid as f64, 2.0, 3.0)));
            assert_eq!(saved.experience.stored().2, 100 * uuid as i32);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_failed_write_and_a_gone_player_do_not_block_the_wave() {
        let dir = world("echec");
        let registry = registry(&dir);
        drop(register(&registry, 1));
        assert!(request_saves(&registry).finish().await);

        let mut rx = register(&registry, 2);
        let wave = request_saves(&registry);
        let Some(Outbound::Control(ControlMsg::Save { done })) = rx.recv().await else {
            panic!("demande de sauvegarde attendue");
        };
        let mut player = PlayerState::with_mode("Verdi", GameMode::Survival);
        open(registry.player_store(), 2, &mut player).await.unwrap();
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        std::fs::write(&dir, b"un fichier a la place du dossier").unwrap();
        done.send(persist(&registry, &mut player).await).unwrap();
        drop(done);
        assert!(!wave.finish().await);
        assert!(
            player.save.is_some(),
            "la sauvegarde suivante reste possible"
        );
        let _ = std::fs::remove_file(&dir);
    }

    #[tokio::test]
    async fn without_a_store_nothing_is_asked_nor_written() {
        let registry = PlayerRegistry::with_permissions("motd", 20, Vec::new(), 0);
        let mut rx = register(&registry, 1);
        assert!(request_saves(&registry).finish().await);
        assert!(rx.try_recv().is_err());
        let mut player = PlayerState::with_mode("Verdi", GameMode::Survival);
        open(None, 1, &mut player).await.unwrap();
        assert!(player.save.is_none());
        assert!(persist(&registry, &mut player).await);
    }

    #[tokio::test]
    async fn stopping_waits_until_the_last_player_has_left() {
        let registry = Arc::new(registry(&world("arret")));
        let mut rx = register(&registry, 1);
        let leaving = Arc::clone(&registry);
        let session = tokio::spawn(async move {
            let Some(Outbound::Control(ControlMsg::Disconnect { reason })) = rx.recv().await else {
                panic!("expulsion attendue");
            };
            tokio::time::sleep(Duration::from_millis(50)).await;
            leaving.depart(1);
            reason
        });
        disconnect_all(&registry).await;
        assert_eq!(registry.count(), 0);
        assert_eq!(
            *session.await.unwrap(),
            Component::translate(DISCONNECT_SERVER_SHUTDOWN)
        );
    }
}
