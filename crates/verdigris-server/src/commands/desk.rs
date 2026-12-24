use std::future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Duration, Instant, timeout};
use tracing::error;
use verdigris_protocol::Component;
use verdigris_protocol::commands::Fault;
use verdigris_protocol::survival::OVERWORLD;

use super::crowd::Being;
use super::realm::Realm;
use super::run::perform;
use super::source::{Seal, Source, Voice};
use crate::DISCONNECT_SPAM;
use crate::registry::{ControlMsg, Outbound};

const HIGHEST_LEVEL: u8 = 4;
const HOLD: Duration = Duration::from_millis(100);
const CLOSING: Duration = Duration::from_secs(2);
const MAX_WAITING: usize = 256;

#[derive(Default)]
struct Board {
    waiting: AtomicUsize,
    settled: Notify,
}

pub(crate) struct Ticket(Arc<Board>);

impl Drop for Ticket {
    fn drop(&mut self) {
        self.0.waiting.fetch_sub(1, Ordering::AcqRel);
        self.0.settled.notify_one();
    }
}

pub(crate) struct Queue {
    board: Arc<Board>,
    since: Instant,
}

impl Queue {
    pub(crate) fn new() -> Self {
        Queue {
            board: Arc::default(),
            since: Instant::now(),
        }
    }

    pub(crate) fn ticket(&mut self) -> Ticket {
        if self.board.waiting.fetch_add(1, Ordering::AcqRel) == 0 {
            self.since = Instant::now();
        }
        Ticket(Arc::clone(&self.board))
    }

    fn waiting(&self) -> usize {
        self.board.waiting.load(Ordering::Acquire)
    }

    pub(crate) fn is_full(&self) -> bool {
        self.waiting() >= MAX_WAITING
    }

    pub(crate) fn holds_back(&self) -> bool {
        self.waiting() > 0 && self.since.elapsed() < HOLD
    }

    pub(crate) async fn settled(&self) {
        self.board.settled.notified().await;
    }
}

pub(crate) enum Caller {
    Player {
        uuid: u128,
        entity_id: i32,
        seal: Option<Seal>,
        spams: bool,
        ticket: Ticket,
    },
    Remote {
        name: &'static str,
        announces: bool,
        voice: UnboundedSender<Component>,
    },
}

pub(crate) struct Order {
    pub(crate) caller: Caller,
    pub(crate) input: String,
}

struct Counter {
    orders: UnboundedSender<Order>,
    waiting: Option<UnboundedReceiver<Order>>,
}

impl Counter {
    fn new() -> Self {
        let (orders, waiting) = unbounded_channel();
        Counter {
            orders,
            waiting: Some(waiting),
        }
    }
}

pub(crate) struct Desk(Mutex<Counter>);

impl Desk {
    pub(crate) fn new() -> Self {
        Desk(Mutex::new(Counter::new()))
    }

    pub(crate) fn place(&self, order: Order) {
        let counter = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = counter.orders.send(order);
    }

    pub(crate) fn open(&self, realm: Realm) -> OpenDesk {
        let mut counter = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if counter.waiting.is_none() {
            *counter = Counter::new();
        }
        let (stop, stopping) = oneshot::channel();
        OpenDesk {
            stop: Some(stop),
            task: tokio::spawn(serve(realm, counter.waiting.take(), stopping)),
        }
    }
}

pub(crate) struct OpenDesk {
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl OpenDesk {
    pub(crate) async fn close(mut self) {
        self.stop.take();
        let _ = timeout(CLOSING, &mut self.task).await;
    }
}

impl Drop for OpenDesk {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn next(orders: &mut Option<UnboundedReceiver<Order>>) -> Option<Order> {
    match orders {
        Some(orders) => orders.recv().await,
        None => future::pending().await,
    }
}

async fn serve(
    realm: Realm,
    mut orders: Option<UnboundedReceiver<Order>>,
    mut stopping: oneshot::Receiver<()>,
) {
    loop {
        let order = tokio::select! {
            biased;
            _ = &mut stopping => return,
            order = next(&mut orders) => order,
        };
        let Some(order) = order else {
            return;
        };
        execute(&realm, order).await;
    }
}

async fn execute(realm: &Realm, Order { caller, input }: Order) {
    let Some(source) = source_of(realm, &caller).await else {
        return;
    };
    let mut running = JoinSet::new();
    let (place, author) = (realm.clone(), source.clone());
    running.spawn(async move {
        perform(&place, source, &input).await;
    });
    if let Some(Err(err)) = running.join_next().await
        && err.is_panic()
    {
        error!(erreur = %err, "commande interrompue");
        author.refuse(&Fault::new("command.failed"), "");
    }
    if let Caller::Player { spams, ticket, .. } = caller {
        if let Some(speaker) = author.speaker().filter(|_| spams) {
            let reason = Box::new(Component::translate(DISCONNECT_SPAM));
            let _ = speaker.send(Outbound::Control(ControlMsg::Disconnect { reason }));
        }
        drop(ticket);
    }
}

async fn source_of(realm: &Realm, caller: &Caller) -> Option<Source> {
    match caller {
        Caller::Player {
            uuid,
            entity_id,
            seal,
            ..
        } => {
            let sheet = realm.registry.sheet_of(*uuid)?;
            if sheet.entity_id != *entity_id {
                return None;
            }
            let level = realm.registry.level_of(*uuid, &sheet.name);
            let voice = Voice::Player {
                uuid: *uuid,
                sender: sheet.sender.clone(),
            };
            let author = Being::of_player(sheet);
            Some(Source {
                name: author.title,
                entity: Some(*uuid),
                pos: author.pos,
                yaw: author.yaw,
                pitch: author.pitch,
                eyes: 0.0,
                dimension: OVERWORLD,
                level,
                silent: false,
                announces: true,
                seal: *seal,
                voice,
            })
        }
        Caller::Remote {
            name,
            announces,
            voice,
        } => Some(Source {
            name: Component::text(*name),
            entity: None,
            pos: realm.spawn().await.corner(),
            yaw: 0.0,
            pitch: 0.0,
            eyes: 0.0,
            dimension: OVERWORLD,
            level: HIGHEST_LEVEL,
            silent: false,
            announces: *announces,
            seal: None,
            voice: Voice::Remote(voice.clone()),
        }),
    }
}
