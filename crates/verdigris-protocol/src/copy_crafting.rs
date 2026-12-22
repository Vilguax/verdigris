use std::sync::LazyLock;

use crate::component_shape::book_generation;
use crate::components::{ItemComponents, component_ids};
use crate::crafting::{CraftingInput, set_once, stack_parts};
use crate::dye_crafting::{ColoredItems, color_of, colored_items};
use crate::play::{ItemStack, take_var_int};
use crate::recipes::{Ingredient, RecipeResult};
use crate::varint::write_var_int;

const MAX_LAYERS: i32 = 6;
const NO_LAYERS: [u8; 1] = [0];

fn layer_count(components: &ItemComponents) -> i32 {
    components
        .get(component_ids().banner_patterns)
        .and_then(|mut value| take_var_int(&mut value).ok())
        .unwrap_or(0)
}

pub(crate) fn duplicate_banner(
    input: &CraftingInput,
    banner: &Ingredient,
    result: &RecipeResult,
) -> Option<ItemStack> {
    let (mut source, mut target) = (None, None);
    for (stack, item) in input.filled() {
        let (_, components) = stack_parts(stack)?;
        if !banner.accepts(item) {
            return None;
        }
        match layer_count(components) {
            0 => set_once(&mut target, ())?,
            1..=MAX_LAYERS => set_once(&mut source, components.clone())?,
            _ => return None,
        }
    }
    target?;
    Some(ItemStack::with_components(
        result.item,
        result.count,
        source?,
    ))
}

pub(crate) fn decorate_shield(
    input: &CraftingInput,
    banner: &Ingredient,
    target: &Ingredient,
    result: &RecipeResult,
) -> Option<ItemStack> {
    static BANNERS: LazyLock<ColoredItems> = LazyLock::new(|| colored_items("banner"));
    let (mut pattern, mut shield) = (None, None);
    for (stack, item) in input.filled() {
        let (_, components) = stack_parts(stack)?;
        if banner.accepts(item) {
            set_once(&mut pattern, (item, components))?;
        } else if target.accepts(item) && layer_count(components) == 0 {
            set_once(&mut shield, components)?;
        } else {
            return None;
        }
    }
    let (item, layers) = pattern?;
    let ids = component_ids();
    let mut color = Vec::new();
    write_var_int(color_of(&BANNERS, item)? as i32, &mut color);
    let components = shield?
        .copying(layers, ids.banner_patterns, &NO_LAYERS)?
        .with(ids.base_color, color)
        .ok()?;
    Some(ItemStack::with_components(
        result.item,
        result.count,
        components,
    ))
}

pub(crate) fn clone_book(
    input: &CraftingInput,
    source: &Ingredient,
    material: &Ingredient,
    generations: std::ops::RangeInclusive<i32>,
    result: &RecipeResult,
) -> Option<ItemStack> {
    let (mut original, mut copies) = (None, 0);
    for (stack, item) in input.filled() {
        if source.accepts(item) {
            set_once(&mut original, stack_parts(stack)?.1)?;
        } else if material.accepts(item) {
            copies += 1;
        } else {
            return None;
        }
    }
    let components = original?;
    let ty = component_ids().written_book_content;
    let content = components.get(ty)?;
    let (generation, at) = book_generation(content)?;
    if copies == 0 || !generations.contains(&generation) {
        return None;
    }
    let mut value = content[..at.start].to_vec();
    write_var_int(generation + 1, &mut value);
    value.extend_from_slice(&content[at.end..]);
    Some(ItemStack::with_components(
        result.item,
        result.count * copies,
        components.with(ty, value).ok()?,
    ))
}

pub(crate) fn kept_source(
    input: &CraftingInput,
    is_source: impl Fn(&ItemStack) -> bool,
) -> Vec<ItemStack> {
    let kept = |stack: &ItemStack| match stack {
        ItemStack::Item {
            item, components, ..
        } if is_source(stack) => ItemStack::with_components(*item, 1, components.clone()),
        _ => ItemStack::Empty,
    };
    input.cells().iter().map(kept).collect()
}

pub(crate) fn has_layers(stack: &ItemStack) -> bool {
    stack_parts(stack).is_some_and(|(_, components)| layer_count(components) > 0)
}
