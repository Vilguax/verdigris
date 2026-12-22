use std::sync::LazyLock;

use crate::blocks::item_id_of_name;
use crate::components::{ItemComponents, component_ids};
use crate::crafting::{CraftingInput, stack_parts};
use crate::network::network_data;
use crate::play::{ItemStack, take_var_int};
use crate::recipes::{Ingredient, RecipeResult};
use crate::varint::write_var_int;

const FULL_SIDE: usize = 3;
const CENTER: usize = 4;
const DEFAULT_POTION: [u8; 4] = [0; 4];
const MAX_MAP_SCALE: i32 = 4;
const SCALE_MAP: i32 = 1;
const REPAIR_BONUS: i32 = 5;
const NO_ENCHANTMENTS: [u8; 1] = [0];

fn is_full_side(input: &CraftingInput) -> bool {
    (input.width, input.height) == (FULL_SIDE, FULL_SIDE)
}

fn surrounded<'a>(
    input: &'a CraftingInput,
    center: &Ingredient,
    around: &Ingredient,
) -> Option<&'a ItemStack> {
    let matches = is_full_side(input)
        && input.cells().iter().enumerate().all(|(index, stack)| {
            let expected = if index == CENTER { center } else { around };
            stack_parts(stack).is_some_and(|(item, _)| expected.accepts(item))
        });
    matches.then(|| &input.cells()[CENTER])
}

pub(crate) fn imbue(
    input: &CraftingInput,
    source: &Ingredient,
    material: &Ingredient,
    result: &RecipeResult,
) -> Option<ItemStack> {
    let (_, potion) = stack_parts(surrounded(input, source, material)?)?;
    let ty = component_ids().potion_contents;
    let components = result.components.copying(potion, ty, &DEFAULT_POTION)?;
    Some(ItemStack::with_components(
        result.item,
        result.count,
        components,
    ))
}

fn write_face(item: i32, components: &ItemComponents, out: &mut Vec<u8>) {
    out.push(1);
    write_var_int(item, out);
    write_var_int(1, out);
    components.write(out);
}

pub(crate) fn decorated_pot(
    input: &CraftingInput,
    faces: [&Ingredient; 4],
    result: &RecipeResult,
) -> Option<ItemStack> {
    static PLAIN: LazyLock<Vec<u8>> = LazyLock::new(|| {
        let brick = item_id_of_name("minecraft:brick").expect("brique absente");
        let mut value = Vec::new();
        for _ in 0..4 {
            write_face(brick, &ItemComponents::EMPTY, &mut value);
        }
        value
    });
    if !is_full_side(input) || input.filled().count() != faces.len() {
        return None;
    }
    let mut value = Vec::new();
    for (face, cell) in faces.into_iter().zip([1, 3, 5, 7]) {
        let (item, components) = stack_parts(&input.cells()[cell])?;
        if !face.accepts(item) {
            return None;
        }
        write_face(item, components, &mut value);
    }
    let ty = component_ids().pot_decorations;
    let components = result.components.with_unless_default(ty, value, &PLAIN)?;
    Some(ItemStack::with_components(
        result.item,
        result.count,
        components,
    ))
}

pub(crate) fn extend_map(
    input: &CraftingInput,
    map: &Ingredient,
    material: &Ingredient,
    scale_of: impl Fn(i32) -> Option<i32>,
) -> Option<ItemStack> {
    let (item, components) = stack_parts(surrounded(input, map, material)?)?;
    let ids = component_ids();
    let id = take_var_int(&mut components.get(ids.map_id)?).ok()?;
    if scale_of(id)? >= MAX_MAP_SCALE {
        return None;
    }
    let mut value = Vec::new();
    write_var_int(SCALE_MAP, &mut value);
    let components = components.with(ids.map_post_processing, value).ok()?;
    Some(ItemStack::with_components(item, 1, components))
}

fn curses(components: &ItemComponents) -> Vec<(i32, i32)> {
    static CURSES: LazyLock<Vec<i32>> = LazyLock::new(|| {
        let mut registries = network_data().tags.iter();
        let enchantments = registries.find(|tags| tags.registry == "minecraft:enchantment");
        let mut tags = enchantments.iter().flat_map(|tags| &tags.tags);
        let curse = tags.find(|tag| tag.name == "minecraft:curse");
        curse.expect("tag curse absent").ids.clone()
    });
    let read = |mut value: &[u8]| {
        let count = take_var_int(&mut value).ok()?;
        (0..count)
            .map(|_| {
                let enchantment = take_var_int(&mut value).ok()?;
                Some((enchantment, take_var_int(&mut value).ok()?))
            })
            .collect::<Option<Vec<_>>>()
    };
    let mut found = components
        .get(component_ids().enchantments)
        .and_then(read)
        .unwrap_or_default();
    found.retain(|(enchantment, _)| CURSES.contains(enchantment));
    found
}

pub(crate) fn repair(input: &CraftingInput) -> Option<ItemStack> {
    let ids = component_ids();
    let mut worn = input.cells().iter().filter_map(|stack| {
        let (item, components) = stack_parts(stack)?;
        Some((stack, item, components))
    });
    let (first, second) = (worn.next()?, worn.next()?);
    if worn.next().is_some() || first.1 != second.1 {
        return None;
    }
    let item = first.1;
    let (mut durability, mut remaining, mut kept) = (0, 0i32, Vec::new());
    for (stack, _, components) in [first, second] {
        let single = matches!(stack, ItemStack::Item { count: 1, .. });
        if !single || !components.tracks_damage(item) {
            return None;
        }
        let max = components.max_damage(item);
        durability = durability.max(max);
        remaining = remaining.wrapping_add(max - components.damage().clamp(0, max));
        kept.extend(curses(components));
    }
    let bonus = durability.wrapping_mul(REPAIR_BONUS) / 100;
    let damage = durability
        .wrapping_sub(remaining.wrapping_add(bonus))
        .clamp(0, durability);
    kept.sort_unstable_by_key(|&(enchantment, level)| (enchantment, -level));
    kept.dedup_by_key(|(enchantment, _)| *enchantment);
    let mut enchantments = Vec::new();
    write_var_int(kept.len() as i32, &mut enchantments);
    for (enchantment, level) in kept {
        write_var_int(enchantment, &mut enchantments);
        write_var_int(level, &mut enchantments);
    }
    let components = ItemComponents::EMPTY
        .with_durability(item, durability, damage)?
        .with_unless_default(ids.enchantments, enchantments, &NO_ENCHANTMENTS)?;
    Some(ItemStack::with_components(item, 1, components))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crafting::craft;
    use crate::recipes::{RecipeKind, recipe_book};

    #[test]
    fn a_map_only_grows_when_its_data_allows_it() {
        let recipe = recipe_book().recipe("minecraft:map_extending").unwrap();
        let RecipeKind::MapExtending { map, material } = &recipe.kind else {
            panic!("{} n'agrandit pas de carte", recipe.id);
        };
        let ids = component_ids();
        let mut cells = vec![ItemStack::new(material.items()[0], 1); 9];
        let known = ItemComponents::EMPTY.with(ids.map_id, vec![7]).unwrap();
        cells[CENTER] = ItemStack::with_components(map.items()[0], 1, known.clone());
        let input = CraftingInput::new(3, &cells).unwrap();
        let extended =
            |scale: Option<i32>| extend_map(&input, map, material, |id| scale.filter(|_| id == 7));
        let grown = known.with(ids.map_post_processing, vec![1]).unwrap();
        let grown = ItemStack::with_components(map.items()[0], 1, grown);
        assert_eq!(extended(Some(0)), Some(grown.clone()));
        assert_eq!(extended(Some(3)), Some(grown));
        assert_eq!(extended(Some(4)), None);
        assert_eq!(extended(None), None);
        assert!(craft(&input, None).is_none());
    }
}
