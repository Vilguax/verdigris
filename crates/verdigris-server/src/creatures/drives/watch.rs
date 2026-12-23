use crate::creatures::mind::Being;
use crate::creatures::scene::Passerby;
use crate::creatures::sight::{nearest_player, sees};
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::{Drive, LOOK, MOVE};
use crate::presence::distance_squared;

const ODDS: f32 = 0.02;
const LEAST_WATCH: i32 = 40;
const LEAST_GAPE: i32 = 20;

#[derive(Debug, Clone)]
pub(crate) struct Watch {
    range: f64,
    watched: Option<i32>,
    left: i32,
}

impl Watch {
    pub(crate) fn new(range: f64) -> Self {
        Watch {
            range,
            watched: None,
            left: 0,
        }
    }

    fn watched<T: Terrain>(&self, being: &Being<'_, '_, T>) -> Option<Passerby> {
        let mut players = being.scene.players.iter();
        players
            .find(|player| Some(player.id) == self.watched)
            .copied()
    }
}

impl Drive for Watch {
    const HOLDS: &'static [usize] = &[LOOK];

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        if being.body.dice.float() >= ODDS {
            return false;
        }
        let (here, eye) = (being.body.pos, being.body.eye());
        let terrain = being.scene.terrain;
        let seen = |player: &Passerby| sees(terrain, eye, player.eye());
        let player = nearest_player(being.scene.players, here, eye, self.range, seen);
        self.watched = player.map(|player| player.id);
        self.watched.is_some()
    }

    fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        self.left > 0
            && self.watched(being).is_some_and(|player| {
                let distance = distance_squared(being.body.pos, player.pos);
                player.alive && distance <= self.range * self.range
            })
    }

    fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        let ticks = LEAST_WATCH + being.body.dice.bounded(LEAST_WATCH);
        self.left = (ticks + 1) / 2;
    }

    fn stop<T: Terrain>(&mut self, _being: &mut Being<'_, '_, T>) {
        self.watched = None;
    }

    fn act<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        if let Some(player) = self.watched(being).filter(|player| player.alive) {
            being.limbs.gaze.rest_on(player.eye());
            self.left -= 1;
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Gape {
    toward: [f64; 2],
    left: i32,
}

impl Drive for Gape {
    const HOLDS: &'static [usize] = &[MOVE, LOOK];
    const RESTLESS: bool = true;

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        being.body.dice.float() < ODDS
    }

    fn lasts<T: Terrain>(&mut self, _being: &mut Being<'_, '_, T>) -> bool {
        self.left >= 0
    }

    fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        let angle = 2.0 * std::f64::consts::PI * being.body.dice.double();
        self.toward = [angle.cos(), angle.sin()];
        self.left = LEAST_GAPE + being.body.dice.bounded(LEAST_GAPE);
    }

    fn act<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        self.left -= 1;
        let [x, y, z] = being.body.eye();
        let [ahead, aside] = self.toward;
        being.limbs.gaze.rest_on([x + ahead, y, z + aside]);
    }
}
