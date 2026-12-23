use super::creature::Creature;
use super::herd::Herd;
use super::navigator::Navigator;
use super::quarry::{Mark, Quarry};
use super::route::Route;
use super::scene::Scene;
use super::steering::{Gaze, Steering};
use super::terrain::Terrain;
use super::urges::Urges;
use crate::item_physics::cell;

const REACH: i32 = 1;
const BLOW_REACH: f32 = 2.04;
const BLOW_MARGIN: f32 = 0.6;

#[derive(Debug, Clone, Default)]
pub(crate) struct Limbs {
    pub(crate) navigator: Navigator,
    pub(crate) steering: Steering,
    pub(crate) gaze: Gaze,
    pub(crate) glimpses: Vec<(Quarry, bool)>,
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

impl Herd {
    pub(crate) fn reaches(&self, hunter: &Creature, mark: &Mark) -> bool {
        let reach = f64::from(BLOW_REACH).sqrt() - f64::from(BLOW_MARGIN);
        let around = self.girth_of(hunter).inflate([reach, 0.0, reach]);
        around.intersects(&mark.bounds)
    }
}

impl<T: Terrain> Being<'_, '_, T> {
    pub(crate) fn go(&mut self, to: [f64; 3], pace: f64) {
        let route = self.plot(to, REACH);
        self.set_out(route, pace);
    }

    pub(crate) fn set_out(&mut self, route: Option<Route>, pace: f64) -> bool {
        let Limbs { navigator, .. } = &mut *self.limbs;
        let steed = self.scene.herd.steed_of(self.body);
        let legs = steed.and_then(|slot| self.scene.herd.get(slot));
        navigator.set_out(legs.unwrap_or(self.body), self.scene.terrain, route, pace)
    }

    pub(crate) fn follow(&mut self, to: [f64; 3], pace: f64) {
        let climbs = self.legs().species.habits.arachnid;
        let reach = if climbs { 0 } else { REACH };
        if climbs {
            self.limbs.navigator.pace = pace;
        }
        if let Some(route) = self.plot(to, reach) {
            self.set_out(Some(route), pace);
        }
    }

    pub(crate) fn approach(&mut self, to: [f64; 3]) -> Option<Route> {
        self.plot(to, 0)
    }

    pub(crate) fn close_on(&mut self, to: [f64; 3], pace: f64) -> bool {
        let route = self.approach(to);
        route.is_some() && self.set_out(route, pace)
    }

    pub(crate) fn reaches(&self, mark: &Mark) -> bool {
        self.scene.herd.reaches(self.body, mark)
    }

    pub(crate) fn face(&mut self, at: [f64; 3], turn: f32) {
        let steed = self.scene.herd.steed_of(self.body);
        if let Some(steed) = steed.and_then(|slot| self.scene.herd.get_mut(slot)) {
            steed.face(at, turn);
        }
        self.body.face(at, turn);
    }

    fn legs(&self) -> &Creature {
        let steed = self.scene.herd.steed_of(self.body);
        steed
            .and_then(|slot| self.scene.herd.get(slot))
            .unwrap_or(self.body)
    }

    fn plot(&mut self, to: [f64; 3], reach: i32) -> Option<Route> {
        let navigator = &mut self.limbs.navigator;
        let steed = self.scene.herd.steed_of(self.body);
        let legs = steed.and_then(|slot| self.scene.herd.get(slot));
        let (legs, terrain) = (legs.unwrap_or(self.body), self.scene.terrain);
        navigator.plot(legs, terrain, to.map(cell), reach)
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
    limbs.glimpses.clear();
    scene.herd.trade_paths(creature, limbs);
    scene.herd.trade_reins(creature, limbs);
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
    scene.herd.trade_paths(creature, limbs);
    let terrain = scene.terrain;
    limbs
        .navigator
        .tick(creature, terrain, scene.now, &mut limbs.steering);
    scene.herd.trade_reins(creature, limbs);
    limbs.leaps |= limbs.steering.tick(creature, terrain);
    let carried = scene.herd.is_carried_on(creature);
    let walks = carried.unwrap_or(!limbs.navigator.is_done());
    limbs.gaze.tick(creature, walks);
    creature.jumping = std::mem::take(&mut limbs.leaps);
    creature.mind = Some(mind);
}
