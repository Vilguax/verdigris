use std::collections::{HashMap, HashSet};

use crate::blocks::{block_has_property, block_id_of_name};
use crate::component_nbt::{component_from_nbt, component_to_nbt, entry_id};
use crate::component_shape::{ENCHANTMENT, ITEM, check_stored, component_type_id, is_tag};
use crate::nbtfile::{Compound, NbtText, Tag, encode_network_nbt};
use crate::static_registries::{
    COMPONENT_PREDICATE_TYPE_REGISTRY, COMPONENT_TYPE_REGISTRY, MAP_DECORATION_TYPE_REGISTRY,
    VILLAGER_TYPE_REGISTRY,
};

const REMOVED: char = '!';
const MAX_STORED_LEN: usize = 64 * 1024;

pub(crate) struct Fields<'a>(HashMap<String, &'a Tag>);

impl<'a> Fields<'a> {
    pub(crate) fn of(tag: &'a Tag) -> Option<Fields<'a>> {
        let mut fields = HashMap::new();
        for (name, value) in tag.as_compound()?.iter() {
            if fields.insert(name.to_text()?, value).is_some() {
                return None;
            }
        }
        Some(Fields(fields))
    }

    pub(crate) fn get(&self, name: &str) -> Option<&'a Tag> {
        self.0.get(name).copied()
    }

    pub(crate) fn required(&self, name: &str, check: impl FnOnce(&Tag) -> bool) -> bool {
        self.get(name).is_some_and(check)
    }

    pub(crate) fn optional(&self, name: &str, check: impl FnOnce(&Tag) -> bool) -> bool {
        self.get(name).is_none_or(check)
    }
}

pub(crate) fn elements(tag: &Tag) -> Option<Vec<&Tag>> {
    Some(tag.as_list()?.iter().map(Tag::unwrapped).collect())
}

pub(crate) fn is_number(tag: &Tag) -> bool {
    tag.as_f64().is_some()
}

pub(crate) fn integer(tag: &Tag) -> Option<i32> {
    let value = tag.as_f64()?;
    let whole = value as i32;
    (f64::from(whole) == value).then_some(whole)
}

pub(crate) fn is_quad(tag: &Tag) -> bool {
    match tag {
        Tag::ByteArray(values) => values.len() == 4,
        Tag::IntArray(values) => values.len() == 4,
        Tag::LongArray(values) => values.len() == 4,
        _ => elements(tag)
            .is_some_and(|values| values.len() == 4 && values.iter().all(|value| is_number(value))),
    }
}

pub(crate) fn identifier(text: &str) -> Option<String> {
    let (namespace, path) = match text.split_once(':') {
        Some(("", path)) => ("minecraft", path),
        Some(parts) => parts,
        None => ("minecraft", text),
    };
    let common = |c: char| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.');
    (namespace != ".."
        && namespace.chars().all(common)
        && path.chars().all(|c| common(c) || c == '/'))
    .then(|| format!("{namespace}:{path}"))
}

pub(crate) fn is_identifier(text: &str) -> bool {
    identifier(text).is_some()
}

pub(crate) fn known_entry(registry: &str, name: &str) -> Option<i32> {
    entry_id(registry, &identifier(name)?)
}

fn is_entry(registry: &str, tag: &Tag) -> bool {
    tag.as_text()
        .is_some_and(|name| known_entry(registry, &name).is_some())
}

fn is_entry_set(registry: &str, tag: &Tag) -> bool {
    match tag.as_text() {
        None => {
            elements(tag).is_some_and(|names| names.iter().all(|name| is_entry(registry, name)))
        }
        Some(name) => match name.strip_prefix('#') {
            None => known_entry(registry, &name).is_some(),
            Some(name) => identifier(name).is_some_and(|name| is_tag(registry, &name)),
        },
    }
}

fn is_range(tag: &Tag) -> bool {
    if is_number(tag) {
        return integer(tag).is_some();
    }
    Fields::of(tag).is_some_and(|range| {
        let bound = |name, open| range.get(name).map_or(Some(open), integer);
        bound("min", i32::MIN)
            .zip(bound("max", i32::MAX))
            .is_some_and(|(min, max)| min <= max)
    })
}

pub(crate) fn is_recipe_list(tag: &Tag, _: usize) -> bool {
    elements(tag).is_some_and(|names| {
        names
            .iter()
            .all(|name| name.as_text().is_some_and(|name| is_identifier(&name)))
    })
}

pub(crate) fn is_container_loot(tag: &Tag, _: usize) -> bool {
    Fields::of(tag).is_some_and(|loot| {
        loot.required("loot_table", |table| {
            table.as_text().is_some_and(|table| is_identifier(&table))
        }) && loot.optional("seed", is_number)
    })
}

pub(crate) fn is_map_decorations(tag: &Tag, _: usize) -> bool {
    Fields::of(tag).is_some_and(|decorations| {
        decorations.0.values().all(|decoration| {
            Fields::of(decoration).is_some_and(|decoration| {
                decoration.required("type", |ty| is_entry(MAP_DECORATION_TYPE_REGISTRY, ty))
                    && ["x", "z", "rotation"]
                        .iter()
                        .all(|name| decoration.required(name, is_number))
            })
        })
    })
}

pub(crate) fn is_debug_stick_state(tag: &Tag, _: usize) -> bool {
    Fields::of(tag).is_some_and(|states| {
        let mut seen = HashSet::new();
        states.0.iter().all(|(block, property)| {
            identifier(block)
                .and_then(|block| block_id_of_name(&block))
                .is_some_and(|block| {
                    seen.insert(block)
                        && property
                            .as_text()
                            .is_some_and(|property| block_has_property(block, &property))
                })
        })
    })
}

pub(crate) fn is_item_predicate(tag: &Tag, depth: usize) -> bool {
    Fields::of(tag).is_some_and(|predicate| {
        predicate.optional("items", |items| is_entry_set(ITEM, items))
            && predicate.optional("count", is_range)
            && predicate.optional("components", |components| {
                stored_components(components, false, depth)
            })
            && predicate.optional("predicates", is_predicate_map)
    })
}

fn is_predicate_map(tag: &Tag) -> bool {
    Fields::of(tag).is_some_and(|predicates| {
        let mut seen = HashSet::new();
        predicates.0.iter().all(|(name, value)| {
            let Some(name) = identifier(name) else {
                return false;
            };
            let valid = if entry_id(COMPONENT_PREDICATE_TYPE_REGISTRY, &name).is_some() {
                is_component_predicate(&name, value)
            } else {
                entry_id(COMPONENT_TYPE_REGISTRY, &name).is_some() && value.as_compound().is_some()
            };
            valid && seen.insert(name)
        })
    })
}

pub(crate) fn is_component_predicate(name: &str, value: &Tag) -> bool {
    match name {
        "minecraft:custom_data" => value.as_compound().is_some(),
        "minecraft:damage" => Fields::of(value).is_some_and(|damage| {
            damage.optional("durability", is_range) && damage.optional("damage", is_range)
        }),
        "minecraft:enchantments" | "minecraft:stored_enchantments" => {
            elements(value).is_some_and(|levels| {
                levels.iter().all(|level| {
                    Fields::of(level).is_some_and(|level| {
                        level.optional("enchantments", |set| is_entry_set(ENCHANTMENT, set))
                            && level.optional("levels", is_range)
                    })
                })
            })
        }
        "minecraft:villager/variant" => is_entry_set(VILLAGER_TYPE_REGISTRY, value),
        _ => value.as_compound().is_some_and(Compound::is_empty),
    }
}

pub(crate) fn stored_components(tag: &Tag, removals: bool, depth: usize) -> bool {
    let mut encoded = Vec::new();
    let short = encode_network_nbt(tag, 1, &mut encoded).is_ok() && encoded.len() <= MAX_STORED_LEN;
    let Some(components) = Fields::of(tag).filter(|_| short) else {
        return false;
    };
    let mut seen = HashSet::new();
    components.0.iter().all(|(key, value)| {
        let removed = key.strip_prefix(REMOVED);
        let Some(name) = identifier(removed.unwrap_or(key)) else {
            return false;
        };
        let valid = match removed {
            Some(_) => {
                removals && component_type_id(&name).is_some() && value.as_compound().is_some()
            }
            None => is_stored_component(&name, value, depth),
        };
        valid && seen.insert((removed.is_some(), name))
    })
}

pub(crate) fn is_stored_component(name: &str, tag: &Tag, depth: usize) -> bool {
    component_type_id(name).is_some_and(|ty| {
        check_stored(ty, tag, depth, |tag| {
            let bytes = component_from_nbt(ty, tag)?;
            component_to_nbt(ty, &bytes)
                .is_some_and(|back| ordered(&back) == ordered(tag))
                .then_some(bytes)
        })
    })
}

fn ordered(tag: &Tag) -> Tag {
    match tag {
        Tag::Compound(compound) => {
            let mut entries: Vec<(NbtText, Tag)> = compound
                .iter()
                .map(|(name, value)| (name.clone(), ordered(value)))
                .collect();
            entries.sort_by(|(left, _), (right, _)| left.cmp(right));
            Tag::Compound(entries.into_iter().collect())
        }
        Tag::List(list) => Tag::List(list.map(ordered)),
        _ => tag.clone(),
    }
}
