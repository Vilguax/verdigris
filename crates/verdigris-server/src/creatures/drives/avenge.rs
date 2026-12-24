use verdigris_protocol::collision::Aabb;

use crate::creatures::mind::Being;
use crate::creatures::quarry::Quarry;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::{Drive, TARGET};
use crate::rules::Rule;

const PATIENCE: i32 = 150;
const ALERT_RISE: f64 = 10.0;

#[derive(Debug, Clone)]
pub(crate) struct Avenge {
    allies: &'static [&'static str],
    settled: i32,
    foe: Option<Quarry>,
    unseen: i32,
}

impl Avenge {
    pub(crate) fn new(allies: &'static [&'static str]) -> Self {
        Avenge {
            allies,
            settled: 0,
            foe: None,
            unseen: 0,
        }
    }

    fn alert<T: Terrain>(&self, being: &mut Being<'_, '_, T>) {
        let range = being.body.range();
        let [x, y, z] = being.body.pos;
        let area = Aabb {
            min: [x, y, z],
            max: [x + 1.0, y + 1.0, z + 1.0],
        }
        .inflate([range, ALERT_RISE, range]);
        let mut near = std::mem::take(&mut being.scene.scratch.neighbors);
        being.scene.herd.around(&area, &mut near);
        for &slot in &near {
            if let Some(ally) = being.scene.herd.get_mut(slot)
                && self.allies.contains(&ally.species.name)
                && ally.hunt.quarry.is_none()
            {
                ally.hunt.quarry = self.foe;
            }
        }
        being.scene.scratch.neighbors = near;
    }
}

impl Drive for Avenge {
    const HOLDS: &'static [usize] = &[TARGET];

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        if being.body.hunt.struck == self.settled {
            return false;
        }
        let Some(foe) = &mut being.body.hunt.foe else {
            return false;
        };
        let shared = being.scene.moment.rules.allows(Rule::UniversalAnger);
        if shared && matches!(foe, Quarry::Player(_)) {
            return false;
        }
        let fair = being.scene.mark(foe).is_some_and(|mark| mark.fair);
        self.foe = fair.then_some(*foe);
        fair
    }

    fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        if being.body.hunt.quarry.is_none() {
            being.body.hunt.quarry = self.foe;
        }
        being.pursues(Some(PATIENCE), &mut self.unseen)
    }

    fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        self.unseen = 0;
        self.settled = being.body.hunt.struck;
        being.body.hunt.quarry = self.foe;
        self.alert(being);
    }

    fn stop<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        being.body.hunt.quarry = None;
    }
}
