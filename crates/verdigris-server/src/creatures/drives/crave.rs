use verdigris_protocol::item_id_of_name;
use verdigris_protocol::item_tables::tag_ids;

use crate::creatures::mind::Being;
use crate::creatures::scene::Passerby;
use crate::creatures::sight::nearest_player;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::{Drive, LOOK, MOVE};
use crate::presence::distance_squared;

const RANGE: f64 = 10.0;
const REST: i32 = 50;
const CLOSE_SQUARED: f64 = 6.25;
const TURN: f32 = 95.0;
const TILT: f32 = 40.0;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Lure {
    Tag(&'static str),
    Item(&'static str),
}

impl Lure {
    pub(crate) fn tempts(self, item: i32) -> bool {
        match self {
            Lure::Tag(tag) => {
                tag_ids("minecraft:item", tag).is_some_and(|items| items.contains(&item))
            }
            Lure::Item(name) => item_id_of_name(name) == Some(item),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Crave {
    pace: f64,
    items: &'static [i32],
    single: Option<i32>,
    rest: i32,
    holder: Option<Passerby>,
}

impl Crave {
    pub(crate) fn new(pace: f64, lure: Lure) -> Self {
        let (items, single) = match lure {
            Lure::Tag(tag) => (tag_ids("minecraft:item", tag).unwrap_or_default(), None),
            Lure::Item(name) => (Default::default(), item_id_of_name(name)),
        };
        Crave {
            pace,
            items,
            single,
            rest: 0,
            holder: None,
        }
    }

    fn tempts(&self, player: &Passerby) -> bool {
        let wanted = |item: &i32| self.single == Some(*item) || self.items.contains(item);
        player.hands.iter().any(wanted)
    }
}

impl Drive for Crave {
    const HOLDS: &'static [usize] = &[MOVE, LOOK];

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        if self.rest > 0 {
            self.rest -= 1;
            return false;
        }
        let here = being.body.pos;
        let suits = |player: &Passerby| self.tempts(player);
        self.holder = nearest_player(being.scene.players, here, here, RANGE, suits);
        self.holder.is_some()
    }

    fn stop<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        self.holder = None;
        self.rest = REST;
        being.limbs.navigator.halt();
    }

    fn act<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        let Some(holder) = self.holder else {
            return;
        };
        being.limbs.gaze.aim(holder.eye(), TURN, TILT);
        if distance_squared(being.body.pos, holder.pos) < CLOSE_SQUARED {
            being.limbs.navigator.halt();
        } else {
            being.follow(holder.pos, self.pace);
        }
    }
}
