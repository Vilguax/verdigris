use verdigris_protocol::{
    BlockPos, CONTAINER_SLOTS, ClickType, EquipSlot, GameMode, ItemStack, equip_slot,
    max_stack_size,
};

use crate::player::{ItemSlot, PlayerState};

pub type DroppedStack = ItemSlot;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Drag {
    active: bool,
    kind: i8,
    slots: Vec<i16>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MenuSlots {
    pub crafting: [Option<ItemSlot>; 4],
    pub armor: [Option<ItemSlot>; 4],
    pub offhand: Option<ItemSlot>,
    pub cursor: Option<ItemSlot>,
    pub(crate) open: Option<OpenMenu>,
    pub(crate) last_window_id: i32,
    drag: Drag,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuKind {
    Inventory,
    Container,
    CraftingTable,
}

impl MenuKind {
    pub(crate) fn slot_count(self) -> i16 {
        match self {
            MenuKind::Inventory | MenuKind::CraftingTable => 46,
            MenuKind::Container => 63,
        }
    }

    pub(crate) fn first_cell(self) -> i16 {
        match self {
            MenuKind::Container => 0,
            MenuKind::Inventory | MenuKind::CraftingTable => 1,
        }
    }

    pub(crate) fn cell_count(self) -> usize {
        match self {
            MenuKind::Inventory => 0,
            MenuKind::Container => CONTAINER_SLOTS,
            MenuKind::CraftingTable => 9,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenMenu {
    pub(crate) kind: MenuKind,
    pub(crate) window_id: i32,
    pub(crate) pos: BlockPos,
    pub(crate) block: i32,
    pub(crate) state_id: i32,
    pub(crate) cells: Vec<Option<ItemSlot>>,
    pub(crate) known: Vec<ItemStack>,
}

impl OpenMenu {
    pub(crate) fn next_state_id(&mut self) -> i32 {
        self.state_id = (self.state_id + 1) & 0x7FFF;
        self.state_id
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Nowhere,
    Result,
    Crafting(usize),
    Armor(usize),
    Offhand,
    Inventory(usize),
    Cell(usize),
}

impl Place {
    fn of(kind: MenuKind, slot: i16) -> Place {
        let index = slot as usize;
        match (kind, slot) {
            (MenuKind::Inventory | MenuKind::CraftingTable, 0) => Place::Result,
            (MenuKind::Inventory, 1..=4) => Place::Crafting(index - 1),
            (MenuKind::Inventory, 5..=8) => Place::Armor(index - 5),
            (MenuKind::Inventory, 9..=35) => Place::Inventory(index),
            (MenuKind::Inventory, 36..=44) => Place::Inventory(index - 36),
            (MenuKind::Inventory, 45) => Place::Offhand,
            (MenuKind::Container, 0..=26) => Place::Cell(index),
            (MenuKind::Container, 27..=53) => Place::Inventory(index - 18),
            (MenuKind::Container, 54..=62) => Place::Inventory(index - 54),
            (MenuKind::CraftingTable, 1..=9) => Place::Cell(index - 1),
            (MenuKind::CraftingTable, 10..=36) => Place::Inventory(index - 1),
            (MenuKind::CraftingTable, 37..=45) => Place::Inventory(index - 37),
            _ => Place::Nowhere,
        }
    }

    fn cap(self, item: i32) -> i32 {
        let limit = if matches!(self, Place::Armor(_)) {
            1
        } else {
            99
        };
        limit.min(max_stack_size(item) as i32)
    }

    fn accepts(self, item: i32) -> bool {
        match self {
            Place::Nowhere | Place::Result => false,
            Place::Armor(index) => {
                let want = [
                    EquipSlot::Head,
                    EquipSlot::Chest,
                    EquipSlot::Legs,
                    EquipSlot::Feet,
                ][index];
                equip_slot(item) == Some(want)
            }
            _ => true,
        }
    }
}

pub(crate) fn stack_of(slot: Option<ItemSlot>) -> ItemStack {
    match slot {
        Some(ItemSlot { item, count }) => ItemStack::Item { item, count },
        None => ItemStack::Empty,
    }
}

pub(crate) fn slot_of(stack: ItemStack) -> Option<ItemSlot> {
    match stack {
        ItemStack::Empty => None,
        ItemStack::Item { item, count } => Some(ItemSlot { item, count }),
    }
}

type MenuSnapshot = (Vec<Option<ItemSlot>>, Option<ItemSlot>);

impl PlayerState {
    pub(crate) fn window_slot(&self, index: i16) -> ItemStack {
        stack_of(self.window_get(index))
    }

    pub(crate) fn cursor(&self) -> ItemStack {
        stack_of(self.menu.cursor)
    }

    pub(crate) fn window_contents(&self) -> [ItemStack; 46] {
        let mut out = [ItemStack::Empty; 46];
        for (index, cell) in out.iter_mut().enumerate() {
            *cell = self.window_slot(index as i16);
        }
        out
    }

    fn place_get(&self, place: Place) -> Option<ItemSlot> {
        match place {
            Place::Nowhere | Place::Result => None,
            Place::Crafting(index) => self.menu.crafting[index],
            Place::Armor(index) => self.menu.armor[index],
            Place::Offhand => self.menu.offhand,
            Place::Inventory(index) => self.inventory.slots[index],
            Place::Cell(index) => self.menu.open.as_ref().and_then(|open| open.cells[index]),
        }
    }

    fn place_set(&mut self, place: Place, val: Option<ItemSlot>) {
        match place {
            Place::Nowhere | Place::Result => {}
            Place::Crafting(index) => self.menu.crafting[index] = val,
            Place::Armor(index) => self.menu.armor[index] = val,
            Place::Offhand => self.menu.offhand = val,
            Place::Inventory(index) => self.inventory.slots[index] = val,
            Place::Cell(index) => {
                if let Some(open) = self.menu.open.as_mut() {
                    open.cells[index] = val;
                }
            }
        }
    }

    fn window_get(&self, slot: i16) -> Option<ItemSlot> {
        self.place_get(Place::of(MenuKind::Inventory, slot))
    }

    fn window_set(&mut self, slot: i16, val: Option<ItemSlot>) {
        self.place_set(Place::of(MenuKind::Inventory, slot), val);
    }

    fn menu_kind(&self) -> MenuKind {
        self.menu
            .open
            .as_ref()
            .map_or(MenuKind::Inventory, |open| open.kind)
    }

    fn menu_place(&self, slot: i16) -> Place {
        Place::of(self.menu_kind(), slot)
    }

    fn menu_has(&self, slot: i16) -> bool {
        (0..self.menu_kind().slot_count()).contains(&slot)
    }

    fn menu_get(&self, slot: i16) -> Option<ItemSlot> {
        self.place_get(self.menu_place(slot))
    }

    fn menu_set(&mut self, slot: i16, val: Option<ItemSlot>) {
        self.place_set(self.menu_place(slot), val);
    }

    pub(crate) fn menu_contents(&self) -> Vec<ItemStack> {
        (0..self.menu_kind().slot_count())
            .map(|slot| stack_of(self.menu_get(slot)))
            .collect()
    }

    pub(crate) fn reset_drag(&mut self) {
        self.menu.drag = Drag::default();
    }

    pub(crate) fn set_window_slot(&mut self, case: i16, stack: ItemStack) {
        self.window_set(case, slot_of(stack));
    }

    pub(crate) fn take_from_main(&mut self, all: bool) -> ItemStack {
        let selected = self.inventory.selected;
        let Some(current) = self.inventory.slots[selected] else {
            return ItemStack::Empty;
        };
        if all {
            self.inventory.slots[selected] = None;
            ItemStack::Item {
                item: current.item,
                count: current.count,
            }
        } else {
            let left = current.count - 1;
            self.inventory.slots[selected] = (left > 0).then_some(ItemSlot {
                item: current.item,
                count: left,
            });
            ItemStack::Item {
                item: current.item,
                count: 1,
            }
        }
    }

    pub(crate) fn swap_main_offhand(&mut self) -> (ItemStack, ItemStack) {
        let selected = self.inventory.selected;
        let before_main = stack_of(self.inventory.slots[selected]);
        let before_offhand = stack_of(self.menu.offhand);
        std::mem::swap(&mut self.inventory.slots[selected], &mut self.menu.offhand);
        (before_main, before_offhand)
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

    fn menu_snapshot(&self) -> MenuSnapshot {
        let slots = (0..self.menu_kind().slot_count())
            .map(|slot| self.menu_get(slot))
            .collect();
        (slots, self.menu.cursor)
    }

    fn menu_normalize(&mut self) {
        for slot in 0..self.menu_kind().slot_count() {
            if let Some(cell) = self.menu_get(slot)
                && cell.count <= 0
            {
                self.menu_set(slot, None);
            }
        }
        if let Some(cursor) = self.menu.cursor
            && cursor.count <= 0
        {
            self.menu.cursor = None;
        }
        if self.menu.offhand.is_some_and(|stack| stack.count <= 0) {
            self.menu.offhand = None;
        }
    }

    fn menu_diff(&self, before: &MenuSnapshot) -> (Vec<i16>, bool) {
        let mut changed = Vec::new();
        for (slot, old) in before.0.iter().enumerate() {
            if self.menu_get(slot as i16) != *old {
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
        if self.menu.drag.active && mode != ClickType::QuickCraft {
            self.menu.drag = Drag::default();
            return ClickOutcome {
                changed: Vec::new(),
                cursor_changed: false,
                dropped: Vec::new(),
            };
        }
        let before = self.menu_snapshot();
        let mut dropped = Vec::new();
        match mode {
            ClickType::Pickup => self.menu_pickup(slot, button, &mut dropped),
            ClickType::QuickMove => self.menu_quick_move(slot, button, &mut dropped),
            ClickType::Swap => self.menu_swap(slot, button, &mut dropped),
            ClickType::Clone => self.menu_clone(slot),
            ClickType::Throw => self.menu_throw(slot, button, &mut dropped),
            ClickType::QuickCraft => self.menu_quick_craft(slot, button, &mut dropped),
            ClickType::PickupAll => self.menu_pickup_all(slot, button),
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
        self.reset_drag();
        let grid = match self.menu.open.take() {
            Some(open) if open.kind == MenuKind::CraftingTable => open.cells,
            _ => Vec::new(),
        };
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
            .map(|cell| cell.take())
            .chain(grid)
            .flatten()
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
        let cell = self.menu_get(slot);
        let cursor = self.menu.cursor;
        match (cell, cursor) {
            (None, None) => {}
            (None, Some(c)) => {
                if self.menu_place(slot).accepts(c.item) {
                    let wanted = if button == 0 { c.count } else { 1 };
                    let take = wanted.min(self.menu_place(slot).cap(c.item));
                    if take > 0 {
                        self.menu_set(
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
                self.menu_set(
                    slot,
                    Some(ItemSlot {
                        item: s.item,
                        count: s.count - take,
                    }),
                );
            }
            (Some(s), Some(c)) => {
                if !self.menu_place(slot).accepts(c.item) {
                    return;
                }
                if same_item(s, c) {
                    let wanted = if button == 0 { c.count } else { 1 };
                    let take = wanted.min(self.menu_place(slot).cap(s.item) - s.count);
                    if take > 0 {
                        self.menu_set(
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
                } else if c.count <= self.menu_place(slot).cap(c.item) {
                    self.menu_set(slot, Some(c));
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
        let Some(source) = self.menu_get(slot) else {
            return;
        };
        let item = source.item;
        loop {
            let ranges = self.quick_move_ranges(slot, item);
            if !ranges.iter().any(|range| self.move_to_range(slot, range)) {
                break;
            }
            match self.menu_get(slot) {
                Some(cell) if cell.item == item => continue,
                _ => break,
            }
        }
    }

    fn quick_move_ranges(&self, slot: i16, item: i32) -> Vec<Vec<i16>> {
        match (self.menu_kind(), slot) {
            (MenuKind::Inventory, _) => self.rule_r(slot, item).into_iter().collect(),
            (MenuKind::Container, 0..=26) => vec![(27..=62).rev().collect()],
            (MenuKind::Container, _) => vec![(0..=26).collect()],
            (MenuKind::CraftingTable, 0) => Vec::new(),
            (MenuKind::CraftingTable, 1..=9) => vec![(10..=45).collect()],
            (MenuKind::CraftingTable, 10..=36) => {
                vec![(1..=9).collect(), (37..=45).collect()]
            }
            (MenuKind::CraftingTable, _) => vec![(1..=9).collect(), (10..=36).collect()],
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
                && self.menu_get(armor).is_none()
            {
                return Some(vec![armor]);
            }
            if equip == EquipSlot::Offhand && self.menu_get(45).is_none() {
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
        let Some(source) = self.menu_get(src) else {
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
                if let Some(dst) = self.menu_get(target)
                    && dst.item == item
                    && self.menu_place(target).accepts(item)
                {
                    let add = (self.menu_place(target).cap(item) - dst.count).min(remaining);
                    if add > 0 {
                        self.menu_set(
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
                if self.menu_get(target).is_none() && self.menu_place(target).accepts(item) {
                    let add = remaining.min(self.menu_place(target).cap(item));
                    if add > 0 {
                        self.menu_set(target, Some(ItemSlot { item, count: add }));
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
            self.menu_set(src, rest);
        }
        moved
    }

    fn menu_swap(&mut self, slot: i16, button: i8, dropped: &mut Vec<DroppedStack>) {
        if !((0..=8).contains(&button) || button == 40) {
            return;
        }
        if !self.menu_has(slot) {
            return;
        }
        let source = button as usize;
        let s_cell = self.inv_get(source);
        let k_cell = self.menu_get(slot);
        match (s_cell, k_cell) {
            (None, None) => {}
            (None, Some(k)) => {
                self.inv_set(source, Some(k));
                self.menu_set(slot, None);
            }
            (Some(s), None) => {
                if self.menu_place(slot).accepts(s.item) {
                    let take = s.count.min(self.menu_place(slot).cap(s.item));
                    self.menu_set(
                        slot,
                        Some(ItemSlot {
                            item: s.item,
                            count: take,
                        }),
                    );
                    self.inv_set(
                        source,
                        Some(ItemSlot {
                            item: s.item,
                            count: s.count - take,
                        }),
                    );
                }
            }
            (Some(s), Some(k)) => {
                if !self.menu_place(slot).accepts(s.item) {
                    return;
                }
                let cap = self.menu_place(slot).cap(s.item);
                if s.count <= cap {
                    self.menu_set(slot, Some(s));
                    self.inv_set(source, Some(k));
                } else {
                    self.menu_set(
                        slot,
                        Some(ItemSlot {
                            item: s.item,
                            count: cap,
                        }),
                    );
                    self.inv_set(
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
        if !self.menu_has(slot) {
            return;
        }
        if let Some(cell) = self.menu_get(slot) {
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
        if !self.menu_has(slot) {
            return;
        }
        if let Some(cell) = self.menu_get(slot) {
            if button == 0 {
                dropped.push(ItemSlot {
                    item: cell.item,
                    count: 1,
                });
                self.menu_set(
                    slot,
                    Some(ItemSlot {
                        item: cell.item,
                        count: cell.count - 1,
                    }),
                );
            } else {
                dropped.push(cell);
                self.menu_set(slot, None);
            }
        }
    }

    fn menu_quick_craft(&mut self, slot: i16, button: i8, dropped: &mut Vec<DroppedStack>) {
        let header = button & 3;
        let kind = (button >> 2) & 3;
        let active = self.menu.drag.active;
        let valid = (!active && header == 0) || (active && (header == 1 || header == 2));
        if !valid {
            self.menu.drag = Drag::default();
            return;
        }
        let Some(cursor) = self.menu.cursor else {
            self.menu.drag = Drag::default();
            return;
        };
        match header {
            0 => {
                let type_valid =
                    kind == 0 || kind == 1 || (kind == 2 && self.mode == GameMode::Creative);
                if type_valid {
                    self.menu.drag.active = true;
                    self.menu.drag.kind = kind;
                    self.menu.drag.slots = Vec::new();
                } else {
                    self.menu.drag = Drag::default();
                }
            }
            1 => {
                if self.menu_has(slot) {
                    let cell_ok = match self.menu_get(slot) {
                        None => true,
                        Some(c) => same_item(c, cursor),
                    };
                    let drag_kind = self.menu.drag.kind;
                    let count_ok =
                        drag_kind == 2 || cursor.count > self.menu.drag.slots.len() as i32;
                    if cell_ok
                        && self.menu_place(slot).accepts(cursor.item)
                        && count_ok
                        && !self.menu.drag.slots.contains(&slot)
                    {
                        self.menu.drag.slots.push(slot);
                    }
                }
            }
            _ => {
                let kind = self.menu.drag.kind;
                let slots = std::mem::take(&mut self.menu.drag.slots);
                self.menu.drag = Drag::default();
                match slots.len() {
                    0 => {}
                    1 => self.menu_pickup(slots[0], kind, dropped),
                    n => {
                        let item = cursor.item;
                        let part = match kind {
                            1 => 1,
                            2 => max_stack_size(item) as i32,
                            _ => cursor.count / n as i32,
                        };
                        let mut reste = cursor.count;
                        for &k in &slots {
                            let existant = match self.menu_get(k) {
                                None => 0,
                                Some(c) if same_item(c, cursor) => c.count,
                                Some(_) => continue,
                            };
                            if !self.menu_place(k).accepts(item) {
                                continue;
                            }
                            if !(kind == 2 || cursor.count >= n as i32) {
                                continue;
                            }
                            let nouveau = (part + existant).min(self.menu_place(k).cap(item));
                            if nouveau <= existant {
                                continue;
                            }
                            self.menu_set(
                                k,
                                Some(ItemSlot {
                                    item,
                                    count: nouveau,
                                }),
                            );
                            reste -= nouveau - existant;
                        }
                        self.menu.cursor = Some(ItemSlot { item, count: reste });
                    }
                }
            }
        }
    }

    fn menu_pickup_all(&mut self, slot: i16, button: i8) {
        if !self.menu_has(slot) {
            return;
        }
        let Some(cursor) = self.menu.cursor else {
            return;
        };
        if self.menu_get(slot).is_some() {
            return;
        }
        let item = cursor.item;
        let max = max_stack_size(item) as i32;
        let order: Vec<i16> = if button == 0 {
            (0..self.menu_kind().slot_count()).collect()
        } else {
            (0..self.menu_kind().slot_count()).rev().collect()
        };
        let mut count = cursor.count;
        for pass in 0..2 {
            for &k in &order {
                if count >= max {
                    break;
                }
                if self.menu_place(k) == Place::Result {
                    continue;
                }
                let Some(cell) = self.menu_get(k) else {
                    continue;
                };
                if cell.item != item {
                    continue;
                }
                if pass == 0 && cell.count >= max {
                    continue;
                }
                let prise = cell.count.min(max - count);
                if prise <= 0 {
                    continue;
                }
                count += prise;
                self.menu_set(
                    k,
                    Some(ItemSlot {
                        item,
                        count: cell.count - prise,
                    }),
                );
            }
        }
        self.menu.cursor = Some(ItemSlot { item, count });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::{Inventory, SPAWN};
    use std::collections::HashMap;
    use verdigris_protocol::{UseItemOn, World, item_id_of_name};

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
    fn tq1_left_drag_splits_evenly_leaves_remainder() {
        let mut player = new_player(GameMode::Survival);
        player.menu.cursor = item(dirt(), 10);
        player.container_click(-999, 0, ClickType::QuickCraft);
        player.container_click(9, 1, ClickType::QuickCraft);
        player.container_click(10, 1, ClickType::QuickCraft);
        player.container_click(11, 1, ClickType::QuickCraft);
        let out = player.container_click(-999, 2, ClickType::QuickCraft);
        assert_eq!(player.window_get(9), item(dirt(), 3));
        assert_eq!(player.window_get(10), item(dirt(), 3));
        assert_eq!(player.window_get(11), item(dirt(), 3));
        assert_eq!(player.menu.cursor, item(dirt(), 1));
        assert_eq!(out.changed, vec![9, 10, 11]);
        assert!(out.cursor_changed);
        assert!(out.dropped.is_empty());
        assert!(!player.menu.drag.active);
    }

    #[test]
    fn tq1_left_drag_respects_slot_capacity() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 9, item(dirt(), 63));
        player.menu.cursor = item(dirt(), 10);
        player.container_click(-999, 0, ClickType::QuickCraft);
        player.container_click(9, 1, ClickType::QuickCraft);
        player.container_click(10, 1, ClickType::QuickCraft);
        player.container_click(-999, 2, ClickType::QuickCraft);
        assert_eq!(player.window_get(9), item(dirt(), 64));
        assert_eq!(player.window_get(10), item(dirt(), 5));
        assert_eq!(player.menu.cursor, item(dirt(), 4));
    }

    #[test]
    fn tq2_right_drag_places_one_each() {
        let mut player = new_player(GameMode::Survival);
        player.menu.cursor = item(dirt(), 10);
        player.container_click(-999, 4, ClickType::QuickCraft);
        player.container_click(9, 5, ClickType::QuickCraft);
        player.container_click(10, 5, ClickType::QuickCraft);
        player.container_click(-999, 6, ClickType::QuickCraft);
        assert_eq!(player.window_get(9), item(dirt(), 1));
        assert_eq!(player.window_get(10), item(dirt(), 1));
        assert_eq!(player.menu.cursor, item(dirt(), 8));
    }

    #[test]
    fn tq3_single_slot_release_delegates_to_pickup() {
        let mut player = new_player(GameMode::Survival);
        player.menu.cursor = item(dirt(), 5);
        player.container_click(-999, 0, ClickType::QuickCraft);
        player.container_click(9, 1, ClickType::QuickCraft);
        player.container_click(-999, 2, ClickType::QuickCraft);
        assert_eq!(player.window_get(9), item(dirt(), 5));
        assert_eq!(player.menu.cursor, None);
    }

    #[test]
    fn tq3_single_slot_middle_release_does_nothing() {
        let mut player = new_player(GameMode::Creative);
        player.menu.cursor = item(dirt(), 5);
        player.container_click(-999, 8, ClickType::QuickCraft);
        player.container_click(9, 9, ClickType::QuickCraft);
        player.container_click(-999, 10, ClickType::QuickCraft);
        assert_eq!(player.window_get(9), None);
        assert_eq!(player.menu.cursor, item(dirt(), 5));
    }

    #[test]
    fn tq4_middle_drag_fills_to_cap_only_in_creative() {
        let mut player = new_player(GameMode::Creative);
        player.menu.cursor = item(dirt(), 5);
        player.container_click(-999, 8, ClickType::QuickCraft);
        player.container_click(9, 9, ClickType::QuickCraft);
        player.container_click(10, 9, ClickType::QuickCraft);
        player.container_click(-999, 10, ClickType::QuickCraft);
        assert_eq!(player.window_get(9), item(dirt(), 64));
        assert_eq!(player.window_get(10), item(dirt(), 64));
        assert_eq!(player.menu.cursor, None);
    }

    #[test]
    fn tq5_middle_drag_rejected_in_survival() {
        let mut player = new_player(GameMode::Survival);
        player.menu.cursor = item(dirt(), 5);
        player.container_click(-999, 8, ClickType::QuickCraft);
        assert!(!player.menu.drag.active);
        player.container_click(9, 9, ClickType::QuickCraft);
        let out = player.container_click(-999, 10, ClickType::QuickCraft);
        assert_eq!(player.window_get(9), None);
        assert_eq!(player.menu.cursor, item(dirt(), 5));
        assert!(out.changed.is_empty());
        assert!(!out.cursor_changed);
    }

    #[test]
    fn tq6_guard_cancels_drag_and_eats_click() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 20, item(stone(), 5));
        player.menu.cursor = item(dirt(), 10);
        player.container_click(-999, 0, ClickType::QuickCraft);
        player.container_click(9, 1, ClickType::QuickCraft);
        assert!(player.menu.drag.active);
        let out = player.container_click(20, 0, ClickType::Pickup);
        assert!(out.changed.is_empty());
        assert!(!out.cursor_changed);
        assert!(out.dropped.is_empty());
        assert!(!player.menu.drag.active);
        assert_eq!(player.window_get(20), item(stone(), 5));
        assert_eq!(player.menu.cursor, item(dirt(), 10));
        let out = player.container_click(20, 0, ClickType::Pickup);
        assert_eq!(player.window_get(20), item(dirt(), 10));
        assert_eq!(player.menu.cursor, item(stone(), 5));
        assert_eq!(out.changed, vec![20]);
    }

    #[test]
    fn tq7_empty_cursor_resets_drag() {
        let mut player = new_player(GameMode::Survival);
        let out = player.container_click(-999, 0, ClickType::QuickCraft);
        assert!(!player.menu.drag.active);
        assert!(out.changed.is_empty());
        assert!(!out.cursor_changed);
    }

    #[test]
    fn tq7_out_of_window_slot_ignored_drag_stays_active() {
        let mut player = new_player(GameMode::Survival);
        player.menu.cursor = item(dirt(), 10);
        player.container_click(-999, 0, ClickType::QuickCraft);
        player.container_click(46, 1, ClickType::QuickCraft);
        assert!(player.menu.drag.active);
        player.container_click(9, 1, ClickType::QuickCraft);
        player.container_click(10, 1, ClickType::QuickCraft);
        player.container_click(-999, 2, ClickType::QuickCraft);
        assert_eq!(player.window_get(9), item(dirt(), 5));
        assert_eq!(player.window_get(10), item(dirt(), 5));
        assert_eq!(player.menu.cursor, None);
    }

    #[test]
    fn tq7_type_bits_ignored_on_add() {
        let mut player = new_player(GameMode::Survival);
        player.menu.cursor = item(dirt(), 10);
        player.container_click(-999, 0, ClickType::QuickCraft);
        player.container_click(9, 5, ClickType::QuickCraft);
        player.container_click(10, 9, ClickType::QuickCraft);
        player.container_click(-999, 2, ClickType::QuickCraft);
        assert_eq!(player.window_get(9), item(dirt(), 5));
        assert_eq!(player.window_get(10), item(dirt(), 5));
        assert_eq!(player.menu.cursor, None);
    }

    #[test]
    fn tq8_different_item_at_release_skipped_but_counts() {
        let mut player = new_player(GameMode::Survival);
        player.menu.cursor = item(dirt(), 9);
        player.container_click(-999, 0, ClickType::QuickCraft);
        player.container_click(9, 1, ClickType::QuickCraft);
        player.container_click(10, 1, ClickType::QuickCraft);
        player.container_click(11, 1, ClickType::QuickCraft);
        set_window(&mut player, 10, item(stone(), 1));
        player.container_click(-999, 2, ClickType::QuickCraft);
        assert_eq!(player.window_get(9), item(dirt(), 3));
        assert_eq!(player.window_get(10), item(stone(), 1));
        assert_eq!(player.window_get(11), item(dirt(), 3));
        assert_eq!(player.menu.cursor, item(dirt(), 3));
    }

    #[test]
    fn tp1_pickup_all_forward_two_passes() {
        let mut player = new_player(GameMode::Survival);
        set_window(&mut player, 9, item(dirt(), 20));
        set_window(&mut player, 10, item(dirt(), 30));
        set_window(&mut player, 11, item(dirt(), 64));
        player.menu.cursor = item(dirt(), 1);
        let out = player.container_click(12, 0, ClickType::PickupAll);
        assert_eq!(player.menu.cursor, item(dirt(), 64));
        assert_eq!(player.window_get(9), None);
        assert_eq!(player.window_get(10), None);
        assert_eq!(player.window_get(11), item(dirt(), 51));
        assert!(out.dropped.is_empty());
    }

    #[test]
    fn tp2_pickup_all_direction_follows_button() {
        let mut forward = new_player(GameMode::Survival);
        set_window(&mut forward, 9, item(dirt(), 40));
        set_window(&mut forward, 44, item(dirt(), 40));
        forward.menu.cursor = item(dirt(), 1);
        forward.container_click(10, 0, ClickType::PickupAll);
        assert_eq!(forward.menu.cursor, item(dirt(), 64));
        assert_eq!(forward.window_get(9), None);
        assert_eq!(forward.window_get(44), item(dirt(), 17));

        let mut backward = new_player(GameMode::Survival);
        set_window(&mut backward, 9, item(dirt(), 40));
        set_window(&mut backward, 44, item(dirt(), 40));
        backward.menu.cursor = item(dirt(), 1);
        backward.container_click(10, -1, ClickType::PickupAll);
        assert_eq!(backward.menu.cursor, item(dirt(), 64));
        assert_eq!(backward.window_get(44), None);
        assert_eq!(backward.window_get(9), item(dirt(), 17));
    }

    #[test]
    fn tp3_pickup_all_requires_empty_clicked_cell_and_cursor() {
        let mut occupied = new_player(GameMode::Survival);
        set_window(&mut occupied, 9, item(dirt(), 10));
        set_window(&mut occupied, 12, item(dirt(), 5));
        occupied.menu.cursor = item(dirt(), 1);
        let out = occupied.container_click(12, 0, ClickType::PickupAll);
        assert!(out.changed.is_empty());
        assert!(!out.cursor_changed);
        assert_eq!(occupied.window_get(9), item(dirt(), 10));

        let mut no_cursor = new_player(GameMode::Survival);
        set_window(&mut no_cursor, 9, item(dirt(), 10));
        let out = no_cursor.container_click(12, 0, ClickType::PickupAll);
        assert!(out.changed.is_empty());
        assert_eq!(no_cursor.window_get(9), item(dirt(), 10));
    }

    #[test]
    fn tq9_drag_and_pickup_all_sweep_holds_invariants() {
        let mut slots = vec![i16::MIN, -999, -1, i16::MAX];
        slots.extend(0i16..=46);
        let modes = [ClickType::QuickCraft, ClickType::PickupAll];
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
                                    assert!(
                                        Place::of(MenuKind::Inventory, s).accepts(cell.item),
                                        "armure {s} mauvais type"
                                    );
                                }
                            }
                        }
                        assert!(out.dropped.is_empty(), "dropped non vide");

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

                        let distributes = mode == ClickType::QuickCraft
                            && game == GameMode::Creative
                            && ((button >> 2) & 3) == 2;
                        if !distributes {
                            let after = totals(&player, &out.dropped);
                            assert_eq!(after, base, "conservation slot={slot} mode={mode:?}");
                        }
                    }
                }
            }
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
                                    assert!(
                                        Place::of(MenuKind::Inventory, s).accepts(cell.item),
                                        "armure {s} mauvais type"
                                    );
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
