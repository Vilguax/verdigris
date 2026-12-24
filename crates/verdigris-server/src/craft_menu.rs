use verdigris_protocol::recipes::Recipe;
use verdigris_protocol::{
    CraftingInput, FURNACE_INPUT, GameMode, ItemStack, craft, craft_remainders,
};

use crate::item_slot::{slot_of, stack_of};
use crate::menu::{DroppedStack, MenuKind};
use crate::player::{ItemSlot, PlayerState};
use crate::rules::Rule;

pub(crate) const RESULT_SLOT: i16 = 0;
pub(crate) const INVENTORY_SIDE: usize = 2;
pub(crate) const TABLE_SIDE: usize = 3;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CraftResult {
    pub(crate) stack: Option<ItemSlot>,
    pub(crate) recipe: Option<&'static str>,
}

impl PlayerState {
    pub(crate) fn result(&self, kind: MenuKind) -> Option<&CraftResult> {
        match kind {
            MenuKind::Inventory => Some(&self.menu.result),
            MenuKind::CraftingTable => self.menu.open.as_ref().map(|open| &open.result),
            MenuKind::Container | MenuKind::Furnace(_) => None,
        }
    }

    fn crafting_input(&self, kind: MenuKind) -> Option<(usize, CraftingInput)> {
        let (side, cells) = match kind {
            MenuKind::Inventory => (INVENTORY_SIDE, &self.menu.crafting[..]),
            MenuKind::CraftingTable => (TABLE_SIDE, &self.menu.open.as_ref()?.cells[..]),
            MenuKind::Container | MenuKind::Furnace(_) => return None,
        };
        let grid: Vec<ItemStack> = cells.iter().cloned().map(stack_of).collect();
        CraftingInput::new(side, &grid).map(|input| (side, input))
    }

    pub(crate) fn shows(&self, kind: MenuKind, recipe: &'static Recipe) -> bool {
        if let MenuKind::Furnace(_) = kind {
            let input = self.menu_get(FURNACE_INPUT as i16);
            let mut needs = recipe.kind.requirements().into_iter();
            return input.is_some_and(|input| needs.any(|need| need.accepts(input.item)));
        }
        self.crafting_input(kind)
            .and_then(|(_, input)| craft(&input, Some(recipe)))
            .is_some_and(|crafted| std::ptr::eq(crafted.recipe, recipe))
    }

    pub(crate) fn recompute_result(&mut self, kind: MenuKind, hint: Option<&'static Recipe>) {
        let limited = self.rules.allows(Rule::LimitedCrafting);
        let crafted = self
            .crafting_input(kind)
            .and_then(|(_, input)| craft(&input, hint))
            .filter(|crafted| !limited || self.book.permits(crafted.recipe));
        let result = crafted.map_or_else(CraftResult::default, |crafted| CraftResult {
            stack: slot_of(crafted.result),
            recipe: Some(&crafted.recipe.id),
        });
        self.menu.results.push(stack_of(result.stack.clone()));
        match self.menu.open.as_mut() {
            Some(open) if kind == MenuKind::CraftingTable => open.result = result,
            _ => self.menu.result = result,
        }
    }

    pub(crate) fn pickup_result(&mut self, dropped: &mut Vec<DroppedStack>) {
        let Some(result) = self.menu_get(RESULT_SLOT) else {
            return;
        };
        let held = match &self.menu.cursor {
            None => 0,
            Some(cursor) if cursor.same_kind(&result) => cursor.count,
            Some(_) => return,
        };
        let total = held + result.count;
        if held > 0 && total > result.max_stack() {
            return;
        }
        self.menu.cursor = Some(result.with_count(total));
        self.consume_grid(dropped);
    }

    pub(crate) fn quick_move_result(&mut self, dropped: &mut Vec<DroppedStack>) {
        let range: Vec<i16> = match self.menu_kind() {
            MenuKind::Inventory => (9..=44).rev().collect(),
            _ => (10..=45).rev().collect(),
        };
        let first = self.menu_get(RESULT_SLOT);
        while let Some(result) = self.repeated_result(first.as_ref()) {
            let left = self.store_in(&result, &range);
            if left == result.count {
                return;
            }
            self.consume_grid(dropped);
            if left > 0 {
                dropped.push(result.with_count(left));
            }
        }
    }

    pub(crate) fn swap_result(&mut self, target: usize, dropped: &mut Vec<DroppedStack>) {
        if self.inv_get(target).is_some() {
            return;
        }
        if let Some(result) = self.menu_get(RESULT_SLOT) {
            self.inv_set(target, Some(result));
            self.consume_grid(dropped);
        }
    }

    pub(crate) fn throw_result(&mut self, button: i8, dropped: &mut Vec<DroppedStack>) {
        let first = self.menu_get(RESULT_SLOT);
        while let Some(result) = self.repeated_result(first.as_ref()) {
            self.consume_grid(dropped);
            dropped.push(result);
            if button != 1 {
                return;
            }
        }
    }

    fn repeated_result(&self, first: Option<&ItemSlot>) -> Option<ItemSlot> {
        self.menu_get(RESULT_SLOT)
            .filter(|result| first.is_some_and(|first| first.same_kind(result)))
    }

    fn consume_grid(&mut self, dropped: &mut Vec<DroppedStack>) {
        let kind = self.menu_kind();
        let Some((side, input)) = self.crafting_input(kind) else {
            return;
        };
        let used = self.result(kind).and_then(|result| result.recipe);
        self.book.award_used(used);
        for (index, rest) in craft_remainders(&input).into_iter().enumerate() {
            let row = input.top + index / input.width;
            let cell = row * side + input.left + index % input.width;
            let slot = kind.first_cell() + cell as i16;
            if let Some(pile) = self.menu_get(slot) {
                let left = pile.count - 1;
                self.menu_set(slot, (left > 0).then(|| pile.with_count(left)));
            }
            if let Some(rest) = slot_of(rest) {
                self.leave_remainder(slot, rest, dropped);
            }
        }
    }

    fn leave_remainder(&mut self, slot: i16, rest: ItemSlot, dropped: &mut Vec<DroppedStack>) {
        match self.menu_get(slot) {
            None => self.menu_set(slot, Some(rest)),
            Some(pile) if pile.same_kind(&rest) => {
                let total = rest.count + pile.count;
                self.menu_set(slot, Some(rest.with_count(total)));
            }
            Some(_) => {
                let (left, _) = self.add_to_inventory(self.inventory.selected, &rest);
                if left > 0 && self.mode != GameMode::Creative {
                    dropped.push(rest.with_count(left));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::{ClickOutcome, OpenMenu};
    use crate::player::{Inventory, SPAWN};
    use crate::recipe_book::PlayerBook;
    use crate::rules::RuleSet;
    use verdigris_protocol::nbtfile::{Compound, Tag, TagList};
    use verdigris_protocol::{BlockPos, ClickType, ItemComponents, item_id_of_name};

    fn id(name: &str) -> i32 {
        item_id_of_name(&format!("minecraft:{name}")).unwrap()
    }

    fn pile(name: &str, count: i32) -> Option<ItemSlot> {
        Some(ItemSlot::new(id(name), count))
    }

    fn named(name: &str, count: i32) -> Option<ItemSlot> {
        let components = ItemComponents::EMPTY.with(6, vec![8, 0, 1, b'a']);
        let components = components.unwrap();
        pile(name, count).map(|slot| ItemSlot { components, ..slot })
    }

    fn player(mode: GameMode) -> PlayerState {
        PlayerState::with_inventory(mode, SPAWN, Inventory::new())
    }

    fn at_table(grid: &[(&str, i32)]) -> PlayerState {
        let mut player = player(GameMode::Survival);
        let pos = BlockPos { x: 0, y: 0, z: 0 };
        player.menu.open = Some(OpenMenu::new(MenuKind::CraftingTable, 1, pos, 0));
        fill(&mut player, grid);
        player
    }

    fn in_inventory(grid: &[(&str, i32)]) -> PlayerState {
        let mut player = player(GameMode::Survival);
        fill(&mut player, grid);
        player
    }

    fn fill(player: &mut PlayerState, grid: &[(&str, i32)]) {
        for (slot, (name, count)) in (1..).zip(grid) {
            if !name.is_empty() {
                player.menu_set(slot, pile(name, *count));
            }
        }
        player.menu.results.clear();
    }

    fn pick(player: &mut PlayerState, slot: i16, button: i8) -> ClickOutcome {
        player.container_click(slot, button, ClickType::Pickup)
    }

    fn grid(player: &PlayerState, cells: i16) -> Vec<Option<ItemSlot>> {
        (1..=cells).map(|slot| player.menu_get(slot)).collect()
    }

    const CAKE: [(&str, i32); 9] = [
        ("milk_bucket", 1),
        ("milk_bucket", 1),
        ("milk_bucket", 1),
        ("sugar", 1),
        ("egg", 1),
        ("sugar", 1),
        ("wheat", 1),
        ("wheat", 1),
        ("wheat", 1),
    ];

    #[test]
    fn each_action_recomputes_as_often_as_vanilla() {
        let mut player = at_table(&[]);
        player.menu.cursor = pile("oak_planks", 10);
        assert_eq!(pick(&mut player, 1, 1).results.len(), 1, "pose");
        assert_eq!(pick(&mut player, 1, 1).results.len(), 1, "ajout");
        for (slot, button) in [(-999, 4), (2, 5), (3, 5), (5, 5)] {
            let out = player.container_click(slot, button, ClickType::QuickCraft);
            assert!(out.results.is_empty());
        }
        let out = player.container_click(-999, 6, ClickType::QuickCraft);
        assert_eq!(out.results.len(), 3, "glisser sur trois cases");
        assert_eq!(player.menu.cursor, pile("oak_planks", 5));

        let left = player.menu.cursor.take();
        player.menu_set(10, left);
        let out = player.container_click(10, 0, ClickType::QuickMove);
        assert_eq!(out.changed, [1, 10]);
        assert!(out.results.is_empty(), "fusion par shift-clic");
        player.menu_set(10, pile("stone", 5));
        let out = player.container_click(10, 0, ClickType::QuickMove);
        assert_eq!(out.changed, [4, 10]);
        assert_eq!(out.results.len(), 1, "shift-clic vers une case vide");

        assert_eq!(pick(&mut player, 1, 1).results.len(), 1, "prise partielle");
        player.menu.cursor = None;
        assert_eq!(pick(&mut player, 1, 0).results.len(), 2, "prise totale");
        player.menu.cursor = None;
        let out = player.container_click(4, 1, ClickType::Throw);
        assert_eq!((out.results.len(), out.dropped.len()), (2, 1));
        let out = player.container_click(2, 0, ClickType::Swap);
        assert_eq!(out.results.len(), 1, "échange avec la barre");
    }

    #[test]
    fn cake_leaves_its_buckets_and_recomputes_twelve_times() {
        let mut player = at_table(&CAKE);
        let out = pick(&mut player, 0, 0);
        assert_eq!(player.menu.cursor, pile("cake", 1));
        assert_eq!(out.results, [const { ItemStack::Empty }; 12]);
        let mut left = vec![pile("bucket", 1); 3];
        left.resize(9, None);
        assert_eq!(grid(&player, 9), left);
        assert_eq!(out.changed, (1..=9).collect::<Vec<i16>>());
        assert!(out.dropped.is_empty());
    }

    #[test]
    fn right_click_takes_the_whole_result_and_shows_what_is_left() {
        let planks = [("oak_planks", 1); 4];
        let mut player = in_inventory(&planks);
        let out = pick(&mut player, 0, 1);
        assert_eq!(player.menu.cursor, pile("crafting_table", 1));
        let shown = [
            None,
            pile("oak_pressure_plate", 1),
            pile("oak_button", 1),
            None,
        ];
        assert_eq!(out.results, shown.map(stack_of));
        assert_eq!(out.changed, [1, 2, 3, 4]);

        let mut player = in_inventory(&[("oak_log", 64)]);
        for taken in 1..=16 {
            pick(&mut player, 0, 1);
            assert_eq!(player.menu.cursor, pile("oak_planks", 4 * taken));
        }
        assert_eq!(player.menu_get(1), pile("oak_log", 48));
    }

    #[test]
    fn a_cursor_that_cannot_hold_everything_takes_nothing() {
        for cursor in [
            pile("oak_planks", 62),
            pile("stone", 1),
            named("oak_planks", 1),
        ] {
            let mut player = in_inventory(&[("oak_log", 2)]);
            player.menu.cursor = cursor.clone();
            let out = pick(&mut player, 0, 0);
            assert_eq!(out, ClickOutcome::default());
            assert_eq!(player.menu.cursor, cursor);
            assert_eq!(player.menu_get(1), pile("oak_log", 2));
        }
        let mut player = player(GameMode::Survival);
        player.menu_set(1, named("filled_map", 1));
        player.menu_set(2, pile("map", 2));
        player.menu.cursor = pile("filled_map", 1);
        pick(&mut player, 0, 0);
        assert_eq!(player.menu.cursor, pile("filled_map", 1));
        player.menu.cursor = named("filled_map", 3);
        pick(&mut player, 0, 0);
        assert_eq!(player.menu.cursor, named("filled_map", 5));
        assert_eq!(player.menu_get(2), pile("map", 1));
    }

    #[test]
    fn creative_middle_click_copies_without_consuming() {
        let mut player = player(GameMode::Creative);
        fill(&mut player, &[("oak_log", 1)]);
        let out = player.container_click(0, 2, ClickType::Clone);
        assert_eq!(player.menu.cursor, pile("oak_planks", 64));
        assert_eq!(player.menu_get(1), pile("oak_log", 1));
        assert!(out.results.is_empty());
    }

    #[test]
    fn a_duplicated_banner_stays_in_its_cell() {
        let layers = ItemComponents::EMPTY.with(74, vec![1, 3, 2]).unwrap();
        let decorated = |count| {
            pile("white_banner", count).map(|slot| ItemSlot {
                components: layers.clone(),
                ..slot
            })
        };
        for source in [1, 2] {
            let mut player = in_inventory(&[]);
            player.menu_set(1, decorated(source));
            player.menu_set(2, pile("white_banner", 2));
            pick(&mut player, RESULT_SLOT, 0);
            assert_eq!(player.menu.cursor, decorated(1));
            let left = [decorated(source), pile("white_banner", 1)];
            assert_eq!(grid(&player, 2), left);
            assert_eq!(player.menu_get(RESULT_SLOT), decorated(1));
        }
    }

    #[test]
    fn a_remainder_without_room_goes_to_the_inventory_then_to_the_ground() {
        let honey = [("", 0), ("", 0), ("", 0), ("", 0), ("honey_bottle", 2)];
        let mut player = at_table(&honey);
        pick(&mut player, 0, 0);
        assert_eq!(player.menu.cursor, pile("sugar", 3));
        assert_eq!(player.menu_get(5), pile("honey_bottle", 1));
        assert_eq!(player.menu_get(37), pile("glass_bottle", 1));

        for (mode, fallen) in [(GameMode::Survival, 1), (GameMode::Creative, 0)] {
            let mut player = at_table(&honey);
            player.mode = mode;
            for slot in 10..46 {
                player.menu_set(slot, pile("stone", 64));
            }
            let out = pick(&mut player, 0, 0);
            assert_eq!(
                out.dropped,
                vec![ItemSlot::new(id("glass_bottle"), 1); fallen]
            );
        }
    }

    #[test]
    fn shift_click_crafts_until_the_grid_is_empty() {
        let mut player = at_table(&[("oak_planks", 32), ("", 0), ("", 0), ("oak_planks", 32)]);
        let out = player.container_click(0, 0, ClickType::QuickMove);
        assert_eq!(player.menu_get(45), pile("stick", 64));
        assert_eq!(player.menu_get(44), pile("stick", 64));
        assert_eq!(grid(&player, 9), [const { None }; 9]);
        assert_eq!(out.results.len(), 64);
        assert_eq!(out.changed, [1, 4, 44, 45]);
        assert!(out.dropped.is_empty());

        let mut player = in_inventory(&[("oak_log", 3)]);
        player.menu_set(9, pile("oak_planks", 60));
        player.container_click(0, 0, ClickType::QuickMove);
        assert_eq!(player.menu_get(9), pile("oak_planks", 64));
        assert_eq!(player.menu_get(44), pile("oak_planks", 8));
    }

    #[test]
    fn shift_click_stops_when_the_recipe_changes() {
        let mut player = in_inventory(&[("oak_planks", 2), ("oak_planks", 1)]);
        assert_eq!(player.menu_get(0), pile("oak_pressure_plate", 1));
        player.container_click(0, 0, ClickType::QuickMove);
        assert_eq!(player.menu_get(44), pile("oak_pressure_plate", 1));
        assert_eq!(player.menu_get(43), None);
        assert_eq!(player.menu_get(0), pile("oak_button", 1));
        assert_eq!(player.menu_get(1), pile("oak_planks", 1));
    }

    #[test]
    fn a_nearly_full_inventory_drops_the_surplus_then_stops() {
        let mut player = in_inventory(&[("oak_log", 5)]);
        for slot in 9..45 {
            player.menu_set(slot, pile("stone", 64));
        }
        player.menu_set(20, pile("oak_planks", 62));
        let out = player.container_click(0, 0, ClickType::QuickMove);
        assert_eq!(out.dropped, [ItemSlot::new(id("oak_planks"), 2)]);
        assert_eq!(player.menu_get(20), pile("oak_planks", 64));
        assert_eq!(player.menu_get(1), pile("oak_log", 4));
        assert_eq!(player.menu_get(0), pile("oak_planks", 4));
        let out = player.container_click(0, 0, ClickType::QuickMove);
        assert_eq!(out, ClickOutcome::default());
    }

    #[test]
    fn swap_moves_the_whole_result_to_an_empty_place_only() {
        for (button, slot) in [(5, 41), (40, 45)] {
            let mut player = in_inventory(&[("oak_log", 2)]);
            let out = player.container_click(0, button, ClickType::Swap);
            assert_eq!(player.menu_get(slot), pile("oak_planks", 4));
            assert_eq!(player.menu_get(1), pile("oak_log", 1));
            assert_eq!(out.results.len(), 1);
            let out = player.container_click(0, button, ClickType::Swap);
            assert_eq!(out, ClickOutcome::default());
            assert_eq!(player.menu_get(1), pile("oak_log", 1));
        }
    }

    #[test]
    fn throw_drops_one_craft_or_all_of_them() {
        let planks = ItemSlot::new(id("oak_planks"), 4);
        let mut player = in_inventory(&[("oak_log", 3)]);
        let out = player.container_click(0, 0, ClickType::Throw);
        assert_eq!(out.dropped, std::slice::from_ref(&planks));
        assert_eq!(player.menu_get(1), pile("oak_log", 2));
        let out = player.container_click(0, 1, ClickType::Throw);
        assert_eq!(out.dropped, [planks.clone(), planks]);
        assert_eq!(player.menu_get(1), None);
        let out = player.container_click(0, 1, ClickType::Throw);
        assert_eq!(out, ClickOutcome::default());
    }

    #[test]
    fn components_follow_a_shift_clicked_result() {
        let mut player = in_inventory(&[]);
        player.menu_set(1, named("shulker_box", 1));
        player.menu_set(4, pile("black_dye", 3));
        player.container_click(0, 0, ClickType::QuickMove);
        assert_eq!(player.menu_get(44), named("black_shulker_box", 1));
        assert_eq!(player.menu_get(1), None);
        assert_eq!(player.menu_get(4), pile("black_dye", 2));
    }

    #[test]
    fn the_result_refuses_every_deposit() {
        let mut player = in_inventory(&[]);
        player.menu.cursor = pile("stone", 4);
        assert_eq!(pick(&mut player, 0, 0), ClickOutcome::default());
        for (slot, button) in [(-999, 0), (0, 1), (9, 1), (10, 1), (-999, 2)] {
            player.container_click(slot, button, ClickType::QuickCraft);
        }
        assert_eq!(player.menu_get(0), None);
        assert_eq!(player.menu_get(9), pile("stone", 2));

        player.menu_set(1, pile("oak_log", 1));
        player.menu.cursor = pile("oak_planks", 1);
        player.container_click(20, 0, ClickType::PickupAll);
        assert_eq!(player.menu.cursor, pile("oak_planks", 1));
    }

    #[test]
    fn the_menu_remembers_the_recipe_it_shows() {
        let mut player = in_inventory(&[("oak_log", 1)]);
        assert_eq!(player.menu.result.recipe, Some("minecraft:oak_planks"));
        let out = player.container_close();
        assert_eq!(player.menu.result, CraftResult::default());
        assert_eq!(out.changed, [0, 1, 36]);
        assert!(
            player.menu.results.is_empty(),
            "aucun recalcul à la fermeture"
        );

        let mut player = at_table(&CAKE);
        let shown = player.result(MenuKind::CraftingTable).unwrap();
        assert_eq!(shown.recipe, Some("minecraft:cake"));
        assert_eq!(player.window_slot(0), ItemStack::Empty);
        player.container_close();
        assert!(player.menu.results.is_empty());
        assert_eq!(player.menu_get(0), None);
    }

    #[test]
    fn limited_crafting_hides_what_the_book_does_not_know() {
        let recipe = "minecraft:crafting_table";
        let grid = [("oak_planks", 1); 4];
        for (limited, known, crafts) in [
            (false, false, true),
            (true, false, false),
            (true, true, true),
        ] {
            let mut player = player(GameMode::Survival);
            player.rules = RuleSet::default().with(Rule::LimitedCrafting, limited.into());
            if known {
                let mut stored = Compound::new();
                let recipes = TagList::texts([recipe]);
                stored.set("recipes", Tag::List(recipes));
                player.book = PlayerBook::read(&stored);
            }
            fill(&mut player, &grid);
            let made = player.menu_get(RESULT_SLOT) == pile("crafting_table", 1);
            assert_eq!(made, crafts, "{limited} {known}");
        }
    }

    #[test]
    fn limited_crafting_lets_unlisted_recipes_through() {
        let mut player = player(GameMode::Survival);
        player.rules = RuleSet::default().with(Rule::LimitedCrafting, 1);
        fill(&mut player, &[("paper", 1), ("gunpowder", 1)]);
        let made = player.menu_get(RESULT_SLOT);
        assert_eq!(made.map(|slot| slot.item), Some(id("firework_rocket")));
    }
}
