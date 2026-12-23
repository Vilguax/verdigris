use crate::creatures::mind::Being;
use crate::creatures::quarry::Quarry;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::{Drive, MOVE};
use crate::presence::distance_squared;

const NEAR_SQUARED: f64 = 9.0;
const AWAY_SQUARED: f64 = 49.0;

#[derive(Debug, Clone, Default)]
pub(crate) struct Swell {
    foe: Option<Quarry>,
}

impl Swell {
    fn is_provoked<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        let Some(mut foe) = self.foe else {
            return false;
        };
        let mark = being.scene.mark(&mut foe);
        self.foe = mark.map(|_| foe);
        mark.is_some_and(|mark| {
            distance_squared(being.body.pos, mark.pos) <= AWAY_SQUARED && being.sees(foe, &mark)
        })
    }
}

impl Drive for Swell {
    const HOLDS: &'static [usize] = &[MOVE];
    const RESTLESS: bool = true;

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        if being.body.fuse.is_growing() {
            return true;
        }
        let quarry = being.quarry();
        let near = |pos| distance_squared(being.body.pos, pos) < NEAR_SQUARED;
        quarry.is_some_and(|(_, mark)| near(mark.pos))
    }

    fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        being.limbs.navigator.halt();
        self.foe = being.quarry().map(|(foe, _)| foe);
    }

    fn act<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        let provoked = self.is_provoked(being);
        being.body.fuse.lean(provoked);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::creatures::mind::Limbs;
    use crate::creatures::quarry::tests::visitor;
    use crate::creatures::replay::Life;
    use crate::creatures::stage::state_of;

    const PREY: Quarry = Quarry::Player(0);

    #[test]
    fn il_s_arrete_pour_gonfler_et_un_mur_le_retient() {
        let mut life = Life::bare("creeper", [0.5, 64.0, 0.5]);
        life.creature.on_ground = true;
        life.creature.hunt.quarry = Some(PREY);
        life.players = vec![visitor(0, 2.9)];
        let mut swell = Swell::default();
        life.on_scene(|body, scene| {
            let limbs = &mut Limbs::default();
            let mut being = Being { body, limbs, scene };
            being.go([-6.5, 64.0, 0.5], 1.0);
            assert!(!being.limbs.navigator.is_done());
            assert!(swell.starts(&mut being));
            swell.start(&mut being);
            assert!(being.limbs.navigator.is_done());
        });
        for (wall, trend) in [("air", 1), ("stone", -1), ("air", 1)] {
            for y in 64..67 {
                life.terrain.place([0, y, 2], state_of(wall));
            }
            life.on_scene(|body, scene| {
                let limbs = &mut Limbs::default();
                swell.act(&mut Being { body, limbs, scene });
            });
            assert_eq!(life.creature.fuse.trend, trend, "{wall}");
        }
    }
}
