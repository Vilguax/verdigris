use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde_json::Value;
use verdigris_protocol::component_nbt::component_from_nbt;
use verdigris_protocol::enchantment_tables::{
    ENCHANTMENT_REGISTRY, are_compatible, default_component, enchantability, enchantment,
    enchantment_id,
};
use verdigris_protocol::item_tables::tag_ids;
use verdigris_protocol::nbtfile::{Compound, Tag};
use verdigris_protocol::{
    ItemComponents, ItemStack, component_type_id, item_id_of_name, network_data,
    static_registry_id, write_var_int,
};

use crate::loot::{Compiled, Compiler, Draw, Number, pick_weighted};

const EFFECT_REGISTRY: &str = "minecraft:mob_effect";
const INSTRUMENT_REGISTRY: &str = "minecraft:instrument";
const INSTRUMENT: &str = "minecraft:instrument";
const AMPLIFIER: &str = "minecraft:ominous_bottle_amplifier";
const INSTANT_EFFECTS: [&str; 3] = [
    "minecraft:instant_health",
    "minecraft:instant_damage",
    "minecraft:saturation",
];
const TICKS_PER_SECOND: i32 = 20;
const MAX_ENCHANTMENT_LEVEL: i32 = 255;
const MAX_BOTTLE_AMPLIFIER: i32 = 4;
const POWER_SPREAD: f32 = 0.15;
const EXTRA_ENCHANTMENT_BOUND: i32 = 50;
const WORN_TAG: &str = "minecraft:on_mob_spawn_equipment";

struct Ids {
    book: i32,
    enchanted_book: i32,
    stew: i32,
    enchantments: i32,
    stored_enchantments: i32,
    stew_effects: i32,
    amplifier: i32,
    instrument: i32,
    map_id: i32,
}

static IDS: LazyLock<Ids> = LazyLock::new(|| {
    let item = |name: &str| {
        item_id_of_name(name).unwrap_or_else(|| panic!("objet {name} absent de blocks.json"))
    };
    let component = |name: &str| {
        component_type_id(name).unwrap_or_else(|| panic!("type de composant {name} absent"))
    };
    Ids {
        book: item("minecraft:book"),
        enchanted_book: item("minecraft:enchanted_book"),
        stew: item("minecraft:suspicious_stew"),
        enchantments: component("minecraft:enchantments"),
        stored_enchantments: component("minecraft:stored_enchantments"),
        stew_effects: component("minecraft:suspicious_stew_effects"),
        amplifier: component(AMPLIFIER),
        instrument: component(INSTRUMENT),
        map_id: component("minecraft:map_id"),
    }
});

static WORN_OPTIONS: LazyLock<&[i32]> =
    LazyLock::new(|| tag_ids(ENCHANTMENT_REGISTRY, WORN_TAG).unwrap_or_default());

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Loot {
    pub(crate) item: i32,
    pub(crate) count: i32,
    pub(crate) components: ItemComponents,
    enchantments: BTreeMap<i32, i32>,
}

fn var_ints(values: impl IntoIterator<Item = i32>) -> Vec<u8> {
    let mut out = Vec::new();
    for value in values {
        write_var_int(value, &mut out);
    }
    out
}

impl Loot {
    pub(crate) fn one(item: i32) -> Self {
        Loot {
            item,
            count: 1,
            components: ItemComponents::EMPTY,
            enchantments: BTreeMap::new(),
        }
    }

    pub(crate) fn of(stack: ItemStack) -> Option<Self> {
        match stack {
            ItemStack::Item {
                item,
                count,
                components,
            } => Some(Loot {
                count,
                components,
                ..Loot::one(item)
            }),
            ItemStack::Empty => None,
        }
    }

    pub(crate) fn copy(&mut self, from: &ItemComponents, copied: &[i32]) {
        for (component, value) in from.added() {
            if copied.contains(&component) {
                self.set(component, value.to_vec());
            }
        }
    }

    pub(crate) fn stacks_with(&self, other: &Loot) -> bool {
        self.item == other.item
            && self.components == other.components
            && self.enchantments == other.enchantments
    }

    pub(crate) fn is_drawn_map(&self) -> bool {
        self.components.get(IDS.map_id).is_some()
    }

    fn set(&mut self, component: i32, value: Vec<u8>) {
        if let Ok(components) = self.components.with(component, value) {
            self.components = components;
        }
    }

    fn become_enchanted_book(&mut self) {
        if self.item == IDS.book {
            self.item = IDS.enchanted_book;
        }
    }

    fn enchant(&mut self, id: i32, level: i32) {
        self.become_enchanted_book();
        let known = self.enchantments.entry(id).or_default();
        *known = level.max(*known);
    }

    pub(crate) fn into_stacks(mut self) -> impl Iterator<Item = ItemStack> {
        if !self.enchantments.is_empty() {
            let pairs = self
                .enchantments
                .iter()
                .flat_map(|(&id, &level)| [id, level]);
            let value = var_ints(std::iter::once(self.enchantments.len() as i32).chain(pairs));
            let component = if self.item == IDS.enchanted_book {
                IDS.stored_enchantments
            } else {
                IDS.enchantments
            };
            self.set(component, value);
        }
        let limit = self.components.max_stack_size(self.item).max(1);
        let mut left = self.count;
        std::iter::from_fn(move || {
            let count = left.min(limit);
            left -= count;
            (count > 0)
                .then(|| ItemStack::with_components(self.item, count, self.components.clone()))
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ItemEffect {
    EnchantRandomly(Vec<i32>),
    EnchantWithLevels(Number, Vec<i32>),
    Enchant(Vec<(i32, Number)>),
    Wear(f32, f32),
    Set(i32, Vec<u8>),
    Instrument(Vec<(String, Vec<u8>)>),
    Stew(Vec<(i32, Number, i32)>),
    BottleAmplifier(Number),
}

fn enchant_with_levels(loot: &mut Loot, power: i32, options: &[i32], rng: &mut dyn Draw) {
    let item = loot.item;
    let is_book = item == IDS.book;
    loot.become_enchanted_book();
    let Some(ease) = enchantability(item) else {
        return;
    };
    let base = power + 1 + rng.below(ease / 4 + 1) + rng.below(ease / 4 + 1);
    let spread = (rng.unit() + rng.unit() - 1.0) * POWER_SPREAD;
    let wanted = base as f32 + base as f32 * spread;
    let mut power = ((f64::from(wanted) + 0.5).floor() as i32).max(1);
    let mut choices: Vec<(i32, i32, i32)> = options
        .iter()
        .filter_map(|&id| {
            let entry = enchantment(id).filter(|entry| is_book || entry.is_primary(item))?;
            Some((id, entry.level_for(power)?, entry.weight))
        })
        .collect();
    while let Some(&(id, level, _)) = pick_weighted(&choices, |&(_, _, weight)| weight, rng) {
        loot.enchant(id, level);
        if rng.below(EXTRA_ENCHANTMENT_BOUND) > power {
            return;
        }
        choices.retain(|&(other, _, _)| are_compatible(id, other));
        power /= 2;
    }
}

pub(crate) fn enchant_worn(item: i32, power: i32, rng: &mut dyn Draw) -> ItemStack {
    let mut loot = Loot::one(item);
    enchant_with_levels(&mut loot, power, &WORN_OPTIONS, rng);
    loot.into_stacks().next().unwrap_or(ItemStack::Empty)
}

impl ItemEffect {
    pub(crate) fn apply(&self, loot: &mut Loot, rng: &mut dyn Draw) {
        match self {
            ItemEffect::EnchantRandomly(options) => {
                let fitting: Vec<(i32, i32)> = options
                    .iter()
                    .filter_map(|&id| {
                        let entry = enchantment(id)?;
                        let fits = loot.item == IDS.book || entry.supports(loot.item);
                        fits.then_some((id, entry.max_level))
                    })
                    .collect();
                if !fitting.is_empty() {
                    let (id, max) = fitting[rng.below(fitting.len() as i32) as usize];
                    let level = rng.between(1, max);
                    loot.enchant(id, level);
                }
            }
            ItemEffect::EnchantWithLevels(levels, options) => {
                let power = levels.roll(rng);
                enchant_with_levels(loot, power, options, rng);
            }
            ItemEffect::Enchant(levels) => {
                loot.become_enchanted_book();
                for (id, level) in levels {
                    match level.roll(rng).clamp(0, MAX_ENCHANTMENT_LEVEL) {
                        0 => loot.enchantments.remove(id),
                        level => loot.enchantments.insert(*id, level),
                    };
                }
            }
            ItemEffect::Wear(min, max) => {
                if !loot.components.is_damageable(loot.item) {
                    return;
                }
                let left = if min >= max {
                    *min
                } else {
                    rng.unit() * (max - min) + min
                };
                let worn = 1.0 - left.clamp(0.0, 1.0);
                let total = loot.components.max_damage(loot.item);
                loot.components = loot
                    .components
                    .with_damage((worn * total as f32).floor() as i32);
            }
            ItemEffect::Set(component, value) => loot.set(*component, value.clone()),
            ItemEffect::Instrument(instruments) => {
                if instruments.is_empty() {
                    return;
                }
                let (name, value) = &instruments[rng.below(instruments.len() as i32) as usize];
                let own = default_component(loot.item, INSTRUMENT).and_then(Value::as_str);
                if own == Some(name.as_str()) {
                    loot.components = loot.components.restored(IDS.instrument);
                } else {
                    loot.set(IDS.instrument, value.clone());
                }
            }
            ItemEffect::Stew(effects) => {
                if loot.item != IDS.stew || effects.is_empty() {
                    return;
                }
                let (id, duration, unit) = &effects[rng.below(effects.len() as i32) as usize];
                let duration = duration.roll(rng) * unit;
                loot.set(IDS.stew_effects, var_ints([1, *id, duration]));
            }
            ItemEffect::BottleAmplifier(amplifier) => {
                let amplifier = amplifier.roll(rng).clamp(0, MAX_BOTTLE_AMPLIFIER);
                let own = default_component(loot.item, AMPLIFIER).and_then(Value::as_i64);
                if own == Some(i64::from(amplifier)) {
                    loot.components = loot.components.restored(IDS.amplifier);
                } else {
                    loot.set(IDS.amplifier, var_ints([amplifier]));
                }
            }
        }
    }

    pub(crate) fn compile(
        compiler: &Compiler<'_>,
        kind: &str,
        value: &Value,
    ) -> Compiled<Option<ItemEffect>> {
        let fields = |names: &[&str]| {
            let known = [&["type", "condition"], names].concat();
            compiler.object(value, &known)
        };
        let enchantments = || {
            let options = compiler.field(value, "options")?;
            compiler.ids(options, ENCHANTMENT_REGISTRY, enchantment_id)
        };
        Ok(Some(match kind {
            "minecraft:enchant_randomly" => {
                fields(&["options"])?;
                ItemEffect::EnchantRandomly(enchantments()?)
            }
            "minecraft:enchant_with_levels" => {
                fields(&["levels", "options"])?;
                let levels = compiler.number(compiler.field(value, "levels")?)?;
                ItemEffect::EnchantWithLevels(levels, enchantments()?)
            }
            "minecraft:set_enchantments" => {
                fields(&["enchantments"])?;
                let Some(levels) = compiler.field(value, "enchantments")?.as_object() else {
                    return compiler.malformed(format!("niveaux attendus dans {value}"));
                };
                ItemEffect::Enchant(
                    levels
                        .iter()
                        .map(|(name, level)| match enchantment_id(name) {
                            Some(id) => Ok((id, compiler.number(level)?)),
                            None => compiler.malformed(format!("enchantement inconnu {name}")),
                        })
                        .collect::<Compiled<_>>()?,
                )
            }
            "minecraft:set_damage" => {
                fields(&["damage"])?;
                let damage = compiler.field(value, "damage")?;
                if damage.is_number() {
                    let left = compiler.float(damage)?;
                    return Ok(Some(ItemEffect::Wear(left, left)));
                }
                compiler.object(damage, &["type", "min", "max"])?;
                match compiler.text(damage, "type")? {
                    "minecraft:uniform" => ItemEffect::Wear(
                        compiler.float(compiler.field(damage, "min")?)?,
                        compiler.float(compiler.field(damage, "max")?)?,
                    ),
                    kind => return compiler.unknown("nombre", kind),
                }
            }
            "minecraft:set_potion" => {
                fields(&["id"])?;
                let mut contents = Compound::new();
                contents.set("potion", Tag::text(compiler.text(value, "id")?));
                constant(
                    compiler,
                    "minecraft:potion_contents",
                    &Tag::Compound(contents),
                )?
            }
            "minecraft:set_name" => {
                fields(&["name", "target"])?;
                let target = match compiler.text(value, "target")? {
                    "item_name" => "minecraft:item_name",
                    target => return compiler.unknown("nom", target),
                };
                let name = compiler.field(value, "name")?;
                compiler.object(name, &["translate"])?;
                let mut text = Compound::new();
                text.set("translate", Tag::text(compiler.text(name, "translate")?));
                constant(compiler, target, &Tag::Compound(text))?
            }
            "minecraft:set_instrument" => {
                fields(&["options"])?;
                let registry = network_data().registry(INSTRUMENT_REGISTRY);
                let id_of = |name: &str| registry?.entry_id(name);
                let options = compiler.field(value, "options")?;
                let mut instruments = Vec::new();
                for id in compiler.ids(options, INSTRUMENT_REGISTRY, id_of)? {
                    let Some(name) = registry.and_then(|registry| registry.entry_name(id)) else {
                        return compiler.malformed(format!("instrument inconnu {id}"));
                    };
                    let (_, value) = component_value(compiler, INSTRUMENT, &Tag::text(name))?;
                    instruments.push((name.to_owned(), value));
                }
                ItemEffect::Instrument(instruments)
            }
            "minecraft:set_stew_effect" => {
                fields(&["effects"])?;
                ItemEffect::Stew(
                    compiler
                        .list(value, "effects")?
                        .iter()
                        .map(|effect| stew_effect(compiler, effect))
                        .collect::<Compiled<_>>()?,
                )
            }
            "minecraft:set_ominous_bottle_amplifier" => {
                fields(&["amplifier"])?;
                let amplifier = compiler.field(value, "amplifier")?;
                ItemEffect::BottleAmplifier(compiler.number(amplifier)?)
            }
            _ => return Ok(None),
        }))
    }
}

fn component_value(compiler: &Compiler<'_>, name: &str, tag: &Tag) -> Compiled<(i32, Vec<u8>)> {
    let encoded = component_type_id(name).and_then(|ty| {
        let value = component_from_nbt(ty, tag)?;
        ItemComponents::EMPTY.with(ty, value.clone()).ok()?;
        Some((ty, value))
    });
    match encoded {
        Some(encoded) => Ok(encoded),
        None => compiler.malformed(format!("composant {name} refusé : {tag:?}")),
    }
}

fn constant(compiler: &Compiler<'_>, name: &str, tag: &Tag) -> Compiled<ItemEffect> {
    let (component, value) = component_value(compiler, name, tag)?;
    Ok(ItemEffect::Set(component, value))
}

fn stew_effect(compiler: &Compiler<'_>, value: &Value) -> Compiled<(i32, Number, i32)> {
    compiler.object(value, &["type", "duration"])?;
    let name = compiler.text(value, "type")?;
    let Some(id) = static_registry_id(EFFECT_REGISTRY, name) else {
        return compiler.malformed(format!("effet inconnu {name}"));
    };
    let unit = if INSTANT_EFFECTS.contains(&name) {
        1
    } else {
        TICKS_PER_SECOND
    };
    Ok((
        id,
        compiler.number(compiler.field(value, "duration")?)?,
        unit,
    ))
}
