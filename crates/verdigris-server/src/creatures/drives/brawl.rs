use crate::creatures::mind::Being;
use crate::creatures::quarry::Mark;
use crate::creatures::route::Route;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::{Drive, LOOK, MOVE};
use crate::presence::distance_squared;

const PAUSE: i64 = 20;
const TURN: f32 = 30.0;
const MOVED_SQUARED: f64 = 1.0;
const DOUBT: f32 = 0.05;
const LEAST_REPLOT: i32 = 4;
const REPLOT_SPREAD: i32 = 7;
const FAR_SQUARED: f64 = 1024.0;
const FAR_REPLOT: i32 = 10;
const AWAY_SQUARED: f64 = 256.0;
const AWAY_REPLOT: i32 = 5;
const LOST_REPLOT: i32 = 15;
const BLOW_PERIOD: i32 = 20;
const RAISE: i32 = 5;
const WEARY_ODDS: i32 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Temper {
    Armed,
    Steady,
    Dogged,
    Feigned,
}

#[derive(Debug, Clone)]
pub(crate) struct Brawl {
    pace: f64,
    temper: Temper,
    route: Option<Route>,
    judged: i64,
    replot: i32,
    rest: i32,
    seen_at: [f64; 3],
    raised: i32,
}

impl Brawl {
    pub(crate) fn new(pace: f64) -> Self {
        Brawl {
            pace,
            temper: Temper::Armed,
            route: None,
            judged: 0,
            replot: 0,
            rest: 0,
            seen_at: [0.0; 3],
            raised: 0,
        }
    }

    pub(crate) fn steady(pace: f64) -> Self {
        Brawl {
            temper: Temper::Steady,
            ..Brawl::new(pace)
        }
    }

    pub(crate) fn dogged(pace: f64) -> Self {
        Brawl {
            temper: Temper::Dogged,
            ..Brawl::new(pace)
        }
    }

    pub(crate) fn feigned(pace: f64) -> Self {
        Brawl {
            temper: Temper::Feigned,
            ..Brawl::new(pace)
        }
    }

    fn close_in<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>, mark: &Mark, seen: bool) {
        self.replot = (self.replot - 1).max(0);
        let moved =
            |from: [f64; 3]| from == [0.0; 3] || distance_squared(from, mark.pos) >= MOVED_SQUARED;
        if !(seen || self.temper == Temper::Dogged)
            || self.replot > 0
            || !(moved(self.seen_at) || being.body.dice.float() < DOUBT)
        {
            return;
        }
        self.seen_at = mark.pos;
        self.replot = LEAST_REPLOT + being.body.dice.bounded(REPLOT_SPREAD);
        let distance = distance_squared(being.body.pos, mark.pos);
        if distance > FAR_SQUARED {
            self.replot += FAR_REPLOT;
        } else if distance > AWAY_SQUARED {
            self.replot += AWAY_REPLOT;
        }
        if !being.close_on(mark.pos, self.pace) {
            self.replot += LOST_REPLOT;
        }
    }
}

impl Drive for Brawl {
    const HOLDS: &'static [usize] = &[MOVE, LOOK];
    const RESTLESS: bool = true;

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        let now = being.scene.now;
        if now - self.judged < PAUSE {
            return false;
        }
        self.judged = now;
        let Some((_, mark)) = being.quarry() else {
            return false;
        };
        self.route = being.approach(mark.pos);
        self.route.is_some() || being.reaches(&mark)
    }

    fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        if self.temper != Temper::Dogged {
            return being.quarry().is_some() && !being.limbs.navigator.is_done();
        }
        let dazzled = being.body.is_dazzled(being.scene.terrain);
        if dazzled && being.body.dice.bounded(WEARY_ODDS) == 0 {
            being.body.hunt.quarry = None;
            return false;
        }
        being.quarry().is_some()
    }

    fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        being.set_out(self.route.take(), self.pace);
        being.body.hunt.fierce = true;
        (self.replot, self.rest, self.raised) = (0, 0, 0);
    }

    fn stop<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        if being.quarry().is_none() {
            being.body.hunt.quarry = None;
        }
        being.body.hunt.fierce = false;
        being.limbs.navigator.halt();
    }

    fn act<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        if let Some((quarry, mark)) = being.quarry() {
            being.limbs.gaze.aim(mark.eye, TURN, TURN);
            let seen = being.sees(quarry, &mark);
            self.close_in(being, &mark, seen);
            self.rest = (self.rest - 1).max(0);
            if self.rest == 0 && seen && being.reaches(&mark) {
                self.rest = BLOW_PERIOD;
                being.swing();
                if self.temper != Temper::Feigned {
                    being.strike(quarry);
                }
            }
        }
        self.raised += 1;
        being.body.hunt.fierce =
            self.temper != Temper::Armed || self.raised >= RAISE && self.rest < BLOW_PERIOD / 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attributes::Attribute;
    use crate::creatures::arrival::Moment;
    use crate::creatures::creature::Note;
    use crate::creatures::mind::Limbs;
    use crate::creatures::quarry::Quarry;
    use crate::creatures::quarry::tests::{hunter, visitor};
    use crate::creatures::random::Random;
    use crate::difficulty::Difficulty;

    #[test]
    fn plus_la_cible_est_loin_moins_le_chemin_est_refait() {
        for (away, least) in [(10.0, 4), (17.0, 9), (33.0, 14)] {
            let mut delays: Vec<i32> = (0..60)
                .map(|seed| {
                    let mut life = hunter(vec![visitor(0, away)]);
                    life.pass();
                    life.creature.dice = Random::seeded(seed);
                    let mark = Mark::of_player(&life.players[0]);
                    let mut brawl = Brawl::new(1.0);
                    life.on_scene(|body, scene| {
                        let limbs = &mut Limbs::default();
                        let mut being = Being { body, limbs, scene };
                        brawl.close_in(&mut being, &mark, true);
                    });
                    brawl.replot
                })
                .collect();
            delays.sort_unstable();
            assert_eq!((delays[0], delays[59]), (least, least + 6), "{away}");
        }
    }

    #[test]
    fn une_melee_feinte_balance_le_bras_sans_toucher() {
        for (mut brawl, blows) in [(Brawl::new(1.0), 2), (Brawl::feigned(1.0), 0)] {
            let mut life = hunter(vec![visitor(0, 1.0)]);
            life.creature.hunt.quarry = Some(Quarry::Player(0));
            life.notes.clear();
            life.strife.raids.clear();
            for _ in 0..=2 * BLOW_PERIOD / 2 {
                life.on_scene(|body, scene| {
                    let limbs = &mut Limbs::default();
                    brawl.act(&mut Being { body, limbs, scene });
                });
            }
            let swings = life.notes.iter();
            let swings = swings.filter(|note| matches!(note, Note::Swing(_)));
            assert_eq!(swings.count(), 2);
            assert_eq!(life.strife.raids.len(), blows);
        }
    }

    #[test]
    fn un_zombie_en_feu_a_main_vide_enflamme_une_fois_sur_deux_en_normal() {
        let mut lit = 0;
        for seed in 0..200 {
            let mut life = hunter(vec![visitor(0, 1.0)]);
            life.moment = Moment::calm(Difficulty::Normal, 18_000);
            life.creature.dice = Random::seeded(seed);
            let most = Attribute::MaxHealth;
            life.creature.attributes.set_base(most, 1000.0);
            life.creature.health = 1000.0;
            for _ in 0..1_000 {
                if !life.strife.raids.is_empty() {
                    break;
                }
                life.creature.burning = 100;
                life.notes.clear();
                life.pass();
            }
            let swung = |note: &Note| matches!(note, Note::Swing(_));
            assert_eq!(life.notes.iter().filter(|note| swung(note)).count(), 1);
            let [raid] = &life.strife.raids[..] else {
                panic!("un seul coup attendu");
            };
            assert_eq!(raid.amount, 3.0);
            assert!([0, 40].contains(&raid.assault.ignition));
            lit += raid.assault.ignition / 40;
        }
        assert!((75..=107).contains(&lit), "{lit} sur 200 pour 0,456");
    }
}
