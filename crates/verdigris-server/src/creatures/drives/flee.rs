use crate::creatures::mind::Being;
use crate::creatures::quarry::Quarry;
use crate::creatures::route::Route;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::{Drive, MOVE};
use crate::creatures::wander::{Aim, spot_away};
use crate::presence::distance_squared;

const SIGHT: f64 = 6.0;
const SIGHT_RISE: f64 = 3.0;
const REACH: [f64; 2] = [0.0, 16.0];
const RISE: i32 = 7;
const HASTE_SQUARED: f64 = 49.0;
const WALK: f64 = 1.0;
const SPRINT: f64 = 1.2;

#[derive(Debug, Clone)]
pub(crate) struct Flee {
    dreaded: &'static [&'static str],
    foe: Option<Quarry>,
    route: Option<Route>,
}

impl Flee {
    pub(crate) fn new(dreaded: &'static [&'static str]) -> Self {
        Flee {
            dreaded,
            foe: None,
            route: None,
        }
    }
}

impl Drive for Flee {
    const HOLDS: &'static [usize] = &[MOVE];

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        let area = [SIGHT, SIGHT_RISE, SIGHT];
        let Some((foe, mark)) = being.nearest_beast(self.dreaded, |_| true, SIGHT, area) else {
            return false;
        };
        let (body, terrain) = (&mut *being.body, being.scene.terrain);
        let Some(refuge) = spot_away(body, terrain, Aim::Anywhere, mark.pos, REACH, RISE) else {
            return false;
        };
        if distance_squared(mark.pos, refuge) < distance_squared(mark.pos, body.pos) {
            return false;
        }
        self.foe = Some(foe);
        self.route = being.approach(refuge);
        self.route.is_some()
    }

    fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        !being.limbs.navigator.is_done()
    }

    fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        being.set_out(self.route.take(), WALK);
    }

    fn stop<T: Terrain>(&mut self, _being: &mut Being<'_, '_, T>) {
        self.foe = None;
    }

    fn act<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        let Some(mark) = self.foe.as_mut().and_then(|foe| being.scene.mark(foe)) else {
            return;
        };
        let near = distance_squared(being.body.pos, mark.pos) < HASTE_SQUARED;
        being.limbs.navigator.pace = if near { SPRINT } else { WALK };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::creatures::creature::Creature;
    use crate::creatures::mind::Limbs;
    use crate::creatures::random::Random;
    use crate::creatures::replay::Life;
    use crate::creatures::stage::{Stage, state_of};
    use crate::creatures::strangers::anyone;

    const ARMADILLO: &[&str] = &["minecraft:armadillo"];
    const DEPTH: i32 = 8;
    const FOE: [f64; 3] = [-1.5, 64.0, 0.5];

    fn faced(east: f64, dig: impl Fn([i32; 3]) -> Option<&'static str>) -> Life<Stage> {
        let mut life = Life::bare("spider", [east, 64.0, 0.5]);
        life.creature.on_ground = true;
        let armadillo = Creature::new(anyone("armadillo"), FOE, 0.0, Random::seeded(0));
        life.herd.add(armadillo);
        for x in -24..=24 {
            for z in -24..=24 {
                for y in 64 - DEPTH..64 {
                    if let Some(block) = dig([x, y, z]) {
                        life.terrain.place([x, y, z], state_of(block));
                    }
                }
            }
        }
        life
    }

    fn flights(life: &mut Life<Stage>, seeds: i64) -> usize {
        let runs = |seed: &i64| {
            life.creature.dice = Random::seeded(*seed);
            life.on_scene(|body, scene| {
                let limbs = &mut Limbs::default();
                Flee::new(ARMADILLO).starts(&mut Being { body, limbs, scene })
            })
        };
        (0..seeds).filter(runs).count()
    }

    #[test]
    fn un_refuge_sous_terre_ne_remonte_pas_a_la_surface() {
        let mut life = faced(0.9, |_| Some("stone"));
        let runs = flights(&mut life, 400);
        assert!((100..=200).contains(&runs), "{runs} fuites sur 400");
    }

    #[test]
    fn un_refuge_plus_pres_de_la_menace_est_refuse() {
        let pillar = |[x, _, z]: [i32; 3]| Some(if x == 0 && z == 0 { "stone" } else { "air" });
        for (east, runs) in [(0.9, false), (0.1, true)] {
            let mut life = faced(east, pillar);
            assert_eq!(flights(&mut life, 20_000) > 0, runs, "{east}");
        }
    }
}
