use verdigris_protocol::recipes::{Ingredient, Recipe, RecipeKind};
use verdigris_protocol::{
    FURNACE_INPUT, FURNACE_OUTPUT, GameMode, component_type_id, max_stack_size,
};

use crate::craft_menu::{INVENTORY_SIDE, TABLE_SIDE};
use crate::menu::MenuKind;
use crate::player::{ItemSlot, PlayerState};

const ENCHANTMENTS: &str = "minecraft:enchantments";
const CUSTOM_NAME: &str = "minecraft:custom_name";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Placement {
    #[default]
    Done,
    Ghost,
}

struct Stock(Vec<(i32, i32)>);

impl Stock {
    fn of<'a>(piles: impl Iterator<Item = &'a ItemSlot>) -> Self {
        let mut counts: Vec<(i32, i32)> = Vec::new();
        for pile in piles.filter(|pile| pile.is_usable_for_crafting()) {
            let count = pile.count.min(pile.max_stack());
            match counts.iter_mut().find(|(item, _)| *item == pile.item) {
                Some((_, total)) => *total += count,
                None => counts.push((pile.item, count)),
            }
        }
        Self(counts)
    }

    fn assign(&self, needs: &[&Ingredient], amount: i32) -> Option<Vec<i32>> {
        let mut owners = vec![None; needs.len()];
        for need in 0..needs.len() {
            let mut visited = vec![false; self.0.len()];
            if !self.supply(needs, amount, need, &mut owners, &mut visited) {
                return None;
            }
        }
        let item = |owner: Option<usize>| Some(self.0[owner?].0);
        owners.into_iter().map(item).collect()
    }

    fn supply(
        &self,
        needs: &[&Ingredient],
        amount: i32,
        need: usize,
        owners: &mut [Option<usize>],
        visited: &mut [bool],
    ) -> bool {
        for (index, &(item, count)) in self.0.iter().enumerate() {
            if visited[index] || !needs[need].accepts(item) {
                continue;
            }
            visited[index] = true;
            let served: Vec<usize> = (0..needs.len())
                .filter(|&other| owners[other] == Some(index))
                .collect();
            let free = served.len() < (count / amount) as usize;
            if free
                || served
                    .into_iter()
                    .any(|other| self.supply(needs, amount, other, owners, visited))
            {
                owners[need] = Some(index);
                return true;
            }
        }
        false
    }

    fn most(&self, needs: &[&Ingredient]) -> i32 {
        let best = |need: &&Ingredient| {
            let accepted = self.0.iter().filter(|(item, _)| need.accepts(*item));
            accepted.map(|(_, count)| *count).max().unwrap_or(0)
        };
        let (mut low, mut high) = (0, needs.iter().map(best).min().unwrap_or(0));
        while low < high {
            let middle = low + (high - low + 1) / 2;
            if self.assign(needs, middle).is_some() {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        low
    }
}

impl ItemSlot {
    fn is_usable_for_crafting(&self) -> bool {
        let value = |name| self.components.get(component_type_id(name)?);
        let worn = self.components.is_damageable(self.item) && self.components.damage() > 0;
        let enchanted = value(ENCHANTMENTS).is_some_and(|value| value.first() != Some(&0));
        !worn && !enchanted && value(CUSTOM_NAME).is_none()
    }
}

fn centered(side: usize, size: usize) -> usize {
    if 2 * size < side {
        (side - size) / 2
    } else {
        0
    }
}

fn layout(kind: &RecipeKind, side: usize) -> Option<Vec<usize>> {
    let shaped = match kind {
        RecipeKind::Shaped(shaped) => shaped,
        RecipeKind::Shapeless { .. }
        | RecipeKind::Transmute(_)
        | RecipeKind::Dye { .. }
        | RecipeKind::Imbue { .. } => {
            let count = kind.requirements().len();
            return (count <= side * side).then(|| (0..count).collect());
        }
        _ => return None,
    };
    if shaped.width > side || shaped.height > side {
        return None;
    }
    let (left, top) = (centered(side, shaped.width), centered(side, shaped.height));
    let cells = (0..shaped.height).flat_map(|y| (0..shaped.width).map(move |x| (x, y)));
    let filled = cells.filter(|&(x, y)| shaped.ingredient(x, y).is_some());
    Some(filled.map(|(x, y)| (top + y) * side + left + x).collect())
}

pub(crate) struct Plan {
    menu: MenuKind,
    pub(crate) recipe: &'static Recipe,
    targets: Vec<i16>,
    inputs: Vec<i16>,
    cleared: Vec<i16>,
}

impl Plan {
    pub(crate) fn new(menu: MenuKind, recipe: &'static Recipe) -> Option<Self> {
        let side = match menu {
            MenuKind::Container => return None,
            MenuKind::Furnace(kind) => {
                let input = FURNACE_INPUT as i16;
                return kind.cooks(recipe).then(|| Self {
                    menu,
                    recipe,
                    targets: vec![input],
                    inputs: vec![input],
                    cleared: vec![input, FURNACE_OUTPUT as i16],
                });
            }
            MenuKind::Inventory => INVENTORY_SIDE,
            MenuKind::CraftingTable => TABLE_SIDE,
        };
        let first = menu.first_cell();
        let inputs: Vec<i16> = (first..first + (side * side) as i16).collect();
        let targets = layout(&recipe.kind, side)?;
        Some(Self {
            menu,
            recipe,
            targets: targets.into_iter().map(|cell| inputs[cell]).collect(),
            cleared: inputs.clone(),
            inputs,
        })
    }
}

impl PlayerState {
    pub(crate) fn place_recipe(&mut self, plan: &Plan, use_max: bool) -> Placement {
        let placement = self.fill_grid(plan, use_max);
        if plan.menu == MenuKind::CraftingTable {
            self.menu.results.clear();
            self.recompute_result(plan.menu, Some(plan.recipe));
        }
        placement
    }

    fn fill_grid(&mut self, plan: &Plan, use_max: bool) -> Placement {
        let cells = plan.inputs.iter();
        let grid: Vec<ItemSlot> = cells.filter_map(|&slot| self.menu_get(slot)).collect();
        if self.mode != GameMode::Creative && !self.can_take_back(&grid) {
            return Placement::Done;
        }
        let stock = Stock::of(grid.iter().chain(self.inventory.slots.iter().flatten()));
        let needs = plan.recipe.kind.requirements();
        let most = stock.most(&needs);
        if most == 0 {
            self.empty_cells(&plan.cleared);
            return Placement::Ghost;
        }
        let placed = self.shows(plan.menu, plan.recipe);
        let full = |pile: &ItemSlot| pile.count >= most.min(pile.max_stack());
        if placed && grid.iter().any(full) {
            return Placement::Done;
        }
        let wanted = match grid.iter().map(|pile| pile.count).min() {
            _ if use_max => most,
            Some(smallest) if placed => smallest + 1,
            _ => 1,
        };
        let amount = stock.assign(&needs, wanted).map(|items| {
            let limits = items.into_iter().map(max_stack_size).map(i32::from);
            limits.min().unwrap_or(wanted).min(wanted)
        });
        let Some((amount, items)) = amount.and_then(|n| Some((n, stock.assign(&needs, n)?))) else {
            return Placement::Done;
        };
        self.empty_cells(&plan.cleared);
        for (&slot, item) in plan.targets.iter().zip(items) {
            self.fill_cell(slot, item, amount);
        }
        Placement::Done
    }

    fn can_take_back(&self, grid: &[ItemSlot]) -> bool {
        let slots = &self.inventory.slots;
        let free = slots.iter().filter(|slot| slot.is_none()).count();
        let mut pending: Vec<ItemSlot> = Vec::new();
        for pile in grid {
            let has_room = |cell: &ItemSlot| {
                cell.is_stackable() && cell.same_kind(pile) && cell.count < cell.max_stack()
            };
            let mut held = slots.iter().chain([&self.menu.offhand]).flatten();
            if held.any(has_room) {
                continue;
            }
            let crowded = pending.len() >= free;
            let merged = pending
                .iter_mut()
                .find(|other| has_room(other) && other.count + pile.count <= other.max_stack());
            match merged {
                Some(other) => other.count += pile.count,
                None if crowded => return false,
                None => pending.push(pile.clone()),
            }
        }
        true
    }

    fn empty_cells(&mut self, cells: &[i16]) {
        for &slot in cells {
            if let Some(pile) = self.menu_get(slot) {
                let (left, _) = self.add_to_inventory(self.inventory.selected, &pile);
                self.menu_set(slot, (left > 0).then(|| pile.with_count(left)));
            }
        }
    }

    fn fill_cell(&mut self, slot: i16, item: i32, amount: i32) {
        let mut pile = self.menu_get(slot);
        let held = pile.as_ref().map_or(0, |pile| pile.count);
        let mut missing = amount.min(i32::from(max_stack_size(item)) - held);
        while missing > 0 {
            let source = self.inventory.slots.iter_mut().find(|cell| {
                cell.as_ref().is_some_and(|cell| {
                    cell.item == item
                        && cell.is_usable_for_crafting()
                        && pile.as_ref().is_none_or(|pile| pile.same_kind(cell))
                })
            });
            let Some((cell, found)) = source.and_then(|cell| {
                let found = cell.clone()?;
                Some((cell, found))
            }) else {
                break;
            };
            let taken = found.count.min(missing);
            missing -= taken;
            *cell = (found.count > taken).then(|| found.with_count(found.count - taken));
            let total = pile.map_or(0, |pile| pile.count) + taken;
            pile = Some(found.with_count(total));
        }
        self.menu_set(slot, pile);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container_menu::{self, MenuFrame};
    use crate::item_slot::stack_of;
    use crate::player::{Inventory, SPAWN};
    use verdigris_protocol::recipe_display::PlaceRecipe;
    use verdigris_protocol::recipes::recipe_book;
    use verdigris_protocol::{
        BlockPos, ItemComponents, ItemStack, World, component_ids, default_state_of_name,
        item_id_of_name,
    };

    const POS: BlockPos = BlockPos { x: 2, y: -60, z: 0 };
    const TABLE: i32 = 339;
    const STICK: i32 = 1421;
    const FURNACE: i32 = 657;
    const CHARCOAL: i32 = 171;
    const DYED_BOOTS: i32 = 808;
    const TIPPED_ARROW: i32 = 1508;

    fn id(name: &str) -> i32 {
        item_id_of_name(&format!("minecraft:{name}")).unwrap()
    }

    fn pile(name: &str, count: i32) -> Option<ItemSlot> {
        (count > 0).then(|| ItemSlot::new(id(name), count))
    }

    fn with(name: &str, component: i32, value: Vec<u8>) -> Option<ItemSlot> {
        let components = ItemComponents::EMPTY.with(component, value).unwrap();
        pile(name, 1).map(|slot| ItemSlot { components, ..slot })
    }

    struct Bench {
        player: PlayerState,
        world: World,
        window: i32,
    }

    impl Bench {
        fn new(block: Option<&str>, held: &[Option<ItemSlot>]) -> Self {
            let world = World::flat().unwrap();
            let mut inventory = Inventory::new();
            for (slot, pile) in inventory.slots.iter_mut().zip(held) {
                *slot = pile.clone();
            }
            let mut player = PlayerState::with_inventory(GameMode::Survival, SPAWN, inventory);
            for recipe in recipe_book().recipes() {
                player.book.award_used([recipe.id.as_str()]);
            }
            if let Some(block) = block {
                let state = default_state_of_name(&format!("minecraft:{block}")).unwrap();
                world.set_state(POS.x, POS.y, POS.z, state as u16);
                assert_eq!(
                    container_menu::open(&mut player, &world, POS)[1..].len() % 4,
                    1
                );
            }
            let window = block.map_or(0, |_| 1);
            Self {
                player,
                world,
                window,
            }
        }

        fn table(held: &[Option<ItemSlot>]) -> Self {
            Self::new(Some("crafting_table"), held)
        }

        fn request(&mut self, window_id: i32, display: i32, use_max: bool) -> Vec<MenuFrame> {
            let request = PlaceRecipe {
                window_id,
                display,
                use_max,
            };
            container_menu::place(&mut self.player, &self.world, &request)
        }

        fn place(&mut self, display: i32, use_max: bool) -> Vec<(i16, ItemStack)> {
            let frames = self.request(self.window, display, use_max);
            let shown = |frame: MenuFrame| match frame {
                MenuFrame::Slot { slot, stack, .. } => (slot, stack),
                MenuFrame::Ghost { display, .. } => (-1, ItemStack::new(display, 1)),
                MenuFrame::Data { id, value, .. } => (-2 - id, ItemStack::new(value.into(), 1)),
                other => panic!("trame inattendue {other:?}"),
            };
            frames.into_iter().map(shown).collect()
        }

        fn cells(&self, slots: std::ops::RangeInclusive<i16>) -> Vec<Option<ItemSlot>> {
            slots.map(|slot| self.player.menu_get(slot)).collect()
        }
    }

    fn slots(cells: &[(i16, Option<ItemSlot>)]) -> Vec<(i16, ItemStack)> {
        let cells = cells.iter().cloned();
        cells.map(|(slot, pile)| (slot, stack_of(pile))).collect()
    }

    fn ghost(display: i32) -> (i16, ItemStack) {
        (-1, ItemStack::new(display, 1))
    }

    #[test]
    fn repeated_requests_grow_the_grid_as_captured() {
        let planks = |count| pile("oak_planks", count);
        let table = (0, pile("crafting_table", 1));
        let mut bench = Bench::table(&[None, planks(9)]);
        let filled = |count, left| {
            let cells = [1, 2, 4, 5].map(|slot| (slot, planks(count)));
            slots(&[&[table.clone()][..], &cells, &[(38, planks(left))]].concat())
        };
        assert_eq!(bench.place(TABLE, false), filled(1, 5));
        assert_eq!(bench.place(TABLE, false), filled(2, 1));
        assert_eq!(
            bench.place(TABLE, true),
            slots(std::slice::from_ref(&table))
        );
        assert_eq!(bench.place(TABLE, false), slots(&[table]));

        let mut bench = Bench::table(&[None, planks(64)]);
        let halves = [
            (0, pile("stick", 4)),
            (2, planks(32)),
            (5, planks(32)),
            (38, None),
        ];
        assert_eq!(bench.place(STICK, true), slots(&halves));
    }

    #[test]
    fn a_missing_ingredient_empties_the_grid_and_shows_a_ghost() {
        let mut bench = Bench::table(&[pile("cobblestone", 2)]);
        bench.player.menu_set(1, pile("cobblestone", 1));
        bench.player.menu.results.clear();
        let mut expected = slots(&[(0, None)]);
        expected.push(ghost(FURNACE));
        expected.extend(slots(&[(1, None), (37, pile("cobblestone", 3))]));
        assert_eq!(bench.place(FURNACE, false), expected);
        let mut expected = slots(&[(0, None)]);
        expected.push(ghost(STICK));
        assert_eq!(bench.place(STICK, false), expected);
        let [_, MenuFrame::Ghost { window_id, .. }] = bench.request(1, STICK, false)[..] else {
            panic!("fantôme attendu");
        };
        assert_eq!(window_id, 1);
    }

    #[test]
    fn the_inventory_grid_shows_a_result_for_each_cell() {
        let plank = || pile("oak_planks", 1);
        let mut bench = Bench::new(None, &[pile("oak_planks", 4)]);
        let expected = [
            (0, pile("oak_button", 1)),
            (0, pile("oak_pressure_plate", 1)),
            (0, None),
            (0, pile("crafting_table", 1)),
            (1, plank()),
            (2, plank()),
            (3, plank()),
            (4, plank()),
            (36, None),
        ];
        assert_eq!(bench.place(TABLE, false), slots(&expected));
        assert_eq!(bench.place(STICK, false).len(), 9);
        assert_eq!(bench.cells(1..=4), [plank(), None, plank(), None]);
        assert_eq!(bench.player.menu_get(36), pile("oak_planks", 2));
        assert!(bench.place(FURNACE, false).is_empty());
        assert_eq!(bench.player.menu_get(36), pile("oak_planks", 2));
    }

    #[test]
    fn a_grid_that_cannot_be_put_away_is_left_alone() {
        let mut held = vec![pile("dirt", 64); 36];
        held[0] = pile("oak_planks", 64);
        let mut bench = Bench::table(&held);
        bench.player.menu_set(1, pile("stone", 1));
        bench.player.menu.results.clear();
        let unchanged = slots(&[(0, pile("stone_button", 1))]);
        assert_eq!(bench.place(STICK, false), unchanged);
        assert_eq!(bench.player.menu_get(1), pile("stone", 1));

        bench.player.mode = GameMode::Creative;
        assert_eq!(bench.place(STICK, false).len(), 4);
        assert_eq!(bench.player.menu_get(1), pile("stone", 1));
        assert_eq!(bench.player.menu_get(5), pile("oak_planks", 1));

        let mut held = vec![pile("dirt", 64); 36];
        held[7] = None;
        let mut bench = Bench::table(&held);
        for slot in [1, 2, 4, 5] {
            bench.player.menu_set(slot, pile("oak_planks", 1));
        }
        bench.player.menu.results.clear();
        assert_eq!(bench.place(STICK, false).len(), 4);
        assert_eq!(bench.player.menu_get(44), pile("oak_planks", 2));
    }

    #[test]
    fn worn_enchanted_and_named_items_stay_in_the_inventory() {
        let ids = component_ids();
        let named = component_type_id(CUSTOM_NAME).unwrap();
        let enchanted = component_type_id(ENCHANTMENTS).unwrap();
        let dyed = with("leather_boots", ids.dyed_color, vec![0, 176, 46, 38]);
        let dye = pile("red_dye", 1);
        for spoiled in [
            with("leather_boots", ids.damage, vec![5]),
            with("leather_boots", named, vec![8, 0, 1, b'a']),
            with("leather_boots", enchanted, vec![1, 0, 1]),
        ] {
            let mut bench = Bench::table(&[spoiled.clone(), dye.clone()]);
            assert_eq!(bench.place(DYED_BOOTS, false)[1], ghost(DYED_BOOTS));
            let held = [spoiled.clone(), dye.clone(), dyed.clone()];
            let mut bench = Bench::table(&held);
            bench.place(DYED_BOOTS, false);
            assert_eq!(bench.cells(1..=2), [dyed.clone(), dye.clone()]);
            assert_eq!(bench.player.menu_get(37), spoiled);
        }
    }

    #[test]
    fn a_potion_goes_to_the_center_of_its_arrows() {
        let ids = component_ids();
        let potion = with("lingering_potion", ids.potion_contents, vec![1, 5, 0, 0, 0]);
        let mut bench = Bench::table(&[pile("arrow", 8), potion.clone()]);
        bench.place(TIPPED_ARROW, false);
        let mut grid = vec![pile("arrow", 1); 9];
        grid[4] = potion;
        assert_eq!(bench.cells(1..=9), grid);
        assert_eq!(
            bench.player.menu_get(0).map(|slot| (slot.item, slot.count)),
            Some((id("tipped_arrow"), 8))
        );
    }

    #[test]
    fn each_ingredient_uses_one_kind_of_item() {
        let held = [("oak_planks", 3), ("birch_planks", 2), ("stone", 9)];
        let mut bench = Bench::table(&held.map(|(name, count)| pile(name, count)));
        bench.place(TABLE, true);
        let counts = |bench: &Bench, name: &str| {
            let cells = bench.cells(1..=9).into_iter().flatten();
            cells.filter(|cell| cell.item == id(name)).count()
        };
        assert_eq!(counts(&bench, "oak_planks"), 3);
        assert_eq!(counts(&bench, "birch_planks"), 1);

        let stock = Stock(vec![(id("oak_planks"), 5), (id("birch_planks"), 4)]);
        let table = recipe_book().recipe("minecraft:crafting_table").unwrap();
        let needs = table.kind.requirements();
        assert_eq!(stock.most(&needs), 2);
        assert_eq!(stock.assign(&needs, 3), None);
        let stock = Stock(vec![(id("coal"), 1), (id("stick"), 1), (id("charcoal"), 9)]);
        let torch = recipe_book().recipe("minecraft:torch").unwrap();
        assert_eq!(stock.most(&torch.kind.requirements()), 1);
    }

    #[test]
    fn a_furnace_takes_its_input_and_gives_its_output_back() {
        let held = [pile("oak_log", 5), pile("birch_log", 3)];
        let mut bench = Bench::new(Some("furnace"), &held);
        bench.world.with_container(POS.x, POS.y, POS.z, |slots| {
            slots[2] = ItemStack::new(id("glass"), 4);
        });
        let expected = [
            (0, pile("oak_log", 1)),
            (30, pile("oak_log", 4)),
            (32, pile("glass", 4)),
        ];
        let mut expected = slots(&expected);
        expected.push((-5, ItemStack::new(200, 1)));
        assert_eq!(bench.place(CHARCOAL, false), expected);
        assert_eq!(bench.place(CHARCOAL, false).len(), 2);
        assert_eq!(bench.place(CHARCOAL, true).len(), 2);
        assert_eq!(bench.cells(0..=2), [pile("oak_log", 5), None, None]);
        let stored = bench.world.block_entity(POS).unwrap();
        assert_eq!(stored.slot(0), ItemStack::new(id("oak_log"), 5));
        let glass = recipe_book().recipe("minecraft:glass").unwrap().displays[0];
        assert_eq!(bench.place(glass, false)[0], ghost(glass));
        assert_eq!(bench.player.menu_get(30), pile("oak_log", 5));
        for display in [TABLE, STICK] {
            assert!(bench.place(display, false).is_empty());
        }
    }

    #[test]
    fn impossible_requests_are_silent() {
        let planks = [pile("oak_planks", 64)];
        let mut bench = Bench::table(&planks);
        for (window, display) in [(0, TABLE), (2, TABLE), (1, -1), (1, 1746), (1, CHARCOAL)] {
            assert!(bench.request(window, display, true).is_empty());
        }
        bench.player.mode = GameMode::Spectator;
        assert!(bench.request(1, TABLE, true).is_empty());
        bench.player.mode = GameMode::Creative;
        bench.player.pos.0 += 20.0;
        assert!(bench.request(1, TABLE, true).is_empty());

        let mut bench = Bench::table(&planks);
        bench.player.book = Default::default();
        assert!(bench.request(1, TABLE, true).is_empty());
        let mut bench = Bench::new(Some("chest"), &planks);
        assert!(bench.request(1, TABLE, true).is_empty());
        assert_eq!(bench.player.inventory.slots[0], planks[0]);
    }
}
