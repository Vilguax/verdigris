use std::io;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Semaphore;
use tokio::task::spawn_blocking;
use tokio::time::Instant;
use tracing::{error, info};
use verdigris_protocol::crypt::{
    CHALLENGE_LEN, ServerKey, SharedSecret, encryption_request_payload, random_challenge,
};
use verdigris_protocol::{
    Component, ProtocolError, Serverbound, State, decode_serverbound, offline_uuid, read_var_int,
};

use crate::player::PlayerState;
use crate::server_config::ServerConfig;
use crate::transport::ClientStream;
use crate::{Framing, Next, refuse, write_packet};

pub(crate) const LOGIN_BUDGET: Duration = Duration::from_secs(30);
pub(crate) const PROTOCOL_ERROR: &str = "Protocol error";
const ENCRYPTION_REQUEST_ID: i32 = 0x01;
const MAX_LOGIN_FRAME: i32 = 2048;
const PARALLEL_CHECKS: usize = 32;
const DISCONNECT_UNVERIFIED: &str = "multiplayer.disconnect.unverified_username";
const DISCONNECT_SLOW_LOGIN: &str = "multiplayer.disconnect.slow_login";

pub(crate) struct Identity {
    pub(crate) uuid: u128,
    pub(crate) name: String,
}

impl Identity {
    fn offline(name: String) -> Self {
        Identity {
            uuid: offline_uuid(&name),
            name,
        }
    }
}

enum LoginMode {
    Plain,
    Encrypted(Arc<ServerKey>),
    Online(Arc<ServerKey>),
}

pub(crate) struct LoginPolicy {
    mode: LoginMode,
    budget: Duration,
    checks: Arc<Semaphore>,
}

impl Default for LoginPolicy {
    fn default() -> Self {
        LoginPolicy::new(LoginMode::Plain, LOGIN_BUDGET)
    }
}

impl LoginPolicy {
    fn new(mode: LoginMode, budget: Duration) -> Self {
        LoginPolicy {
            mode,
            budget,
            checks: Arc::new(Semaphore::new(PARALLEL_CHECKS)),
        }
    }

    pub(crate) fn from_config(config: &ServerConfig) -> io::Result<Self> {
        let mode = if config.online_mode {
            LoginMode::Online(fresh_key()?)
        } else if config.encrypt_offline {
            LoginMode::Encrypted(fresh_key()?)
        } else {
            LoginMode::Plain
        };
        Ok(LoginPolicy::new(mode, config.login_budget))
    }

    pub(crate) fn deadline(&self) -> Instant {
        Instant::now() + self.budget
    }

    fn key(&self) -> Option<&Arc<ServerKey>> {
        match &self.mode {
            LoginMode::Plain => None,
            LoginMode::Encrypted(key) | LoginMode::Online(key) => Some(key),
        }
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
    let authenticate = matches!(policy.mode, LoginMode::Online(_));
    let request = encryption_request_payload(key.public_der(), &challenge, authenticate);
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
        LoginMode::Online(key) => verify(key, &secret, &name).await,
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

async fn verify(_key: &ServerKey, _secret: &SharedSecret, name: &str) -> Result<Identity, Next> {
    info!(player = name, "aucun serveur de sessions, entrée refusée");
    Err(refuse(Component::translate(DISCONNECT_UNVERIFIED)))
}
