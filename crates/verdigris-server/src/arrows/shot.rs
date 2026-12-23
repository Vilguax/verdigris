use verdigris_protocol::{ItemStack, item_id_of_name};

use super::aim;
use super::flight::{Arrow, Pickup};
use crate::creatures::Random;
use crate::difficulty::Difficulty;
use crate::enchants::Enchants;
use crate::player::ItemSlot;
use crate::target::Prey;

pub(crate) const ARROW: &str = "minecraft:arrow";
pub(super) const SPECTRAL_ARROW: &str = "minecraft:spectral_arrow";
const CREATURE_POWER: f32 = 1.6;
const CLUMSINESS: i32 = 14;
const PRACTICE: i32 = 4;

pub(super) fn ammo_of(kind: &str) -> ItemStack {
    item_id_of_name(kind).map_or(ItemStack::Empty, |item| ItemStack::new(item, 1))
}

pub(super) fn plain_ammo() -> ItemStack {
    ammo_of(ARROW)
}

pub(super) fn kind_of(ammo: &ItemStack) -> &'static str {
    match ammo {
        ItemStack::Item { item, .. } if Some(*item) == item_id_of_name(SPECTRAL_ARROW) => {
            SPECTRAL_ARROW
        }
        _ => ARROW,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Shot {
    pub(crate) from: [f64; 3],
    pub(crate) toward: [f64; 3],
    pub(crate) power: f32,
    pub(crate) spread: f32,
    pub(crate) shooter: Option<Prey>,
    pub(crate) weapon: Option<ItemSlot>,
    pub(crate) ammo: ItemStack,
    pub(crate) critical: bool,
    pub(crate) pickup: Pickup,
    pub(crate) rage: Option<Difficulty>,
    pub(crate) bolt: bool,
}

impl Shot {
    pub(crate) fn new(from: [f64; 3], toward: [f64; 3], power: f32, spread: f32) -> Self {
        Shot {
            from,
            toward,
            power,
            spread,
            shooter: None,
            weapon: None,
            ammo: plain_ammo(),
            critical: false,
            pickup: Pickup::Never,
            rage: None,
            bolt: false,
        }
    }

    pub(crate) fn of_creature(
        id: i32,
        from: [f64; 3],
        target: ([f64; 3], f64),
        difficulty: Difficulty,
    ) -> Self {
        let spread = (CLUMSINESS - PRACTICE * difficulty.id()) as f32;
        Shot {
            shooter: Some(Prey::Creature(id)),
            rage: Some(difficulty),
            ..Shot::new(from, aim::toward(from, target), CREATURE_POWER, spread)
        }
    }

    pub(crate) fn loosed(&self, drift: [f64; 3], dice: Random) -> Arrow {
        let arms = Enchants::of(self.weapon.as_ref());
        let mut arrow = Arrow::new(self.from, [0.0; 3], self.ammo.clone(), dice).armed(arms);
        arrow.shooter = self.shooter;
        arrow.critical = self.critical;
        arrow.pickup = self.pickup;
        arrow.bolt = self.bolt;
        if let Some(difficulty) = self.rage {
            arrow.rage(difficulty.id());
        }
        arrow.throw(self.toward, self.power, self.spread);
        if self.bolt {
            return arrow;
        }
        for (speed, drift) in arrow.body.velocity.iter_mut().zip(drift) {
            *speed += drift;
        }
        arrow
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Shooter {
    pub(crate) uuid: u128,
    pub(crate) entity_id: i32,
    pub(crate) drift: [f64; 3],
}
