use std::sync::LazyLock;

use crate::blocks::item_id_of_name;
use crate::components::{ItemComponents, component_ids};
use crate::error::ProtocolError;
use crate::play::{ensure_consumed, take_bool, take_var_int};
use crate::primitives::{write_f32, write_string};
use crate::recipes::{
    CookingRecipe, Ingredient, Recipe, RecipeKind, RecipeResult, ShapedRecipe, TransmuteRecipe,
    recipe_book,
};
use crate::varint::write_var_int;

pub const NOTIFICATION_FLAG: u8 = 1;
pub const HIGHLIGHT_FLAG: u8 = 2;
pub const BOOK_TYPES: usize = 4;

const EMPTY: i32 = 0;
const ANY_FUEL: i32 = 1;
const WITH_ANY_POTION: i32 = 2;
const ONLY_WITH_COMPONENT: i32 = 3;
const ITEM: i32 = 4;
const ITEM_STACK: i32 = 5;
const TAG: i32 = 6;
const DYED: i32 = 7;
const SMITHING_TRIM: i32 = 8;
const COMPOSITE: i32 = 10;

const SHAPELESS: i32 = 0;
const SHAPED: i32 = 1;
const FURNACE: i32 = 2;
const STONECUTTER: i32 = 3;
const SMITHING: i32 = 4;

const IMBUE_SIDE: usize = 3;
const IMBUE_CENTER: usize = 4;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BookSettings {
    pub open: bool,
    pub filtering: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaceRecipe {
    pub window_id: i32,
    pub display: i32,
    pub use_max: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangeBookSettings {
    pub book: usize,
    pub settings: BookSettings,
}

struct Stations {
    crafting: i32,
    furnace: i32,
    blast_furnace: i32,
    smoker: i32,
    campfire: i32,
    stonecutter: i32,
    smithing: i32,
}

static STATIONS: LazyLock<Stations> = LazyLock::new(|| {
    let id = |name: &str| {
        item_id_of_name(name).unwrap_or_else(|| panic!("poste de travail {name} absent"))
    };
    Stations {
        crafting: id("minecraft:crafting_table"),
        furnace: id("minecraft:furnace"),
        blast_furnace: id("minecraft:blast_furnace"),
        smoker: id("minecraft:smoker"),
        campfire: id("minecraft:campfire"),
        stonecutter: id("minecraft:stonecutter"),
        smithing: id("minecraft:smithing_table"),
    }
});

fn write_ingredient(ingredient: &Ingredient, out: &mut Vec<u8>) {
    match ingredient.tag() {
        Some(name) => {
            write_var_int(0, out);
            write_string(name, out);
        }
        None => {
            write_var_int(ingredient.items().len() as i32 + 1, out);
            for &item in ingredient.items() {
                write_var_int(item, out);
            }
        }
    }
}

fn write_choice(ingredient: &Ingredient, out: &mut Vec<u8>) {
    write_var_int(TAG, out);
    write_ingredient(ingredient, out);
}

fn write_stack(item: i32, count: i32, components: &ItemComponents, out: &mut Vec<u8>) {
    write_var_int(ITEM_STACK, out);
    write_var_int(item, out);
    write_var_int(count, out);
    components.write(out);
}

fn write_result(result: &RecipeResult, out: &mut Vec<u8>) {
    write_stack(result.item, result.count, &result.components, out);
}

fn write_station(item: i32, out: &mut Vec<u8>) {
    write_var_int(ITEM, out);
    write_var_int(item, out);
}

fn write_dye(dye: &Ingredient, out: &mut Vec<u8>) {
    write_var_int(ONLY_WITH_COMPONENT, out);
    write_choice(dye, out);
    write_var_int(component_ids().dye, out);
}

fn write_shaped(shaped: &ShapedRecipe, out: &mut Vec<u8>) {
    write_var_int(SHAPED, out);
    write_var_int(shaped.width as i32, out);
    write_var_int(shaped.height as i32, out);
    write_var_int((shaped.width * shaped.height) as i32, out);
    for y in 0..shaped.height {
        for x in 0..shaped.width {
            match shaped.ingredient(x, y) {
                Some(ingredient) => write_choice(ingredient, out),
                None => write_var_int(EMPTY, out),
            }
        }
    }
    write_result(&shaped.result, out);
    write_station(STATIONS.crafting, out);
}

fn write_transmute(recipe: &TransmuteRecipe, variant: usize, out: &mut Vec<u8>) {
    let materials = recipe.min + variant as i32;
    write_var_int(SHAPELESS, out);
    write_var_int(materials + 1, out);
    write_choice(&recipe.input, out);
    for _ in 0..materials {
        write_choice(&recipe.material, out);
    }
    let added = if recipe.add_material_count {
        materials
    } else {
        0
    };
    let results = match &recipe.result_item {
        Some(item) => std::slice::from_ref(item),
        None => {
            write_var_int(COMPOSITE, out);
            write_var_int(recipe.input.items().len() as i32, out);
            recipe.input.items()
        }
    };
    for &item in results {
        write_stack(item, recipe.count + added, &ItemComponents::EMPTY, out);
    }
    write_station(STATIONS.crafting, out);
}

fn write_imbue(
    source: &Ingredient,
    material: &Ingredient,
    result: &RecipeResult,
    out: &mut Vec<u8>,
) {
    let cells = IMBUE_SIDE * IMBUE_SIDE;
    write_var_int(SHAPED, out);
    write_var_int(IMBUE_SIDE as i32, out);
    write_var_int(IMBUE_SIDE as i32, out);
    write_var_int(cells as i32, out);
    for cell in 0..cells {
        if cell == IMBUE_CENTER {
            write_var_int(WITH_ANY_POTION, out);
            write_choice(source, out);
        } else {
            write_choice(material, out);
        }
    }
    write_var_int(WITH_ANY_POTION, out);
    write_result(result, out);
    write_station(STATIONS.crafting, out);
}

fn write_cooking(cooking: &CookingRecipe, station: i32, out: &mut Vec<u8>) {
    write_var_int(FURNACE, out);
    write_choice(&cooking.ingredient, out);
    write_var_int(ANY_FUEL, out);
    write_result(&cooking.result, out);
    write_station(station, out);
    write_var_int(cooking.cooking_time, out);
    write_f32(cooking.experience, out);
}

fn write_display(kind: &RecipeKind, variant: usize, out: &mut Vec<u8>) {
    match kind {
        RecipeKind::Shaped(shaped) => write_shaped(shaped, out),
        RecipeKind::Shapeless {
            ingredients,
            result,
        } => {
            write_var_int(SHAPELESS, out);
            write_var_int(ingredients.len() as i32, out);
            for ingredient in ingredients {
                write_choice(ingredient, out);
            }
            write_result(result, out);
            write_station(STATIONS.crafting, out);
        }
        RecipeKind::Transmute(recipe) => write_transmute(recipe, variant, out),
        RecipeKind::Dye { target, dye, .. } => {
            write_var_int(SHAPELESS, out);
            write_var_int(2, out);
            write_choice(target, out);
            write_dye(dye, out);
            write_var_int(DYED, out);
            write_dye(dye, out);
            write_choice(target, out);
            write_station(STATIONS.crafting, out);
        }
        RecipeKind::Imbue {
            source,
            material,
            result,
        } => write_imbue(source, material, result, out),
        RecipeKind::Smelting(cooking) => write_cooking(cooking, STATIONS.furnace, out),
        RecipeKind::Blasting(cooking) => write_cooking(cooking, STATIONS.blast_furnace, out),
        RecipeKind::Smoking(cooking) => write_cooking(cooking, STATIONS.smoker, out),
        RecipeKind::CampfireCooking(cooking) => write_cooking(cooking, STATIONS.campfire, out),
        RecipeKind::Stonecutting { ingredient, result } => {
            write_var_int(STONECUTTER, out);
            write_choice(ingredient, out);
            write_result(result, out);
            write_station(STATIONS.stonecutter, out);
        }
        RecipeKind::SmithingTransform { slots, result } => {
            write_var_int(SMITHING, out);
            write_choice(&slots.template, out);
            write_choice(&slots.base, out);
            write_choice(&slots.addition, out);
            write_result(result, out);
            write_station(STATIONS.smithing, out);
        }
        RecipeKind::SmithingTrim { slots, pattern } => {
            write_var_int(SMITHING, out);
            write_choice(&slots.template, out);
            write_choice(&slots.base, out);
            write_choice(&slots.addition, out);
            write_var_int(SMITHING_TRIM, out);
            write_choice(&slots.base, out);
            write_choice(&slots.addition, out);
            write_var_int(pattern.id() + 1, out);
            write_station(STATIONS.smithing, out);
        }
        RecipeKind::DecoratedPot { .. }
        | RecipeKind::BannerDuplicate { .. }
        | RecipeKind::BookCloning { .. }
        | RecipeKind::FireworkRocket { .. }
        | RecipeKind::FireworkStar { .. }
        | RecipeKind::FireworkStarFade { .. }
        | RecipeKind::MapExtending { .. }
        | RecipeKind::RepairItem
        | RecipeKind::ShieldDecoration { .. }
        | RecipeKind::Brewing { .. } => {}
    }
}

fn write_entry(recipe: &Recipe, variant: usize, display: i32, out: &mut Vec<u8>) {
    write_var_int(display, out);
    write_display(&recipe.kind, variant, out);
    write_var_int(recipe.group.map_or(0, |group| group + 1), out);
    write_var_int(recipe.category.unwrap_or(0), out);
    let requirements = recipe.kind.requirements();
    out.push(1);
    write_var_int(requirements.len() as i32, out);
    for ingredient in requirements {
        write_ingredient(ingredient, out);
    }
}

pub fn recipe_book_add_payload<'a>(
    recipes: impl IntoIterator<Item = (&'a Recipe, u8)>,
    replace: bool,
) -> Vec<u8> {
    let (mut entries, mut count) = (Vec::new(), 0);
    for (recipe, flags) in recipes {
        for (variant, &display) in recipe.displays.iter().enumerate() {
            write_entry(recipe, variant, display, &mut entries);
            entries.push(flags);
            count += 1;
        }
    }
    let mut payload = Vec::with_capacity(entries.len() + 6);
    write_var_int(count, &mut payload);
    payload.append(&mut entries);
    payload.push(replace.into());
    payload
}

pub fn recipe_book_settings_payload(settings: &[BookSettings; BOOK_TYPES]) -> Vec<u8> {
    settings
        .iter()
        .flat_map(|book| [book.open.into(), book.filtering.into()])
        .collect()
}

pub fn place_ghost_recipe_payload(window_id: i32, recipe: &Recipe, display: i32) -> Vec<u8> {
    let variant = recipe.displays.iter().position(|&other| other == display);
    let mut payload = Vec::new();
    write_var_int(window_id, &mut payload);
    write_display(&recipe.kind, variant.unwrap_or(0), &mut payload);
    payload
}

pub fn update_recipes_payload() -> &'static [u8] {
    static PAYLOAD: LazyLock<Vec<u8>> = LazyLock::new(|| {
        let book = recipe_book();
        let mut payload = Vec::new();
        write_var_int(book.property_sets().len() as i32, &mut payload);
        for (name, items) in book.property_sets() {
            write_string(name, &mut payload);
            write_var_int(items.len() as i32, &mut payload);
            for &item in items {
                write_var_int(item, &mut payload);
            }
        }
        let cuts = || {
            let recipes = book.recipes().iter();
            recipes.filter_map(|recipe| match &recipe.kind {
                RecipeKind::Stonecutting { ingredient, result } => Some((ingredient, result)),
                _ => None,
            })
        };
        write_var_int(cuts().count() as i32, &mut payload);
        for (ingredient, result) in cuts() {
            write_ingredient(ingredient, &mut payload);
            write_result(result, &mut payload);
        }
        payload
    });
    &PAYLOAD
}

pub fn decode_place_recipe(body: &[u8]) -> Result<PlaceRecipe, ProtocolError> {
    let mut cursor = body;
    let packet = PlaceRecipe {
        window_id: take_var_int(&mut cursor)?,
        display: take_var_int(&mut cursor)?,
        use_max: take_bool(&mut cursor)?,
    };
    ensure_consumed(cursor)?;
    Ok(packet)
}

pub fn decode_change_book_settings(body: &[u8]) -> Result<ChangeBookSettings, ProtocolError> {
    let mut cursor = body;
    let book = take_var_int(&mut cursor)?;
    let packet = ChangeBookSettings {
        book: usize::try_from(book)
            .ok()
            .filter(|book| *book < BOOK_TYPES)
            .ok_or(ProtocolError::InvalidRecipeBookType(book))?,
        settings: BookSettings {
            open: take_bool(&mut cursor)?,
            filtering: take_bool(&mut cursor)?,
        },
    };
    ensure_consumed(cursor)?;
    Ok(packet)
}

pub fn decode_seen_recipe(body: &[u8]) -> Result<i32, ProtocolError> {
    let mut cursor = body;
    let display = take_var_int(&mut cursor)?;
    ensure_consumed(cursor)?;
    Ok(display)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::play::take_string;
    use std::collections::{BTreeMap, BTreeSet};

    const DISPLAYS: &[u8] = include_bytes!("../tests/data/recipe-displays-26.3.bin");
    const UPDATE_RECIPES: &[u8] = include_bytes!("../tests/data/update-recipes-26.3.bin");

    fn recipe(name: &str) -> &'static Recipe {
        recipe_book().recipe(&format!("minecraft:{name}")).unwrap()
    }

    #[test]
    fn every_display_matches_the_capture() {
        let mut rest = DISPLAYS;
        let mut shown = 0;
        for recipe in recipe_book().recipes() {
            for (variant, &display) in recipe.displays.iter().enumerate() {
                let mut entry = Vec::new();
                write_entry(recipe, variant, display, &mut entry);
                let length = entry.len().min(rest.len());
                assert_eq!(entry, rest[..length], "{} {variant}", recipe.id);
                rest = &rest[length..];
                shown += 1;
            }
        }
        assert_eq!((rest.len(), shown), (0, 1746));
    }

    type PropertySets = BTreeMap<String, BTreeSet<i32>>;

    fn split_update(payload: &[u8]) -> (PropertySets, &[u8]) {
        let mut cursor = payload;
        let sets = (0..take_var_int(&mut cursor).unwrap())
            .map(|_| {
                let name = take_string(&mut cursor, 256).unwrap();
                let count = take_var_int(&mut cursor).unwrap();
                let items = (0..count).map(|_| take_var_int(&mut cursor).unwrap());
                (name, items.collect())
            })
            .collect();
        (sets, cursor)
    }

    #[test]
    fn update_recipes_matches_the_capture() {
        let (sets, cuts) = split_update(update_recipes_payload());
        let (expected_sets, expected_cuts) = split_update(UPDATE_RECIPES);
        assert_eq!(sets.len(), 9);
        assert_eq!(sets, expected_sets);
        assert_eq!(cuts, expected_cuts);
        assert_eq!(update_recipes_payload().len(), UPDATE_RECIPES.len());
    }

    #[test]
    fn book_payloads_carry_flags_and_settings() {
        assert_eq!(recipe_book_add_payload([], true), [0, 1]);
        let maps = recipe_book_add_payload([(recipe("map_cloning"), HIGHLIGHT_FLAG)], true);
        assert_eq!(maps[0], 8);
        let stick = recipe("stick");
        let added = recipe_book_add_payload([(stick, NOTIFICATION_FLAG)], false);
        assert_eq!(added[..3], [1, 0x8D, 0x0B]);
        assert_eq!(added[added.len() - 2..], [NOTIFICATION_FLAG, 0]);
        let mut settings = [BookSettings::default(); BOOK_TYPES];
        assert_eq!(recipe_book_settings_payload(&settings), [0; 8]);
        settings[0].open = true;
        settings[3].filtering = true;
        let payload = recipe_book_settings_payload(&settings);
        assert_eq!(payload, [1, 0, 0, 0, 0, 0, 0, 1]);
    }

    #[test]
    fn a_ghost_is_the_display_alone() {
        let mut expected = vec![1, 1, 1, 2, 2];
        for _ in 0..2 {
            expected.extend([6, 0, 0x10]);
            expected.extend(b"minecraft:planks");
        }
        expected.extend([5, 0xA4, 8, 4, 0, 0, 4, 0x95, 3]);
        let stick = recipe("stick");
        assert_eq!(place_ghost_recipe_payload(1, stick, 1421), expected);
        let book = recipe_book();
        assert_eq!(
            book.index_of_display(1421),
            book.index_of("minecraft:stick")
        );
        assert_eq!(
            book.index_of_display(943),
            book.index_of("minecraft:map_cloning")
        );
        assert_eq!(book.index_of_display(1746), None);
        assert_eq!(book.index_of_display(-1), None);
    }

    #[test]
    fn client_packets_are_checked() {
        let placed = decode_place_recipe(&[1, 0xD3, 2, 1]);
        let expected = PlaceRecipe {
            window_id: 1,
            display: 339,
            use_max: true,
        };
        assert_eq!(placed, Ok(expected));
        assert_eq!(
            decode_place_recipe(&[1, 0xD3, 2]),
            Err(ProtocolError::UnexpectedEof)
        );
        assert_eq!(
            decode_place_recipe(&[0, 0, 0, 0]),
            Err(ProtocolError::TrailingBytes)
        );
        let changed = decode_change_book_settings(&[3, 1, 0]).unwrap();
        assert_eq!((changed.book, changed.settings.open), (3, true));
        for book in [4, 0x7F] {
            let refused = decode_change_book_settings(&[book, 1, 0]);
            let error = ProtocolError::InvalidRecipeBookType(book.into());
            assert_eq!(refused, Err(error));
        }
        assert_eq!(decode_seen_recipe(&[0x8D, 0x0B]), Ok(1421));
        assert_eq!(decode_seen_recipe(&[]), Err(ProtocolError::UnexpectedEof));
    }
}
