use std::ops::RangeInclusive;

use super::names::identifier;
use super::reader::{Reader, Reading};
use super::snbt::tag;
use super::suggest;
use super::value::Value;

const NO_SUCH_ELEMENT: &str = "argument.resource_or_id.no_such_element";
const SLOT_SOURCES: &str = "minecraft:slot_source";

const SINGLE: [(&str, i32); 12] = [
    ("contents", 0),
    ("weapon", 98),
    ("weapon.mainhand", 98),
    ("weapon.offhand", 99),
    ("armor.feet", 100),
    ("armor.legs", 101),
    ("armor.chest", 102),
    ("armor.head", 103),
    ("armor.body", 105),
    ("saddle", 106),
    ("horse.chest", 499),
    ("player.cursor", 499),
];
const SERIES: [(&str, RangeInclusive<i32>); 7] = [
    ("container", 0..=53),
    ("hotbar", 0..=8),
    ("inventory", 9..=35),
    ("enderchest", 200..=226),
    ("mob.inventory", 300..=307),
    ("horse", 500..=514),
    ("player.crafting", 500..=503),
];
const WEAPONS: [i32; 2] = [98, 99];
const ARMOR: [i32; 5] = [100, 101, 102, 103, 105];

pub fn slots_named(name: &str) -> Option<Vec<i32>> {
    if let Some((_, slot)) = SINGLE.iter().find(|(known, _)| *known == name) {
        return Some(vec![*slot]);
    }
    let (series, index) = name.rsplit_once('.')?;
    if index == "*" {
        return match series {
            "weapon" => Some(WEAPONS.to_vec()),
            "armor" => Some(ARMOR.to_vec()),
            _ => range(series).map(|slots| slots.collect()),
        };
    }
    let slots = range(series)?;
    let offset: i32 = index.parse().ok()?;
    let slot = slots.start() + offset;
    (offset.to_string() == index && slots.contains(&slot)).then(|| vec![slot])
}

fn range(name: &str) -> Option<RangeInclusive<i32>> {
    let mut series = SERIES.iter();
    series
        .find(|(known, _)| *known == name)
        .map(|(_, slots)| slots.clone())
}

fn names(single: bool) -> Vec<String> {
    let mut names: Vec<String> = SINGLE.iter().map(|(name, _)| (*name).to_owned()).collect();
    for (series, slots) in &SERIES {
        let count = slots.end() - slots.start();
        names.extend((0..=count).map(|index| format!("{series}.{index}")));
        if !single {
            names.push(format!("{series}.*"));
        }
    }
    if !single {
        names.extend(["weapon.*", "armor.*"].map(str::to_owned));
    }
    names
}

pub fn slot_source(reader: &mut Reader) -> Reading<Value> {
    reader.skip_blanks();
    if reader.follows('{') || reader.follows('[') {
        let start = reader.at();
        tag(reader)?;
        return Ok(Value::Opaque(reader.since(start).to_owned()));
    }
    let start = reader.at();
    let rest = reader.rest();
    reader.hint(start, || {
        suggest::matching(rest, names(false).iter().map(String::as_str))
    });
    let name = reader.until_space();
    if let Some(slots) = slots_named(name) {
        return Ok(Value::Slots(slots));
    }
    reader.seek(start);
    let name = identifier(reader)?;
    Err(reader.fault(NO_SUCH_ELEMENT, &[&name, SLOT_SOURCES]))
}

pub fn slot_numbers(reader: &mut Reader, single: bool) -> Reading<Vec<i32>> {
    let at = reader.at();
    let rest = reader.rest();
    reader.hint(at, || {
        suggest::matching(rest, names(single).iter().map(String::as_str))
    });
    let name = reader.until_space();
    match slots_named(name) {
        Some(slots) if single && slots.len() > 1 => {
            Err(reader.fault("slot.only_single_allowed", &[name]))
        }
        Some(slots) => Ok(slots),
        None => Err(reader.fault("slot.unknown", &[name])),
    }
}
