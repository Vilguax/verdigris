use super::creature::Creature;
use super::herd::Herd;
use super::mind::Limbs;
use super::scene::Scene;
use super::step::{Fate, is_forgotten, pass, tick};
use super::terrain::Terrain;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gait {
    Walks,
    Rides,
    Waits,
}

const REIN_PERIOD: i32 = 5;

impl Creature {
    pub(crate) fn is_ridden(&self) -> bool {
        self.saddle.rider.is_some()
    }

    pub(crate) fn rein_in(&mut self) {
        let ridden = self.is_ridden();
        if self.lived % REIN_PERIOD == 0
            && let Some(mind) = &mut self.mind
        {
            mind.urges.rein(ridden);
        }
    }
}

impl Herd {
    pub(crate) fn shares_mount(&self, creature: &Creature, slot: usize) -> bool {
        let root = self.root_of(slot);
        self.get(root).is_none() || self.steed_of(creature) == Some(root)
    }

    pub(crate) fn gait(&self, slot: usize) -> Gait {
        let mount = self.get(slot).and_then(|creature| creature.saddle.mount);
        if mount.is_some() {
            Gait::Waits
        } else {
            Gait::Walks
        }
    }

    pub(crate) fn after(&self, slot: usize, gait: Gait) -> Option<(usize, Gait)> {
        if gait == Gait::Waits {
            return None;
        }
        let rider = self.get(slot)?.saddle.rider?;
        Some((rider, Gait::Rides))
    }

    pub(crate) fn is_carried_on(&self, rider: &Creature) -> Option<bool> {
        let steed = self.get(self.steed_of(rider)?)?;
        let mind = steed.mind.as_ref()?;
        Some(!mind.limbs.navigator.is_done())
    }

    fn limbs_under(&mut self, rider: &Creature) -> Option<&mut Limbs> {
        let steed = self.get_mut(self.steed_of(rider)?)?;
        Some(&mut steed.mind.as_mut()?.limbs)
    }

    pub(crate) fn trade_paths(&mut self, rider: &Creature, limbs: &mut Limbs) {
        if let Some(under) = self.limbs_under(rider) {
            std::mem::swap(&mut limbs.navigator, &mut under.navigator);
        }
    }

    pub(crate) fn trade_reins(&mut self, rider: &Creature, limbs: &mut Limbs) {
        if let Some(under) = self.limbs_under(rider) {
            std::mem::swap(&mut limbs.steering, &mut under.steering);
        }
    }
}

pub(crate) fn turn<T: Terrain>(
    creature: &mut Creature,
    gait: Gait,
    scene: &mut Scene<'_, T>,
) -> Fate {
    match gait {
        Gait::Walks => tick(creature, scene),
        Gait::Rides => ride(creature, scene),
        Gait::Waits if is_forgotten(creature, scene) => Fate::Leaves,
        Gait::Waits => Fate::Stays,
    }
}

fn ride<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>) -> Fate {
    scene.rally(creature);
    creature.velocity = [0.0; 3];
    let fate = pass(creature, scene);
    let mount = creature.saddle.mount.and_then(|slot| scene.herd.get(slot));
    if fate == Fate::Stays
        && let Some(mount) = mount
    {
        creature.sit_on(mount);
    }
    fate
}
