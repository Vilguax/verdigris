use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::{Instant, timeout_at};

use crate::registry::{ControlMsg, Outbound, OutboundSender};
use crate::transport::ClientStream;
use crate::{Framing, Session, survival};

pub(crate) const PATIENCE: Duration = Duration::from_secs(2);

pub(crate) type Pending<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

type Errand =
    Box<dyn for<'h, 'w, 's> FnOnce(&'h mut Host<'w, 's>) -> Pending<'h, ()> + Send + 'static>;

type Shelf = Mutex<Option<Errand>>;

pub(crate) struct Host<'w, 's> {
    pub(crate) stream: &'w mut ClientStream,
    pub(crate) framing: &'w Framing,
    pub(crate) session: &'w mut Session<'s>,
    pub(crate) lost: bool,
}

impl Host<'_, '_> {
    pub(crate) async fn send(&mut self, id: i32, payload: &[u8]) {
        if !self.lost {
            self.lost = survival::send(self.stream, self.framing, id, payload).await;
        }
    }

    pub(crate) async fn send_frame(&mut self, frame: &[u8]) {
        if !self.lost {
            self.lost = self.stream.write_all(frame).await.is_err();
        }
    }
}

#[derive(Clone)]
pub struct Visit(Arc<Shelf>);

impl fmt::Debug for Visit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Visit")
    }
}

fn take(shelf: &Shelf) -> Option<Errand> {
    shelf.lock().unwrap_or_else(PoisonError::into_inner).take()
}

impl Visit {
    pub(crate) async fn receive(&self, host: &mut Host<'_, '_>) {
        if let Some(errand) = take(&self.0) {
            errand(host).await;
        }
    }
}

pub(crate) struct Reply<T> {
    answer: oneshot::Receiver<T>,
    errand: Weak<Shelf>,
    deadline: Instant,
}

pub(crate) fn visit<T, F>(sender: &OutboundSender, act: F) -> Reply<T>
where
    T: Send + 'static,
    F: for<'h, 'w, 's> FnOnce(&'h mut Host<'w, 's>) -> Pending<'h, T> + Send + 'static,
{
    let (done, answer) = oneshot::channel();
    let errand: Errand = Box::new(move |host| {
        Box::pin(async move {
            let _ = done.send(act(host).await);
        })
    });
    let shelf = Arc::new(Mutex::new(Some(errand)));
    let reply = Reply {
        answer,
        errand: Arc::downgrade(&shelf),
        deadline: Instant::now() + PATIENCE,
    };
    let _ = sender.send(Outbound::Control(ControlMsg::Visit(Visit(shelf))));
    reply
}

impl<T> Reply<T> {
    pub(crate) async fn wait(self, until: Instant) {
        let _ = timeout_at(until, self.answer).await;
    }

    pub(crate) async fn answer(mut self) -> Option<T> {
        if let Ok(answer) = timeout_at(self.deadline, &mut self.answer).await {
            return answer.ok();
        }
        if self
            .errand
            .upgrade()
            .is_none_or(|shelf| take(&shelf).is_some())
        {
            return None;
        }
        let deadline = Instant::now() + PATIENCE;
        timeout_at(deadline, self.answer).await.ok()?.ok()
    }
}
