use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::sync::Notify;

pub(crate) struct Closing {
    open: Arc<AtomicUsize>,
    over: Arc<Notify>,
}

pub(crate) struct Lingering {
    open: Arc<AtomicUsize>,
    over: Arc<Notify>,
}

impl Closing {
    pub(crate) fn watched_by(over: &Arc<Notify>) -> Self {
        Closing {
            open: Arc::default(),
            over: Arc::clone(over),
        }
    }

    pub(crate) fn enter(&self) -> Lingering {
        self.open.fetch_add(1, Ordering::SeqCst);
        Lingering {
            open: Arc::clone(&self.open),
            over: Arc::clone(&self.over),
        }
    }

    pub(crate) fn is_over(&self) -> bool {
        self.open.load(Ordering::SeqCst) == 0
    }
}

impl Drop for Lingering {
    fn drop(&mut self) {
        self.open.fetch_sub(1, Ordering::SeqCst);
        self.over.notify_waiters();
    }
}
