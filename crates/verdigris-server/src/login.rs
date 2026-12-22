use std::io;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Semaphore;
use tokio::task::spawn_blocking;
use tokio::time::Instant;
use tracing::{error, info, warn};
use verdigris_protocol::crypt::{
    CHALLENGE_LEN, ServerKey, encryption_request_payload, random_challenge,
};
use verdigris_protocol::{
    Component, ProfileProperty, ProtocolError, Serverbound, State, decode_serverbound,
    offline_uuid, read_var_int,
};

use crate::accounts::{Accounts, Doubt};
use crate::gate::{Gate, PENDING_PER_ADDRESS};
use crate::player::PlayerState;
use crate::playerdata::{PlayerStore, dashed_uuid};
use crate::server_config::ServerConfig;
use crate::transport::ClientStream;
use crate::{Framing, Next, refuse, write_packet};

pub(crate) const LOGIN_BUDGET: Duration = Duration::from_secs(30);
pub(crate) const PROTOCOL_ERROR: &str = "Protocol error";
const ENCRYPTION_REQUEST_ID: i32 = 0x01;
const MAX_LOGIN_FRAME: i32 = 2048;
const PARALLEL_CHECKS: usize = 32;
const DISCONNECT_UNVERIFIED: &str = "multiplayer.disconnect.unverified_username";
const DISCONNECT_UNAVAILABLE: &str = "multiplayer.disconnect.authservers_down";
const DISCONNECT_SLOW_LOGIN: &str = "multiplayer.disconnect.slow_login";

pub(crate) struct Identity {
    pub(crate) uuid: u128,
    pub(crate) name: String,
    pub(crate) properties: Arc<[ProfileProperty]>,
}

impl Identity {
    fn offline(name: String) -> Self {
        Identity {
            uuid: offline_uuid(&name),
            name,
            properties: Arc::default(),
        }
    }
}

enum LoginMode {
    Plain,
    Encrypted(Arc<ServerKey>),
    Online(Arc<ServerKey>, Arc<Accounts>),
}

impl LoginMode {
    fn description(&self) -> &'static str {
        match self {
            LoginMode::Online(..) => {
                "mode en ligne actif (online-mode=true): connexions chiffrées, compte de chaque joueur vérifié"
            }
            LoginMode::Encrypted(_) => {
                "mode hors ligne actif (online-mode=false): connexions chiffrées, aucun compte vérifié"
            }
            LoginMode::Plain => {
                "mode hors ligne actif (online-mode=false): connexions en clair, aucun compte vérifié"
            }
        }
    }
}

pub(crate) struct LoginPolicy {
    pub(crate) gate: Gate,
    mode: LoginMode,
    budget: Duration,
    checks: Arc<Semaphore>,
}

impl Default for LoginPolicy {
    fn default() -> Self {
        LoginPolicy::new(LoginMode::Plain, LOGIN_BUDGET, PENDING_PER_ADDRESS)
    }
}

impl LoginPolicy {
    fn new(mode: LoginMode, budget: Duration, pending: usize) -> Self {
        LoginPolicy {
            gate: Gate::new(pending),
            mode,
            budget,
            checks: Arc::new(Semaphore::new(PARALLEL_CHECKS)),
        }
    }

    pub(crate) fn from_config(config: &ServerConfig) -> io::Result<Self> {
        let mode = if config.online_mode {
            LoginMode::Online(fresh_key()?, Arc::new(Accounts::from_config(config)?))
        } else if config.encrypt_offline {
            LoginMode::Encrypted(fresh_key()?)
        } else {
            LoginMode::Plain
        };
        info!("{}", mode.description());
        Ok(LoginPolicy::new(
            mode,
            config.login_budget,
            config.pending_per_address,
        ))
    }

    pub(crate) fn deadline(&self) -> Instant {
        Instant::now() + self.budget
    }

    pub(crate) fn is_online(&self) -> bool {
        self.accounts().is_some()
    }

    pub(crate) fn accounts(&self) -> Option<&Arc<Accounts>> {
        match &self.mode {
            LoginMode::Online(_, accounts) => Some(accounts),
            LoginMode::Plain | LoginMode::Encrypted(_) => None,
        }
    }

    fn key(&self) -> Option<&Arc<ServerKey>> {
        match &self.mode {
            LoginMode::Plain => None,
            LoginMode::Encrypted(key) | LoginMode::Online(key, _) => Some(key),
        }
    }
}

pub(crate) fn warn_left_behind(store: &PlayerStore) {
    let joueurs = store.offline_players();
    if joueurs > 0 {
        warn!(
            joueurs,
            "ce monde contient des joueurs enregistrés hors ligne: en mode en ligne leur UUID change, \
             leurs inventaires ne les suivront pas, ni les opérateurs, la liste blanche et les bans \
             posés hors ligne (voir « Mode en ligne et hors ligne » dans le README)"
        );
    }
}

fn fresh_key() -> io::Result<Arc<ServerKey>> {
    let key = ServerKey::generate().map_err(io::Error::other)?;
    info!("paire de clés RSA générée pour ce démarrage");
    Ok(Arc::new(key))
}

struct ExpectedKey {
    name: String,
    challenge: [u8; CHALLENGE_LEN],
}

pub(crate) struct LoginProgress {
    pub(crate) deadline: Instant,
    pub(crate) awaiting_ack: bool,
    pub(crate) player: Option<PlayerState>,
    expected: Option<ExpectedKey>,
}

impl LoginProgress {
    pub(crate) fn new(policy: &LoginPolicy) -> Self {
        LoginProgress {
            deadline: policy.deadline(),
            awaiting_ack: false,
            player: None,
            expected: None,
        }
    }

    pub(crate) fn expects_key(&self) -> bool {
        self.expected.is_some()
    }
}

pub(crate) fn slow_login() -> Component {
    Component::translate(DISCONNECT_SLOW_LOGIN)
}

pub(crate) fn check_frame_length(buf: &[u8]) -> Result<(), ProtocolError> {
    match read_var_int(buf)? {
        Some((len, _)) if len > MAX_LOGIN_FRAME => Err(ProtocolError::FrameLengthTooLarge),
        _ => Ok(()),
    }
}

pub(crate) async fn identify(
    stream: &mut ClientStream,
    framing: &Framing,
    policy: &LoginPolicy,
    login: &mut LoginProgress,
    name: &str,
) -> Result<Identity, Next> {
    let Some(key) = policy.key() else {
        return Ok(Identity::offline(name.to_owned()));
    };
    let challenge = random_challenge().map_err(|err| {
        error!(erreur = %err, "générateur aléatoire du système indisponible, entrée refusée");
        Next::Close(PROTOCOL_ERROR)
    })?;
    let request = encryption_request_payload(key.public_der(), &challenge, policy.is_online());
    write_packet(
        stream,
        framing,
        State::Login,
        ENCRYPTION_REQUEST_ID,
        &request,
    )
    .await
    .map_err(|_| Next::Close(PROTOCOL_ERROR))?;
    login.expected = Some(ExpectedKey {
        name: name.to_owned(),
        challenge,
    });
    Err(Next::Continue)
}

pub(crate) async fn receive_key(
    stream: &mut ClientStream,
    policy: &LoginPolicy,
    login: &mut LoginProgress,
    body: &[u8],
) -> Result<Identity, Next> {
    const REJECTED: Next = Next::Close(PROTOCOL_ERROR);
    let (Some(expected), Some(key)) = (login.expected.take(), policy.key()) else {
        return Err(REJECTED);
    };
    let Ok(Serverbound::EncryptionResponse(response)) = decode_serverbound(State::Login, body)
    else {
        return Err(REJECTED);
    };
    let ExpectedKey { name, challenge } = expected;
    let opening = Arc::clone(key);
    let secret = checked(policy, move || opening.open(&response, &challenge)).await;
    let Some(secret) = secret.flatten() else {
        return Err(REJECTED);
    };
    stream.encrypt(&secret);
    info!(player = name, "chiffrement activé");
    match &policy.mode {
        LoginMode::Plain => Err(REJECTED),
        LoginMode::Encrypted(_) => Ok(Identity::offline(name)),
        LoginMode::Online(key, accounts) => {
            verify(stream, policy, accounts, key.server_hash(&secret), name).await
        }
    }
}

async fn checked<T: Send + 'static>(
    policy: &LoginPolicy,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let permit = Arc::clone(&policy.checks).acquire_owned().await.ok()?;
    spawn_blocking(move || {
        let done = work();
        drop(permit);
        done
    })
    .await
    .ok()
}

async fn verify(
    stream: &mut ClientStream,
    policy: &LoginPolicy,
    accounts: &Arc<Accounts>,
    server_hash: String,
    name: String,
) -> Result<Identity, Next> {
    let address = stream
        .peer_addr()
        .map_err(|_| Next::Close(PROTOCOL_ERROR))?
        .ip();
    let (accounts, asked) = (Arc::clone(accounts), name.clone());
    let question = checked(policy, move || {
        accounts.has_joined(&asked, &server_hash, address)
    });
    let mut stray = [0u8; 1];
    let answer = tokio::select! {
        biased;
        _ = stream.read(&mut stray) => return Err(Next::Close(PROTOCOL_ERROR)),
        answer = question => answer,
    };
    match answer {
        Some(Ok(account)) => {
            info!(
                player = name,
                uuid = %dashed_uuid(account.uuid),
                proprietes = account.properties.len(),
                "compte vérifié"
            );
            Ok(Identity {
                uuid: account.uuid,
                name,
                properties: account.properties,
            })
        }
        Some(Err(Doubt::Unknown(cause))) => {
            warn!(player = name, %cause, "compte non vérifié, entrée refusée");
            Err(refuse(Component::translate(DISCONNECT_UNVERIFIED)))
        }
        Some(Err(Doubt::Unavailable(cause))) => {
            warn!(player = name, %cause, "vérification impossible, entrée refusée");
            Err(refuse(Component::translate(DISCONNECT_UNAVAILABLE)))
        }
        None => {
            error!(player = name, "vérification interrompue, entrée refusée");
            Err(refuse(Component::translate(DISCONNECT_UNAVAILABLE)))
        }
    }
}
