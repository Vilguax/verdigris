use verdigris_protocol::item_id_of_name;

use super::creature::Creature;
use super::gear::{CHEST, FEET, HEAD, LEGS, MAIN_HAND, Piece};
use super::peril::Peril;
use super::random::Random;
use crate::difficulty::Difficulty;
use crate::item_slot::slot_of;
use crate::loot_items::enchant_worn;
use crate::player::ItemSlot;

const TIERS: [&str; 6] = [
    "leather",
    "copper",
    "golden",
    "chainmail",
    "iron",
    "diamond",
];
const FIRST_TIERS: i32 = 3;
const SUITS: [(usize, &str); 4] = [
    (HEAD, "helmet"),
    (CHEST, "chestplate"),
    (LEGS, "leggings"),
    (FEET, "boots"),
];
const ENCHANTED: [(usize, f32); 5] = [
    (MAIN_HAND, 0.25),
    (FEET, 0.5),
    (LEGS, 0.5),
    (CHEST, 0.5),
    (HEAD, 0.5),
];
const DRESSED_ODDS: f32 = 0.15;
const BETTER_ODDS: f32 = 0.1087;
const USUAL_GAP: f32 = 0.25;
const HARD_GAP: f32 = 0.1;
const LEAST_POWER: i32 = 5;
const POWER_SPREAD: f32 = 17.0;

pub(crate) fn piece(name: &str) -> Option<Piece> {
    let item = item_id_of_name(&format!("minecraft:{name}"))?;
    Some(Piece::usual(ItemSlot::new(item, 1)))
}

impl Creature {
    pub(crate) fn put_on_armor(&mut self, peril: &Peril, dice: &mut Random) {
        if dice.float() >= DRESSED_ODDS * peril.special() {
            return;
        }
        let first = dice.bounded(FIRST_TIERS) as usize;
        let better = (0..FIRST_TIERS).filter(|_| dice.float() < BETTER_ODDS);
        let tier = TIERS[first + better.count()];
        let gap = if peril.difficulty == Difficulty::Hard {
            HARD_GAP
        } else {
            USUAL_GAP
        };
        for (rank, (place, suit)) in SUITS.into_iter().enumerate() {
            if rank > 0 && dice.float() < gap {
                return;
            }
            if self.gear.at(place).is_none() {
                self.wear(place, piece(&format!("{tier}_{suit}")));
            }
        }
    }

    pub(crate) fn enchant_outfit(&mut self, peril: &Peril, dice: &mut Random) {
        let special = peril.special();
        for (place, odds) in ENCHANTED {
            let Some(mut worn) = self.gear.at(place).cloned() else {
                continue;
            };
            if dice.float() >= odds * special {
                continue;
            }
            let power = LEAST_POWER + dice.bounded((special * POWER_SPREAD) as i32 + 1);
            if let Some(item) = slot_of(enchant_worn(worn.item.item, power, dice)) {
                worn.item = item;
                self.wear(place, Some(worn));
            }
        }
    }
}
