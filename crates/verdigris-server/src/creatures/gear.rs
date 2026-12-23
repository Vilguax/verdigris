use std::sync::Arc;

use verdigris_protocol::ItemStack;
use verdigris_protocol::combat_tables::WornSlot;
use verdigris_protocol::nbtfile::{Compound, Tag};

use super::creature::Creature;
use crate::enchants::{Enchant, Enchants};
use crate::item_slot::stack_of;
use crate::player::ItemSlot;
use crate::playerdata::{read_stack, write_stack};

pub(crate) const SADDLE: &str = "minecraft:saddle";
pub(crate) const MAIN_HAND: usize = 0;
pub(crate) const OFF_HAND: usize = 1;
pub(crate) const FEET: usize = 2;
pub(crate) const LEGS: usize = 3;
pub(crate) const CHEST: usize = 4;
pub(crate) const HEAD: usize = 5;
pub(crate) const SADDLE_PLACE: usize = 7;
pub(crate) const PLACES: [&str; 8] = [
    "mainhand", "offhand", "feet", "legs", "chest", "head", "body", "saddle",
];
const ARMOR: std::ops::RangeInclusive<usize> = FEET..=HEAD;
pub(crate) const WORN: [WornSlot; 6] = [
    WornSlot::MainHand,
    WornSlot::OffHand,
    WornSlot::Feet,
    WornSlot::Legs,
    WornSlot::Chest,
    WornSlot::Head,
];
const EQUIPMENT: &str = "equipment";
const DROP_CHANCES: &str = "drop_chances";
const USUAL_CHANCE: f32 = 0.085;
const CERTAIN: f32 = 1.0;
const LOOTING_CHANCE: f32 = 0.01;
const GIVEN_CHANCE: f32 = 2.0;
const LEAST_WEAR: i32 = 3;

type Pieces = [Option<Piece>; PLACES.len()];

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Piece {
    pub(crate) item: ItemSlot,
    pub(crate) chance: f32,
}

impl Piece {
    pub(crate) fn usual(item: ItemSlot) -> Self {
        Piece {
            item,
            chance: USUAL_CHANCE,
        }
    }

    pub(crate) fn given(item: ItemSlot) -> Self {
        Piece {
            item,
            chance: GIVEN_CHANCE,
        }
    }

    fn is_certain(&self) -> bool {
        self.chance > CERTAIN
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Gear {
    pieces: Option<Arc<Pieces>>,
    revision: u32,
}

impl PartialEq for Gear {
    fn eq(&self, other: &Self) -> bool {
        match (&self.pieces, &other.pieces) {
            (Some(mine), Some(theirs)) => Arc::ptr_eq(mine, theirs) || mine == theirs,
            (mine, theirs) => mine.is_none() && theirs.is_none(),
        }
    }
}

impl Gear {
    pub(crate) fn at(&self, place: usize) -> Option<&Piece> {
        self.pieces.as_ref()?.get(place)?.as_ref()
    }

    pub(crate) fn revision(&self) -> u32 {
        self.revision
    }

    pub(crate) fn unsure(&self) -> usize {
        let worn = (0..SADDLE_PLACE).filter_map(|place| self.at(place));
        worn.filter(|piece| !piece.is_certain()).count()
    }

    pub(crate) fn protection(&self, kind: i32) -> f32 {
        let worn = ARMOR.filter_map(|place| self.at(place));
        worn.map(|piece| Enchants::of(Some(&piece.item)).protection(kind))
            .sum()
    }

    fn set(&mut self, place: usize, piece: Option<Piece>) {
        self.revision = self.revision.wrapping_add(1);
        let pieces = Arc::make_mut(self.pieces.get_or_insert_default());
        if let Some(held) = pieces.get_mut(place) {
            *held = piece;
        }
        if pieces.iter().all(Option::is_none) {
            self.pieces = None;
        }
    }

    pub(crate) fn changes(&self, before: &Gear) -> Vec<(i8, ItemStack)> {
        if self == before {
            return Vec::new();
        }
        let shown =
            |gear: &Gear, place: usize| stack_of(gear.at(place).map(|piece| piece.item.clone()));
        (0..PLACES.len())
            .map(|place| (place, shown(self, place), shown(before, place)))
            .filter(|(_, now, then)| now != then)
            .map(|(place, now, _)| (place as i8, now))
            .collect()
    }

    pub(crate) fn write(&self, root: &mut Compound, rest: &Compound) {
        let mut equipment = Compound::new();
        let mut chances = Compound::new();
        for (place, name) in PLACES.into_iter().enumerate() {
            let Some(piece) = self.at(place) else {
                continue;
            };
            if let Some(stack) = write_stack(Compound::new(), &piece.item) {
                equipment.set(name, Tag::Compound(stack));
                if piece.chance != USUAL_CHANCE {
                    chances.set(name, Tag::Float(piece.chance));
                }
            }
        }
        for (key, mut slots) in [(EQUIPMENT, equipment), (DROP_CHANCES, chances)] {
            if let Some(others) = rest.get(key).and_then(Tag::as_compound) {
                slots.fill_from(others.clone());
            }
            if !slots.is_empty() {
                root.set(key, Tag::Compound(slots));
            }
        }
    }
}

fn slots_of(root: &mut Compound, key: &str) -> Compound {
    match root.remove(key) {
        Some(Tag::Compound(slots)) => slots,
        _ => Compound::new(),
    }
}

impl Creature {
    pub(crate) fn wear(&mut self, place: usize, piece: Option<Piece>) {
        self.rearmed = true;
        self.refit(place, piece);
    }

    pub(crate) fn refit(&mut self, place: usize, piece: Option<Piece>) {
        if let Some(worn) = WORN.get(place) {
            let item = piece.as_ref().map(|piece| &piece.item);
            self.attributes.equip(*worn, item);
        }
        self.gear.set(place, piece);
    }

    pub(crate) fn is_saddled(&self) -> bool {
        self.gear.at(SADDLE_PLACE).is_some()
    }

    pub(crate) fn read_gear(&mut self, root: &mut Compound) {
        let mut equipment = slots_of(root, EQUIPMENT);
        let mut chances = slots_of(root, DROP_CHANCES);
        for (place, name) in PLACES.into_iter().enumerate() {
            let stack = equipment.get(name).and_then(Tag::as_compound);
            let Some(Ok(Some(item))) = stack.map(read_stack) else {
                continue;
            };
            equipment.remove(name);
            let mut piece = Piece::usual(item);
            if let Some(chance) = chances.remove(name).and_then(|chance| chance.as_f64()) {
                piece.chance = chance as f32;
            }
            self.wear(place, Some(piece));
        }
        for (key, slots) in [(EQUIPMENT, equipment), (DROP_CHANCES, chances)] {
            if !slots.is_empty() {
                root.set(key, Tag::Compound(slots));
            }
        }
    }

    pub(crate) fn shed_gear(&mut self, looting: i32) -> Vec<ItemStack> {
        let mut shed = Vec::new();
        for place in 0..PLACES.len() {
            let Some(piece) = self.gear.at(place).cloned() else {
                continue;
            };
            let chance = piece.chance;
            let cursed = Enchants::of(Some(&piece.item)).level(Enchant::VanishingCurse) > 0;
            if chance == 0.0 || cursed || (self.credit.is_none() && !piece.is_certain()) {
                continue;
            }
            if self.dice.float() >= chance + LOOTING_CHANCE * looting as f32 {
                continue;
            }
            let certain = piece.is_certain();
            let mut item = piece.item;
            if !certain && item.components.is_damageable(item.item) {
                let most = item.components.max_damage(item.item);
                let spread = 1 + self.dice.bounded((most - LEAST_WEAR).max(1));
                let damage = most - self.dice.bounded(spread);
                item.components = item.components.with_damage(damage);
            }
            self.wear(place, None);
            shed.push(item.into());
        }
        shed
    }
}
