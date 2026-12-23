use crate::creatures::fiend::DAZZLING;
use crate::creatures::gear::HEAD;
use crate::creatures::mind::Being;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::{Drive, MOVE};

const NIGHTFALL: u8 = 4;
const TRIES: usize = 10;
const REACH: i32 = 10;
const RISE: i32 = 3;

impl<T: Terrain> Being<'_, '_, T> {
    fn fears_sun(&self) -> bool {
        self.scene.moment.sky.darkness < NIGHTFALL && self.body.gear.at(HEAD).is_none()
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Lurk;

impl Drive for Lurk {
    const HOLDS: &'static [usize] = &[];

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        being.fears_sun()
    }

    fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        being.limbs.navigator.shuns_sky = true;
    }

    fn stop<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        being.limbs.navigator.shuns_sky = false;
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Shelter {
    pace: f64,
    refuge: [f64; 3],
}

impl Shelter {
    pub(crate) fn new(pace: f64) -> Self {
        Shelter {
            pace,
            refuge: [0.0; 3],
        }
    }
}

impl Drive for Shelter {
    const HOLDS: &'static [usize] = &[MOVE];

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        let feet = being.body.feet();
        let terrain = being.scene.terrain;
        if being.body.burning <= 0
            || !being.fears_sun()
            || being.quarry().is_some()
            || !terrain.is_open(feet)
        {
            return false;
        }
        let dice = &mut being.body.dice;
        let found = (0..TRIES).find_map(|_| {
            let away = [REACH, RISE, REACH].map(|reach| dice.bounded(2 * reach) - reach);
            let at = std::array::from_fn(|axis| feet[axis] + away[axis]);
            let fit = !terrain.is_open(at) && terrain.is_lit(at, DAZZLING);
            fit.then_some(at)
        });
        let Some(refuge) = found else {
            return false;
        };
        self.refuge = refuge.map(f64::from);
        true
    }

    fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        !being.limbs.navigator.is_done()
    }

    fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        being.go(self.refuge, self.pace);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::creatures::arrival::Moment;
    use crate::creatures::gear::{HEAD, MAIN_HAND};
    use crate::creatures::outfit::piece;
    use crate::creatures::quarry::tests::visitor;
    use crate::creatures::replay::Life;
    use crate::creatures::skeleton::tests::archer;
    use crate::creatures::stage::Stage;
    use crate::difficulty::Difficulty;

    const NOON: i64 = 6_000;

    fn shaded(zs: std::ops::RangeInclusive<i32>) -> Life<Stage> {
        let mut life = Life::bare("skeleton", [0.5, 64.0, 0.5]);
        life.moment = Moment::calm(Difficulty::Normal, NOON);
        let cells: Vec<String> = (-12..=12)
            .flat_map(|x| (61..=67).map(move |y| (x, y)))
            .flat_map(|(x, y)| zs.clone().map(move |z| format!("{x} {y} {z}")))
            .collect();
        let light = json!({ "14": cells.join(" ") });
        life.terrain = Stage::new("stone", &json!({})).lit(&light, 0);
        life.creature.on_ground = true;
        life
    }

    #[test]
    fn sans_casque_il_poursuit_de_jour_sans_quitter_l_ombre() {
        let mut life = shaded(-12..=4);
        life.creature.wear(MAIN_HAND, piece("stick"));
        life.players = vec![visitor(0, 9.0)];
        let farthest = |life: &mut Life<Stage>| {
            let steps = (0..300).map(|_| {
                life.pass();
                life.creature.pos[2]
            });
            steps.fold(f64::MIN, f64::max)
        };
        let kept = farthest(&mut life);
        assert!((3.0..5.0).contains(&kept), "{kept}");
        life.creature.wear(HEAD, piece("iron_helmet"));
        let freed = farthest(&mut life);
        assert!(freed > 7.0, "{freed}");
    }

    #[test]
    fn en_feu_il_ne_court_vers_l_ombre_que_depuis_le_plein_jour() {
        for (sunny, runs) in [(true, true), (false, false)] {
            let from = if sunny { 2 } else { -12 };
            let mut life = shaded(from..=12);
            life.creature.burning = 200;
            let ran = (0..8).any(|_| {
                life.pass();
                let mind = life.creature.mind.as_ref().unwrap();
                !mind.limbs.navigator.is_done()
            });
            assert_eq!(ran, runs, "{sunny}");
        }
    }

    #[test]
    fn sur_une_dalle_l_ombre_se_juge_a_la_case_du_corps() {
        let mut life = archer(Difficulty::Normal, &[]);
        let shade = json!({"14": "0 64 0"});
        let slab = json!({"smooth_stone_slab": "0 64 0"});
        life.terrain = Stage::new("stone", &slab).lit(&shade, 0);
        life.creature.pos = [0.5, 64.5, 0.5];
        let mut navigator = crate::creatures::navigator::Navigator::default();
        navigator.shuns_sky = true;
        let route = navigator.plot(&life.creature, &life.terrain, [4, 64, 0], 0);
        assert!(navigator.set_out(&life.creature, &life.terrain, route, 1.0));
    }
}
