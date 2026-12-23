use super::creature::Creature;
use super::navigator::Navigator;
use super::route::Route;
use super::scene::Scene;
use super::steering::{Gaze, Steering};
use super::terrain::Terrain;
use super::urges::Urges;
use crate::item_physics::cell;

const REACH: i32 = 1;

#[derive(Debug, Clone, Default)]
pub(crate) struct Limbs {
    pub(crate) navigator: Navigator,
    pub(crate) steering: Steering,
    pub(crate) gaze: Gaze,
    pub(crate) leaps: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Mind {
    pub(crate) targets: Urges,
    pub(crate) urges: Urges,
    pub(crate) limbs: Limbs,
}

pub(crate) struct Being<'a, 's, T> {
    pub(crate) body: &'a mut Creature,
    pub(crate) limbs: &'a mut Limbs,
    pub(crate) scene: &'a mut Scene<'s, T>,
}

impl<T: Terrain> Being<'_, '_, T> {
    pub(crate) fn go(&mut self, to: [f64; 3], pace: f64) {
        let route = self.plot(to);
        let Limbs { navigator, .. } = &mut *self.limbs;
        navigator.set_out(self.body, self.scene.terrain, route, pace);
    }

    pub(crate) fn follow(&mut self, to: [f64; 3], pace: f64) {
        let Some(route) = self.plot(to) else {
            return;
        };
        let Limbs { navigator, .. } = &mut *self.limbs;
        navigator.set_out(self.body, self.scene.terrain, Some(route), pace);
    }

    fn plot(&mut self, to: [f64; 3]) -> Option<Route> {
        let navigator = &mut self.limbs.navigator;
        navigator.plot(self.body, self.scene.terrain, to.map(cell), REACH)
    }
}

pub(crate) fn reroute(
    creature: &mut Creature,
    terrain: &impl Terrain,
    reshaped: &[[i32; 3]],
    now: i64,
) {
    let Some(mut mind) = creature.mind.take() else {
        return;
    };
    for &at in reshaped {
        mind.limbs.navigator.disturb(creature, terrain, now, at);
    }
    creature.mind = Some(mind);
}

pub(crate) fn think<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>) {
    creature.idle += 1;
    let Some(mut mind) = creature.mind.take() else {
        return;
    };
    let Mind {
        targets,
        urges,
        limbs,
    } = &mut *mind;
    let whole = creature.lived <= 1 || (creature.lived.wrapping_add(creature.id)) % 2 == 0;
    let mut being = Being {
        body: creature,
        limbs,
        scene,
    };
    for list in [targets, urges] {
        if whole {
            list.cycle(&mut being);
        } else {
            list.prolong(&mut being);
        }
    }
    let terrain = scene.terrain;
    limbs
        .navigator
        .tick(creature, terrain, scene.now, &mut limbs.steering);
    limbs.leaps |= limbs.steering.tick(creature, terrain);
    limbs.gaze.tick(creature, !limbs.navigator.is_done());
    creature.jumping = std::mem::take(&mut limbs.leaps);
    creature.mind = Some(mind);
}
