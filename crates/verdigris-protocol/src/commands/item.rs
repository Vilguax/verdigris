use super::error::Fault;
use super::names::{identifier, registry_names, tag_names};
use super::numbers::Bounds;
use super::reader::{Reader, Reading};
use super::snbt::tag;
use super::suggest::{self, Completion};
use crate::blocks::item_id_of_name;
use crate::component_input::{admit, admit_predicate};
use crate::component_shape::{component_name, component_type_id};
use crate::components::ItemComponents;
use crate::item_tables::{ITEM_REGISTRY, tag_ids};
use crate::nbtfile::Tag;
use crate::static_registries::{
    COMPONENT_PREDICATE_TYPE_REGISTRY, COMPONENT_TYPE_REGISTRY, static_registry_id,
};

const COUNT: &str = "minecraft:count";
const UNSTORED: [&str; 3] = [
    "minecraft:additional_trade_cost",
    "minecraft:creative_slot_lock",
    "minecraft:map_post_processing",
];
const EXPECTED: &str = "arguments.item.component.expected";
const UNKNOWN: &str = "arguments.item.component.unknown";
const MALFORMED: &str = "arguments.item.component.malformed";
const MALFORMED_TEST: &str = "arguments.item.predicate.malformed";
const MALFORMED_ITEM: &str = "arguments.item.malformed";
const STACKED_GEAR: &str = "Item cannot be both damageable and stackable";
const REPEATED: &str = "arguments.item.component.repeated";
const UNKNOWN_ITEM: &str = "argument.item.id.invalid";
const INVALID_ID: &str = "argument.id.invalid";

#[derive(Debug, Clone, PartialEq)]
pub struct ItemInput {
    pub item: i32,
    pub name: String,
    pub components: ItemComponents,
}

impl ItemInput {
    pub fn check(&self) -> Result<(), Fault> {
        if self.components.stacks_and_wears(self.item) {
            return Err(Fault::with(MALFORMED_ITEM, &[STACKED_GEAR]));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemKind {
    Any,
    One(i32),
    Tagged { tag: String, items: &'static [i32] },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemCheck {
    Present(i32),
    Equal(i32, Vec<u8>),
    Matching(&'static str, Tag),
    Count(Bounds<i32>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ItemClause {
    pub negated: bool,
    pub check: ItemCheck,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ItemTest {
    pub kind: ItemKind,
    pub clauses: Vec<Vec<ItemClause>>,
}

fn component_names() -> impl Iterator<Item = &'static str> {
    let names = registry_names(COMPONENT_TYPE_REGISTRY).unwrap_or_default();
    names.into_iter().filter(|name| !UNSTORED.contains(name))
}

fn hint_items(reader: &mut Reader) {
    let at = reader.at();
    let rest = reader.rest();
    reader.hint(at, || {
        suggest::resources(rest, "", registry_names(ITEM_REGISTRY).unwrap_or_default())
    });
}

fn hint_mark(reader: &mut Reader, marks: &[&str]) {
    let at = reader.at();
    let rest = reader.rest();
    reader.hint(at, || suggest::starting(rest, marks.iter().copied()));
}

fn known_item(reader: &mut Reader) -> Reading<(i32, String)> {
    let start = reader.at();
    let name = identifier(reader)?;
    match item_id_of_name(&name) {
        Some(item) => Ok((item, name)),
        None => Err(Fault::with(UNKNOWN_ITEM, &[&name]).at(start)),
    }
}

pub fn item_input(reader: &mut Reader) -> Reading<ItemInput> {
    hint_items(reader);
    let (item, name) = known_item(reader)?;
    hint_mark(reader, &["["]);
    let mut components = ItemComponents::EMPTY;
    if reader.accept('[') {
        components = patch(reader)?;
        reader.forget_hint();
    }
    Ok(ItemInput {
        item,
        name,
        components,
    })
}

fn hint_components(reader: &mut Reader, removal: bool) {
    let at = reader.at();
    let rest = reader.rest();
    reader.hint(at, || {
        let mut options = suggest::resources(rest, "", component_names());
        if !removal {
            for option in &mut options {
                option.text.push('=');
            }
            options.push(Completion::plain("!"));
        }
        options
    });
}

fn component_type(reader: &mut Reader) -> Reading<i32> {
    if reader.at_end() {
        return Err(reader.fault(EXPECTED, &[]));
    }
    let start = reader.at();
    let name = identifier(reader)?;
    match component_type_id(&name) {
        Some(ty) if !UNSTORED.contains(&name.as_str()) => Ok(ty),
        _ => Err(Fault::with(UNKNOWN, &[&name]).at(start)),
    }
}

fn unseen(ty: i32, seen: &mut Vec<i32>) -> Reading<()> {
    if seen.contains(&ty) {
        let name = component_name(ty).unwrap_or_default();
        return Err(Fault::with(REPEATED, &[name]));
    }
    seen.push(ty);
    Ok(())
}

fn patch(reader: &mut Reader) -> Reading<ItemComponents> {
    let mut components = ItemComponents::EMPTY;
    let mut seen = Vec::new();
    hint_components(reader, false);
    while !reader.at_end() && !reader.follows(']') {
        reader.skip_blanks();
        let start = reader.at();
        let removal = reader.accept('!');
        if removal {
            hint_components(reader, true);
        }
        let ty = component_type(reader)?;
        unseen(ty, &mut seen)?;
        let refused = |reason: &str, at: usize| {
            let name = component_name(ty).unwrap_or_default();
            Fault::with(MALFORMED, &[name, reason]).at(at)
        };
        if removal {
            reader.forget_hint();
            components = components
                .excluding(ty)
                .map_err(|error| refused(&error.to_string(), start))?;
            reader.skip_blanks();
        } else {
            reader.skip_blanks();
            hint_mark(reader, &["="]);
            reader.expect('=')?;
            reader.forget_hint();
            reader.skip_blanks();
            let start = reader.at();
            let value = tag(reader)?;
            components = admit(ty, &value)
                .and_then(|bytes| {
                    components
                        .with(ty, bytes)
                        .map_err(|error| error.to_string())
                })
                .map_err(|reason| {
                    reader.seek(start);
                    refused(&reason, start)
                })?;
            reader.skip_blanks();
        }
        hint_mark(reader, &[",", "]"]);
        if !reader.accept(',') {
            break;
        }
        reader.skip_blanks();
        hint_components(reader, false);
        if reader.at_end() {
            return Err(reader.fault(EXPECTED, &[]));
        }
    }
    reader.expect(']')?;
    Ok(components)
}

pub fn item_test(reader: &mut Reader) -> Reading<ItemTest> {
    let start = reader.at();
    let rest = reader.rest();
    reader.hint(start, || {
        let mut options =
            suggest::resources(rest, "", registry_names(ITEM_REGISTRY).unwrap_or_default());
        if rest.is_empty() {
            options.extend(["#", "*"].map(Completion::plain));
        } else if rest.starts_with('#') {
            options.extend(suggest::resources(rest, "#", tag_names(ITEM_REGISTRY)));
        }
        options
    });
    let kind = item_kind(reader)?;
    hint_mark(reader, &["["]);
    let after = reader.at();
    reader.skip_blanks();
    let mut clauses = Vec::new();
    if reader.accept('[') {
        hint_tests(reader, true);
        if closes(reader) {
            reader.forget_hint();
        } else {
            loop {
                clauses.push(clause_group(reader)?);
                if !take(reader, ',') {
                    break;
                }
                hint_tests(reader, false);
            }
            if !closes(reader) {
                return Err(expected(reader, "|"));
            }
            reader.forget_hint();
        }
    } else {
        reader.seek(after);
    }
    Ok(ItemTest { kind, clauses })
}

fn expected(reader: &mut Reader, literal: &str) -> Fault {
    reader.skip_blanks();
    Fault::literal(literal).at(reader.at())
}

fn take(reader: &mut Reader, mark: char) -> bool {
    let start = reader.at();
    reader.skip_blanks();
    let taken = reader.accept(mark);
    if !taken {
        reader.seek(start);
    }
    taken
}

fn closes(reader: &mut Reader) -> bool {
    take(reader, ']')
}

fn item_kind(reader: &mut Reader) -> Reading<ItemKind> {
    if reader.accept('*') {
        return Ok(ItemKind::Any);
    }
    if reader.accept('#') {
        let tag = spaced_identifier(reader)?;
        return match tag_ids(ITEM_REGISTRY, &tag) {
            Some(items) => Ok(ItemKind::Tagged { tag, items }),
            None => Err(reader.fault("arguments.item.tag.unknown", &[&tag])),
        };
    }
    let name = spaced_identifier(reader)?;
    match item_id_of_name(&name) {
        Some(item) => Ok(ItemKind::One(item)),
        None => Err(reader.fault(UNKNOWN_ITEM, &[&name])),
    }
}

fn spaced_identifier(reader: &mut Reader) -> Reading<String> {
    reader.skip_blanks();
    let start = reader.at();
    if !reader.peek().is_some_and(super::names::is_identifier_char) {
        return Err(reader.fault(INVALID_ID, &[]));
    }
    identifier(reader).map_err(|fault| fault.at(start))
}

fn hint_tests(reader: &mut Reader, closes: bool) {
    let at = reader.at();
    let rest = reader.rest();
    reader.hint(at, || {
        let mut options = suggest::resources(rest, "", component_names().chain([COUNT]));
        if rest.is_empty() {
            options.push(Completion::plain("!"));
            if closes {
                options.push(Completion::plain("]"));
            }
        }
        options
    });
}

fn clause_group(reader: &mut Reader) -> Reading<Vec<ItemClause>> {
    let mut group = Vec::new();
    loop {
        let negated = take(reader, '!');
        if negated {
            hint_tests(reader, false);
        }
        let check = item_check(reader)?;
        group.push(ItemClause { negated, check });
        if !take(reader, '|') {
            return Ok(group);
        }
        hint_tests(reader, false);
    }
}

fn item_check(reader: &mut Reader) -> Reading<ItemCheck> {
    let name = spaced_identifier(reader)?;
    let stored = component_type_id(&name).filter(|_| !UNSTORED.contains(&name.as_str()));
    let predicate = static_registry_id(COMPONENT_PREDICATE_TYPE_REGISTRY, &name).is_some();
    if component_type_id(&name).is_none() && name != COUNT {
        return Err(reader.fault(UNKNOWN, &[&name]));
    }
    hint_mark(reader, &["=", "~", ",", "|", "]"]);
    if (stored.is_some() || name == COUNT) && take(reader, '=') {
        reader.forget_hint();
        return exact_check(reader, &name, stored);
    }
    if take(reader, '~') {
        reader.forget_hint();
        return matching_check(reader, &name, predicate);
    }
    let after = reader.at();
    reader.skip_blanks();
    let complete = matches!(reader.peek(), Some(',' | '|' | ']'));
    reader.seek(after);
    match stored {
        _ if !complete => {
            let literal = if stored.is_some() || name == COUNT {
                "="
            } else {
                "~"
            };
            Err(expected(reader, literal))
        }
        Some(ty) => Ok(ItemCheck::Present(ty)),
        None if name == COUNT => Ok(ItemCheck::Count(Bounds::default())),
        None => Err(expected(reader, "~")),
    }
}

fn test_value(reader: &mut Reader) -> Reading<Tag> {
    reader.skip_blanks();
    tag(reader)
}

fn exact_check(reader: &mut Reader, name: &str, ty: Option<i32>) -> Reading<ItemCheck> {
    let value = test_value(reader)?;
    let read = match ty {
        Some(ty) => admit(ty, &value).map(|bytes| ItemCheck::Equal(ty, bytes)),
        None => amount(&value).map(ItemCheck::Count),
    };
    read.map_err(|reason| reader.fault(MALFORMED, &[name, &reason]))
}

fn matching_check(reader: &mut Reader, name: &str, predicate: bool) -> Reading<ItemCheck> {
    let value = test_value(reader)?;
    if name == COUNT {
        return amount(&value)
            .map(ItemCheck::Count)
            .map_err(|reason| reader.fault(MALFORMED_TEST, &[name, &reason]));
    }
    let known = component_type_id(name).and_then(component_name);
    match admit_predicate(name, predicate, &value) {
        Ok(()) => Ok(ItemCheck::Matching(known.unwrap_or_default(), value)),
        Err(reason) => Err(reader.fault(MALFORMED_TEST, &[name, &reason])),
    }
}

fn amount(value: &Tag) -> Result<Bounds<i32>, String> {
    let number = |tag: &Tag| tag.as_i32().ok_or_else(|| "Not a number".to_owned());
    match value {
        Tag::Compound(range) => Ok(Bounds {
            min: range.get("min").map(number).transpose()?,
            max: range.get("max").map(number).transpose()?,
        }),
        value => {
            let exact = value.as_i32().ok_or_else(|| {
                format!(
                    "Failed to parse either. First: Not a map: {}; Second: Not a number",
                    super::snbt::write(value)
                )
            })?;
            Ok(Bounds {
                min: Some(exact),
                max: Some(exact),
            })
        }
    }
}
