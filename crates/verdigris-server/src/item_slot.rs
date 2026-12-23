use verdigris_protocol::{EquipSlot, ItemComponents, ItemStack, component_type_id, equip_slot};

use crate::player::ItemSlot;

const EQUIPPABLE: &str = "minecraft:equippable";
const CUSTOM_NAME: &str = "minecraft:custom_name";

impl ItemSlot {
    pub fn new(item: i32, count: i32) -> Self {
        Self {
            item,
            count,
            components: ItemComponents::EMPTY,
        }
    }

    pub fn with_count(&self, count: i32) -> Self {
        Self {
            count,
            ..self.clone()
        }
    }

    pub fn same_kind(&self, other: &Self) -> bool {
        self.item == other.item && self.components == other.components
    }

    pub fn max_stack(&self) -> i32 {
        self.components.max_stack_size(self.item)
    }

    pub fn is_named(&self) -> bool {
        component_type_id(CUSTOM_NAME).is_some_and(|ty| self.components.get(ty).is_some())
    }

    pub fn is_stackable(&self) -> bool {
        self.max_stack() > 1
            && !(self.components.damage() > 0 && self.components.is_damageable(self.item))
    }

    pub fn equip_slot(&self) -> Option<EquipSlot> {
        if self.components.is_empty() {
            return equip_slot(self.item);
        }
        let ty = component_type_id(EQUIPPABLE)?;
        if self.components.is_removed(ty) {
            return None;
        }
        match self.components.get(ty) {
            None => equip_slot(self.item),
            Some([1, ..]) => Some(EquipSlot::Feet),
            Some([2, ..]) => Some(EquipSlot::Legs),
            Some([3, ..]) => Some(EquipSlot::Chest),
            Some([4, ..]) => Some(EquipSlot::Head),
            Some([5, ..]) => Some(EquipSlot::Offhand),
            Some(_) => None,
        }
    }
}

pub(crate) fn stack_of(slot: Option<ItemSlot>) -> ItemStack {
    slot.map_or(ItemStack::Empty, ItemStack::from)
}

pub(crate) fn slot_of(stack: ItemStack) -> Option<ItemSlot> {
    match stack {
        ItemStack::Empty => None,
        ItemStack::Item {
            item,
            count,
            components,
        } => Some(ItemSlot {
            item,
            count,
            components,
        }),
    }
}

impl From<ItemSlot> for ItemStack {
    fn from(slot: ItemSlot) -> Self {
        ItemStack::with_components(slot.item, slot.count, slot.components)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::{Inventory, PlayerState, SPAWN};
    use std::collections::BTreeMap;
    use verdigris_protocol::{ClickType, GameMode, component_ids, item_id_of_name};

    fn id(name: &str) -> i32 {
        item_id_of_name(name).unwrap()
    }

    fn named(item: i32, count: i32, name: u8) -> ItemSlot {
        let ty = component_type_id("minecraft:custom_name").unwrap();
        ItemSlot {
            components: ItemComponents::EMPTY.with(ty, vec![8, 0, 1, name]).unwrap(),
            ..ItemSlot::new(item, count)
        }
    }

    fn worn(item: i32, damage: i32) -> ItemSlot {
        ItemSlot {
            components: ItemComponents::EMPTY.with_damage(damage),
            ..ItemSlot::new(item, 1)
        }
    }

    fn fixture(mode: GameMode) -> PlayerState {
        let mut player = PlayerState::with_inventory(mode, SPAWN, Inventory::new());
        let dirt = id("minecraft:dirt");
        for (slot, stack) in [
            (1, named(dirt, 3, b'a')),
            (9, named(dirt, 40, b'a')),
            (10, named(dirt, 40, b'b')),
            (11, ItemSlot::new(dirt, 40)),
            (12, worn(id("minecraft:iron_pickaxe"), 7)),
            (13, worn(id("minecraft:iron_pickaxe"), 7)),
            (14, worn(id("minecraft:diamond_helmet"), 9)),
            (36, named(dirt, 63, b'b')),
            (45, named(dirt, 2, b'a')),
        ] {
            player.set_window_slot(slot, stack.into());
        }
        player.menu.cursor = Some(named(dirt, 5, b'a'));
        player
    }

    fn totals(player: &PlayerState, dropped: &[ItemSlot]) -> BTreeMap<String, i32> {
        let mut out = BTreeMap::new();
        let held = (0..46).map(|slot| player.window_slot(slot));
        for stack in held
            .chain([player.cursor()])
            .chain(dropped.iter().cloned().map(ItemStack::from))
        {
            if let Some(slot) = slot_of(stack) {
                *out.entry(format!("{} {:?}", slot.item, slot.components))
                    .or_default() += slot.count;
            }
        }
        out
    }

    #[test]
    fn no_click_loses_or_mixes_components() {
        let modes = [
            ClickType::Pickup,
            ClickType::QuickMove,
            ClickType::Swap,
            ClickType::Throw,
            ClickType::QuickCraft,
            ClickType::PickupAll,
        ];
        for carrying in [true, false] {
            for mode in modes {
                for slot in -1..46 {
                    for button in [0, 1, 40] {
                        let mut player = fixture(GameMode::Survival);
                        if !carrying {
                            player.menu.cursor = None;
                        }
                        let before = totals(&player, &[]);
                        let outcome = player.container_click(slot, button, mode);
                        assert_eq!(
                            totals(&player, &outcome.dropped),
                            before,
                            "{mode:?} case {slot} bouton {button}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn dragging_closing_and_dropping_keep_components() {
        let mut player = fixture(GameMode::Survival);
        let before = totals(&player, &[]);
        for (slot, button) in [(-999, 0), (2, 1), (3, 1), (16, 1), (11, 1), (-999, 2)] {
            player.container_click(slot, button, ClickType::QuickCraft);
        }
        assert_eq!(totals(&player, &[]), before);
        let dirt = id("minecraft:dirt");
        assert_eq!(player.window_slot(2), named(dirt, 1, b'a').into());
        assert_eq!(player.window_slot(11), ItemStack::new(dirt, 40));
        let outcome = player.container_close();
        assert_eq!(totals(&player, &outcome.dropped), before);
        assert_eq!(player.take_from_main(false), named(dirt, 1, b'b').into());
        assert_eq!(player.window_slot(36), named(dirt, 62, b'b').into());
    }

    #[test]
    fn creative_copies_carry_components() {
        let mut player = fixture(GameMode::Creative);
        player.menu.cursor = None;
        player.container_click(12, 2, ClickType::Clone);
        assert_eq!(
            player.menu.cursor,
            Some(worn(id("minecraft:iron_pickaxe"), 7))
        );
        player.menu.cursor = None;
        player.container_click(10, 2, ClickType::Clone);
        assert_eq!(
            player.menu.cursor,
            Some(named(id("minecraft:dirt"), 64, b'b'))
        );
    }

    #[test]
    fn worn_items_equip_and_never_stack() {
        let mut player = fixture(GameMode::Survival);
        player.menu.cursor = None;
        player.container_click(14, 0, ClickType::QuickMove);
        let helmet = worn(id("minecraft:diamond_helmet"), 9);
        assert_eq!(player.menu.armor[0], Some(helmet));

        let stick = id("minecraft:stick");
        let ids = component_ids();
        let mut slot = ItemSlot::new(stick, 1);
        assert!(slot.is_stackable());
        slot.components = slot.components.with(ids.max_damage, vec![9]).unwrap();
        slot.components = slot.components.with_damage(1);
        assert!(!slot.is_stackable());
        assert!(!worn(id("minecraft:iron_pickaxe"), 7).is_stackable());
    }

    #[test]
    fn equipment_slot_follows_the_patch() {
        let ty = component_type_id(EQUIPPABLE).unwrap();
        let mut helmet = ItemSlot::new(id("minecraft:iron_helmet"), 1);
        assert_eq!(helmet.equip_slot(), Some(EquipSlot::Head));
        helmet.components = ItemComponents::EMPTY.excluding(ty).unwrap();
        assert_eq!(helmet.equip_slot(), None);
        for (slot, expected) in [
            (0, None),
            (1, Some(EquipSlot::Feet)),
            (2, Some(EquipSlot::Legs)),
            (3, Some(EquipSlot::Chest)),
            (4, Some(EquipSlot::Head)),
            (5, Some(EquipSlot::Offhand)),
            (6, None),
        ] {
            let mut value = vec![slot, 1];
            value.extend([0; 8]);
            value.push(1);
            helmet.components = ItemComponents::EMPTY.with(ty, value).unwrap();
            assert_eq!(helmet.equip_slot(), expected, "emplacement {slot}");
        }
    }
}
