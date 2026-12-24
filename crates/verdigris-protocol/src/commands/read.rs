use super::block::{block_state, block_test};
use super::error::Fault;
use super::item::{item_input, item_test};
use super::message::message;
use super::names::{chosen, identifier, is_identifier_char, resource, resource_or_tag};
use super::numbers::{self, boolean, bounds, ticks};
use super::path::path;
use super::position::{angle, block_position, column, flat_position, position, rotation};
use super::reader::{Reader, Reading};
use super::selector::{Scope, Selector, selector};
use super::slots::{slot_numbers, slot_source};
use super::snbt::{compound, lenient_uuid, tag};
use super::suggest;
use super::tree::{Argument, Phrase, Properties};
use super::value::{Holder, Named, Value};
use crate::gamemode::GameMode;
use crate::nbtfile::Tag;
use crate::text_reason::check_text;

pub const COLOR_NAMES: [&str; 17] = [
    "black",
    "dark_blue",
    "dark_green",
    "dark_aqua",
    "dark_red",
    "dark_purple",
    "gold",
    "gray",
    "dark_gray",
    "blue",
    "green",
    "aqua",
    "red",
    "light_purple",
    "yellow",
    "white",
    "reset",
];
const MODES: [&str; 4] = ["survival", "creative", "adventure", "spectator"];
const OPERATIONS: [&str; 9] = ["=", "+=", "-=", "*=", "/=", "%=", "<", ">", "><"];
const MIRRORS: [&str; 3] = ["none", "left_right", "front_back"];
const ROTATIONS: [&str; 4] = ["none", "clockwise_90", "180", "counterclockwise_90"];
const HEIGHTMAPS: [&str; 4] = [
    "world_surface",
    "motion_blocking",
    "motion_blocking_no_leaves",
    "ocean_floor",
];
const DIMENSIONS: [&str; 3] = [
    "minecraft:overworld",
    "minecraft:the_end",
    "minecraft:the_nether",
];
const DISPLAY_SLOTS: [&str; 3] = ["list", "sidebar", "below_name"];
const TEAM_SIDEBAR: &str = "sidebar.team.";
const SHORT_HEX: usize = 3;
const LONG_HEX: usize = 6;

pub fn read(reader: &mut Reader, argument: &Argument, selectors: bool) -> Reading<Value> {
    let registry = match &argument.properties {
        Properties::Registry(registry) => registry.as_str(),
        _ => "",
    };
    let kind = argument.kind.split_once(':').map_or("", |(_, kind)| kind);
    Ok(match kind {
        "bool" => Value::Flag(boolean(reader)?),
        "integer" | "long" | "float" | "double" => numbers::read(reader, &argument.properties)?,
        "string" => Value::Text(phrase(reader, &argument.properties)?),
        "time" => match argument.properties {
            Properties::Ticks(min) => Value::Ticks(ticks(reader, min)?),
            _ => Value::Ticks(ticks(reader, 0)?),
        },
        "entity" => Value::Targets(entity(reader, &argument.properties, selectors)?),
        "game_profile" => Value::Targets(profile(reader, selectors)?),
        "score_holder" => Value::Holder(holder(reader, &argument.properties, selectors)?),
        "block_pos" => Value::Position(block_position(reader)?),
        "column_pos" => Value::Position(column(reader)?),
        "vec3" => Value::Position(position(reader)?),
        "vec2" => Value::Position(flat_position(reader)?),
        "rotation" => Value::Rotation(rotation(reader)?),
        "angle" => Value::Angle(angle(reader)?),
        "block_state" => Value::Block(block_state(reader)?),
        "block_predicate" => Value::BlockTest(block_test(reader)?),
        "item_stack" => Value::Item(item_input(reader)?),
        "item_predicate" => Value::ItemTest(item_test(reader)?),
        "team_color" => named(reader, &COLOR_NAMES, "argument.color.invalid")?,
        "hex_color" => Value::Color(hex(reader)?),
        "component" => Value::Component(component(reader)?),
        "message" => Value::Message(message(reader, selectors)?),
        "nbt_compound_tag" | "style" => Value::Nbt(Tag::Compound(compound(reader)?)),
        "nbt_tag" => Value::Nbt(tag(reader)?),
        "nbt_path" => Value::Path(path(reader)?),
        "objective" | "team" => Value::Text(reader.word().to_owned()),
        "operation" => operation(reader)?,
        "entity_anchor" => anchor(reader)?,
        "swizzle" => axes(reader)?,
        "gamemode" => mode(reader)?,
        "scoreboard_slot" => display_slot(reader)?,
        "item_slot" => Value::Slots(slot_numbers(reader, true)?),
        "item_slots" => Value::Slots(slot_numbers(reader, false)?),
        "slot_source" => slot_source(reader)?,
        "int_range" => Value::Whole(bounds(reader, "int", true)?),
        "float_range" => Value::Decimal(bounds(reader, "double", true)?),
        "template_mirror" => chosen(reader, &MIRRORS)?,
        "template_rotation" => chosen(reader, &ROTATIONS)?,
        "heightmap" => chosen(reader, &HEIGHTMAPS)?,
        "dimension" => {
            let at = reader.at();
            let rest = reader.rest();
            reader.hint(at, || suggest::resources(rest, "", DIMENSIONS));
            Value::Text(identifier(reader)?)
        }
        "resource" => Value::Resource(Named {
            tag: false,
            name: resource(reader, registry)?,
        }),
        "resource_or_tag" => Value::Resource(resource_or_tag(reader, registry, true)?),
        "resource_or_tag_key" => Value::Resource(resource_or_tag(reader, registry, false)?),
        "function" => {
            let tag = reader.accept('#');
            let name = identifier(reader)?;
            Value::Resource(Named { tag, name })
        }
        "resource_key" => {
            let at = reader.at();
            let rest = reader.rest();
            reader.hint(at, || {
                let names = super::names::registry_names(registry).unwrap_or_default();
                suggest::resources(rest, "", names)
            });
            Value::Text(identifier(reader)?)
        }
        "resource_location" => Value::Text(identifier(reader)?),
        "uuid" => Value::Uuid(uuid(reader)?),
        _ => opaque(reader)?,
    })
}

fn phrase(reader: &mut Reader, properties: &Properties) -> Reading<String> {
    match properties {
        Properties::Text(Phrase::Quotable) => reader.text(),
        Properties::Text(Phrase::Greedy) => Ok(reader.everything().to_owned()),
        _ => Ok(reader.word().to_owned()),
    }
}

fn entity(reader: &mut Reader, properties: &Properties, allowed: bool) -> Reading<Selector> {
    let chosen = selector(reader, allowed)?;
    let (single, players) = match properties {
        Properties::Targets { single, players } => (*single, *players),
        _ => (false, false),
    };
    if single && chosen.limit() > 1 {
        let key = if players {
            "argument.player.toomany"
        } else {
            "argument.entity.toomany"
        };
        reader.seek(0);
        return Err(reader.fault(key, &[]));
    }
    if players && !chosen.only_players() && !chosen.is_myself() {
        reader.seek(0);
        return Err(reader.fault("argument.player.entities", &[]));
    }
    Ok(chosen)
}

fn profile(reader: &mut Reader, allowed: bool) -> Reading<Selector> {
    if !reader.follows('@') {
        return Ok(Selector::Name(reader.until_space().to_owned()));
    }
    let chosen = selector(reader, allowed)?;
    if !chosen.only_players() {
        return Err(reader.fault("argument.player.entities", &[]));
    }
    Ok(chosen)
}

fn holder(reader: &mut Reader, properties: &Properties, allowed: bool) -> Reading<Holder> {
    if reader.follows('@') {
        let chosen = selector(reader, allowed)?;
        let single = matches!(properties, Properties::Targets { single: true, .. });
        if single && chosen.limit() > 1 {
            return Err(reader.fault("argument.entity.toomany", &[]));
        }
        return Ok(Holder::Chosen(chosen));
    }
    let name = reader.until_space();
    Ok(match name {
        "*" => Holder::Everyone,
        name => Holder::Name(name.to_owned()),
    })
}

fn named(reader: &mut Reader, names: &[&str], key: &str) -> Reading<Value> {
    let word = reader.word();
    if names.contains(&word) {
        return Ok(Value::Text(word.to_owned()));
    }
    Err(reader.fault(key, &[word]))
}

fn hex(reader: &mut Reader) -> Reading<i32> {
    let word = reader.word();
    let doubled = |digit: char| [digit, digit];
    let digits: String = match word.chars().count() {
        SHORT_HEX => word.chars().flat_map(doubled).collect(),
        LONG_HEX => word.to_owned(),
        _ => return Err(reader.fault("argument.hexcolor.invalid", &[word])),
    };
    i32::from_str_radix(&digits, 16).map_err(|_| {
        let width = word.len() / 3;
        let wrong = word.char_indices().find(|(_, c)| !c.is_ascii_hexdigit());
        let at = wrong.map_or(0, |(index, _)| index);
        let part = &word[at / width * width..at / width * width + width];
        let reason = format!("Error at index {} in: \"{part}\"", at % width);
        Fault::dispatched(reason).at(reader.at())
    })
}

fn component(reader: &mut Reader) -> Reading<Tag> {
    let start = reader.at();
    let value = tag(reader)?;
    match check_text(&value) {
        Ok(()) => Ok(value),
        Err(reason) => {
            reader.seek(start);
            Err(reader.fault("argument.component.invalid", &[&reason]))
        }
    }
}

fn operation(reader: &mut Reader) -> Reading<Value> {
    let at = reader.at();
    let rest = reader.rest();
    reader.hint(at, || suggest::matching(rest, OPERATIONS));
    let word = reader.until_space();
    if OPERATIONS.contains(&word) {
        return Ok(Value::Text(word.to_owned()));
    }
    Err(Fault::new("arguments.operation.invalid"))
}

fn anchor(reader: &mut Reader) -> Reading<Value> {
    let start = reader.at();
    let rest = reader.rest();
    reader.hint(start, || suggest::matching(rest, ["feet", "eyes"]));
    match reader.word() {
        "feet" => Ok(Value::Eyes(false)),
        "eyes" => Ok(Value::Eyes(true)),
        other => {
            reader.seek(start);
            Err(reader.fault("argument.anchor.invalid", &[other]))
        }
    }
}

fn axes(reader: &mut Reader) -> Reading<Value> {
    let mut axes = [false; 3];
    while reader.peek().is_some_and(|next| next != ' ') {
        let index = match reader.take() {
            Some('x') => 0,
            Some('y') => 1,
            Some('z') => 2,
            _ => return Err(reader.fault("arguments.swizzle.invalid", &[])),
        };
        if axes[index] {
            return Err(reader.fault("arguments.swizzle.invalid", &[]));
        }
        axes[index] = true;
    }
    Ok(Value::Axes(axes))
}

fn mode(reader: &mut Reader) -> Reading<Value> {
    let at = reader.at();
    let rest = reader.rest();
    reader.hint(at, || suggest::matching(rest, MODES));
    let word = reader.word();
    match GameMode::parse(word) {
        Some(mode) => Ok(Value::Mode(mode)),
        None => Err(reader.fault("argument.gamemode.invalid", &[word])),
    }
}

fn display_slot(reader: &mut Reader) -> Reading<Value> {
    let at = reader.at();
    let rest = reader.rest();
    let teams = COLOR_NAMES.iter().filter(|name| **name != "reset");
    let teams: Vec<String> = teams.map(|name| format!("{TEAM_SIDEBAR}{name}")).collect();
    reader.hint(at, || {
        let names = teams.iter().map(String::as_str);
        suggest::matching(rest, names.chain(DISPLAY_SLOTS))
    });
    let word = reader.word();
    if DISPLAY_SLOTS.contains(&word) || teams.iter().any(|team| team == word) {
        return Ok(Value::Text(word.to_owned()));
    }
    Err(reader.fault("argument.scoreboardDisplaySlot.invalid", &[word]))
}

fn uuid(reader: &mut Reader) -> Reading<u128> {
    let start = reader.at();
    let text = reader.take_while(|c| c.is_ascii_hexdigit() || c == '-');
    lenient_uuid(text).ok_or_else(|| {
        reader.seek(start);
        reader.fault("argument.uuid.invalid", &[])
    })
}

fn opaque(reader: &mut Reader) -> Reading<Value> {
    let start = reader.at();
    let inline = reader
        .peek()
        .is_some_and(|c| matches!(c, '{' | '[' | '"' | '\'' | '-' | '.') || c.is_ascii_digit());
    if inline {
        tag(reader)?;
    } else {
        reader.accept('#');
        reader.take_while(|c| is_identifier_char(c) || matches!(c, '*' | '?'));
        if reader.follows('{') {
            compound(reader)?;
        }
    }
    if reader.at() == start {
        reader.until_space();
    }
    Ok(Value::Opaque(reader.since(start).to_owned()))
}

impl Selector {
    pub fn is_everyone(&self) -> bool {
        matches!(self, Selector::Filter(filter) if filter.scope == Scope::Players)
    }
}
