use std::sync::Arc;

use verdigris_protocol::World;

use super::crowd::{Being, Nature};
use super::visit::{Host, Pending, Reply, visit};
use crate::landing::{SpawnPoint, world_spawn};
use crate::registry::PlayerRegistry;
use crate::simulation::Simulation;

#[derive(Clone)]
pub(crate) struct Realm {
    pub(crate) registry: Arc<PlayerRegistry>,
    pub(crate) world: Arc<World>,
}

impl Realm {
    pub(crate) fn new(registry: Arc<PlayerRegistry>, world: Arc<World>) -> Self {
        Realm { registry, world }
    }

    pub(crate) async fn spawn(&self) -> SpawnPoint {
        world_spawn(&self.registry, &self.world).await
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
