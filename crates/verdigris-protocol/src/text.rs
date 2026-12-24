use crate::blocks::item_name_of_id;
use crate::clientbound::write_nbt_network_string;
use crate::combat_tables::combat_traits;
use crate::component_nbt::component_to_nbt;
use crate::component_shape::{component_name, component_type_id};
use crate::components::ItemComponents;
use crate::nbtfile::{Compound, Tag, decode_network_nbt, encode_network_nbt};
use crate::primitives::{write_f32, write_f64, write_i32, write_i64};

pub use crate::play::packet_ids::clientbound::SYSTEM_CHAT;

const TAG_END: u8 = 0x00;
const TAG_BYTE: u8 = 0x01;
const TAG_INT: u8 = 0x03;
const TAG_LONG: u8 = 0x04;
const TAG_FLOAT: u8 = 0x05;
const TAG_DOUBLE: u8 = 0x06;
const TAG_STRING: u8 = 0x08;
const TAG_LIST: u8 = 0x09;
const TAG_COMPOUND: u8 = 0x0A;
const TAG_INT_ARRAY: u8 = 0x0B;

const MAX_TEXT_DEPTH: usize = 16;
const CUSTOM_NAME: &str = "minecraft:custom_name";
const ENCHANTMENTS: &str = "minecraft:enchantments";
const SHOWN: [&str; 5] = [
    "minecraft:damage",
    "minecraft:enchantment_glint_override",
    ENCHANTMENTS,
    "minecraft:max_damage",
    "minecraft:unbreakable",
];
const COLORS: [&str; 16] = [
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
];

#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    Text(String),
    Translatable { key: String, args: Vec<Arg> },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Arg {
    Str(String),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Comp(Box<Component>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClickEvent {
    pub action: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum HoverEvent {
    ShowText(Box<Component>),
    ShowEntity {
        id: String,
        uuid: u128,
        name: Box<Component>,
    },
    ShowItem {
        id: String,
        count: Option<i32>,
        components: Compound,
    },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Style {
    pub color: Option<String>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underlined: Option<bool>,
    pub strikethrough: Option<bool>,
    pub obfuscated: Option<bool>,
    pub insertion: Option<String>,
    pub click: Option<ClickEvent>,
    pub hover: Option<HoverEvent>,
}

impl Style {
    pub fn is_empty(&self) -> bool {
        self.color.is_none()
            && self.bold.is_none()
            && self.italic.is_none()
            && self.underlined.is_none()
            && self.strikethrough.is_none()
            && self.obfuscated.is_none()
            && self.insertion.is_none()
            && self.click.is_none()
            && self.hover.is_none()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Component {
    pub content: Content,
    pub style: Style,
    pub extra: Vec<Component>,
}

impl Component {
    pub fn text(value: impl Into<String>) -> Self {
        Component {
            content: Content::Text(value.into()),
            style: Style::default(),
            extra: Vec::new(),
        }
    }

    pub fn translate(key: impl Into<String>) -> Self {
        Component {
            content: Content::Translatable {
                key: key.into(),
                args: Vec::new(),
            },
            style: Style::default(),
            extra: Vec::new(),
        }
    }

    pub fn color(mut self, color: impl Into<String>) -> Self {
        self.style.color = Some(color.into());
        self
    }

    pub fn from_nbt(tag: &Tag) -> Option<Self> {
        read_component(tag, MAX_TEXT_DEPTH)
    }

    fn to_nbt(&self) -> Option<Tag> {
        let mut bytes = Vec::new();
        write_nbt(&mut bytes, self);
        decode_network_nbt(&mut bytes.as_slice()).ok()
    }

    pub fn with(mut self, arg: Arg) -> Self {
        if let Content::Translatable { args, .. } = &mut self.content {
            args.push(arg);
        }
        self
    }
}

pub fn root_tag_type(component: &Component) -> u8 {
    match &component.content {
        Content::Text(_) if component.style.is_empty() && component.extra.is_empty() => TAG_STRING,
        _ => TAG_COMPOUND,
    }
}

pub fn write_nbt(buf: &mut Vec<u8>, component: &Component) {
    buf.push(root_tag_type(component));
    write_component_payload(buf, component);
}

pub fn system_chat_payload(component: &Component, overlay: bool) -> Vec<u8> {
    let mut payload = Vec::new();
    write_nbt(&mut payload, component);
    payload.push(u8::from(overlay));
    payload
}

pub fn player_display_name(name: &str, uuid: u128) -> Component {
    Component {
        content: Content::Text(name.to_owned()),
        style: Style {
            insertion: Some(name.to_owned()),
            click: Some(ClickEvent {
                action: "suggest_command".to_owned(),
                value: format!("/tell {name} "),
            }),
            hover: Some(HoverEvent::ShowEntity {
                id: "minecraft:player".to_owned(),
                uuid,
                name: Box::new(Component::text(name)),
            }),
            ..Style::default()
        },
        extra: Vec::new(),
    }
}

pub const OVERWORLD_DIMENSION_ID: &str = "minecraft:overworld";

pub fn time_set_absolute_message(time: i32) -> Component {
    Component::translate("commands.time.set.absolute")
        .with(Arg::Str(OVERWORLD_DIMENSION_ID.to_owned()))
        .with(Arg::Int(time))
}

pub fn time_set_marker_message(marker: &str) -> Component {
    Component::translate("commands.time.set.time_marker")
        .with(Arg::Str(OVERWORLD_DIMENSION_ID.to_owned()))
        .with(Arg::Str(marker.to_owned()))
}

pub fn time_already_at_marker_message(marker: &str) -> Component {
    Component::translate("commands.time.set.already_at_time_marker")
        .with(Arg::Str(OVERWORLD_DIMENSION_ID.to_owned()))
        .with(Arg::Str(marker.to_owned()))
}

pub fn weather_set_message(kind: &str) -> Component {
    Component::translate(format!("commands.weather.set.{kind}"))
}

pub fn item_name_translation_key(name: &str) -> String {
    let path = name.rsplit_once(':').map_or(name, |(_, path)| path);
    let places = crate::blocks::item_id_of_name(name)
        .map(crate::blocks::item_places_block)
        .unwrap_or(false);
    if places {
        format!("block.minecraft.{path}")
    } else {
        format!("item.minecraft.{path}")
    }
}

pub fn item_component(name: &str, count: i32) -> Component {
    let inner = Component::translate(item_name_translation_key(name));
    Component {
        content: Content::Translatable {
            key: "chat.square_brackets".to_owned(),
            args: vec![Arg::Comp(Box::new(inner))],
        },
        style: Style {
            color: Some("white".to_owned()),
            hover: Some(HoverEvent::ShowItem {
                id: name.to_owned(),
                count: if count == 1 { None } else { Some(count) },
                components: Compound::new(),
            }),
            ..Style::default()
        },
        extra: Vec::new(),
    }
}

pub fn named_item_component(
    item: i32,
    count: i32,
    components: &ItemComponents,
) -> Option<Component> {
    let value = |name: &str| components.get(component_type_id(name)?);
    let name = component_to_nbt(component_type_id(CUSTOM_NAME)?, value(CUSTOM_NAME)?)?;
    let name = Component::from_nbt(&name)?;
    let mut shown = Compound::new();
    for (ty, bytes) in components.added() {
        let kept = component_name(ty).filter(|name| SHOWN.contains(name));
        if let Some((name, tag)) = kept.zip(component_to_nbt(ty, bytes)) {
            shown.set(name, tag);
        }
    }
    shown.set(CUSTOM_NAME, name.to_nbt()?);
    let rarity = combat_traits(item, components).rarity;
    let enchanted = value(ENCHANTMENTS).is_some_and(|levels| levels.first() != Some(&0));
    let rarity = if enchanted {
        rarity.enchanted()
    } else {
        rarity
    };
    let label = Component {
        content: Content::Text(String::new()),
        style: Style {
            italic: Some(true),
            ..Style::default()
        },
        extra: vec![name],
    };
    let mut brackets = Component::translate("chat.square_brackets")
        .color(rarity.color())
        .with(Arg::Comp(Box::new(label)));
    brackets.style.hover = Some(HoverEvent::ShowItem {
        id: item_name_of_id(item)?.to_owned(),
        count: (count != 1).then_some(count),
        components: shown,
    });
    Some(brackets)
}

fn is_color(name: &str) -> bool {
    let digits = name.strip_prefix('#');
    COLORS.contains(&name)
        || digits.is_some_and(|digits| {
            digits.len() == 6 && digits.bytes().all(|digit| digit.is_ascii_hexdigit())
        })
}

fn read_all(tags: &[Tag], depth: usize) -> Option<Vec<Component>> {
    tags.iter().map(|tag| read_component(tag, depth)).collect()
}

fn read_component(tag: &Tag, depth: usize) -> Option<Component> {
    let depth = depth.checked_sub(1)?;
    if let Some(text) = tag.as_text() {
        return Some(Component::text(text));
    }
    if let Some(parts) = tag.as_list() {
        let mut parts = read_all(parts, depth)?.into_iter();
        let mut first = parts.next()?;
        first.extra.extend(parts);
        return Some(first);
    }
    let fields = tag.as_compound()?;
    if let Some(inner) = fields.get("") {
        return read_component(inner, depth);
    }
    let text = |name: &str| fields.get(name).and_then(Tag::as_text);
    let list = |name: &str| {
        let tags = fields.get(name).map_or(Some(&[][..]), Tag::as_list)?;
        read_all(tags, depth)
    };
    let flag = |name: &str| fields.get(name).and_then(Tag::as_i32).map(|set| set != 0);
    let content = match (text("text"), text("translate")) {
        (Some(value), _) => Content::Text(value),
        (None, Some(key)) => Content::Translatable {
            key,
            args: list("with")?
                .into_iter()
                .map(|arg| Arg::Comp(Box::new(arg)))
                .collect(),
        },
        (None, None) => return None,
    };
    Some(Component {
        content,
        style: Style {
            color: text("color").filter(|name| is_color(name)),
            bold: flag("bold"),
            italic: flag("italic"),
            underlined: flag("underlined"),
            strikethrough: flag("strikethrough"),
            obfuscated: flag("obfuscated"),
            ..Style::default()
        },
        extra: list("extra")?,
    })
}

fn write_component_payload(buf: &mut Vec<u8>, component: &Component) {
    if root_tag_type(component) == TAG_STRING {
        if let Content::Text(value) = &component.content {
            write_nbt_network_string(value, buf);
        }
        return;
    }

    match &component.content {
        Content::Text(value) => write_string_entry(buf, "text", value),
        Content::Translatable { key, .. } => write_string_entry(buf, "translate", key),
    }

    write_style(buf, &component.style);

    if let Content::Translatable { args, .. } = &component.content
        && !args.is_empty()
    {
        write_entry_header(buf, TAG_LIST, "with");
        write_arg_list(buf, args);
    }

    if !component.extra.is_empty() {
        write_entry_header(buf, TAG_LIST, "extra");
        write_component_list(buf, &component.extra);
    }

    buf.push(TAG_END);
}

fn write_style(buf: &mut Vec<u8>, style: &Style) {
    if let Some(color) = &style.color {
        write_string_entry(buf, "color", color);
    }
    write_bool_flag(buf, "bold", style.bold);
    write_bool_flag(buf, "italic", style.italic);
    write_bool_flag(buf, "underlined", style.underlined);
    write_bool_flag(buf, "strikethrough", style.strikethrough);
    write_bool_flag(buf, "obfuscated", style.obfuscated);
    if let Some(insertion) = &style.insertion {
        write_string_entry(buf, "insertion", insertion);
    }
    if let Some(click) = &style.click {
        write_entry_header(buf, TAG_COMPOUND, "click_event");
        write_click_event(buf, click);
    }
    if let Some(hover) = &style.hover {
        write_entry_header(buf, TAG_COMPOUND, "hover_event");
        write_hover_event(buf, hover);
    }
}

fn write_click_event(buf: &mut Vec<u8>, click: &ClickEvent) {
    write_string_entry(buf, "action", &click.action);
    let field = match click.action.as_str() {
        "suggest_command" | "run_command" => "command",
        "open_url" => "url",
        _ => "value",
    };
    write_string_entry(buf, field, &click.value);
    buf.push(TAG_END);
}

fn write_hover_event(buf: &mut Vec<u8>, hover: &HoverEvent) {
    match hover {
        HoverEvent::ShowText(component) => {
            write_string_entry(buf, "action", "show_text");
            write_entry_header(buf, root_tag_type(component), "value");
            write_component_payload(buf, component);
        }
        HoverEvent::ShowEntity { id, uuid, name } => {
            write_string_entry(buf, "action", "show_entity");
            write_string_entry(buf, "id", id);
            write_entry_header(buf, TAG_INT_ARRAY, "uuid");
            write_uuid_int_array(buf, *uuid);
            write_entry_header(buf, root_tag_type(name), "name");
            write_component_payload(buf, name);
        }
        HoverEvent::ShowItem {
            id,
            count,
            components,
        } => {
            write_string_entry(buf, "action", "show_item");
            write_string_entry(buf, "id", id);
            if let Some(count) = count {
                write_entry_header(buf, TAG_INT, "count");
                write_i32(*count, buf);
            }
            write_components(buf, components);
        }
    }
    buf.push(TAG_END);
}

fn write_components(buf: &mut Vec<u8>, components: &Compound) {
    if components.is_empty() {
        return;
    }
    let mut encoded = Vec::new();
    let tag = Tag::Compound(components.clone());
    if encode_network_nbt(&tag, MAX_TEXT_DEPTH, &mut encoded).is_ok() {
        write_entry_header(buf, TAG_COMPOUND, "components");
        buf.extend_from_slice(&encoded[1..]);
    }
}

fn write_uuid_int_array(buf: &mut Vec<u8>, uuid: u128) {
    write_i32(4, buf);
    write_i32((uuid >> 96) as i32, buf);
    write_i32((uuid >> 64) as i32, buf);
    write_i32((uuid >> 32) as i32, buf);
    write_i32(uuid as i32, buf);
}

enum ListItem<'a> {
    Str(&'a str),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Comp(&'a Component),
}

impl ListItem<'_> {
    fn tag(&self) -> u8 {
        match self {
            ListItem::Str(_) => TAG_STRING,
            ListItem::Int(_) => TAG_INT,
            ListItem::Long(_) => TAG_LONG,
            ListItem::Float(_) => TAG_FLOAT,
            ListItem::Double(_) => TAG_DOUBLE,
            ListItem::Comp(component) => root_tag_type(component),
        }
    }

    fn write_payload(&self, buf: &mut Vec<u8>) {
        match self {
            ListItem::Str(value) => write_nbt_network_string(value, buf),
            ListItem::Int(value) => write_i32(*value, buf),
            ListItem::Long(value) => write_i64(*value, buf),
            ListItem::Float(value) => write_f32(*value, buf),
            ListItem::Double(value) => write_f64(*value, buf),
            ListItem::Comp(component) => write_component_payload(buf, component),
        }
    }
}

fn write_arg_list(buf: &mut Vec<u8>, args: &[Arg]) {
    let items: Vec<ListItem> = args
        .iter()
        .map(|arg| match arg {
            Arg::Str(value) => ListItem::Str(value),
            Arg::Int(value) => ListItem::Int(*value),
            Arg::Long(value) => ListItem::Long(*value),
            Arg::Float(value) => ListItem::Float(*value),
            Arg::Double(value) => ListItem::Double(*value),
            Arg::Comp(component) => ListItem::Comp(component),
        })
        .collect();
    write_list(buf, &items);
}

fn write_component_list(buf: &mut Vec<u8>, components: &[Component]) {
    let items: Vec<ListItem> = components.iter().map(ListItem::Comp).collect();
    write_list(buf, &items);
}

fn write_list(buf: &mut Vec<u8>, items: &[ListItem]) {
    let first_tag = items.first().map_or(TAG_END, ListItem::tag);
    let homogeneous = items.iter().all(|item| item.tag() == first_tag);
    if homogeneous {
        buf.push(first_tag);
        write_i32(items.len() as i32, buf);
        for item in items {
            item.write_payload(buf);
        }
    } else {
        buf.push(TAG_COMPOUND);
        write_i32(items.len() as i32, buf);
        for item in items {
            if item.tag() == TAG_COMPOUND {
                item.write_payload(buf);
            } else {
                buf.push(item.tag());
                write_nbt_network_string("", buf);
                item.write_payload(buf);
                buf.push(TAG_END);
            }
        }
    }
}

fn write_entry_header(buf: &mut Vec<u8>, tag: u8, name: &str) {
    buf.push(tag);
    write_nbt_network_string(name, buf);
}

fn write_string_entry(buf: &mut Vec<u8>, name: &str, value: &str) {
    write_entry_header(buf, TAG_STRING, name);
    write_nbt_network_string(value, buf);
}

fn write_bool_flag(buf: &mut Vec<u8>, name: &str, flag: Option<bool>) {
    if flag == Some(true) {
        write_entry_header(buf, TAG_BYTE, name);
        buf.push(0x01);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::item_id_of_name;
    use crate::component_nbt::components_from_nbt;
    use crate::nbtfile::TagList;

    fn nbt(component: &Component) -> Vec<u8> {
        let mut buf = Vec::new();
        write_nbt(&mut buf, component);
        buf
    }

    fn joined(name: &str) -> Component {
        Component::translate("multiplayer.player.joined")
            .color("yellow")
            .with(Arg::Str(name.to_owned()))
    }

    fn left(name: &str) -> Component {
        Component::translate("multiplayer.player.left")
            .color("yellow")
            .with(Arg::Str(name.to_owned()))
    }

    #[test]
    fn plain_text_falls_back_to_tag_string() {
        let component = Component::text("Bonjour");
        assert_eq!(root_tag_type(&component), TAG_STRING);
        assert_eq!(
            nbt(&component),
            vec![0x08, 0x00, 0x07, b'B', b'o', b'n', b'j', b'o', b'u', b'r']
        );
        assert_eq!(nbt(&component).len(), 10);
    }

    #[test]
    fn empty_style_and_extra_keeps_string_root() {
        let component = Component::text("x");
        assert_eq!(root_tag_type(&component), TAG_STRING);
        let styled = Component::text("x").color("white");
        assert_eq!(root_tag_type(&styled), TAG_COMPOUND);
    }

    #[test]
    fn joined_message_is_seventy_six_bytes() {
        let expected = vec![
            0x0A, 0x08, 0x00, 0x09, b't', b'r', b'a', b'n', b's', b'l', b'a', b't', b'e', 0x00,
            0x19, b'm', b'u', b'l', b't', b'i', b'p', b'l', b'a', b'y', b'e', b'r', b'.', b'p',
            b'l', b'a', b'y', b'e', b'r', b'.', b'j', b'o', b'i', b'n', b'e', b'd', 0x08, 0x00,
            0x05, b'c', b'o', b'l', b'o', b'r', 0x00, 0x06, b'y', b'e', b'l', b'l', b'o', b'w',
            0x09, 0x00, 0x04, b'w', b'i', b't', b'h', 0x08, 0x00, 0x00, 0x00, 0x01, 0x00, 0x05,
            b'A', b'l', b'i', b'c', b'e', 0x00,
        ];
        let payload = nbt(&joined("Alice"));
        assert_eq!(payload.len(), 76);
        assert_eq!(payload, expected);

        let mut body = expected.clone();
        body.push(0x00);
        assert_eq!(system_chat_payload(&joined("Alice"), false), body);
        assert_eq!(system_chat_payload(&joined("Alice"), false).len(), 77);
    }

    #[test]
    fn left_message_is_seventy_four_bytes() {
        let expected = vec![
            0x0A, 0x08, 0x00, 0x09, b't', b'r', b'a', b'n', b's', b'l', b'a', b't', b'e', 0x00,
            0x17, b'm', b'u', b'l', b't', b'i', b'p', b'l', b'a', b'y', b'e', b'r', b'.', b'p',
            b'l', b'a', b'y', b'e', b'r', b'.', b'l', b'e', b'f', b't', 0x08, 0x00, 0x05, b'c',
            b'o', b'l', b'o', b'r', 0x00, 0x06, b'y', b'e', b'l', b'l', b'o', b'w', 0x09, 0x00,
            0x04, b'w', b'i', b't', b'h', 0x08, 0x00, 0x00, 0x00, 0x01, 0x00, 0x05, b'A', b'l',
            b'i', b'c', b'e', 0x00,
        ];
        let payload = nbt(&left("Alice"));
        assert_eq!(payload.len(), 74);
        assert_eq!(payload, expected);
    }

    #[test]
    fn red_error_with_text_color_extra_is_seventy_five_bytes() {
        let message = "Impossible d'interagir avec ce bloc!";
        assert_eq!(message.len(), 36);
        let component = Component {
            content: Content::Text(String::new()),
            style: Style {
                color: Some("red".to_owned()),
                ..Style::default()
            },
            extra: vec![Component::text(message)],
        };
        let mut expected = Vec::new();
        expected.push(0x0A);
        expected.extend_from_slice(&[0x08, 0x00, 0x04, b't', b'e', b'x', b't', 0x00, 0x00]);
        expected.extend_from_slice(&[
            0x08, 0x00, 0x05, b'c', b'o', b'l', b'o', b'r', 0x00, 0x03, b'r', b'e', b'd',
        ]);
        expected.extend_from_slice(&[0x09, 0x00, 0x05, b'e', b'x', b't', b'r', b'a']);
        expected.extend_from_slice(&[0x08, 0x00, 0x00, 0x00, 0x01]);
        expected.push(0x00);
        expected.push(0x24);
        expected.extend_from_slice(message.as_bytes());
        expected.push(0x00);

        let payload = nbt(&component);
        assert_eq!(payload.len(), 75);
        assert_eq!(payload, expected);
    }

    #[test]
    fn heterogeneous_with_list_is_eighty_seven_bytes() {
        let string_arg = "Le temps du monde actuel :";
        assert_eq!(string_arg.len(), 26);
        let component = Component::translate("commands.time.query")
            .with(Arg::Str(string_arg.to_owned()))
            .with(Arg::Int(1000));

        let mut expected = Vec::new();
        expected.push(0x0A);
        expected.extend_from_slice(&[0x08, 0x00, 0x09]);
        expected.extend_from_slice(b"translate");
        expected.push(0x00);
        expected.push(0x13);
        expected.extend_from_slice(b"commands.time.query");
        expected.extend_from_slice(&[0x09, 0x00, 0x04, b'w', b'i', b't', b'h']);
        expected.push(0x0A);
        expected.extend_from_slice(&[0x00, 0x00, 0x00, 0x02]);
        expected.extend_from_slice(&[0x08, 0x00, 0x00]);
        expected.push(0x00);
        expected.push(0x1A);
        expected.extend_from_slice(string_arg.as_bytes());
        expected.push(0x00);
        expected.extend_from_slice(&[0x03, 0x00, 0x00]);
        expected.extend_from_slice(&1000i32.to_be_bytes());
        expected.push(0x00);
        expected.push(0x00);

        let payload = nbt(&component);
        assert_eq!(payload.len(), 87);
        assert_eq!(payload, expected);
    }

    #[test]
    fn weather_body_is_forty_two_bytes() {
        let key = "commands.weather.set.rain";
        assert_eq!(key.len(), 25);
        let component = Component::translate(key);
        let nbt_payload = nbt(&component);
        assert_eq!(nbt_payload.len(), 41);

        let body = system_chat_payload(&component, false);
        assert_eq!(body.len(), 42);
        assert_eq!(body[41], 0x00);
        assert_eq!(&body[..41], nbt_payload.as_slice());
    }

    #[test]
    fn time_set_absolute_body_is_eighty_seven_bytes() {
        let component = time_set_absolute_message(13000);
        let nbt_payload = nbt(&component);
        assert_eq!(nbt_payload.len(), 87);
        assert!(contains_subslice(
            &nbt_payload,
            b"commands.time.set.absolute"
        ));
        assert!(contains_subslice(&nbt_payload, b"minecraft:overworld"));

        let body = system_chat_payload(&component, false);
        assert_eq!(body.len(), 88);
        assert_eq!(body[87], 0x00);
        assert_eq!(&body[..87], nbt_payload.as_slice());
    }

    #[test]
    fn time_set_marker_message_is_homogeneous_string_list() {
        let component = time_set_marker_message("minecraft:day");
        match &component.content {
            Content::Translatable { key, args } => {
                assert_eq!(key, "commands.time.set.time_marker");
                assert_eq!(
                    args,
                    &vec![
                        Arg::Str("minecraft:overworld".to_owned()),
                        Arg::Str("minecraft:day".to_owned()),
                    ]
                );
            }
            other => panic!("contenu inattendu {other:?}"),
        }
        let payload = nbt(&component);
        assert!(contains_subslice(
            &payload,
            b"commands.time.set.time_marker"
        ));
        assert!(contains_subslice(&payload, b"minecraft:day"));
    }

    #[test]
    fn time_already_at_marker_message_keeps_marker_argument() {
        let component = time_already_at_marker_message("minecraft:day");
        let payload = nbt(&component);
        assert!(contains_subslice(
            &payload,
            b"commands.time.set.already_at_time_marker"
        ));
        assert!(contains_subslice(&payload, b"minecraft:overworld"));
        assert!(contains_subslice(&payload, b"minecraft:day"));
    }

    #[test]
    fn weather_set_message_matches_translate_key() {
        assert_eq!(
            weather_set_message("rain"),
            Component::translate("commands.weather.set.rain")
        );
        let body = system_chat_payload(&weather_set_message("rain"), false);
        assert_eq!(body.len(), 42);
    }

    #[test]
    fn mutf8_encodes_nul_and_non_ascii() {
        let component = Component::text("a\u{0}\u{e9}");
        assert_eq!(
            nbt(&component),
            vec![0x08, 0x00, 0x05, 0x61, 0xC0, 0x80, 0xC3, 0xA9]
        );
    }

    #[test]
    fn player_display_name_is_rich_with_insertion_click_and_hover() {
        let name = player_display_name("Alice", 0x0102_0304_0506_0708_090A_0B0C_0D0E_0F10);
        assert_eq!(name.content, Content::Text("Alice".to_owned()));
        assert_eq!(name.style.insertion.as_deref(), Some("Alice"));
        let click = name.style.click.as_ref().expect("clic présent");
        assert_eq!(click.action, "suggest_command");
        assert_eq!(click.value, "/tell Alice ");
        match name.style.hover.as_ref().expect("survol présent") {
            HoverEvent::ShowEntity {
                id,
                uuid,
                name: display,
            } => {
                assert_eq!(id, "minecraft:player");
                assert_eq!(*uuid, 0x0102_0304_0506_0708_090A_0B0C_0D0E_0F10);
                assert_eq!(**display, Component::text("Alice"));
            }
            other => panic!("survol inattendu: {other:?}"),
        }

        let mut buf = Vec::new();
        write_nbt(&mut buf, &name);
        assert_eq!(buf[0], TAG_COMPOUND);
    }

    #[test]
    fn item_component_diamond_is_white_square_brackets_with_item_key() {
        let component = item_component("minecraft:diamond", 5);
        assert_eq!(component.style.color.as_deref(), Some("white"));
        match &component.content {
            Content::Translatable { key, args } => {
                assert_eq!(key, "chat.square_brackets");
                assert_eq!(args.len(), 1);
                match &args[0] {
                    Arg::Comp(inner) => assert_eq!(
                        inner.content,
                        Content::Translatable {
                            key: "item.minecraft.diamond".to_owned(),
                            args: Vec::new(),
                        }
                    ),
                    other => panic!("argument inattendu {other:?}"),
                }
            }
            other => panic!("contenu inattendu {other:?}"),
        }
        match component.style.hover.as_ref().unwrap() {
            HoverEvent::ShowItem { id, count, .. } => {
                assert_eq!(id, "minecraft:diamond");
                assert_eq!(*count, Some(5));
            }
            other => panic!("survol inattendu {other:?}"),
        }
    }

    #[test]
    fn item_component_count_one_omits_count_field() {
        let component = item_component("minecraft:diamond", 1);
        match component.style.hover.as_ref().unwrap() {
            HoverEvent::ShowItem { count, .. } => assert_eq!(*count, None),
            other => panic!("survol inattendu {other:?}"),
        }
        let mut buf = Vec::new();
        write_nbt(&mut buf, &component);
        assert!(
            !contains_subslice(&buf, b"count"),
            "le champ count est absent quand count vaut 1"
        );
    }

    #[test]
    fn item_component_block_uses_block_key() {
        assert_eq!(
            item_name_translation_key("minecraft:dirt"),
            "block.minecraft.dirt"
        );
        assert_eq!(
            item_name_translation_key("minecraft:diamond"),
            "item.minecraft.diamond"
        );
    }

    fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|w| w == needle)
    }

    #[test]
    fn uuid_serialises_as_four_big_endian_ints() {
        let mut buf = Vec::new();
        write_uuid_int_array(&mut buf, 0x0000_0001_0000_0002_0000_0003_0000_0004);
        assert_eq!(
            buf,
            vec![
                0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00,
                0x00, 0x03, 0x00, 0x00, 0x00, 0x04,
            ]
        );
    }

    const NAMED_SWORD: &str = "\
        090004776974680a000000010900056578747261080000000100044c616d650800047465787400000100\
        066974616c69630100080005636f6c6f720004617175610a000b686f7665725f6576656e740a000a636f\
        6d706f6e656e74730a00166d696e6563726166743a656e6368616e746d656e74730300136d696e656372\
        6166743a73686172706e65737300000003000300106d696e6563726166743a64616d6167650000000208\
        00156d696e6563726166743a637573746f6d5f6e616d6500044c616d6500080006616374696f6e000973\
        686f775f6974656d080002696400176d696e6563726166743a6469616d6f6e645f73776f726400080009\
        7472616e736c6174650014636861742e7371756172655f627261636b65747300";

    fn unhex(text: &str) -> Vec<u8> {
        let digits = text.as_bytes().chunks(2);
        digits
            .map(|pair| u8::from_str_radix(str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    fn ordered(tag: &Tag) -> String {
        let Some(fields) = tag.as_compound() else {
            return match tag.as_list() {
                Some(items) => format!("{:?}", items.iter().map(ordered).collect::<Vec<_>>()),
                None => format!("{tag:?}"),
            };
        };
        let mut fields: Vec<String> = fields
            .iter()
            .map(|(name, value)| format!("{:?} {}", name.to_text(), ordered(value)))
            .collect();
        fields.sort();
        format!("{fields:?}")
    }

    fn sword(name: &Tag) -> ItemComponents {
        let mut stored = Compound::new();
        stored.set(CUSTOM_NAME, name.clone());
        let mut levels = Compound::new();
        levels.set("minecraft:sharpness", Tag::Int(3));
        stored.set(ENCHANTMENTS, Tag::Compound(levels));
        stored.set("minecraft:damage", Tag::Int(2));
        stored.set("minecraft:repair_cost", Tag::Int(2));
        let (components, rest) = components_from_nbt(&stored);
        assert!(rest.is_empty());
        components
    }

    #[test]
    fn objet_nomme_comme_le_serveur_officiel() {
        let id = item_id_of_name("minecraft:diamond_sword").unwrap();
        let shown = named_item_component(id, 1, &sword(&Tag::text("Lame"))).unwrap();
        let mut wanted = unhex(NAMED_SWORD);
        wanted.insert(0, TAG_COMPOUND);
        let wanted = decode_network_nbt(&mut wanted.as_slice()).unwrap();
        assert_eq!(ordered(&shown.to_nbt().unwrap()), ordered(&wanted));
        assert_eq!(named_item_component(id, 1, &ItemComponents::EMPTY), None);
    }

    #[test]
    fn nom_relu_sans_ce_qu_un_client_ne_saurait_lire() {
        let read = |fields: &[(&str, Tag)]| {
            let mut compound = Compound::new();
            for (name, value) in fields {
                compound.set(name, value.clone());
            }
            Component::from_nbt(&Tag::Compound(compound))
        };
        let text = ("text", Tag::text("Lame"));
        let red = read(&[text.clone(), ("color", Tag::text("red"))]).unwrap();
        assert_eq!(red.style.color.as_deref(), Some("red"));
        for forged in ["rouge", "#12345", "#12345\u{e9}", ""] {
            let plain = read(&[text.clone(), ("color", Tag::text(forged))]).unwrap();
            assert_eq!(plain, Component::text("Lame"), "{forged}");
        }
        assert_eq!(read(&[("score", Tag::Int(1))]), None);
        assert_eq!(read(&[text, ("extra", Tag::Int(1))]), None);
        let mut deep = Tag::text("fond");
        for _ in 0..MAX_TEXT_DEPTH {
            deep = Tag::List(TagList::new(vec![deep]).unwrap());
        }
        assert_eq!(Component::from_nbt(&deep), None);
        let id = item_id_of_name("minecraft:diamond_sword").unwrap();
        assert_eq!(named_item_component(id, 1, &sword(&deep)), None);
    }
}
