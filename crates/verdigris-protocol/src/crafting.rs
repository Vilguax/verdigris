use std::sync::OnceLock;

use crate::components::ItemComponents;
use crate::copy_crafting::{
    clone_book, decorate_shield, duplicate_banner, has_layers, kept_source,
};
use crate::cross_crafting::{decorated_pot, extend_map, imbue, repair};
use crate::dye_crafting::{StarParts, dye_item, fade_star, firework_rocket, firework_star};
use crate::play::ItemStack;
use crate::recipes::{
    Ingredient, Recipe, RecipeKind, RecipeResult, ShapedRecipe, TransmuteRecipe, recipe_book,
};

const MAX_CELLS: usize = 9;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CraftingInput {
    pub left: usize,
    pub top: usize,
    pub width: usize,
    pub height: usize,
    cells: Vec<ItemStack>,
}

fn item_of(stack: &ItemStack) -> Option<i32> {
    match stack {
        ItemStack::Item { item, .. } => Some(*item),
        ItemStack::Empty => None,
    }
}

pub(crate) fn stack_parts(stack: &ItemStack) -> Option<(i32, &ItemComponents)> {
    match stack {
        ItemStack::Item {
            item, components, ..
        } => Some((*item, components)),
        ItemStack::Empty => None,
    }
}

pub(crate) fn set_once<T>(slot: &mut Option<T>, value: T) -> Option<()> {
    slot.replace(value).is_none().then_some(())
}

impl CraftingInput {
    pub fn new(side: usize, grid: &[ItemStack]) -> Option<Self> {
        let filled = || {
            grid.iter()
                .enumerate()
                .filter(|(_, stack)| **stack != ItemStack::Empty)
                .map(|(index, _)| (index % side, index / side))
        };
        let left = filled().map(|(x, _)| x).min()?;
        let right = filled().map(|(x, _)| x).max()?;
        let top = filled().map(|(_, y)| y).min()?;
        let bottom = filled().map(|(_, y)| y).max()?;
        let cells = (top..=bottom)
            .flat_map(|y| (left..=right).map(move |x| y * side + x))
            .map(|index| grid[index].clone())
            .collect();
        Some(Self {
            left,
            top,
            width: right - left + 1,
            height: bottom - top + 1,
            cells,
        })
    }

    pub fn cells(&self) -> &[ItemStack] {
        &self.cells
    }

    pub(crate) fn filled(&self) -> impl Iterator<Item = (&ItemStack, i32)> {
        self.cells
            .iter()
            .filter_map(|stack| item_of(stack).map(|item| (stack, item)))
    }
}

pub struct Crafted {
    pub recipe: &'static Recipe,
    pub result: ItemStack,
}

fn checked(result: ItemStack) -> ItemStack {
    match &result {
        ItemStack::Item {
            count,
            item,
            components,
        } if components.fits(*item, *count) => result,
        _ => ItemStack::Empty,
    }
}

fn stack_of(result: &RecipeResult) -> ItemStack {
    ItemStack::with_components(result.item, result.count, result.components.clone())
}

fn shaped_matches(shaped: &ShapedRecipe, input: &CraftingInput) -> bool {
    if (input.width, input.height) != (shaped.width, shaped.height) {
        return false;
    }
    let compare = |mirrored: bool| {
        input.cells.iter().enumerate().all(|(index, stack)| {
            let (x, y) = (index % input.width, index / input.width);
            let x = if mirrored { input.width - 1 - x } else { x };
            match (shaped.ingredient(x, y), item_of(stack)) {
                (Some(ingredient), Some(item)) => ingredient.accepts(item),
                (None, None) => true,
                _ => false,
            }
        })
    };
    (!shaped.symmetric && compare(true)) || compare(false)
}

fn assign(
    ingredient: usize,
    ingredients: &[Ingredient],
    items: &[i32],
    seen: &mut [bool],
    owners: &mut [Option<usize>],
) -> bool {
    for (cell, &item) in items.iter().enumerate() {
        if seen[cell] || !ingredients[ingredient].accepts(item) {
            continue;
        }
        seen[cell] = true;
        let free = match owners[cell] {
            None => true,
            Some(other) => assign(other, ingredients, items, seen, owners),
        };
        if free {
            owners[cell] = Some(ingredient);
            return true;
        }
    }
    false
}

fn shapeless_matches(ingredients: &[Ingredient], input: &CraftingInput) -> bool {
    let items: Vec<i32> = input.filled().map(|(_, item)| item).collect();
    let mut owners = vec![None; items.len()];
    items.len() == ingredients.len()
        && (0..ingredients.len()).all(|ingredient| {
            let mut seen = vec![false; items.len()];
            assign(ingredient, ingredients, &items, &mut seen, &mut owners)
        })
}

fn transmute(recipe: &TransmuteRecipe, input: &CraftingInput) -> Option<ItemStack> {
    let mut source = None;
    let mut materials = 0;
    for (stack, item) in input.filled() {
        if recipe.input.accepts(item) {
            if source.replace(stack).is_some() {
                return None;
            }
        } else if recipe.material.accepts(item) {
            materials += 1;
        } else {
            return None;
        }
    }
    let ItemStack::Item {
        item, components, ..
    } = source?
    else {
        return None;
    };
    if !(recipe.min..=recipe.max).contains(&materials) {
        return None;
    }
    let added = if recipe.add_material_count {
        materials
    } else {
        0
    };
    let count = recipe.count + added;
    let result = recipe.result_item.unwrap_or(*item);
    if count == 1 && (result == *item || !components.fits(result, count)) {
        return None;
    }
    Some(ItemStack::with_components(
        result,
        count,
        components.clone(),
    ))
}

impl RecipeKind {
    fn takes(&self, filled: usize) -> bool {
        match self {
            Self::Shaped(shaped) => shaped.ingredient_count() == filled,
            Self::Shapeless { ingredients, .. } => ingredients.len() == filled,
            Self::Transmute(transmute) => {
                (transmute.min..=transmute.max).contains(&(filled as i32 - 1))
            }
            Self::Dye { .. }
            | Self::FireworkStar { .. }
            | Self::FireworkStarFade { .. }
            | Self::FireworkRocket { .. }
            | Self::BookCloning { .. } => filled >= 2,
            Self::Imbue { .. } | Self::MapExtending { .. } => filled == MAX_CELLS,
            Self::DecoratedPot { .. } => filled == 4,
            Self::RepairItem | Self::BannerDuplicate { .. } | Self::ShieldDecoration { .. } => {
                filled == 2
            }
            _ => false,
        }
    }

    fn assemble(&self, input: &CraftingInput) -> Option<ItemStack> {
        match self {
            Self::RepairItem => repair(input),
            _ => self.build(input).map(checked),
        }
    }

    fn build(&self, input: &CraftingInput) -> Option<ItemStack> {
        match self {
            Self::Shaped(shaped) => shaped_matches(shaped, input).then(|| stack_of(&shaped.result)),
            Self::Shapeless {
                ingredients,
                result,
            } => shapeless_matches(ingredients, input).then(|| stack_of(result)),
            Self::Transmute(recipe) => transmute(recipe, input),
            Self::Dye {
                target,
                dye,
                result,
            } => dye_item(input, target, dye, result),
            Self::FireworkStar {
                shapes,
                trail,
                twinkle,
                fuel,
                dye,
                result,
            } => {
                let parts = StarParts {
                    shapes,
                    trail,
                    twinkle,
                    fuel,
                    dye,
                };
                firework_star(input, &parts, result)
            }
            Self::FireworkStarFade {
                target,
                dye,
                result,
            } => fade_star(input, target, dye, result),
            Self::FireworkRocket {
                shell,
                fuel,
                star,
                result,
            } => firework_rocket(input, shell, fuel, star, result),
            Self::Imbue {
                source,
                material,
                result,
            } => imbue(input, source, material, result),
            Self::DecoratedPot {
                back,
                left,
                right,
                front,
                result,
            } => decorated_pot(input, [back, left, right, front], result),
            Self::MapExtending { map, material } => extend_map(input, map, material, |_| None),
            Self::BannerDuplicate { banner, result } => duplicate_banner(input, banner, result),
            Self::ShieldDecoration {
                banner,
                target,
                result,
            } => decorate_shield(input, banner, target, result),
            Self::BookCloning {
                source,
                material,
                min_generation,
                max_generation,
                result,
            } => clone_book(
                input,
                source,
                material,
                *min_generation..=*max_generation,
                result,
            ),
            _ => None,
        }
    }

    fn remainders(&self, input: &CraftingInput) -> Vec<ItemStack> {
        match self {
            Self::BannerDuplicate { .. } => return kept_source(input, has_layers),
            Self::BookCloning { source, .. } => {
                return kept_source(input, |stack| {
                    item_of(stack).is_some_and(|item| source.accepts(item))
                });
            }
            _ => {}
        }
        let remainder = |stack| {
            item_of(stack)
                .and_then(|item| recipe_book().craft_remainder(item))
                .map_or(ItemStack::Empty, |item| ItemStack::new(item, 1))
        };
        input.cells.iter().map(remainder).collect()
    }
}

fn candidates(filled: usize) -> &'static [&'static Recipe] {
    static BY_COUNT: OnceLock<[Vec<&'static Recipe>; MAX_CELLS + 1]> = OnceLock::new();
    let by_count = BY_COUNT.get_or_init(|| {
        std::array::from_fn(|filled| {
            let recipes = recipe_book().recipes().iter();
            recipes.filter(|r| r.kind.takes(filled)).collect()
        })
    });
    by_count.get(filled).map_or(&[], Vec::as_slice)
}

pub fn craft(input: &CraftingInput, hint: Option<&'static Recipe>) -> Option<Crafted> {
    let known = candidates(input.filled().count()).iter().copied();
    hint.into_iter().chain(known).find_map(|recipe| {
        let result = recipe.kind.assemble(input)?;
        Some(Crafted { recipe, result })
    })
}

pub fn craft_remainders(input: &CraftingInput) -> Vec<ItemStack> {
    craft(input, None).map_or_else(
        || input.cells.clone(),
        |crafted| crafted.recipe.kind.remainders(input),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::item_id_of_name;
    use crate::components::component_ids;
    use crate::network::network_data;
    use crate::play::take_var_int;

    fn id(name: &str) -> i32 {
        item_id_of_name(&format!("minecraft:{name}")).unwrap()
    }

    const SPECIAL_CORPUS: &str = include_str!("../tests/data/special-crafting-26.3.txt");

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn stacks(text: &str) -> Vec<ItemStack> {
        let bytes = unhex(text);
        let mut cursor = bytes.as_slice();
        let mut out = Vec::new();
        while !cursor.is_empty() {
            let count = take_var_int(&mut cursor).unwrap();
            out.push(if count == 0 {
                ItemStack::Empty
            } else {
                let item = take_var_int(&mut cursor).unwrap();
                let components = ItemComponents::read(&mut cursor).unwrap();
                ItemStack::with_components(item, count, components)
            });
        }
        out
    }

    fn with_sorted_enchantments(stack: ItemStack) -> ItemStack {
        let ty = component_ids().enchantments;
        let ItemStack::Item {
            count,
            item,
            components,
        } = stack
        else {
            return stack;
        };
        let Some(value) = components.get(ty) else {
            return ItemStack::with_components(item, count, components);
        };
        let mut levels: Vec<&[u8]> = value[1..].chunks(2).collect();
        levels.sort_unstable();
        let sorted = [&value[..1], &levels.concat()].concat();
        ItemStack::with_components(item, count, components.with(ty, sorted).unwrap())
    }

    fn special_disagreements(corpus: &str) -> Vec<String> {
        let mut out = Vec::new();
        for line in corpus.lines() {
            let mut fields = line.split(' ');
            let cells = stacks(fields.next().unwrap());
            let expected = fields.next().filter(|id| *id != "-").map(|id| {
                let mut result = stacks(fields.next().unwrap());
                let result = with_sorted_enchantments(result.remove(0));
                (id.to_owned(), result, stacks(fields.next().unwrap()))
            });
            let found = CraftingInput::new(3, &cells).and_then(|input| {
                let crafted = craft(&input, None)?;
                Some((
                    crafted.recipe.id.clone(),
                    with_sorted_enchantments(crafted.result),
                    crafted.recipe.kind.remainders(&input),
                ))
            });
            if found != expected {
                out.push(format!("{line}\n  {found:?}\n  {expected:?}"));
            }
        }
        out
    }

    #[test]
    fn special_recipes_agree_with_the_vanilla_corpus() {
        let out = special_disagreements(SPECIAL_CORPUS);
        assert!(
            out.is_empty(),
            "{} ecarts\n{}",
            out.len(),
            out[..out.len().min(8)].join("\n")
        );
        for recipe in recipe_book().recipes() {
            if recipe.kind.is_special_crafting() && recipe.id != "minecraft:map_extending" {
                assert!(SPECIAL_CORPUS.contains(&recipe.id), "{} absente", recipe.id);
            }
        }
    }

    fn grid(side: usize, names: &[&str]) -> Vec<ItemStack> {
        assert!(names.len() <= side * side);
        let mut out = vec![ItemStack::Empty; side * side];
        for (cell, name) in out.iter_mut().zip(names) {
            if !name.is_empty() {
                *cell = ItemStack::new(id(name), 1);
            }
        }
        out
    }

    fn craft_grid(side: usize, cells: &[ItemStack]) -> Option<Crafted> {
        craft(&CraftingInput::new(side, cells)?, None)
    }

    fn result(side: usize, names: &[&str]) -> Option<(i32, i32)> {
        match craft_grid(side, &grid(side, names))?.result {
            ItemStack::Item {
                item,
                count,
                components,
            } => {
                assert!(components.is_empty());
                Some((item, count))
            }
            ItemStack::Empty => None,
        }
    }

    fn named(item: i32) -> ItemStack {
        let name = ItemComponents::EMPTY.with(6, vec![8, 0, 1, b'a']);
        ItemStack::with_components(item, 1, name.unwrap())
    }

    fn canonical(kind: &RecipeKind, shift: usize) -> Option<Vec<ItemStack>> {
        let mut cells = vec![ItemStack::Empty; 9];
        let first = |ingredient: &Ingredient| ItemStack::new(ingredient.items()[0], 1);
        let line = match kind {
            RecipeKind::Shaped(shaped) => {
                let dx = shift.min(3 - shaped.width);
                let dy = shift.min(3 - shaped.height);
                if shift > 0 && dx + dy == 0 {
                    return None;
                }
                for y in 0..shaped.height {
                    for x in 0..shaped.width {
                        if let Some(ingredient) = shaped.ingredient(x, y) {
                            cells[(y + dy) * 3 + x + dx] = first(ingredient);
                        }
                    }
                }
                return Some(cells);
            }
            RecipeKind::Shapeless { ingredients, .. } => ingredients.iter().map(first).collect(),
            RecipeKind::Transmute(recipe) => {
                let mut inputs = recipe.input.items().iter();
                let input = inputs.find(|&&item| Some(item) != recipe.result_item);
                let mut line = vec![ItemStack::new(*input.unwrap(), 1)];
                line.resize(1 + recipe.min as usize, first(&recipe.material));
                line
            }
            _ => return None,
        };
        if line.len() + shift > 9 {
            return None;
        }
        for (cell, stack) in cells[shift..].iter_mut().zip(line) {
            *cell = stack;
        }
        Some(cells)
    }

    #[test]
    fn every_recipe_is_found_from_its_canonical_grid() {
        let mut found = [0, 0];
        for recipe in recipe_book().recipes() {
            for (shift, found) in found.iter_mut().enumerate() {
                let Some(cells) = canonical(&recipe.kind, shift) else {
                    continue;
                };
                let crafted = craft_grid(3, &cells).unwrap();
                let found_id = match recipe.id.as_str() {
                    "minecraft:decorated_pot_simple" => "minecraft:decorated_pot",
                    "minecraft:firework_rocket_simple" => "minecraft:firework_rocket",
                    id => id,
                };
                assert_eq!(crafted.recipe.id, found_id, "décalage {shift}");
                *found += 1;
            }
        }
        assert_eq!(found, [1235, 865], "les autres remplissent la grille");
    }

    #[test]
    fn shapes_accept_the_horizontal_mirror_only() {
        let axe = Some((1028, 1));
        assert_eq!(id("wooden_axe"), 1028);
        let (p, s) = ("oak_planks", "stick");
        assert_eq!(result(3, &[p, p, "", p, s, "", "", s, ""]), axe);
        assert_eq!(result(3, &[p, p, "", s, p, "", s, "", ""]), axe);
        assert_eq!(result(3, &["", s, "", p, s, "", p, p, ""]), None);
        assert_eq!(result(3, &[p, p, "", p, "", s]), None);
    }

    #[test]
    fn planks_make_what_their_layout_says() {
        let p = "oak_planks";
        assert_eq!(result(2, &[p, p, p, p]), Some((405, 1)));
        assert_eq!(result(2, &[p, p]), Some((875, 1)));
        assert_eq!(result(2, &["", "", p, p]), Some((875, 1)));
        assert_eq!(result(2, &[p, "", p]), Some((1060, 4)));
        assert_eq!(result(2, &["", "", "", p]), Some((858, 1)));
        assert_eq!(result(2, &[p, p, p]), None);
        assert_eq!(result(2, &[p, "", "", p]), None);
        assert_eq!(result(2, &[]), None);
        assert!(CraftingInput::new(3, &grid(3, &[])).is_none());
    }

    #[test]
    fn tags_and_lists_accept_each_of_their_items() {
        for fuel in ["coal", "charcoal"] {
            assert_eq!(result(2, &[fuel, "", "stick"]), Some((395, 4)));
        }
        let tags = &network_data().tags;
        let items = tags.iter().find(|t| t.registry == "minecraft:item");
        let planks = items.unwrap().tags.iter();
        let planks = planks.clone().find(|t| t.name == "minecraft:planks");
        let planks = &planks.unwrap().ids;
        assert_eq!(planks.len(), 13);
        for &item in planks {
            let mut cells = grid(2, &[]);
            cells[1] = ItemStack::new(item, 1);
            cells[3] = ItemStack::new(planks[0], 1);
            let crafted = craft_grid(2, &cells).unwrap();
            assert_eq!(crafted.result, ItemStack::new(id("stick"), 4));
        }
    }

    #[test]
    fn counts_and_components_never_matter_to_the_match() {
        let mut cells = grid(2, &["", "", "oak_log"]);
        cells[2] = ItemStack::new(id("oak_log"), 64);
        let crafted = craft_grid(2, &cells).unwrap();
        assert_eq!(crafted.result, ItemStack::new(id("oak_planks"), 4));
        cells[2] = named(id("oak_log"));
        let crafted = craft_grid(2, &cells).unwrap();
        assert_eq!(crafted.result, ItemStack::new(id("oak_planks"), 4));
    }

    #[test]
    fn suspicious_stew_carries_its_effects_in_any_order() {
        let parts = ["bowl", "red_mushroom", "brown_mushroom", "poppy"];
        for turn in 0..4 {
            let mut order = parts;
            order.rotate_left(turn);
            let crafted = craft_grid(2, &grid(2, &order)).unwrap();
            assert_eq!(crafted.recipe.id, "minecraft:suspicious_stew_from_poppy");
            let ItemStack::Item {
                item,
                count,
                components,
            } = crafted.result
            else {
                panic!()
            };
            assert_eq!((item, count), (1492, 1));
            let effects = components.get(55).unwrap();
            assert_eq!((effects[0], effects[2]), (1, 100));
        }
    }

    #[test]
    fn shapeless_finds_the_only_assignment() {
        let book = recipe_book();
        let either = Ingredient::clone(match &book.recipe("minecraft:stick").unwrap().kind {
            RecipeKind::Shaped(shaped) => shaped.ingredient(0, 0).unwrap(),
            _ => panic!(),
        });
        let RecipeKind::Shapeless { ingredients, .. } =
            &book.recipe("minecraft:oak_button").unwrap().kind
        else {
            panic!()
        };
        let ingredients = [either, ingredients[0].clone()];
        let input = |names: &[&str]| CraftingInput::new(2, &grid(2, names)).unwrap();
        assert!(shapeless_matches(
            &ingredients,
            &input(&["oak_planks", "birch_planks"])
        ));
        assert!(shapeless_matches(
            &ingredients,
            &input(&["birch_planks", "oak_planks"])
        ));
        assert!(!shapeless_matches(
            &ingredients,
            &input(&["birch_planks", "birch_planks"])
        ));
    }

    #[test]
    fn transmute_keeps_the_components_of_its_input() {
        let black = id("black_shulker_box");
        assert_eq!(
            (id("shulker_box"), id("black_dye"), black),
            (656, 1214, 672)
        );
        assert_eq!(result(2, &["shulker_box", "black_dye"]), Some((672, 1)));
        assert_eq!(result(2, &["black_shulker_box", "black_dye"]), None);
        assert_eq!(result(2, &["shulker_box", "black_dye", "black_dye"]), None);
        assert_eq!(result(2, &["shulker_box", "shulker_box"]), None);
        let cells = [ItemStack::new(id("black_dye"), 3), named(656)];
        let crafted = craft_grid(2, &cells).unwrap();
        assert_eq!(crafted.result, named(672));
    }

    #[test]
    fn map_cloning_counts_its_blank_maps() {
        for blanks in 1..=8 {
            let mut names = vec!["map"; blanks + 1];
            names[blanks / 2] = "filled_map";
            let expected = (id("filled_map"), blanks as i32 + 1);
            assert_eq!(result(3, &names), Some(expected));
        }
    }

    #[test]
    fn remainders_stay_in_their_cells() {
        let (m, s, w) = ("milk_bucket", "sugar", "wheat");
        let cells = grid(3, &[m, m, m, s, "egg", s, w, w, w]);
        assert_eq!(result(3, &[m, m, m, s, "egg", s, w, w, w]), Some((1218, 1)));
        let left = craft_remainders(&CraftingInput::new(3, &cells).unwrap());
        assert_eq!(left, grid(3, &["bucket", "bucket", "bucket"]));

        let nothing = grid(2, &["stone", "", "", "stick"]);
        let input = CraftingInput::new(2, &nothing).unwrap();
        assert!(craft(&input, None).is_none());
        assert_eq!(craft_remainders(&input), nothing);
    }

    #[test]
    fn input_is_the_smallest_filled_box() {
        let cells = grid(3, &["", "", "", "", "stone", "", "", "", "stick"]);
        let input = CraftingInput::new(3, &cells).unwrap();
        assert_eq!((input.left, input.top), (1, 1));
        assert_eq!((input.width, input.height), (2, 2));
        assert_eq!(input.cells(), grid(2, &["stone", "", "", "stick"]));
    }

    #[test]
    fn a_hint_is_tried_first_and_must_still_match() {
        let book = recipe_book();
        let hint = |name: &str| book.recipe(&format!("minecraft:{name}"));
        let input = CraftingInput::new(2, &grid(2, &["oak_planks"])).unwrap();
        for name in ["oak_button", "torch", "charcoal"] {
            assert!(hint(name).is_some());
            let crafted = craft(&input, hint(name)).unwrap();
            assert_eq!(crafted.recipe.id, "minecraft:oak_button");
        }
    }
}
