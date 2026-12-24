use std::hint::black_box;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::unbounded_channel;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, timeout, timeout_at};
use tracing::{Instrument, error, info, info_span, warn};

use crate::commands::{Caller, Order};
use crate::english::plain_text;
use crate::registry::PlayerRegistry;
use crate::server_config::{Secret, ServerConfig};

const NAME: &str = "Rcon";
const TYPE_ANSWER: i32 = 0;
const TYPE_COMMAND: i32 = 2;
const TYPE_LOGIN: i32 = 3;
const REFUSED_ID: i32 = -1;
const HEADER: usize = 8;
const TRAILER: usize = 2;
const MAX_BODY: usize = 4096;
const MAX_CLIENTS: usize = 32;
const LOGIN_BUDGET: Duration = Duration::from_secs(30);
const WRITE_BUDGET: Duration = Duration::from_secs(10);
const CLOSE_BUDGET: Duration = Duration::from_secs(1);
const READ_CHUNK: usize = 1024;

pub(crate) struct Rcon {
    listener: TcpListener,
    password: Secret,
    announces: bool,
}

pub(crate) struct RconTask {
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

#[derive(Debug, PartialEq, Eq)]
struct Request {
    id: i32,
    kind: i32,
    body: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
struct BadLength(i32);

pub(crate) async fn bind(config: &ServerConfig) -> Option<Rcon> {
    if !config.enable_rcon {
        return None;
    }
    if config.rcon_password.is_empty() {
        warn!("enable-rcon=true sans rcon.password: accès RCON désactivé");
        return None;
    }
    if config.rcon_port == 0 {
        warn!("rcon.port=0 invalide: accès RCON désactivé");
        return None;
    }
    let address = config.rcon_address();
    match TcpListener::bind(&address).await {
        Ok(listener) => {
            info!(adresse = %address, "accès RCON ouvert");
            Some(Rcon {
                listener,
                password: config.rcon_password.clone(),
                announces: config.broadcast_rcon_to_ops,
            })
        }
        Err(err) => {
            error!(adresse = %address, erreur = %err, "accès RCON impossible, serveur lancé sans");
            None
        }
    }
}

impl Rcon {
    pub(crate) fn serve(self, registry: Arc<PlayerRegistry>) -> RconTask {
        let (stop, stopping) = watch::channel(false);
        let task = tokio::spawn(accept_clients(self, registry, stopping));
        RconTask { stop, task }
    }
}

impl RconTask {
    pub(crate) async fn close(mut self) {
        let _ = self.stop.send(true);
        if timeout(CLOSE_BUDGET, &mut self.task).await.is_err() {
            self.task.abort();
        }
    }
}

async fn accept_clients(
    rcon: Rcon,
    registry: Arc<PlayerRegistry>,
    mut stopping: watch::Receiver<bool>,
) {
    let password = Arc::new(rcon.password);
    let mut clients = JoinSet::new();
    loop {
        let accepted = tokio::select! {
            _ = stopping.changed() => break,
            Some(_) = clients.join_next() => continue,
            accepted = rcon.listener.accept() => accepted,
        };
        let (stream, peer) = match accepted {
            Ok(accepted) => accepted,
            Err(err) => {
                error!(erreur = %err, "connexion RCON non acceptée");
                continue;
            }
        };
        if clients.len() >= MAX_CLIENTS {
            warn!(%peer, "trop de clients RCON, connexion refusée");
            continue;
        }
        let client = Client {
            stream,
            password: Arc::clone(&password),
            registry: Arc::clone(&registry),
            announces: rcon.announces,
            logged_in: false,
        };
        clients.spawn(
            client
                .run(stopping.clone())
                .instrument(info_span!("rcon", %peer)),
        );
    }
    while clients.join_next().await.is_some() {}
}

struct Client {
    stream: TcpStream,
    password: Arc<Secret>,
    registry: Arc<PlayerRegistry>,
    announces: bool,
    logged_in: bool,
}

impl Client {
    async fn run(mut self, mut stopping: watch::Receiver<bool>) {
        let login_deadline = Instant::now() + LOGIN_BUDGET;
        let mut buf = Vec::new();
        let mut chunk = [0; READ_CHUNK];
        loop {
            loop {
                let request = match take_request(&mut buf) {
                    Ok(Some(request)) => request,
                    Ok(None) => break,
                    Err(BadLength(length)) => {
                        warn!(
                            longueur = length,
                            "paquet RCON incohérent, connexion fermée"
                        );
                        return;
                    }
                };
                let answer = self.answer(request).await;
                let written = timeout(WRITE_BUDGET, self.stream.write_all(&answer)).await;
                if !matches!(written, Ok(Ok(()))) {
                    return;
                }
            }
            let logged_in = self.logged_in;
            let read = async {
                let read = self.stream.read(&mut chunk);
                if logged_in {
                    return read.await.ok();
                }
                timeout_at(login_deadline, read).await.ok()?.ok()
            };
            let count = tokio::select! {
                _ = stopping.changed() => return,
                read = read => read,
            };
            match count {
                None | Some(0) => return,
                Some(count) => buf.extend_from_slice(&chunk[..count]),
            }
        }
    }

    async fn answer(&mut self, request: Request) -> Vec<u8> {
        match request.kind {
            TYPE_LOGIN => {
                self.logged_in = same_secret(self.password.expose().as_bytes(), &request.body);
                if self.logged_in {
                    info!("client RCON authentifié");
                    return packet(request.id, TYPE_COMMAND, "");
                }
                warn!("mot de passe RCON refusé");
                packet(REFUSED_ID, TYPE_COMMAND, "")
            }
            TYPE_COMMAND if !self.logged_in => packet(REFUSED_ID, TYPE_COMMAND, ""),
            TYPE_COMMAND => {
                let command = String::from_utf8_lossy(&request.body);
                let text = execute(&self.registry, self.announces, &command).await;
                split_answer(&text)
                    .into_iter()
                    .flat_map(|part| packet(request.id, TYPE_ANSWER, part))
                    .collect()
            }
            other => {
                let text = format!("Unknown request {other:x}");
                packet(request.id, TYPE_ANSWER, &text)
            }
        }
    }
}

pub(crate) async fn execute(registry: &PlayerRegistry, announces: bool, command: &str) -> String {
    let (voice, mut lines) = unbounded_channel();
    let caller = Caller::Remote {
        name: NAME,
        announces,
        voice,
    };
    let input = command.strip_prefix('/').unwrap_or(command).to_owned();
    registry.desk.place(Order { caller, input });
    let mut answer = String::new();
    while let Some(line) = lines.recv().await {
        answer.push_str(&plain_text(&line));
    }
    answer
}

fn take_i32(bytes: &[u8]) -> Option<i32> {
    let bytes = bytes.first_chunk::<4>()?;
    Some(i32::from_le_bytes(*bytes))
}

fn take_request(buf: &mut Vec<u8>) -> Result<Option<Request>, BadLength> {
    let Some(announced) = take_i32(buf) else {
        return Ok(None);
    };
    let length = usize::try_from(announced)
        .ok()
        .filter(|length| (HEADER + TRAILER..=HEADER + TRAILER + MAX_BODY).contains(length))
        .ok_or(BadLength(announced))?;
    let Some(packet) = buf.get(4..4 + length) else {
        return Ok(None);
    };
    let (Some(id), Some(kind)) = (take_i32(packet), take_i32(&packet[4..])) else {
        return Err(BadLength(announced));
    };
    let body = &packet[HEADER..length - TRAILER];
    let end = body.iter().position(|&byte| byte == 0);
    let body = body[..end.unwrap_or(body.len())].to_vec();
    buf.drain(..4 + length);
    Ok(Some(Request { id, kind, body }))
}

fn packet(id: i32, kind: i32, body: &str) -> Vec<u8> {
    let length = (HEADER + TRAILER + body.len()) as i32;
    let mut out = Vec::with_capacity(4 + HEADER + TRAILER + body.len());
    for value in [length, id, kind] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(body.as_bytes());
    out.extend_from_slice(&[0; TRAILER]);
    out
}

fn split_answer(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut units) = (0, 0);
    for (index, ch) in text.char_indices() {
        if units + ch.len_utf16() > MAX_BODY {
            parts.push(&text[start..index]);
            (start, units) = (index, 0);
        }
        units += ch.len_utf16();
    }
    parts.push(&text[start..]);
    parts
}

fn same_secret(expected: &[u8], given: &[u8]) -> bool {
    if expected.is_empty() {
        return false;
    }
    let mut difference = expected.len() ^ given.len();
    for (index, byte) in given.iter().enumerate() {
        let known = expected[index % expected.len()];
        difference |= usize::from(black_box(byte ^ known));
    }
    black_box(difference) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_have_the_reference_bytes() {
        let accepted = [10, 0, 0, 0, 9, 0, 0, 0, 2, 0, 0, 0, 0, 0];
        let refused = [10, 0, 0, 0, 255, 255, 255, 255, 2, 0, 0, 0, 0, 0];
        assert_eq!(packet(9, TYPE_COMMAND, ""), accepted);
        assert_eq!(packet(REFUSED_ID, TYPE_COMMAND, ""), refused);
    }

    #[test]
    fn requests_survive_any_cutting() {
        let mut stream = packet(1, TYPE_LOGIN, "secret");
        stream.extend(packet(2, TYPE_COMMAND, "say é"));
        let mut buf = Vec::new();
        let mut requests = Vec::new();
        for byte in stream {
            buf.push(byte);
            requests.extend(take_request(&mut buf).unwrap());
        }
        assert!(buf.is_empty());
        assert_eq!(requests[0].body, b"secret");
        assert_eq!(requests[1].id, 2);
        assert_eq!(requests[1].body, "say é".as_bytes());
    }

    #[test]
    fn incoherent_lengths_are_refused_before_the_body_arrives() {
        for length in [i32::MIN, -1, 0, 3, 9, 4107, i32::MAX] {
            let mut buf = length.to_le_bytes().to_vec();
            assert_eq!(take_request(&mut buf), Err(BadLength(length)));
        }
        for length in [10, 4106_i32] {
            let mut buf = length.to_le_bytes().to_vec();
            assert_eq!(take_request(&mut buf), Ok(None));
        }
    }

    #[test]
    fn a_body_stops_at_its_first_null_byte() {
        let mut buf = packet(1, TYPE_COMMAND, "list\0suite");
        assert_eq!(take_request(&mut buf).unwrap().unwrap().body, b"list");
    }

    #[test]
    fn long_answers_are_cut_every_4096_characters() {
        assert_eq!(split_answer(""), [""]);
        let text = "é".repeat(4096) + "b";
        assert_eq!(split_answer(&text), [&text[..8192], "b"]);
        let pairs = "a".repeat(4095) + "\u{1F600}";
        assert_eq!(split_answer(&pairs), [&pairs[..4095], &pairs[4095..]]);
        assert_eq!(split_answer(&text).concat(), text);
    }

    #[test]
    fn only_the_exact_password_passes() {
        assert!(same_secret(b"secret", b"secret"));
        for wrong in ["", "s", "secre", "secrets", "Secret", "secretsecret"] {
            assert!(!same_secret(b"secret", wrong.as_bytes()), "{wrong}");
        }
        assert!(!same_secret(b"", b""));
    }
}
