use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::time::timeout;

use crate::simulation::Simulation;

const PATIENCE: Duration = Duration::from_secs(2);

pub(crate) type Experiment = Box<dyn FnOnce(&mut Simulation) + Send>;

pub(crate) enum CoreRequest {
    SaveChunks(oneshot::Sender<bool>),
    Simulate(Experiment),
    Stop,
}

pub(crate) struct CoreLink {
    requests: Mutex<Option<UnboundedSender<CoreRequest>>>,
    autosave: AtomicBool,
}

impl CoreLink {
    pub(crate) fn new() -> Self {
        CoreLink {
            requests: Mutex::new(None),
            autosave: AtomicBool::new(true),
        }
    }

    pub(crate) fn attach(&self) -> UnboundedReceiver<CoreRequest> {
        let (sender, requests) = unbounded_channel();
        *self.requests.lock().unwrap_or_else(PoisonError::into_inner) = Some(sender);
        requests
    }

    pub(crate) fn autosave(&self) -> bool {
        self.autosave.load(Ordering::Relaxed)
    }

    pub(crate) fn switch_autosave(&self, active: bool) -> bool {
        self.autosave.swap(active, Ordering::Relaxed) != active
    }

    fn ask(&self, request: CoreRequest) {
        let requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(requests) = &*requests {
            let _ = requests.send(request);
        }
    }

    pub(crate) fn stop(&self) {
        self.ask(CoreRequest::Stop);
    }

    pub(crate) async fn save_chunks(&self) -> bool {
        let (done, saved) = oneshot::channel();
        self.ask(CoreRequest::SaveChunks(done));
        saved.await.unwrap_or(false)
    }

    pub(crate) async fn simulate<T: Send + 'static>(
        &self,
        act: impl FnOnce(&mut Simulation) -> T + Send + 'static,
    ) -> Option<T> {
        let (done, told) = oneshot::channel();
        self.ask(CoreRequest::Simulate(Box::new(move |simulation| {
            let _ = done.send(act(simulation));
        })));
        timeout(PATIENCE, told).await.ok()?.ok()
    }
}
