use verdigris_protocol::{ClickType, EquipSlot, GameMode, equip_slot, max_stack_size};

use crate::player::{ItemSlot, PlayerState};

pub type DroppedStack = ItemSlot;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MenuSlots {
    pub crafting: [Option<ItemSlot>; 4],
    pub armor: [Option<ItemSlot>; 4],
    pub offhand: Option<ItemSlot>,
    pub cursor: Option<ItemSlot>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClickOutcome {
    pub changed: Vec<i16>,
    pub cursor_changed: bool,
    pub dropped: Vec<DroppedStack>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseOutcome {
    pub changed: Vec<i16>,
    pub cursor_changed: bool,
    pub dropped: Vec<DroppedStack>,
    pub returned: Vec<(u8, ItemSlot)>,
}

fn same_item(a: ItemSlot, b: ItemSlot) -> bool {
    a.item == b.item
}

fn stackable(item: i32) -> bool {
    max_stack_size(item) > 1
}

fn slot_limit(slot: i16) -> i32 {
    if (5..=8).contains(&slot) { 1 } else { 99 }
}

fn slot_cap(slot: i16, item: i32) -> i32 {
    slot_limit(slot).min(max_stack_size(item) as i32)
}

fn slot_accepts(slot: i16, item: i32) -> bool {
    match slot {
        0 => false,
        5..=8 => {
            let want = match slot {
                5 => EquipSlot::Head,
                6 => EquipSlot::Chest,
                7 => EquipSlot::Legs,
                _ => EquipSlot::Feet,
            };
            equip_slot(item) == Some(want)
        }
        1..=4 | 9..=45 => true,
        _ => false,
    }
}

fn index_to_window(index: usize) -> i16 {
    match index {
        0..=8 => 36 + index as i16,
        9..=35 => index as i16,
        40 => 45,
        _ => 0,
    }
}

impl PlayerState {
    fn window_get(&self, slot: i16) -> Option<ItemSlot> {
        match slot {
            1..=4 => self.menu.crafting[(slot - 1) as usize],
            5..=8 => self.menu.armor[(slot - 5) as usize],
            9..=35 => self.inventory.slots[slot as usize],
            36..=44 => self.inventory.slots[(slot - 36) as usize],
            45 => self.menu.offhand,
            _ => None,
        }
    }

    fn window_set(&mut self, slot: i16, val: Option<ItemSlot>) {
        match slot {
            1..=4 => self.menu.crafting[(slot - 1) as usize] = val,
            5..=8 => self.menu.armor[(slot - 5) as usize] = val,
            9..=35 => self.inventory.slots[slot as usize] = val,
            36..=44 => self.inventory.slots[(slot - 36) as usize] = val,
            45 => self.menu.offhand = val,
            _ => {}
        }
    }

    fn inv_get(&self, index: usize) -> Option<ItemSlot> {
        if index == 40 {
            self.menu.offhand
        } else {
            self.inventory.slots[index]
        }
    }

    fn inv_set(&mut self, index: usize, val: Option<ItemSlot>) {
        if index == 40 {
            self.menu.offhand = val;
        } else {
            self.inventory.slots[index] = val;
        }
    }

    fn menu_snapshot(&self) -> ([Option<ItemSlot>; 46], Option<ItemSlot>) {
        let mut slots = [None; 46];
        for (slot, cell) in slots.iter_mut().enumerate() {
            *cell = self.window_get(slot as i16);
        }
        (slots, self.menu.cursor)
    }

    fn menu_normalize(&mut self) {
        for slot in 0i16..46 {
            if let Some(cell) = self.window_get(slot)
                && cell.count <= 0
            {
                self.window_set(slot, None);
            }
        }
        if let Some(cursor) = self.menu.cursor
            && cursor.count <= 0
        {
            self.menu.cursor = None;
        }
    }

    fn menu_diff(&self, before: &([Option<ItemSlot>; 46], Option<ItemSlot>)) -> (Vec<i16>, bool) {
        let mut changed = Vec::new();
        for (slot, old) in before.0.iter().enumerate() {
            if self.window_get(slot as i16) != *old {
                changed.push(slot as i16);
            }
        }
        (changed, self.menu.cursor != before.1)
    }

    fn add_to_inventory(&mut self, selected: usize, stack: ItemSlot) -> (i32, Vec<(u8, ItemSlot)>) {
        let item = stack.item;
        let max = max_stack_size(item) as i32;
        let mut remaining = stack.count;
        let mut deposits = Vec::new();
        if max <= 0 {
            return (remaining, deposits);
        }
        let mut order = vec![selected, 40];
        order.extend(0usize..=35);
        loop {
            if remaining <= 0 {
                break;
            }
            let mut landed = false;
            if stackable(item) {
                for &idx in &order {
                    if let Some(cur) = self.inv_get(idx)
                        && cur.item == item
                        && cur.count < max
                    {
                        let add = (max - cur.count).min(remaining);
                        let total = cur.count + add;
                        self.inv_set(idx, Some(ItemSlot { item, count: total }));
                        remaining -= add;
                        deposits.push((idx as u8, ItemSlot { item, count: total }));
                        landed = true;
                        break;
                    }
                }
            }
            if landed {
                continue;
            }
            match (0usize..=35).find(|&i| self.inventory.slots[i].is_none()) {
                Some(idx) => {
                    let add = remaining.min(max);
                    self.inventory.slots[idx] = Some(ItemSlot { item, count: add });
                    remaining -= add;
                    deposits.push((idx as u8, ItemSlot { item, count: add }));
                }
                None => break,
            }
        }
        (remaining, deposits)
    }

    fn drop_cursor(&mut self, button: i8, dropped: &mut Vec<DroppedStack>) {
        let Some(cursor) = self.menu.cursor else {
            return;
        };
        if button == 0 {
            dropped.push(cursor);
            self.menu.cursor = None;
        } else {
            dropped.push(ItemSlot {
                item: cursor.item,
                count: 1,
            });
            self.menu.cursor = Some(ItemSlot {
                item: cursor.item,
                count: cursor.count - 1,
            });
        }
    }

    pub fn container_click(&mut self, slot: i16, button: i8, mode: ClickType) -> ClickOutcome {
        let before = self.menu_snapshot();
        let mut dropped = Vec::new();
        match mode {
            ClickType::Pickup => self.menu_pickup(slot, button, &mut dropped),
            ClickType::QuickMove => self.menu_quick_move(slot, button, &mut dropped),
            ClickType::Swap => self.menu_swap(slot, button, &mut dropped),
            ClickType::Clone => self.menu_clone(slot),
            ClickType::Throw => self.menu_throw(slot, button, &mut dropped),
            ClickType::QuickCraft | ClickType::PickupAll => {}
        }
        self.menu_normalize();
        let (changed, cursor_changed) = self.menu_diff(&before);
        ClickOutcome {
            changed,
            cursor_changed,
            dropped,
        }
    }

    pub fn container_close(&mut self) -> CloseOutcome {
        let before = self.menu_snapshot();
        let mut dropped = Vec::new();
        let mut returned = Vec::new();
        let selected = self.inventory.selected;
        if let Some(cursor) = self.menu.cursor.take() {
            let (leftover, deposits) = self.add_to_inventory(selected, cursor);
            returned.extend(deposits);
            if leftover > 0 {
                dropped.push(ItemSlot {
                    item: cursor.item,
                    count: leftover,
                });
            }
        }
        let piles: Vec<ItemSlot> = self
            .menu
            .crafting
            .iter_mut()
            .filter_map(|cell| cell.take())
            .collect();
        for pile in piles {
            let (leftover, deposits) = self.add_to_inventory(selected, pile);
            returned.extend(deposits);
            if leftover > 0 {
                dropped.push(ItemSlot {
                    item: pile.item,
                    count: leftover,
                });
            }
        }
        self.menu_normalize();
        let (changed, cursor_changed) = self.menu_diff(&before);
        CloseOutcome {
            changed,
            cursor_changed,
            dropped,
            returned,
        }
    }

    fn menu_pickup(&mut self, slot: i16, button: i8, dropped: &mut Vec<DroppedStack>) {
        if button != 0 && button != 1 {
            return;
        }
        if slot == -999 {
            self.drop_cursor(button, dropped);
            return;
        }
        if slot < 0 {
            return;
        }
        let cell = self.window_get(slot);
        let cursor = self.menu.cursor;
        match (cell, cursor) {
            (None, None) => {}
            (None, Some(c)) => {
                if slot_accepts(slot, c.item) {
                    let wanted = if button == 0 { c.count } else { 1 };
                    let take = wanted.min(slot_cap(slot, c.item));
                    if take > 0 {
                        self.window_set(
                            slot,
                            Some(ItemSlot {
                                item: c.item,
                                count: take,
                            }),
                        );
                        self.menu.cursor = Some(ItemSlot {
                            item: c.item,
                            count: c.count - take,
                        });
                    }
                }
            }
            (Some(s), None) => {
                let take = if button == 0 {
                    s.count
                } else {
                    (s.count + 1) / 2
                };
                self.menu.cursor = Some(ItemSlot {
                    item: s.item,
                    count: take,
                });
                self.window_set(
                    slot,
                    Some(ItemSlot {
                        item: s.item,
                        count: s.count - take,
                    }),
                );
            }
            (Some(s), Some(c)) => {
                if !slot_accepts(slot, c.item) {
                    return;
                }
                if same_item(s, c) {
                    let wanted = if button == 0 { c.count } else { 1 };
                    let take = wanted.min(slot_cap(slot, s.item) - s.count);
                    if take > 0 {
                        self.window_set(
                            slot,
                            Some(ItemSlot {
                                item: s.item,
                                count: s.count + take,
                            }),
                        );
                        self.menu.cursor = Some(ItemSlot {
                            item: c.item,
                            count: c.count - take,
                        });
                    }
                } else if c.count <= slot_cap(slot, c.item) {
                    self.window_set(slot, Some(c));
                    self.menu.cursor = Some(s);
                }
            }
        }
    }

    fn menu_quick_move(&mut self, slot: i16, button: i8, dropped: &mut Vec<DroppedStack>) {
        if button != 0 && button != 1 {
            return;
        }
        if slot == -999 {
            self.drop_cursor(button, dropped);
            return;
        }
        if slot < 0 {
            return;
        }
        let Some(source) = self.window_get(slot) else {
            return;
        };
        let item = source.item;
        while let Some(range) = self.rule_r(slot, item) {
            if !self.move_to_range(slot, &range) {
                break;
            }
            match self.window_get(slot) {
                Some(cell) if cell.item == item => continue,
                _ => break,
            }
        }
    }

    fn rule_r(&self, slot: i16, item: i32) -> Option<Vec<i16>> {
        if (1..=8).contains(&slot) {
            return Some((9i16..=44).collect());
        }
        if let Some(equip) = equip_slot(item) {
            let armor = match equip {
                EquipSlot::Head => Some(5),
                EquipSlot::Chest => Some(6),
                EquipSlot::Legs => Some(7),
                EquipSlot::Feet => Some(8),
                EquipSlot::Offhand => None,
            };
            if let Some(armor) = armor
                && self.window_get(armor).is_none()
            {
                return Some(vec![armor]);
            }
            if equip == EquipSlot::Offhand && self.window_get(45).is_none() {
                return Some(vec![45]);
            }
        }
        if (9..=35).contains(&slot) {
            return Some((36i16..=44).collect());
        }
        if (36..=44).contains(&slot) {
            return Some((9i16..=35).collect());
        }
        if slot == 45 {
            return Some((9i16..=44).collect());
        }
        None
    }

    fn move_to_range(&mut self, src: i16, range: &[i16]) -> bool {
        let Some(source) = self.window_get(src) else {
            return false;
        };
        let item = source.item;
        let mut remaining = source.count;
        let mut moved = false;
        if stackable(item) {
            for &target in range {
                if remaining <= 0 {
                    break;
                }
                if let Some(dst) = self.window_get(target)
                    && dst.item == item
                    && slot_accepts(target, item)
                {
                    let add = (slot_cap(target, item) - dst.count).min(remaining);
                    if add > 0 {
                        self.window_set(
                            target,
                            Some(ItemSlot {
                                item,
                                count: dst.count + add,
                            }),
                        );
                        remaining -= add;
                        moved = true;
                    }
                }
            }
        }
        if remaining > 0 {
            for &target in range {
                if self.window_get(target).is_none() && slot_accepts(target, item) {
                    let add = remaining.min(slot_cap(target, item));
                    if add > 0 {
                        self.window_set(target, Some(ItemSlot { item, count: add }));
                        remaining -= add;
                        moved = true;
                    }
                    break;
                }
            }
        }
        if moved {
            let rest = (remaining > 0).then_some(ItemSlot {
                item,
                count: remaining,
            });
            self.window_set(src, rest);
        }
        moved
    }

    fn menu_swap(&mut self, slot: i16, button: i8, dropped: &mut Vec<DroppedStack>) {
        if !((0..=8).contains(&button) || button == 40) {
            return;
        }
        if !(0..=45).contains(&slot) {
            return;
        }
        let source = index_to_window(button as usize);
        let s_cell = self.window_get(source);
        let k_cell = self.window_get(slot);
        match (s_cell, k_cell) {
            (None, None) => {}
            (None, Some(k)) => {
                self.window_set(source, Some(k));
                self.window_set(slot, None);
            }
            (Some(s), None) => {
                if slot_accepts(slot, s.item) {
                    let take = s.count.min(slot_cap(slot, s.item));
                    self.window_set(
                        slot,
                        Some(ItemSlot {
                            item: s.item,
                            count: take,
                        }),
                    );
                    self.window_set(
                        source,
                        Some(ItemSlot {
                            item: s.item,
                            count: s.count - take,
                        }),
                    );
                }
            }
            (Some(s), Some(k)) => {
                if !slot_accepts(slot, s.item) {
                    return;
                }
                let cap = slot_cap(slot, s.item);
                if s.count <= cap {
                    self.window_set(slot, Some(s));
                    self.window_set(source, Some(k));
                } else {
                    self.window_set(
                        slot,
                        Some(ItemSlot {
                            item: s.item,
                            count: cap,
                        }),
                    );
                    self.window_set(
                        source,
                        Some(ItemSlot {
                            item: s.item,
                            count: s.count - cap,
                        }),
                    );
                    let selected = self.inventory.selected;
                    let (leftover, _) = self.add_to_inventory(selected, k);
                    if leftover > 0 && self.mode != GameMode::Creative {
                        dropped.push(ItemSlot {
                            item: k.item,
                            count: leftover,
                        });
                    }
                }
            }
        }
    }

    fn menu_clone(&mut self, slot: i16) {
        if self.mode != GameMode::Creative {
            return;
        }
        if self.menu.cursor.is_some() {
            return;
        }
        if !(0..=45).contains(&slot) {
            return;
        }
        if let Some(cell) = self.window_get(slot) {
            self.menu.cursor = Some(ItemSlot {
                item: cell.item,
                count: max_stack_size(cell.item) as i32,
            });
        }
    }

    fn menu_throw(&mut self, slot: i16, button: i8, dropped: &mut Vec<DroppedStack>) {
        if self.menu.cursor.is_some() {
            return;
        }
        if !(0..=45).contains(&slot) {
            return;
        }
        if let Some(cell) = self.window_get(slot) {
            if button == 0 {
                dropped.push(ItemSlot {
                    item: cell.item,
                    count: 1,
                });
                self.window_set(
                    slot,
                    Some(ItemSlot {
                        item: cell.item,
                        count: cell.count - 1,
                    }),
                );
            } else {
                dropped.push(cell);
                self.window_set(slot, None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::{Inventory, SPAWN};
    use std::collections::HashMap;
    use verdigris_protocol::{BlockPos, UseItemOn, World, item_id_of_name};

    fn id(name: &str) -> i32 {
        item_id_of_name(name).unwrap()
    }

    fn dirt() -> i32 {
        id("minecraft:dirt")
    }
    fn stone() -> i32 {
        id("minecraft:stone")
    }
    fn pearl() -> i32 {
        id("minecraft:ender_pearl")
    }
    fn sword() -> i32 {
        id("minecraft:diamond_sword")
    }
    fn helmet() -> i32 {
        id("minecraft:diamond_helmet")
    }
    fn pumpkin() -> i32 {
        id("minecraft:carved_pumpkin")
    }
    fn shield() -> i32 {
        id("minecraft:shield")
    }

    fn item(item: i32, count: i32) -> Option<ItemSlot> {
        Some(ItemSlot { item, count })
    }

    fn new_player(mode: GameMode) -> PlayerState {
        PlayerState::with_inventory(mode, SPAWN, Inventory::new())
    }

    fn set_window(player: &mut PlayerState, slot: i16, value: Option<ItemSlot>) {
        player.window_set(slot, value);
    }

    #[test]
    fn t1_initial_state_is_empty() {
        let player = new_player(GameMode::Survival);
        for slot in 0i16..46 {
            assert_eq!(player.window_get(slot), None, "case {slot}");
        }
        assert_eq!(player.menu.cursor, None);
        assert_eq!(player.menu.crafting, [None; 4]);
        assert_eq!(player.menu.armor, [None; 4]);
        assert_eq!(player.menu.offhand, None);
    }

    #[test]
    fn t2_pickup_takes_whole_stack() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 9, item(dirt(), 10));
        let out = player.container_click(9, 0, ClickType::Pickup);
        assert_eq!(player.menu.cursor, item(dirt(), 10));
        assert_eq!(player.window_get(9), None);
        assert_eq!(out.changed, vec![9]);
        assert!(out.cursor_changed);
        assert!(out.dropped.is_empty());
    }

    #[test]
    fn t2_right_click_takes_half_rounded_up() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 9, item(dirt(), 9));
        player.container_click(9, 1, ClickType::Pickup);
        assert_eq!(player.menu.cursor, item(dirt(), 5));
        assert_eq!(player.window_get(9), item(dirt(), 4));
    }

    #[test]
    fn t2_place_all_then_right_click_places_one() {
        let mut player = new_player(GameMode::Survival);
        player.menu.cursor = item(dirt(), 10);
        player.container_click(9, 0, ClickType::Pickup);
        assert_eq!(player.window_get(9), item(dirt(), 10));
        assert_eq!(player.menu.cursor, None);

        player.menu.cursor = item(dirt(), 3);
        player.container_click(20, 1, ClickType::Pickup);
        assert_eq!(player.window_get(20), item(dirt(), 1));
        assert_eq!(player.menu.cursor, item(dirt(), 2));
    }

    #[test]
    fn t2_merge_same_item_respects_cap() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 9, item(dirt(), 60));
        player.menu.cursor = item(dirt(), 10);
        player.container_click(9, 0, ClickType::Pickup);
        assert_eq!(player.window_get(9), item(dirt(), 64));
        assert_eq!(player.menu.cursor, item(dirt(), 6));
    }

    #[test]
    fn t2_swap_different_items_with_cursor() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 9, item(dirt(), 1));
        player.menu.cursor = item(stone(), 1);
        player.container_click(9, 0, ClickType::Pickup);
        assert_eq!(player.window_get(9), item(stone(), 1));
        assert_eq!(player.menu.cursor, item(dirt(), 1));
    }

    #[test]
    fn t2_refuse_swap_when_cursor_exceeds_cap() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 5, item(helmet(), 1));
        player.menu.cursor = item(pumpkin(), 1);
        let out = player.container_click(5, 0, ClickType::Pickup);
        assert_eq!(player.window_get(5), item(pumpkin(), 1));
        assert_eq!(player.menu.cursor, item(helmet(), 1));
        assert_eq!(out.changed, vec![5]);
    }

    #[test]
    fn t3_result_slot_zero_rejects_everything() {
        let mut player = new_player(GameMode::Survival);
        player.menu.cursor = item(dirt(), 5);
        let out = player.container_click(0, 0, ClickType::Pickup);
        assert_eq!(player.window_get(0), None);
        assert_eq!(player.menu.cursor, item(dirt(), 5));
        assert!(out.changed.is_empty());
        assert!(!out.cursor_changed);
    }

    #[test]
    fn t3_armor_slots_accept_only_matching_type() {
        let armor = [
            ("minecraft:diamond_helmet", 5),
            ("minecraft:elytra", 6),
            ("minecraft:leather_leggings", 7),
            ("minecraft:leather_boots", 8),
        ];
        for (name, correct) in armor {
            let piece = id(name);
            for slot in 5..=8 {
                let mut player = new_player(GameMode::Survival);
                player.menu.cursor = item(piece, 1);
                player.container_click(slot, 0, ClickType::Pickup);
                if slot == correct {
                    assert_eq!(player.window_get(slot), item(piece, 1), "{name} en {slot}");
                    assert_eq!(player.menu.cursor, None);
                } else {
                    assert_eq!(player.window_get(slot), None, "{name} refuse {slot}");
                    assert_eq!(player.menu.cursor, item(piece, 1));
                }
            }
        }
    }

    #[test]
    fn t3_carved_pumpkin_as_helmet() {
        let mut player = new_player(GameMode::Survival);
        player.menu.cursor = item(pumpkin(), 1);
        player.container_click(5, 0, ClickType::Pickup);
        assert_eq!(player.window_get(5), item(pumpkin(), 1));
    }

    #[test]
    fn t3_shield_refuses_armor_accepts_offhand() {
        for slot in 5..=8 {
            let mut player = new_player(GameMode::Survival);
            player.menu.cursor = item(shield(), 1);
            player.container_click(slot, 0, ClickType::Pickup);
            assert_eq!(player.window_get(slot), None);
        }
        let mut player = new_player(GameMode::Survival);
        player.menu.cursor = item(shield(), 1);
        player.container_click(45, 0, ClickType::Pickup);
        assert_eq!(player.window_get(45), item(shield(), 1));
    }

    #[test]
    fn t4_out_of_window_is_inert() {
        for slot in [46i16, 100, 1000, i16::MAX] {
            let mut player = new_player(GameMode::Survival);
            player.menu.cursor = item(dirt(), 5);
            let out = player.container_click(slot, 0, ClickType::Pickup);
            assert!(out.changed.is_empty(), "case {slot}");
            assert!(!out.cursor_changed);
            assert_eq!(player.menu.cursor, item(dirt(), 5));
        }
    }

    #[test]
    fn t4_drop_outside_with_minus_999() {
        let mut player = new_player(GameMode::Survival);
        player.menu.cursor = item(dirt(), 5);
        let out = player.container_click(-999, 1, ClickType::Pickup);
        assert_eq!(
            out.dropped,
            vec![ItemSlot {
                item: dirt(),
                count: 1
            }]
        );
        assert_eq!(player.menu.cursor, item(dirt(), 4));

        let out = player.container_click(-999, 0, ClickType::Pickup);
        assert_eq!(
            out.dropped,
            vec![ItemSlot {
                item: dirt(),
                count: 4
            }]
        );
        assert_eq!(player.menu.cursor, None);
    }

    #[test]
    fn t5a_quick_move_storage_to_hotbar() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 9, item(dirt(), 64));
        let out = player.container_click(9, 0, ClickType::QuickMove);
        assert_eq!(player.window_get(9), None);
        assert_eq!(player.window_get(36), item(dirt(), 64));
        assert_eq!(out.changed, vec![9, 36]);
    }

    #[test]
    fn t5b_quick_move_hotbar_to_storage() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 36, item(dirt(), 64));
        player.container_click(36, 0, ClickType::QuickMove);
        assert_eq!(player.window_get(36), None);
        assert_eq!(player.window_get(9), item(dirt(), 64));
    }

    #[test]
    fn t5c_quick_move_equips_armor() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 9, item(helmet(), 1));
        player.container_click(9, 0, ClickType::QuickMove);
        assert_eq!(player.window_get(5), item(helmet(), 1));
        assert_eq!(player.window_get(9), None);
    }

    #[test]
    fn t5d_quick_move_to_offhand() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 9, item(shield(), 1));
        player.container_click(9, 0, ClickType::QuickMove);
        assert_eq!(player.window_get(45), item(shield(), 1));
        assert_eq!(player.window_get(9), None);
    }

    #[test]
    fn t5f_quick_move_merges_then_stops_when_range_full() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 36, item(dirt(), 64));
        for slot in 9..=34 {
            set_window(&mut player, slot, item(stone(), 64));
        }
        set_window(&mut player, 35, item(dirt(), 60));
        player.container_click(36, 0, ClickType::QuickMove);
        assert_eq!(player.window_get(35), item(dirt(), 64));
        assert_eq!(player.window_get(36), item(dirt(), 60));
    }

    #[test]
    fn t5_quick_move_equips_one_then_rest_to_hotbar() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 9, item(pumpkin(), 64));
        player.container_click(9, 0, ClickType::QuickMove);
        assert_eq!(player.window_get(5), item(pumpkin(), 1));
        assert_eq!(player.window_get(36), item(pumpkin(), 63));
        assert_eq!(player.window_get(9), None);
    }

    #[test]
    fn t6a_swap_into_empty_hotbar() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 9, item(dirt(), 7));
        let out = player.container_click(9, 3, ClickType::Swap);
        assert_eq!(player.window_get(39), item(dirt(), 7));
        assert_eq!(player.window_get(9), None);
        assert_eq!(out.changed, vec![9, 39]);
    }

    #[test]
    fn t6b_swap_exchanges_two_full_slots() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 36, item(dirt(), 10));
        set_window(&mut player, 9, item(stone(), 5));
        player.container_click(9, 0, ClickType::Swap);
        assert_eq!(player.window_get(9), item(dirt(), 10));
        assert_eq!(player.window_get(36), item(stone(), 5));
    }

    #[test]
    fn t6c_swap_to_armor_slot() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 36, item(helmet(), 1));
        player.container_click(5, 0, ClickType::Swap);
        assert_eq!(player.window_get(5), item(helmet(), 1));
        assert_eq!(player.window_get(36), None);
    }

    #[test]
    fn t6_offhand_swap_uses_button_40() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 45, item(shield(), 1));
        player.container_click(9, 40, ClickType::Swap);
        assert_eq!(player.window_get(9), item(shield(), 1));
        assert_eq!(player.window_get(45), None);
    }

    fn overflow_player(mode: GameMode) -> PlayerState {
        let mut player = new_player(mode);
        set_window(&mut player, 36, item(pumpkin(), 64));
        for slot in 9..=35 {
            set_window(&mut player, slot, item(stone(), 64));
        }
        for slot in 37..=44 {
            set_window(&mut player, slot, item(stone(), 64));
        }
        set_window(&mut player, 5, item(helmet(), 1));
        player
    }

    #[test]
    fn t6j_swap_overflow_drops_in_survival() {
        let mut player = overflow_player(GameMode::Survival);
        let out = player.container_click(5, 0, ClickType::Swap);
        assert_eq!(player.window_get(5), item(pumpkin(), 1));
        assert_eq!(player.window_get(36), item(pumpkin(), 63));
        assert_eq!(
            out.dropped,
            vec![ItemSlot {
                item: helmet(),
                count: 1
            }]
        );
    }

    #[test]
    fn t6j_swap_overflow_vanishes_in_creative() {
        let mut player = overflow_player(GameMode::Creative);
        let out = player.container_click(5, 0, ClickType::Swap);
        assert_eq!(player.window_get(5), item(pumpkin(), 1));
        assert_eq!(player.window_get(36), item(pumpkin(), 63));
        assert!(out.dropped.is_empty());
    }

    #[test]
    fn t7_throw_drops_one_or_whole_stack() {
        for mode in [GameMode::Survival, GameMode::Creative] {
            let mut player = new_player(mode);
            set_window(&mut player, 9, item(dirt(), 10));
            let out = player.container_click(9, 0, ClickType::Throw);
            assert_eq!(
                out.dropped,
                vec![ItemSlot {
                    item: dirt(),
                    count: 1
                }]
            );
            assert_eq!(player.window_get(9), item(dirt(), 9));

            let out = player.container_click(9, 1, ClickType::Throw);
            assert_eq!(
                out.dropped,
                vec![ItemSlot {
                    item: dirt(),
                    count: 9
                }]
            );
            assert_eq!(player.window_get(9), None);
        }
    }

    #[test]
    fn t7_throw_requires_empty_cursor() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 9, item(dirt(), 10));
        player.menu.cursor = item(stone(), 1);
        let out = player.container_click(9, 0, ClickType::Throw);
        assert!(out.dropped.is_empty());
        assert_eq!(player.window_get(9), item(dirt(), 10));
    }

    #[test]
    fn t8_clone_only_in_creative_with_empty_cursor() {
        let mut player = new_player(GameMode::Creative);
        set_window(&mut player, 9, item(dirt(), 3));
        player.container_click(9, 0, ClickType::Clone);
        assert_eq!(player.menu.cursor, item(dirt(), 64));
        assert_eq!(player.window_get(9), item(dirt(), 3));

        let mut survival = new_player(GameMode::Survival);
        set_window(&mut survival, 9, item(dirt(), 3));
        survival.container_click(9, 0, ClickType::Clone);
        assert_eq!(survival.menu.cursor, None);

        let mut busy = new_player(GameMode::Creative);
        set_window(&mut busy, 9, item(dirt(), 3));
        busy.menu.cursor = item(stone(), 1);
        busy.container_click(9, 0, ClickType::Clone);
        assert_eq!(busy.menu.cursor, item(stone(), 1));
    }

    #[test]
    fn t9_quick_craft_and_pickup_all_are_inert() {
        for mode in [ClickType::QuickCraft, ClickType::PickupAll] {
            let mut player = new_player(GameMode::Survival);
            set_window(&mut player, 9, item(dirt(), 10));
            player.menu.cursor = item(stone(), 1);
            let out = player.container_click(9, 0, mode);
            assert!(out.changed.is_empty());
            assert!(!out.cursor_changed);
            assert!(out.dropped.is_empty());
            assert_eq!(player.window_get(9), item(dirt(), 10));
            assert_eq!(player.menu.cursor, item(stone(), 1));
        }
    }

    #[test]
    fn t10_close_returns_cursor_then_crafting() {
        let mut player = new_player(GameMode::Survival);
        player.menu.cursor = item(dirt(), 5);
        set_window(&mut player, 1, item(stone(), 3));
        set_window(&mut player, 2, item(dirt(), 2));
        let out = player.container_close();
        assert_eq!(player.menu.cursor, None);
        assert_eq!(player.window_get(1), None);
        assert_eq!(player.window_get(2), None);
        assert!(out.dropped.is_empty());
        let total: i32 = out.returned.iter().map(|(_, s)| s.count).sum();
        assert!(total >= 5);
        assert_eq!(player.inventory.slots[0], item(dirt(), 7));
    }

    #[test]
    fn t10_close_drops_when_inventory_full() {
        let mut player = new_player(GameMode::Survival);
        for cell in player.inventory.slots.iter_mut() {
            *cell = item(stone(), 64);
        }
        player.menu.cursor = item(dirt(), 5);
        let out = player.container_close();
        assert_eq!(
            out.dropped,
            vec![ItemSlot {
                item: dirt(),
                count: 5
            }]
        );
        assert!(out.returned.is_empty());
        assert_eq!(player.menu.cursor, None);
    }

    fn use_item(pos: BlockPos, face: i32) -> UseItemOn {
        UseItemOn {
            hand: 0,
            pos,
            face,
            cursor: [0.5, 0.5, 0.5],
            inside: false,
            world_border_hit: false,
            sequence: 1,
        }
    }

    #[test]
    fn t11_click_and_placement_share_inventory_slots() {
        let world = World::flat().unwrap();
        let mut inventory = Inventory::new();
        inventory.slots[0] = item(dirt(), 64);
        inventory.selected = 0;
        let mut player = PlayerState::with_inventory(GameMode::Survival, SPAWN, inventory);
        let ground = BlockPos { x: 0, y: -61, z: 0 };
        player.handle_use_item_on(&world, use_item(ground, 1));
        assert_eq!(player.inventory.slots[0], item(dirt(), 63));

        player.container_click(36, 0, ClickType::QuickMove);
        assert_eq!(player.inventory.slots[0], None);
        assert_eq!(player.inventory.slots[9], item(dirt(), 63));
    }

    fn fixture(mode: GameMode) -> PlayerState {
        let mut player = new_player(mode);
        player.inventory.slots[0] = item(dirt(), 64);
        player.inventory.slots[9] = item(pearl(), 16);
        player.menu.armor[0] = item(helmet(), 1);
        player.menu.offhand = item(shield(), 1);
        player.menu.crafting[0] = item(stone(), 10);
        player.menu.cursor = item(sword(), 1);
        player
    }

    fn totals(player: &PlayerState, dropped: &[ItemSlot]) -> HashMap<i32, i32> {
        let mut map = HashMap::new();
        for slot in 0i16..46 {
            if let Some(cell) = player.window_get(slot) {
                *map.entry(cell.item).or_insert(0) += cell.count;
            }
        }
        if let Some(cell) = player.menu.cursor {
            *map.entry(cell.item).or_insert(0) += cell.count;
        }
        for cell in dropped {
            *map.entry(cell.item).or_insert(0) += cell.count;
        }
        map
    }

    #[test]
    fn t12_guard_sweep_never_panics_and_holds_invariants() {
        let slots = [
            i16::MIN,
            -1000,
            -999,
            -998,
            -2,
            -1,
            0,
            1,
            4,
            5,
            8,
            9,
            35,
            36,
            44,
            45,
            46,
            127,
            128,
            i16::MAX,
        ];
        let modes = [
            ClickType::Pickup,
            ClickType::QuickMove,
            ClickType::Swap,
            ClickType::Clone,
            ClickType::Throw,
            ClickType::QuickCraft,
            ClickType::PickupAll,
        ];
        for &slot in &slots {
            for button in i8::MIN..=i8::MAX {
                for &mode in &modes {
                    for game in [GameMode::Survival, GameMode::Creative] {
                        let before = fixture(game);
                        let base = totals(&before, &[]);
                        let mut snapshot = [None; 46];
                        for (s, cell) in snapshot.iter_mut().enumerate() {
                            *cell = before.window_get(s as i16);
                        }
                        let before_cursor = before.menu.cursor;

                        let mut player = fixture(game);
                        let out = player.container_click(slot, button, mode);

                        assert_eq!(player.window_get(0), None);
                        for s in 0i16..46 {
                            if let Some(cell) = player.window_get(s) {
                                assert!(cell.count >= 1, "case {s} count<=0");
                                assert!(
                                    cell.count <= max_stack_size(cell.item) as i32,
                                    "case {s} au-dela de la pile"
                                );
                                if (5..=8).contains(&s) {
                                    assert!(cell.count <= 1, "armure {s} > 1");
                                    assert!(slot_accepts(s, cell.item), "armure {s} mauvais type");
                                }
                            }
                        }

                        let mut expected = Vec::new();
                        for s in 0i16..46 {
                            if player.window_get(s) != snapshot[s as usize] {
                                expected.push(s);
                            }
                        }
                        assert_eq!(out.changed, expected, "changed exact");
                        assert_eq!(
                            out.cursor_changed,
                            player.menu.cursor != before_cursor,
                            "cursor_changed exact"
                        );

                        let conserves = game == GameMode::Survival
                            || !matches!(mode, ClickType::Clone | ClickType::Swap);
                        if conserves {
                            let after = totals(&player, &out.dropped);
                            assert_eq!(after, base, "conservation slot={slot} mode={mode:?}");
                        }
                    }
                }
            }
        }
    }
}
