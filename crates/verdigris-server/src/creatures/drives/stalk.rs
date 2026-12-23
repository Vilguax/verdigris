use crate::creatures::creature::Creature;
use crate::creatures::mind::Being;
use crate::creatures::quarry::Quarry;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::{Drive, TARGET};

const ODDS: i32 = 5;
pub(crate) const PATIENCE: i32 = 30;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Game {
    Players,
    Beasts(&'static [&'static str], fn(&Creature) -> bool),
}

#[derive(Debug, Clone)]
pub(crate) struct Stalk {
    game: Game,
    patience: Option<i32>,
    found: Option<Quarry>,
    unseen: i32,
}

impl Stalk {
    pub(crate) fn new(game: Game, patience: Option<i32>) -> Self {
        Stalk {
            game,
            patience,
            found: None,
            unseen: 0,
        }
    }
}

impl Drive for Stalk {
    const HOLDS: &'static [usize] = &[TARGET];

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        if being.body.dice.bounded(ODDS) != 0 {
            return false;
        }
        self.found = match self.game {
            Game::Players => being.nearest_player(),
            Game::Beasts(kinds, suits) => being.nearest_beast(kinds, suits),
        };
        self.found.is_some()
    }

    fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        being.pursues(self.patience, &mut self.unseen)
    }

    fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        self.unseen = 0;
        being.body.hunt.quarry = self.found.take();
    }

    fn stop<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        being.body.hunt.quarry = None;
    }
}
