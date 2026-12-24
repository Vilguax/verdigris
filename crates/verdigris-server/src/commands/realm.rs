use std::sync::Arc;

use tokio::sync::OnceCell;
use tokio::task::spawn_blocking;
use verdigris_protocol::World;

use super::crowd::{Being, Nature};
use super::visit::{Host, Pending, Reply, visit};
use crate::registry::PlayerRegistry;
use crate::simulation::Simulation;
use crate::spawn_position;

#[derive(Clone)]
pub(crate) struct Realm {
    pub(crate) registry: Arc<PlayerRegistry>,
    pub(crate) world: Arc<World>,
    spawn: Arc<OnceCell<[f64; 3]>>,
}

impl Realm {
    pub(crate) fn new(registry: Arc<PlayerRegistry>, world: Arc<World>) -> Self {
        Realm {
            registry,
            world,
            spawn: Arc::default(),
        }
    }

    pub(crate) async fn spawn(&self) -> [f64; 3] {
        let find = || async {
            let world = Arc::clone(&self.world);
            let found = spawn_blocking(move || spawn_position(&world)).await;
            found.unwrap_or_default().map(f64::floor)
        };
        *self.spawn.get_or_init(find).await
    }

    pub(crate) fn visit<T, F>(&self, being: &Being, act: F) -> Option<Reply<T>>
    where
        T: Send + 'static,
        F: for<'h, 'w, 's> FnOnce(&'h mut Host<'w, 's>) -> Pending<'h, T> + Send + 'static,
    {
        match &being.nature {
            Nature::Player(sheet) => Some(visit(&sheet.sender, act)),
            _ => None,
        }
    }

    pub(crate) async fn simulate<T: Send + 'static>(
        &self,
        act: impl FnOnce(&mut Simulation) -> T + Send + 'static,
    ) -> Option<T> {
        self.registry.core.simulate(act).await
    }
}
