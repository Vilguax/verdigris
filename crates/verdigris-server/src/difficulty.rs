use std::fmt;
use std::sync::Arc;

use tokio::task::spawn_blocking;
use tracing::{error, info, warn};

use verdigris_protocol::survival::{change_difficulty_payload, packet_ids};
use verdigris_protocol::{Arg, Component, failure, unknown_command_components};

use crate::level::store_lock;
use crate::registry::PlayerRegistry;
use crate::survival::send_to_all;
use crate::transport::ClientStream as TcpStream;
use crate::{Framing, Session, send_lines, send_system_line};

pub const DIFFICULTY_ENV: &str = "VERDIGRIS_DIFFICULTY";
const DIFFICULTY_PERMISSION: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Difficulty {
    Peaceful,
    Easy,
    #[default]
    Normal,
    Hard,
}

impl Difficulty {
    pub fn id(self) -> i32 {
        match self {
            Difficulty::Peaceful => 0,
            Difficulty::Easy => 1,
            Difficulty::Normal => 2,
            Difficulty::Hard => 3,
        }
    }

    pub fn from_id(id: i32) -> Option<Self> {
        match id {
            0 => Some(Difficulty::Peaceful),
            1 => Some(Difficulty::Easy),
            2 => Some(Difficulty::Normal),
            3 => Some(Difficulty::Hard),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Difficulty::Peaceful => "peaceful",
            Difficulty::Easy => "easy",
            Difficulty::Normal => "normal",
            Difficulty::Hard => "hard",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        (0..4)
            .filter_map(Difficulty::from_id)
            .find(|difficulty| difficulty.name() == name)
    }

    fn label(self) -> Arg {
        let key = format!("options.difficulty.{}", self.name());
        Arg::Comp(Box::new(Component::translate(key)))
    }

    pub fn scale_mob_damage(self, amount: f32) -> f32 {
        match self {
            Difficulty::Peaceful => 0.0,
            Difficulty::Easy => (amount / 2.0 + 1.0).min(amount),
            Difficulty::Normal => amount,
            Difficulty::Hard => amount * 1.5,
        }
    }
}

impl fmt::Display for Difficulty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DifficultyState {
    pub value: Difficulty,
    pub locked: bool,
}

async fn keep_lock(registry: &Arc<PlayerRegistry>) {
    let Some(world) = registry.level_dir() else {
        return;
    };
    let registry = Arc::clone(registry);
    let written = spawn_blocking(move || store_lock(&world, registry.difficulty().locked))
        .await
        .map_err(|err| err.to_string())
        .and_then(|written| written.map_err(|err| err.to_string()));
    if let Err(err) = written {
        error!(erreur = %err, "verrou de difficulté non sauvegardé");
    }
}

pub(crate) struct Ruling {
    pub(crate) answer: Component,
    pub(crate) changed: Option<DifficultyState>,
}

pub(crate) fn rule(registry: &PlayerRegistry, args: &str) -> Result<Ruling, Vec<Component>> {
    let Some(name) = args.split_whitespace().next() else {
        let current = registry.difficulty().value;
        return Ok(Ruling {
            answer: Component::translate("commands.difficulty.query").with(current.label()),
            changed: None,
        });
    };
    let wanted = Difficulty::parse(name)
        .ok_or_else(|| unknown_command_components(&format!("difficulty {args}"), 0))?;
    let changed = registry.update_difficulty(|state| {
        let differs = state.value != wanted;
        state.value = wanted;
        differs
    });
    if changed.is_none() {
        let same = Component::translate("commands.difficulty.failure").with(wanted.label());
        return Err(vec![failure(same)]);
    }
    Ok(Ruling {
        answer: Component::translate("commands.difficulty.success").with(wanted.label()),
        changed,
    })
}

async fn announce(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &Session<'_>,
    state: DifficultyState,
) -> bool {
    info!(
        player = %session.player.name,
        valeur = state.value.name(),
        verrou = state.locked,
        "difficulté modifiée"
    );
    let id = packet_ids::clientbound::CHANGE_DIFFICULTY;
    let payload = change_difficulty_payload(state.value.id(), state.locked);
    send_to_all(stream, framing, session, id, &payload).await
}

pub(crate) async fn handle_command(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &Session<'_>,
    args: &str,
) -> bool {
    let ruling = match rule(&session.registry, args) {
        Ok(ruling) => ruling,
        Err(errors) => return send_lines(stream, framing, errors).await,
    };
    if let Some(state) = ruling.changed
        && announce(stream, framing, session, state).await
    {
        return true;
    }
    send_system_line(stream, framing, &ruling.answer).await
}

fn may_change(session: &Session<'_>) -> bool {
    let allowed = session.player.permission_level >= DIFFICULTY_PERMISSION;
    if !allowed {
        warn!(player = %session.player.name, "changement de difficulté refusé");
    }
    allowed
}

pub(crate) async fn handle_change(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &Session<'_>,
    id: i32,
) -> bool {
    if !may_change(session) {
        return false;
    }
    let Some(wanted) = Difficulty::from_id(id) else {
        warn!(player = %session.player.name, id, "difficulté inconnue ignorée");
        return false;
    };
    let changed = session.registry.update_difficulty(|state| {
        if !state.locked {
            state.value = wanted;
        }
        !state.locked
    });
    match changed {
        Some(state) => announce(stream, framing, session, state).await,
        None => false,
    }
}

pub(crate) async fn handle_lock(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &Session<'_>,
    locked: bool,
) -> bool {
    if !may_change(session) {
        return false;
    }
    let changed = session.registry.update_difficulty(|state| {
        state.locked = locked;
        true
    });
    keep_lock(&session.registry).await;
    match changed {
        Some(state) => announce(stream, framing, session, state).await,
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nom_et_identifiant_aller_retour() {
        for (id, name) in ["peaceful", "easy", "normal", "hard"].iter().enumerate() {
            let difficulty = Difficulty::from_id(id as i32).unwrap();
            assert_eq!(difficulty.id(), id as i32);
            assert_eq!(difficulty.name(), *name);
            assert_eq!(Difficulty::parse(name), Some(difficulty));
        }
        assert_eq!(Difficulty::from_id(4), None);
        assert_eq!(Difficulty::from_id(-1), None);
        assert_eq!(Difficulty::parse("Hard"), None);
    }

    #[test]
    fn normale_deverrouillee_par_defaut() {
        let state = DifficultyState::default();
        assert_eq!(state.value, Difficulty::Normal);
        assert_eq!(state.value.id(), 2);
        assert!(!state.locked);
    }

    #[test]
    fn echelle_des_degats_de_mob() {
        assert_eq!(Difficulty::Peaceful.scale_mob_damage(6.0), 0.0);
        assert_eq!(Difficulty::Easy.scale_mob_damage(6.0), 4.0);
        assert_eq!(Difficulty::Easy.scale_mob_damage(1.0), 1.0);
        assert_eq!(Difficulty::Normal.scale_mob_damage(6.0), 6.0);
        assert_eq!(Difficulty::Hard.scale_mob_damage(6.0), 9.0);
    }
}
