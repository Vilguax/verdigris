use verdigris_protocol::combat_tables::Kinetic;

use crate::creatures::lance::Lance;
use crate::creatures::mind::Being;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::{Drive, LOOK, MOVE};
use crate::creatures::wander::{Aim, spot_away};
use crate::presence::distance_squared;

const TURN: f32 = 30.0;
const RUN_UP_SQUARED: f64 = 100.0;
const CLOSE_SQUARED: f64 = 4.0;
const PULL_BACK: [f64; 2] = [6.0, 7.0];
const WITHDRAW: [f64; 2] = [9.0, 11.0];
const LEAST_WITHDRAWAL: [f64; 2] = [0.0, 1.0];
const RISE: i32 = 7;
const MOUNTED_ROOM: f64 = 2.0;
const LONGEST_FLIGHT: i32 = 50;

#[derive(Debug, Clone)]
pub(crate) struct Joust {
    pace: f64,
    left: Option<i32>,
    retreat: Option<[f64; 3]>,
    flight: i32,
    done: bool,
}

fn withdraw<T: Terrain>(
    being: &mut Being<'_, '_, T>,
    from: [f64; 3],
    range: [f64; 2],
) -> Option<[f64; 3]> {
    spot_away(
        being.body,
        being.scene.terrain,
        Aim::Land,
        from,
        range,
        RISE,
    )
}

fn cycles(kinetic: &Kinetic) -> i32 {
    let ticks = kinetic.damage.map_or(0, |wanted| wanted.max_ticks);
    (kinetic.delay + ticks + 1) / 2
}

impl Joust {
    pub(crate) fn new(pace: f64) -> Self {
        Joust {
            pace,
            left: None,
            retreat: None,
            flight: 0,
            done: false,
        }
    }
}

impl Drive for Joust {
    const HOLDS: &'static [usize] = &[MOVE, LOOK];

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        being.quarry().is_some()
            && being.body.hunt.lance.is_none()
            && being.body.kinetic().is_some()
    }

    fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        !self.done && being.quarry().is_some() && being.body.kinetic().is_some()
    }

    fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        *self = Joust::new(self.pace);
        being.body.hunt.fierce = true;
    }

    fn stop<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        being.limbs.navigator.halt();
        being.body.hunt.fierce = false;
        being.body.hunt.lance = None;
    }

    fn act<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        let Some((_, mark)) = being.quarry() else {
            return;
        };
        let far = distance_squared(being.body.pos, mark.pos);
        let mounted = being.body.saddle.mount.is_some();
        let room = if mounted { MOUNTED_ROOM } else { 0.0 };
        let distance = far.sqrt() - room;
        being.body.face(mark.eye, TURN);
        being.limbs.gaze.aim(mark.eye, TURN, TURN);
        let mut left = match self.left {
            Some(left) => left,
            None if far > RUN_UP_SQUARED => {
                being.go(mark.pos, self.pace);
                return;
            }
            None => {
                being.body.hunt.lance = Some(Lance::default());
                being.body.kinetic().as_ref().map_or(0, cycles)
            }
        };
        left -= 1;
        self.left = Some(left);
        if left == 0 {
            being.body.hunt.lance = None;
            let range = [0, 1].map(|end| (WITHDRAW[end] - distance).max(LEAST_WITHDRAWAL[end]));
            self.retreat = withdraw(being, mark.pos, range);
            self.flight = 1;
        }
        if self.flight > 0 {
            self.flight += 1;
            if self.flight > LONGEST_FLIGHT {
                self.done = true;
                return;
            }
        }
        if let Some(refuge) = self.retreat {
            being.go(refuge, self.pace);
            if being.limbs.navigator.is_done() {
                self.done |= self.flight > 0;
                self.retreat = None;
            }
        } else {
            being.go(mark.pos, self.pace);
            if far < CLOSE_SQUARED || being.limbs.navigator.is_done() {
                let range = PULL_BACK.map(|end| end - distance);
                self.retreat = withdraw(being, mark.pos, range);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use verdigris_protocol::item_id_of_name;

    use crate::creatures::gear::{MAIN_HAND, Piece};
    use crate::creatures::quarry::tests::{hunter, visitor};
    use crate::player::ItemSlot;

    #[test]
    fn la_lance_se_couche_119_cycles_puis_la_fuite_en_dure_50() {
        let mut life = hunter(vec![visitor(0, 6.0)]);
        let spear = item_id_of_name("minecraft:iron_spear").unwrap();
        let spear = Piece::usual(ItemSlot::new(spear, 1));
        life.creature.wear(MAIN_HAND, Some(spear));
        let mut spans = Vec::new();
        let mut couched = false;
        for now in 0..1200 {
            life.pass();
            if life.creature.hunt.lance.is_some() != couched {
                couched = !couched;
                spans.push(now);
            }
        }
        let spans: Vec<i32> = spans.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert_eq!(spans[..3], [236, 100, 236]);
    }
}
