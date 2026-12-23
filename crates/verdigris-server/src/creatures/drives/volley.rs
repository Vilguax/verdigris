use crate::creatures::mind::Being;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::{Drive, LOOK, MOVE};
use crate::presence::distance_squared;

const TURN: f32 = 30.0;
const RANGE_SQUARED: f64 = 225.0;
const FAR_SQUARED: f64 = 168.75;
const NEAR_SQUARED: f64 = 56.25;
const SETTLED: i32 = 20;
const SWERVE_PERIOD: i32 = 20;
const SWERVE_ODDS: f64 = 0.3;
const LEAN: f32 = 0.5;
const FULL_DRAW: i32 = 20;
const LONGEST_BLIND: i32 = -60;
const NONE: i32 = -1;

#[derive(Debug, Clone)]
pub(crate) struct Volley {
    pace: f64,
    rest: i32,
    seen: i32,
    aside: i32,
    clockwise: bool,
    backward: bool,
}

impl Volley {
    pub(crate) fn new(pace: f64) -> Self {
        Volley {
            pace,
            rest: NONE,
            seen: 0,
            aside: NONE,
            clockwise: false,
            backward: false,
        }
    }

    fn swerve<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        let mut turns = || f64::from(being.body.dice.float()) < SWERVE_ODDS;
        self.clockwise ^= turns();
        self.backward ^= turns();
        self.aside = 0;
    }
}

impl Drive for Volley {
    const HOLDS: &'static [usize] = &[MOVE, LOOK];
    const RESTLESS: bool = true;

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        being.body.bow().is_some() && being.quarry().is_some()
    }

    fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        being.body.bow().is_some() && (being.quarry().is_some() || !being.limbs.navigator.is_done())
    }

    fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        being.body.hunt.fierce = true;
    }

    fn stop<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        being.body.hunt.fierce = false;
        being.body.hunt.drawn = None;
        (self.seen, self.rest) = (0, NONE);
    }

    fn act<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        let Some((quarry, mark)) = being.quarry() else {
            return;
        };
        let distance = distance_squared(being.body.pos, mark.pos);
        let seen = being.sees(quarry, &mark);
        if seen != (self.seen > 0) {
            self.seen = 0;
        }
        self.seen += if seen { 1 } else { -1 };
        if distance <= RANGE_SQUARED && self.seen >= SETTLED {
            being.limbs.navigator.halt();
            self.aside += 1;
        } else {
            being.follow(mark.pos, self.pace);
            self.aside = NONE;
        }
        if self.aside >= SWERVE_PERIOD {
            self.swerve(being);
        }
        if self.aside > NONE {
            if distance > FAR_SQUARED {
                self.backward = false;
            } else if distance < NEAR_SQUARED {
                self.backward = true;
            }
            let ahead = if self.backward { -LEAN } else { LEAN };
            let across = if self.clockwise { LEAN } else { -LEAN };
            being.limbs.steering.sidle(ahead, across);
            being.body.face(mark.eye, TURN);
        } else {
            being.limbs.gaze.aim(mark.eye, TURN, TURN);
        }
        match being.body.hunt.drawn {
            Some(_) if !seen && self.seen < LONGEST_BLIND => being.body.hunt.drawn = None,
            Some(ticks) if seen && ticks >= FULL_DRAW => {
                being.body.hunt.drawn = None;
                being.shoot(&mark);
                self.rest = being.body.hunt.reload;
            }
            Some(_) => {}
            None => {
                self.rest -= 1;
                if self.rest <= 0 && self.seen >= LONGEST_BLIND {
                    being.body.draw();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::creatures::gear::MAIN_HAND;
    use crate::creatures::quarry::Quarry;
    use crate::creatures::quarry::tests::visitor;
    use crate::creatures::replay::Life;
    use crate::creatures::skeleton::tests::{archer, next_shot};
    use crate::creatures::stage::{Stage, state_of};
    use crate::creatures::terrain::Terrain;
    use crate::difficulty::Difficulty;

    const BOW: &[(usize, &str)] = &[(MAIN_HAND, "bow")];

    fn facing(away: f64) -> Life<Stage> {
        let mut life = archer(Difficulty::Normal, BOW);
        life.players = vec![visitor(0, away)];
        life
    }

    fn walks(life: &Life<Stage>) -> bool {
        let mind = life.creature.mind.as_ref().unwrap();
        !mind.limbs.navigator.is_done()
    }

    fn wall(life: &Life<Stage>, block: &str) {
        for x in -6..=6 {
            for y in 64..=69 {
                life.terrain.place([x, y, 4], state_of(block));
            }
        }
    }

    #[test]
    fn il_s_arrete_a_quinze_blocs_et_ne_recule_plus_au_dela_de_treize() {
        for (away, halts, backs) in [
            (12.9, true, true),
            (13.1, true, false),
            (15.0, true, false),
            (15.1, false, false),
        ] {
            let mut life = facing(away);
            let steps: Vec<(bool, bool)> = (0..600)
                .map(|_| {
                    life.pass();
                    (walks(&life), life.creature.forward < 0.0)
                })
                .collect();
            let settled = &steps[60..];
            assert_eq!(settled.iter().all(|(walks, _)| !walks), halts, "{away}");
            assert_eq!(settled.iter().any(|(_, backs)| *backs), backs, "{away}");
        }
    }

    #[test]
    fn un_mur_retient_la_fleche_puis_fait_abandonner_l_arc() {
        let hidden = || {
            let mut life = facing(8.0);
            life.pass();
            life.creature.struck_by(Quarry::Player(0));
            next_shot(&mut life);
            let drawing = (0..100).any(|_| {
                life.pass();
                life.creature.hunt.drawn == Some(10)
            });
            assert!(drawing);
            wall(&life, "stone");
            life.strife.shots.clear();
            life
        };
        let mut life = hidden();
        let held: Vec<Option<i32>> = (0..200)
            .map(|_| {
                life.pass();
                assert!(life.creature.hunt.quarry.is_some());
                life.creature.hunt.drawn
            })
            .collect();
        let kept = held.iter().take_while(|drawn| drawn.is_some()).count();
        assert_eq!(kept, 60);
        assert!(held[kept..].iter().all(Option::is_none));
        assert!(life.strife.shots.is_empty());
        wall(&life, "air");
        assert_eq!(next_shot(&mut life), 21);

        let mut life = hidden();
        for _ in 0..40 {
            life.pass();
        }
        wall(&life, "air");
        assert_eq!(next_shot(&mut life), 1);
    }

    #[test]
    fn une_cible_perdue_puis_retrouvee_n_attend_pas_la_recharge() {
        let mut life = facing(8.0);
        next_shot(&mut life);
        let lost = std::mem::take(&mut life.players);
        for _ in 0..4 {
            life.pass();
        }
        assert!(!life.creature.hunt.fierce);
        life.players = lost;
        let drawn = (0..100).find(|_| {
            life.pass();
            life.creature.hunt.quarry.is_some()
        });
        drawn.unwrap();
        for _ in 0..3 {
            life.pass();
        }
        assert!(life.creature.hunt.drawn.is_some());
    }

    #[test]
    fn sans_cible_il_reste_menacant_jusqu_au_bout_de_son_chemin() {
        let mut life = facing(15.5);
        for _ in 0..30 {
            life.pass();
        }
        assert!(walks(&life) && life.creature.hunt.fierce);
        life.players.clear();
        for _ in 0..10 {
            life.pass();
        }
        assert!(walks(&life) && life.creature.hunt.fierce);
        life.creature.mind.as_mut().unwrap().limbs.navigator.halt();
        for _ in 0..2 {
            life.pass();
        }
        assert!(!life.creature.hunt.fierce);
    }
}
