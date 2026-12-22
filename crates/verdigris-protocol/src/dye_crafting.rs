use std::collections::BTreeMap;
use std::sync::LazyLock;

use crate::blocks::item_id_of_name;
use crate::components::{ItemComponents, component_ids};
use crate::container::take_i32;
use crate::crafting::{CraftingInput, set_once, stack_parts};
use crate::play::{ItemStack, take_bool, take_var_int};
use crate::primitives::write_i32;
use crate::recipes::{FireworkShape, Ingredient, RecipeResult};
use crate::varint::write_var_int;

const DEFAULT_FIREWORKS: [u8; 2] = [1, 0];
const MAX_FUEL: i32 = 3;

struct DyeColor {
    name: &'static str,
    texture: i32,
    firework: i32,
}

const fn color(name: &'static str, texture: i32, firework: i32) -> DyeColor {
    DyeColor {
        name,
        texture,
        firework,
    }
}

static COLORS: [DyeColor; 16] = [
    color("white", 0xF9FFFE, 0xF0F0F0),
    color("orange", 0xF9801D, 0xEB8844),
    color("magenta", 0xC74EBD, 0xC354CD),
    color("light_blue", 0x3AB3DA, 0x6689D3),
    color("yellow", 0xFED83D, 0xDECF2A),
    color("lime", 0x80C71F, 0x41CD34),
    color("pink", 0xF38BAA, 0xD88198),
    color("gray", 0x474F52, 0x434343),
    color("light_gray", 0x9D9D97, 0xABABAB),
    color("cyan", 0x169C9C, 0x287697),
    color("purple", 0x8932B8, 0x7B2FBE),
    color("blue", 0x3C44AA, 0x253192),
    color("brown", 0x835432, 0x51301A),
    color("green", 0x5E7C16, 0x3B511A),
    color("red", 0xB02E26, 0xB3312C),
    color("black", 0x1D1D21, 0x1E1B1B),
];

pub(crate) type ColoredItems = [i32; COLORS.len()];

pub(crate) fn colored_items(suffix: &str) -> ColoredItems {
    std::array::from_fn(|index| {
        let name = format!("minecraft:{}_{suffix}", COLORS[index].name);
        item_id_of_name(&name).unwrap_or_else(|| panic!("objet {name} absent"))
    })
}

pub(crate) fn color_of(items: &ColoredItems, item: i32) -> Option<usize> {
    items.iter().position(|&other| other == item)
}

fn dye_color(stack: &ItemStack, dye: &Ingredient) -> Option<&'static DyeColor> {
    static DYES: LazyLock<ColoredItems> = LazyLock::new(|| colored_items("dye"));
    let (item, components) = stack_parts(stack)?;
    let ty = component_ids().dye;
    if !dye.accepts(item) || components.is_removed(ty) {
        return None;
    }
    let index = match components.get(ty) {
        Some(mut value) => usize::try_from(take_var_int(&mut value).ok()?).unwrap_or(0),
        None => color_of(&DYES, item)?,
    };
    COLORS.get(index).or(COLORS.first())
}

fn channels(rgb: i32) -> [i32; 3] {
    [rgb >> 16 & 0xFF, rgb >> 8 & 0xFF, rgb & 0xFF]
}

fn mixed(colors: impl Iterator<Item = i32>) -> i32 {
    let (mut sums, mut peaks, mut count) = ([0; 3], 0, 0);
    for rgb in colors {
        let rgb = channels(rgb);
        for (sum, channel) in sums.iter_mut().zip(rgb) {
            *sum += channel;
        }
        peaks += rgb.into_iter().max().unwrap_or(0);
        count += 1;
    }
    let means = sums.map(|sum| sum / count);
    let intensity = peaks as f32 / count as f32;
    let peak = means.into_iter().max().unwrap_or(0) as f32;
    means.into_iter().fold(0, |rgb, mean| {
        rgb << 8 | (mean as f32 * intensity / peak) as i32
    })
}

fn split_dyes<'a>(
    input: &'a CraftingInput,
    target: &Ingredient,
    dye: &Ingredient,
) -> Option<(&'a ItemComponents, Vec<&'static DyeColor>)> {
    let (mut base, mut dyes) = (None, Vec::new());
    for (stack, item) in input.filled() {
        if target.accepts(item) {
            set_once(&mut base, stack_parts(stack)?.1)?;
        } else {
            dyes.push(dye_color(stack, dye)?);
        }
    }
    (!dyes.is_empty()).then_some((base?, dyes))
}

pub(crate) fn dye_item(
    input: &CraftingInput,
    target: &Ingredient,
    dye: &Ingredient,
    result: &RecipeResult,
) -> Option<ItemStack> {
    let (components, dyes) = split_dyes(input, target, dye)?;
    let ty = component_ids().dyed_color;
    let current = match components.get(ty) {
        Some(mut value) => Some(take_i32(&mut value).ok()?),
        None => None,
    };
    let textures = dyes.iter().map(|dye| dye.texture);
    let mut value = Vec::with_capacity(4);
    write_i32(mixed(current.into_iter().chain(textures)), &mut value);
    let components = components.with(ty, value).ok()?;
    Some(ItemStack::with_components(
        result.item,
        result.count,
        components,
    ))
}

#[derive(Default)]
struct Explosion {
    shape: i32,
    colors: Vec<i32>,
    fades: Vec<i32>,
    trail: bool,
    twinkle: bool,
}

fn take_colors(cursor: &mut &[u8]) -> Option<Vec<i32>> {
    let count = take_var_int(cursor).ok()?;
    (0..count).map(|_| take_i32(cursor).ok()).collect()
}

fn write_colors(colors: &[i32], out: &mut Vec<u8>) {
    write_var_int(colors.len() as i32, out);
    for &color in colors {
        write_i32(color, out);
    }
}

fn firework_colors(dyes: &[&DyeColor]) -> Vec<i32> {
    dyes.iter().map(|dye| dye.firework).collect()
}

impl Explosion {
    fn of(components: &ItemComponents) -> Option<Self> {
        let mut cursor = components.get(component_ids().firework_explosion)?;
        let shape = take_var_int(&mut cursor).ok()?;
        let known = 0..=FireworkShape::Burst as i32;
        Some(Self {
            shape: if known.contains(&shape) { shape } else { 0 },
            colors: take_colors(&mut cursor)?,
            fades: take_colors(&mut cursor)?,
            trail: take_bool(&mut cursor).ok()?,
            twinkle: take_bool(&mut cursor).ok()?,
        })
    }

    fn write(&self, out: &mut Vec<u8>) {
        write_var_int(self.shape, out);
        write_colors(&self.colors, out);
        write_colors(&self.fades, out);
        out.extend([u8::from(self.trail), u8::from(self.twinkle)]);
    }

    fn on(&self, components: &ItemComponents, result: &RecipeResult) -> Option<ItemStack> {
        let mut value = Vec::new();
        self.write(&mut value);
        let components = components
            .with(component_ids().firework_explosion, value)
            .ok()?;
        Some(ItemStack::with_components(
            result.item,
            result.count,
            components,
        ))
    }
}

pub(crate) struct StarParts<'a> {
    pub shapes: &'a BTreeMap<FireworkShape, Ingredient>,
    pub trail: &'a Ingredient,
    pub twinkle: &'a Ingredient,
    pub fuel: &'a Ingredient,
    pub dye: &'a Ingredient,
}

pub(crate) fn firework_star(
    input: &CraftingInput,
    parts: &StarParts,
    result: &RecipeResult,
) -> Option<ItemStack> {
    let (mut shape, mut trail, mut twinkle, mut fuel) = (None, None, None, None);
    let mut dyes = Vec::new();
    for (stack, item) in input.filled() {
        let mut shapes = parts.shapes.iter();
        if let Some((&found, _)) = shapes.find(|(_, ingredient)| ingredient.accepts(item)) {
            set_once(&mut shape, found)?;
        } else if parts.trail.accepts(item) {
            set_once(&mut trail, ())?;
        } else if parts.twinkle.accepts(item) {
            set_once(&mut twinkle, ())?;
        } else if parts.fuel.accepts(item) {
            set_once(&mut fuel, ())?;
        } else {
            dyes.push(dye_color(stack, parts.dye)?);
        }
    }
    fuel?;
    if dyes.is_empty() {
        return None;
    }
    let explosion = Explosion {
        shape: shape.unwrap_or(FireworkShape::SmallBall) as i32,
        colors: firework_colors(&dyes),
        fades: Vec::new(),
        trail: trail.is_some(),
        twinkle: twinkle.is_some(),
    };
    explosion.on(&result.components, result)
}

pub(crate) fn fade_star(
    input: &CraftingInput,
    target: &Ingredient,
    dye: &Ingredient,
    result: &RecipeResult,
) -> Option<ItemStack> {
    let (components, dyes) = split_dyes(input, target, dye)?;
    let explosion = Explosion {
        fades: firework_colors(&dyes),
        ..Explosion::of(components).unwrap_or_default()
    };
    explosion.on(components, result)
}

pub(crate) fn firework_rocket(
    input: &CraftingInput,
    shell: &Ingredient,
    fuel: &Ingredient,
    star: &Ingredient,
    result: &RecipeResult,
) -> Option<ItemStack> {
    let (mut paper, mut flight, mut explosions) = (None, 0, Vec::new());
    for (stack, item) in input.filled() {
        if shell.accepts(item) {
            set_once(&mut paper, ())?;
        } else if fuel.accepts(item) {
            flight += 1;
        } else if star.accepts(item) {
            explosions.extend(Explosion::of(stack_parts(stack)?.1));
        } else {
            return None;
        }
    }
    paper?;
    if !(1..=MAX_FUEL).contains(&flight) {
        return None;
    }
    let mut value = Vec::new();
    write_var_int(flight, &mut value);
    write_var_int(explosions.len() as i32, &mut value);
    for explosion in &explosions {
        explosion.write(&mut value);
    }
    let ty = component_ids().fireworks;
    let components = result
        .components
        .with_unless_default(ty, value, &DEFAULT_FIREWORKS)?;
    Some(ItemStack::with_components(
        result.item,
        result.count,
        components,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crafting::craft;

    fn dyed(names: &[&str]) -> Option<i32> {
        let mut cells = vec![ItemStack::Empty; 4];
        for (cell, name) in cells.iter_mut().zip(names) {
            let item = item_id_of_name(&format!("minecraft:{name}")).unwrap();
            *cell = ItemStack::new(item, 1);
        }
        let crafted = craft(&CraftingInput::new(2, &cells)?, None)?;
        let (_, components) = stack_parts(&crafted.result)?;
        let mut value = components.get(component_ids().dyed_color)?;
        take_i32(&mut value).ok()
    }

    #[test]
    fn dyes_mix_in_any_order() {
        assert_eq!(dyed(&["leather_boots", "red_dye"]), Some(0xB02E26));
        for order in [["red_dye", "blue_dye"], ["blue_dye", "red_dye"]] {
            assert_eq!(dyed(&["leather_boots", order[0], order[1]]), Some(0xAD5398));
        }
        assert_eq!(dyed(&["wolf_armor", "white_dye"]), Some(0xF9FFFE));
        for refused in [
            &["leather_boots"][..],
            &["red_dye", "blue_dye"],
            &["leather_boots", "leather_boots", "red_dye"],
            &["iron_boots", "red_dye"],
        ] {
            assert_eq!(dyed(refused), None, "{refused:?}");
        }
    }
}
