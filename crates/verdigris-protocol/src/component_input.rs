use crate::commands::{float_text, snbt_tag, snbt_text};
use crate::component_nbt::{Field, Form, Presence, component_from_nbt, entry_id, form_of};
use crate::component_shape::{BLOCK, ITEM, component_name, component_type_id, is_tag};
use crate::nbtfile::{Compound, NbtText, Tag, TagList, encode_network_nbt};
use crate::primitives::write_string;
use crate::static_registries::{
    ATTRIBUTE_REGISTRY, BLOCK_ENTITY_TYPE_REGISTRY, COMPONENT_TYPE_REGISTRY, ENTITY_TYPE_REGISTRY,
    MOB_EFFECT_REGISTRY, POTION_REGISTRY,
};
use crate::text_reason::{check_text, located, unregistered};
use crate::varint::write_var_int;

const DIRECT: [&str; 7] = [
    ATTRIBUTE_REGISTRY,
    BLOCK_ENTITY_TYPE_REGISTRY,
    COMPONENT_TYPE_REGISTRY,
    ENTITY_TYPE_REGISTRY,
    ITEM,
    MOB_EFFECT_REGISTRY,
    POTION_REGISTRY,
];
const CONSUME_EFFECTS: &str = "minecraft:consume_effect_type";
const AIR: &str = "minecraft:air";
const REMOVED: char = '!';
const LEVELS: std::ops::RangeInclusive<i32> = 1..=255;
const SLOTS: std::ops::RangeInclusive<i32> = 0..=255;
const MAX_NAME: usize = 16;
const MAX_TITLE: usize = 32;
const OPAQUE_ALPHA: i32 = 0xFF << 24;
const TEXTS: [(&str, &str); 6] = [
    ("custom_name", ""),
    ("item_name", ""),
    ("lore", ""),
    ("attribute_modifiers", "value"),
    ("written_book_content", "raw"),
    ("written_book_content", "filtered"),
];
const DATA: [(&str, &str); 4] = [
    ("custom_data", ""),
    ("bucket_entity_data", ""),
    ("block_entity_data", ""),
    ("entity_data", ""),
];

enum Limit {
    NonNegative,
    Positive,
    Within(f64, f64),
    Outside(f64, f64),
}

use Limit::*;

const LIMITS: [(&str, &str, Limit); 28] = [
    ("max_stack_size", "", Within(1.0, 99.0)),
    ("max_damage", "", Positive),
    ("damage", "", NonNegative),
    ("use_effects", "speed_multiplier", Outside(0.0, 1.0)),
    ("minimum_attack_charge", "", Within(0.0, 1.0)),
    ("repair_cost", "", NonNegative),
    ("food", "nutrition", NonNegative),
    ("consumable", "consume_seconds", NonNegative),
    ("consumable", "probability", Outside(0.0, 1.0)),
    ("consumable", "diameter", Positive),
    ("death_protection", "probability", Outside(0.0, 1.0)),
    ("death_protection", "diameter", Positive),
    ("use_cooldown", "seconds", Positive),
    ("tool", "speed", Positive),
    ("tool", "damage_per_block", NonNegative),
    ("weapon", "item_damage_per_attack", NonNegative),
    ("weapon", "disable_blocking_for_seconds", NonNegative),
    ("attack_range", "min_reach", Within(0.0, 64.0)),
    ("attack_range", "max_reach", Within(0.0, 64.0)),
    ("attack_range", "min_creative_reach", Within(0.0, 64.0)),
    ("attack_range", "max_creative_reach", Within(0.0, 64.0)),
    ("attack_range", "hitbox_margin", Within(0.0, 1.0)),
    ("attack_range", "mob_factor", Outside(0.0, 2.0)),
    ("enchantable", "value", Positive),
    ("villager_food", "nutrition", Positive),
    ("potion_duration_scale", "", NonNegative),
    ("written_book_content", "generation", Within(0.0, 3.0)),
    ("ominous_bottle_amplifier", "", Within(0.0, 4.0)),
];

type Admitted = Result<Tag, String>;

struct Place<'n> {
    component: &'n str,
    field: &'n str,
}

pub fn admit(ty: i32, value: &Tag) -> Result<Vec<u8>, String> {
    let full = component_name(ty).unwrap_or_default();
    let component = full.split_once(':').map_or(full, |(_, name)| name);
    if matches!(component, "can_break" | "can_place_on") {
        return block_predicates(value);
    }
    let Some(form) = form_of(ty) else {
        return Err(not_a_map(value));
    };
    let place = Place {
        component,
        field: "",
    };
    let whole = place.whole(form, value)?;
    component_from_nbt(ty, &whole).ok_or_else(|| not_a_map(value))
}

pub fn admit_predicate(name: &str, known: bool, value: &Tag) -> Result<(), String> {
    if name == "minecraft:custom_data" {
        return match value {
            Tag::Compound(_) => Ok(()),
            Tag::Text(text) => {
                let text = text.to_text().unwrap_or_default();
                match embedded(&text) {
                    Ok(_) => Ok(()),
                    Err(reason) => Err(either(&reason, &not_data(value))),
                }
            }
            _ => Err(either("Not a string", &not_data(value))),
        };
    }
    let is_list = known
        && matches!(
            name,
            "minecraft:enchantments" | "minecraft:stored_enchantments"
        );
    if is_list && value.as_list().is_none() {
        return Err(format!("Not a list: {}", snbt_text(value)));
    }
    if !is_list && value.as_compound().is_none() && name != "minecraft:villager/variant" {
        return Err(not_a_map(value));
    }
    Ok(())
}

fn either(first: &str, second: &str) -> String {
    format!("Failed to parse either. First: {first}; Second: {second}")
}

fn not_a_map(tag: &Tag) -> String {
    format!("Not a map: {}", snbt_text(tag))
}

fn not_data(tag: &Tag) -> String {
    format!("Not a compound tag: {}", snbt_text(tag))
}

fn not_a_string() -> String {
    "Not a string".to_owned()
}

fn string(tag: &Tag) -> Result<String, String> {
    tag.as_text().ok_or_else(not_a_string)
}

fn embedded(text: &str) -> Admitted {
    let mut reader = crate::commands::Reader::new(text, 0);
    match snbt_tag(&mut reader) {
        Ok(tag @ Tag::Compound(_)) if reader.at_end() => Ok(tag),
        Ok(tag) => Err(format!("Expected compound tag, got {}", snbt_text(&tag))),
        Err(fault) => Err(fault.plain(text)),
    }
}

fn items(tag: &Tag) -> Option<Vec<Tag>> {
    Some(match tag {
        Tag::ByteArray(bytes) => bytes.iter().map(|&b| Tag::Byte(b as i8)).collect(),
        Tag::IntArray(ints) => ints.iter().map(|&int| Tag::Int(int)).collect(),
        Tag::LongArray(longs) => longs.iter().map(|&long| Tag::Long(long)).collect(),
        _ => tag
            .as_list()?
            .iter()
            .map(|item| item.unwrapped().clone())
            .collect(),
    })
}

fn joined<T>(results: impl Iterator<Item = Result<T, String>>) -> Result<Vec<T>, String> {
    let mut kept = Vec::new();
    let mut failed = Vec::new();
    for result in results {
        match result {
            Ok(value) => kept.push(value),
            Err(reason) => failed.push(reason),
        }
    }
    if failed.is_empty() {
        Ok(kept)
    } else {
        Err(failed.join("; "))
    }
}

fn list(items: Vec<Tag>) -> Tag {
    Tag::List(TagList::wrapping(items))
}

fn entry(registry: &str, tag: &Tag) -> Admitted {
    let name = located(&string(tag)?)?;
    if entry_id(registry, &name).is_some() {
        return Ok(Tag::text(&name));
    }
    if DIRECT.contains(&registry) {
        Err(unregistered(registry, &name))
    } else {
        Err(format!(
            "Failed to get element {name} from registry {registry}"
        ))
    }
}

fn entry_set(registry: &str, tag: &Tag) -> Admitted {
    let element = |tag: &Tag| {
        let read = entry(registry, tag);
        read.map_err(|reason| match reason.starts_with("Unknown registry key") {
            true => {
                let name = located(&tag.as_text().unwrap_or_default()).unwrap_or_default();
                format!("Failed to get element {name} from registry {registry}")
            }
            false => reason,
        })
    };
    if let Some(items) = items(tag) {
        return joined(items.iter().map(element)).map(list);
    }
    let text = tag.as_text();
    if let Some(name) = text.as_deref().and_then(|text| text.strip_prefix('#')) {
        let name = located(name)?;
        return match is_tag(registry, &name) {
            true => Ok(Tag::text(&format!("#{name}"))),
            false => Err(format!("Missing tag: '{name}' in '{registry}'")),
        };
    }
    element(tag).map_err(|reason| {
        let first = match tag {
            Tag::Text(_) => "Not a tag id".to_owned(),
            _ => not_a_string(),
        };
        let listed = format!("Not a list: {}", snbt_text(tag));
        either(&first, &either(&listed, &reason))
    })
}

fn chosen(mut names: impl Iterator<Item = &'static str>, tag: &Tag) -> Admitted {
    let name = string(tag)?;
    match names.any(|known| known == name) {
        true => Ok(Tag::text(&name)),
        false => Err(format!("Unknown element name:{name}")),
    }
}

impl Place<'_> {
    fn is_in(&self, known: &[(&str, &str)]) -> bool {
        known.contains(&(self.component, self.field))
            || self.component.starts_with("sign_text") && known.len() == TEXTS.len()
    }

    fn number(&self, tag: &Tag, whole: bool) -> Result<f64, String> {
        let value = tag.as_f64().ok_or("Not a number")?;
        let value = match whole {
            true => f64::from(tag.as_i32().unwrap_or(value as i32)),
            false => value,
        };
        let found = LIMITS
            .iter()
            .find(|(component, field, _)| (*component, *field) == (self.component, self.field));
        let Some((_, _, limit)) = found else {
            return Ok(value);
        };
        let shown = |value: f64| match whole {
            true => (value as i64).to_string(),
            false => float_text(value as f32),
        };
        let given = shown(value);
        match *limit {
            NonNegative if value < 0.0 => Err(format!("Value must be non-negative: {given}")),
            Positive if value <= 0.0 => Err(format!("Value must be positive: {given}")),
            Within(min, max) if !(min..=max).contains(&value) => Err(format!(
                "Value must be within range [{};{}]: {given}",
                shown(min),
                shown(max)
            )),
            Outside(min, max) if !(min..=max).contains(&value) => Err(format!(
                "Value {given} outside of range [{}:{}]",
                shown(min),
                shown(max)
            )),
            _ => Ok(value),
        }
    }

    fn whole(&self, form: &Form, tag: &Tag) -> Admitted {
        match form {
            Form::Unit => match tag {
                Tag::Compound(_) => Ok(Tag::Compound(Compound::new())),
                _ => Err(not_a_map(tag)),
            },
            Form::Bool => {
                let value = tag.as_f64().ok_or("Not a number")?;
                Ok(Tag::Byte(i8::from(value != 0.0)))
            }
            Form::Int => self.color(tag),
            Form::Number => {
                let value = self.number(tag, true)?;
                Ok(Tag::Int(value as i32))
            }
            Form::SmallNumber => {
                let value = self.number(tag, true)? as i32;
                Ok(Tag::Int(i32::from(value as u8)))
            }
            Form::Float => self
                .number(tag, false)
                .map(|value| Tag::Float(value as f32)),
            Form::Double => self.number(tag, false).map(Tag::Double),
            Form::Text => self.string(tag),
            Form::Id => located(&string(tag)?).map(|name| Tag::text(&name)),
            Form::Nbt => self.nbt(tag),
            Form::Name(registry) => entry(registry, tag),
            Form::Choice(names) => chosen(names.iter().copied(), tag),
            Form::Codes(codes) => chosen(codes.iter().map(|(_, name)| *name), tag),
            Form::Holder(registry, direct) => match tag {
                Tag::Text(_) => entry(registry, tag),
                Tag::Compound(_) if !direct.is_empty() => self.record(direct, tag),
                _ if direct.is_empty() && *registry == "minecraft:jukebox_song" => {
                    Err(not_a_string())
                }
                _ => Err(not_a_map(tag)),
            },
            Form::HolderSet(registry) => entry_set(registry, tag),
            Form::List(inner) => self.list(inner, tag, None),
            Form::Four(inner) => self.list(inner, tag, Some(4)),
            Form::Levels(registry) => self.levels(registry, tag),
            Form::Pairs => self.pairs(tag),
            Form::Typed(registry) => self.typed(registry, tag),
            Form::Variant(cases) => self.variant(cases, tag),
            Form::Record(fields) => self.record(fields, tag),
            Form::BlockPos => {
                let axes = items(tag).ok_or("Not a list")?;
                let axes: Option<Vec<i32>> = axes.iter().map(Tag::as_i32).collect();
                match axes {
                    Some(axes) if axes.len() == 3 => Ok(Tag::IntArray(axes)),
                    _ => Err("Input is not a list of 3 ints".to_owned()),
                }
            }
            Form::Uuid => {
                let parts = items(tag).ok_or("Not a list")?;
                let parts: Option<Vec<i32>> = parts.iter().map(Tag::as_i32).collect();
                match parts {
                    Some(parts) if parts.len() == 4 => Ok(Tag::IntArray(parts)),
                    _ => Err("Input is not a list of 4 ints".to_owned()),
                }
            }
            Form::Profile => self.profile(tag),
            Form::Stack => self.stack(tag),
            Form::Slots => self.slots(tag),
        }
    }

    fn color(&self, tag: &Tag) -> Admitted {
        if let Some(value) = tag.as_f64() {
            return Ok(Tag::Int(tag.as_i32().unwrap_or(value as i32)));
        }
        let is_color = matches!(self.component, "dyed_color" | "custom_model_data");
        let Some(parts) = items(tag).filter(|_| is_color) else {
            return Err(match is_color {
                true => either("Not a number", &format!("Not a list: {}", snbt_text(tag))),
                false => "Not a number".to_owned(),
            });
        };
        let parts: Option<Vec<f64>> = parts.iter().map(Tag::as_f64).collect();
        let Some(&[red, green, blue]) = parts.as_deref() else {
            return Err(either("Not a number", "Input is not a list of 3 floats"));
        };
        let channel = |value: f64| (value as f32 * 255.0).floor() as i32 & 0xFF;
        let rgb = channel(red) << 16 | channel(green) << 8 | channel(blue);
        Ok(Tag::Int(OPAQUE_ALPHA | rgb))
    }

    fn string(&self, tag: &Tag) -> Admitted {
        let text = string(tag)?;
        let title = (self.component, self.field) == ("written_book_content", "title");
        let length = text.encode_utf16().count();
        if title && length > MAX_TITLE {
            return Err(too_long(&text, length, MAX_TITLE));
        }
        Ok(Tag::text(&text))
    }

    fn nbt(&self, tag: &Tag) -> Admitted {
        if self.is_in(&TEXTS) {
            return check_text(tag).map(|()| simplest(tag));
        }
        if self.is_in(&DATA) {
            return data(tag);
        }
        let listed = self.component == "recipes";
        match tag {
            Tag::Compound(fields) if !listed => {
                if self.component == "container_loot" && fields.get("loot_table").is_none() {
                    return Err(format!("No key loot_table in MapLike[{}]", snbt_text(tag)));
                }
                Ok(tag.clone())
            }
            Tag::List(_) if listed => {
                let items = items(tag).unwrap_or_default();
                joined(items.iter().map(|item| self.whole(&Form::Id, item))).map(list)
            }
            _ if listed => Err(format!("Not a list: {}", snbt_text(tag))),
            _ => Err(not_a_map(tag)),
        }
    }

    fn list(&self, inner: &Form, tag: &Tag, wanted: Option<usize>) -> Admitted {
        let Some(items) = items(tag) else {
            return Err(format!("Not a list: {}", snbt_text(tag)));
        };
        if let Some(wanted) = wanted
            && items.len() != wanted
        {
            let (side, found) = match items.len() < wanted {
                true => ("short", items.len()),
                false => ("long", items.len()),
            };
            return Err(format!(
                "List is too {side}: {found}, expected range [{wanted}-{wanted}]"
            ));
        }
        joined(items.iter().map(|item| self.whole(inner, item))).map(list)
    }

    fn levels(&self, registry: &str, tag: &Tag) -> Admitted {
        let levels = tag.as_compound().ok_or_else(|| not_a_map(tag))?;
        let mut kept = Compound::new();
        let mut failed = Vec::new();
        let mut missed = Compound::new();
        for (name, level) in levels.iter() {
            let key = Tag::text(&name.to_text().unwrap_or_default());
            let mut reasons = Vec::new();
            let value = match level.as_i32() {
                None => {
                    reasons.push("Not a number".to_owned());
                    0
                }
                Some(value) if !LEVELS.contains(&value) => {
                    reasons.push(format!("Value {value} outside of range [1:255]"));
                    0
                }
                Some(value) => value,
            };
            match entry(registry, &key) {
                Ok(found) if reasons.is_empty() => {
                    kept.set(&found.as_text().unwrap_or_default(), Tag::Int(value));
                    continue;
                }
                Ok(_) => {}
                Err(reason) => reasons.push(reason),
            }
            missed.set(&key.as_text().unwrap_or_default(), level.clone());
            failed.push(reasons.join("; "));
        }
        finish(kept, &failed, missed)
    }

    fn pairs(&self, tag: &Tag) -> Admitted {
        let pairs = tag.as_compound().ok_or_else(|| not_a_map(tag))?;
        let mut missed = Compound::new();
        let mut failed = Vec::new();
        for (name, value) in pairs.iter() {
            if value.as_text().is_none() {
                missed.set(&name.to_text().unwrap_or_default(), value.clone());
                failed.push(not_a_string());
            }
        }
        finish(pairs.clone(), &failed, missed)
    }

    fn typed(&self, registry: &str, tag: &Tag) -> Admitted {
        let Tag::Compound(mut fields) = data(tag)? else {
            return Err(not_a_map(tag));
        };
        let Some(id) = fields.get("id").cloned() else {
            return Err(format!("Expected 'id' field in {}", snbt_text(tag)));
        };
        fields.set("id", entry(registry, &id)?);
        Ok(Tag::Compound(fields))
    }

    fn variant(&self, cases: &'static [(&'static str, &'static [Field])], tag: &Tag) -> Admitted {
        let fields = tag.as_compound().ok_or_else(|| not_a_map(tag))?;
        let Some(name) = fields.get("type") else {
            return Err(format!("No key type in MapLike[{}]", snbt_text(tag)));
        };
        let name = string(name)?;
        let registered = cases.iter().any(|(known, _)| known.contains(':'));
        let wanted = match registered {
            true => located(&name)?,
            false => name,
        };
        let Some((known, fields)) = cases.iter().find(|(known, _)| *known == wanted) else {
            return Err(match registered {
                true => unregistered(CONSUME_EFFECTS, &wanted),
                false => format!("Unknown element name:{wanted}"),
            });
        };
        let Tag::Compound(mut kept) = self.record(fields, tag)? else {
            return Err(not_a_map(tag));
        };
        kept.set("type", Tag::text(known));
        Ok(Tag::Compound(kept))
    }

    fn record(&self, fields: &'static [Field], tag: &Tag) -> Admitted {
        let wrapped = fields.first().is_some_and(|Field(name, ..)| *name == "raw");
        let given = match tag {
            Tag::Compound(given) => given.clone(),
            _ if self.component == "potion_contents" && self.field.is_empty() => {
                return self.potion(tag);
            }
            _ if wrapped => return self.raw(fields, tag),
            _ => return Err(not_a_map(tag)),
        };
        if wrapped && given.get("raw").is_none() {
            return self.raw(fields, tag);
        }
        let mut kept = Compound::new();
        let mut failed = Vec::new();
        for Field(name, form, presence) in fields {
            let place = Place {
                component: self.component,
                field: if *name == "raw" && self.field == "title" {
                    "title"
                } else {
                    name
                },
            };
            match (given.get(name), presence) {
                (Some(value), _) => match place.whole(form, value) {
                    Ok(value) => kept.set(name, value),
                    Err(reason) => failed.push(reason),
                },
                (None, Presence::Always) => {
                    failed.push(format!("No key {name} in MapLike[{}]", snbt_text(tag)));
                }
                (None, _) => {}
            }
        }
        if failed.is_empty() {
            return Ok(Tag::Compound(kept));
        }
        failed.reverse();
        Err(failed.join("; "))
    }

    fn raw(&self, fields: &'static [Field], tag: &Tag) -> Admitted {
        let Some(Field(_, form, _)) = fields.first() else {
            return Err(not_a_map(tag));
        };
        let place = Place {
            component: self.component,
            field: if self.field == "title" {
                "title"
            } else {
                "raw"
            },
        };
        let mut kept = Compound::new();
        let value = place
            .whole(form, tag)
            .map_err(|reason| match matches!(form, Form::Text) {
                true => either(&not_a_map(tag), &reason),
                false => reason,
            })?;
        kept.set("raw", value);
        Ok(Tag::Compound(kept))
    }

    fn potion(&self, tag: &Tag) -> Admitted {
        let name =
            entry(POTION_REGISTRY, tag).map_err(|reason| either(&not_a_map(tag), &reason))?;
        let mut kept = Compound::new();
        kept.set("potion", name);
        Ok(Tag::Compound(kept))
    }

    fn profile(&self, tag: &Tag) -> Admitted {
        let named = |tag: &Tag| {
            let name = string(tag)?;
            let length = name.encode_utf16().count();
            if length > MAX_NAME {
                return Err(too_long(&name, length, MAX_NAME));
            }
            match name.chars().all(|c| c.is_ascii_graphic()) {
                true => Ok(Tag::text(&name)),
                false => Err(format!(
                    "Player name contained disallowed characters: '{name}'"
                )),
            }
        };
        let Tag::Compound(given) = tag else {
            let name = named(tag).map_err(|reason| either(&not_a_map(tag), &reason))?;
            let mut kept = Compound::new();
            kept.set("name", name);
            return Ok(Tag::Compound(kept));
        };
        let mut kept = given.clone();
        let mut partial = Vec::new();
        let mut complete = Vec::new();
        let name = given.get("name").map(named);
        let id = given.get("id").map(|id| self.whole(&Form::Uuid, id));
        for (key, value) in [("name", name), ("id", id)] {
            match value {
                None => complete.push(format!("No key {key} in MapLike[{}]", snbt_text(tag))),
                Some(Err(reason)) => {
                    partial.push(reason.clone());
                    complete.push(reason);
                }
                Some(Ok(value)) => kept.set(key, value),
            }
        }
        if !partial.is_empty() {
            partial.append(&mut complete);
            return Err(either(&partial.join("; "), &not_a_string()));
        }
        if let Some(list) = given.get("properties").and_then(Tag::as_compound) {
            kept.set("properties", properties(list));
        }
        Ok(Tag::Compound(kept))
    }

    fn stack(&self, tag: &Tag) -> Admitted {
        let id = |tag: &Tag| {
            let name = entry(ITEM, tag)?;
            match name.as_text().as_deref() == Some(AIR) {
                true => Err(format!("Item must not be {AIR}")),
                false => Ok(name),
            }
        };
        let mut kept = Compound::new();
        let Tag::Compound(given) = tag else {
            let short = id(tag).map_err(|reason| either(&not_a_map(tag), &reason))?;
            kept.set("id", short);
            return Ok(Tag::Compound(kept));
        };
        let name = match given.get("id") {
            None => Err(format!("No key id in MapLike[{}]", snbt_text(tag))),
            Some(name) => id(name),
        };
        kept.set(
            "id",
            name.map_err(|reason| either(&reason, &not_a_string()))?,
        );
        if let Some(count) = given.get("count") {
            let place = Place {
                component: "max_stack_size",
                field: "",
            };
            kept.set("count", place.whole(&Form::Number, count)?);
        }
        if let Some(components) = given.get("components") {
            kept.set("components", stored(components)?);
        }
        Ok(Tag::Compound(kept))
    }

    fn slots(&self, tag: &Tag) -> Admitted {
        let Some(slots) = items(tag) else {
            return Err(format!("Not a list: {}", snbt_text(tag)));
        };
        let read = slots.iter().map(|slot| {
            let given = slot.as_compound().ok_or_else(|| not_a_map(slot))?;
            let missing = |key: &str| format!("No key {key} in MapLike[{}]", snbt_text(slot));
            let mut failed = Vec::new();
            let mut kept = Compound::new();
            match given.get("item").map(|item| self.stack(item)) {
                None => failed.push(missing("item")),
                Some(Err(reason)) => failed.push(reason),
                Some(Ok(item)) => kept.set("item", item),
            }
            match given.get("slot").map(Tag::as_i32) {
                None => failed.push(missing("slot")),
                Some(None) => failed.push("Not a number".to_owned()),
                Some(Some(slot)) if !SLOTS.contains(&slot) => {
                    failed.push(format!("Value {slot} outside of range [0:255]"));
                }
                Some(Some(slot)) => kept.set("slot", Tag::Int(slot)),
            }
            match failed.is_empty() {
                true => Ok(Tag::Compound(kept)),
                false => Err(failed.join("; ")),
            }
        });
        joined(read).map(list)
    }
}

fn too_long(text: &str, length: usize, max: usize) -> String {
    format!("String \"{text}\" is too long: {length}, expected range [0-{max}]")
}

fn finish(kept: Compound, failed: &[String], missed: Compound) -> Admitted {
    if failed.is_empty() {
        return Ok(Tag::Compound(kept));
    }
    let missed = snbt_text(&Tag::Compound(missed));
    Err(format!("{} missed input: {missed}", failed.join("; ")))
}

fn data(tag: &Tag) -> Admitted {
    match tag {
        Tag::Compound(_) => Ok(tag.clone()),
        Tag::Text(text) => {
            let read = embedded(&text.to_text().unwrap_or_default());
            read.map_err(|reason| either(&not_data(tag), &reason))
        }
        _ => Err(either(&not_data(tag), &not_a_string())),
    }
}

fn chained(parts: &[Tag]) -> Option<Tag> {
    let mut parts = parts.iter().map(|part| simplest(part.unwrapped()));
    let head = parts.next()?;
    let mut others: Vec<Tag> = parts.collect();
    if others.is_empty() {
        return Some(head);
    }
    let mut chain = match head {
        Tag::Compound(chain) => chain,
        text => [(NbtText::from("text"), text)].into_iter().collect(),
    };
    if let Some(extra) = chain.get("extra").and_then(Tag::as_list) {
        others = extra.iter().cloned().chain(others).collect();
    }
    chain.set("extra", list(others));
    Some(Tag::Compound(chain))
}

fn simplest(tag: &Tag) -> Tag {
    match tag {
        Tag::List(_) => {
            let parts = tag.as_list().unwrap_or_default();
            chained(parts).unwrap_or_else(|| tag.clone())
        }
        Tag::Compound(fields) if fields.len() == 1 => match fields.get("text") {
            Some(text) => text.clone(),
            None => tag.clone(),
        },
        _ => tag.clone(),
    }
}

fn properties(map: &Compound) -> Tag {
    let mut listed = Vec::new();
    for (name, values) in map.iter() {
        for value in items(values).unwrap_or_default() {
            let mut property = Compound::new();
            property.set("name", Tag::text(&name.to_text().unwrap_or_default()));
            property.set("value", value);
            listed.push(Tag::Compound(property));
        }
    }
    list(listed)
}

fn stored(tag: &Tag) -> Admitted {
    let given = tag.as_compound().ok_or_else(|| not_a_map(tag))?;
    let mut kept = Compound::new();
    for (key, value) in given.iter() {
        let key = key.to_text().unwrap_or_default();
        let removal = key.starts_with(REMOVED);
        let name = located(key.trim_start_matches(REMOVED))?;
        let Some(ty) = component_type_id(&name) else {
            return Err(unregistered(COMPONENT_TYPE_REGISTRY, &name));
        };
        if removal {
            kept.set(&format!("{REMOVED}{name}"), Tag::Compound(Compound::new()));
            continue;
        }
        let bytes = admit(ty, value)?;
        let Some(value) = crate::component_nbt::component_to_nbt(ty, &bytes) else {
            return Err(not_a_map(value));
        };
        kept.set(&name, value);
    }
    Ok(Tag::Compound(kept))
}

fn block_predicates(tag: &Tag) -> Result<Vec<u8>, String> {
    let given = match (tag, items(tag)) {
        (_, Some(list)) if list.is_empty() => {
            return Err(either("List must have contents", &not_a_map(tag)));
        }
        (_, Some(list)) => list,
        (Tag::Compound(_), None) => vec![tag.clone()],
        _ => {
            let listed = format!("Not a list: {}", snbt_text(tag));
            return Err(either(&listed, &not_a_map(tag)));
        }
    };
    let mut out = Vec::new();
    write_var_int(given.len() as i32, &mut out);
    for predicate in &given {
        block_predicate(predicate, &mut out)?;
    }
    Ok(out)
}

fn block_predicate(tag: &Tag, out: &mut Vec<u8>) -> Result<(), String> {
    let given = tag.as_compound().ok_or_else(|| not_a_map(tag))?;
    match given.get("blocks") {
        None => out.push(0),
        Some(blocks) => {
            out.push(1);
            write_set(&entry_set(BLOCK, blocks)?, out);
        }
    }
    match given.get("state") {
        None => out.push(0),
        Some(state) => {
            out.push(1);
            write_states(state, out)?;
        }
    }
    match given.get("nbt") {
        None => out.push(0),
        Some(nbt) => {
            out.push(1);
            encode_network_nbt(&data(nbt)?, 1, out).map_err(|error| error.to_string())?;
        }
    }
    out.extend([0, 0]);
    Ok(())
}

fn write_set(set: &Tag, out: &mut Vec<u8>) {
    let id = |tag: &Tag| entry_id(BLOCK, &tag.as_text().unwrap_or_default()).unwrap_or_default();
    let text = set.as_text();
    if let Some(name) = text.as_deref().and_then(|text| text.strip_prefix('#')) {
        out.push(0);
        write_string(name, out);
        return;
    }
    let blocks = items(set).unwrap_or_else(|| vec![set.clone()]);
    write_var_int(blocks.len() as i32 + 1, out);
    for block in &blocks {
        write_var_int(id(block), out);
    }
}

fn write_states(tag: &Tag, out: &mut Vec<u8>) -> Result<(), String> {
    let states = tag.as_compound().ok_or_else(|| not_a_map(tag))?;
    write_var_int(states.len() as i32, out);
    let mut missed = Compound::new();
    let mut failed = Vec::new();
    for (name, value) in states.iter() {
        let name = name.to_text().unwrap_or_default();
        write_string(&name, out);
        match value {
            Tag::Text(text) => {
                out.push(1);
                write_string(&text.to_text().unwrap_or_default(), out);
            }
            Tag::Compound(range) => {
                out.push(0);
                for side in ["min", "max"] {
                    match range.get(side).and_then(Tag::as_text) {
                        None => out.push(0),
                        Some(bound) => {
                            out.push(1);
                            write_string(&bound, out);
                        }
                    }
                }
            }
            _ => {
                failed.push(either(&not_a_string(), &not_a_map(value)));
                missed.set(&name, value.clone());
            }
        }
    }
    finish(Compound::new(), &failed, missed).map(|_| ())
}
