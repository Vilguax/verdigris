use std::net::Ipv6Addr;

use crate::component_content::{
    Fields, elements, identifier, integer, is_identifier, is_number, is_quad, is_stored_component,
    known_entry, stored_components,
};
use crate::nbtfile::Tag;
use crate::static_registries::ENTITY_TYPE_REGISTRY;

const MAX_TEXT_DEPTH: usize = 512;
const MAX_SHOWN_COUNT: i32 = 99;
const MAX_UUID_LEN: usize = 36;
const MAX_COLOR: u64 = 0xFF_FFFF;
const DIALOG_REGISTRY: &str = "minecraft:dialog";
const AIR: &str = "minecraft:air";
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

type Check = fn(&Fields, usize) -> bool;
type TextCheck = fn(&str) -> bool;

const CONTENTS: [(&str, Check); 7] = [
    ("text", |fields, _| fields.required("text", is_string)),
    ("translatable", is_translatable),
    ("keybind", |fields, _| fields.required("keybind", is_string)),
    ("score", |fields, _| fields.required("score", is_score)),
    ("selector", is_selection),
    ("nbt", |fields, _| is_nbt_lookup(fields)),
    ("object", is_object),
];
const SOURCES: [(&str, TextCheck); 3] = [
    ("entity", is_selector),
    ("block", is_position),
    ("storage", is_identifier),
];
const OBJECTS: [(&str, Check); 2] = [("atlas", is_sprite), ("player", is_player)];

pub(crate) fn is_text(tag: &Tag, depth: usize) -> bool {
    if depth > MAX_TEXT_DEPTH {
        return false;
    }
    match tag {
        Tag::Text(_) => true,
        Tag::List(_) => is_text_list(tag, depth),
        Tag::Compound(_) => Fields::of(tag).is_some_and(|fields| {
            is_content(&fields, depth)
                && fields.optional("extra", |extra| is_text_list(extra, depth))
                && is_style(&fields, depth)
        }),
        _ => false,
    }
}

fn is_text_list(tag: &Tag, depth: usize) -> bool {
    elements(tag)
        .is_some_and(|parts| !parts.is_empty() && parts.iter().all(|part| is_text(part, depth + 1)))
}

fn is_string(tag: &Tag) -> bool {
    matches!(tag, Tag::Text(_))
}

fn holds(tag: &Tag, check: impl FnOnce(&str) -> bool) -> bool {
    tag.as_text().is_some_and(|text| check(&text))
}

fn chosen<C>(fields: &Fields, key: &str, cases: &[(&str, C)], check: impl Fn(&C) -> bool) -> bool {
    match fields.get(key) {
        None => cases.iter().any(|(_, case)| check(case)),
        Some(name) => holds(name, |name| {
            cases
                .iter()
                .any(|(known, case)| *known == name && check(case))
        }),
    }
}

fn is_content(fields: &Fields, depth: usize) -> bool {
    chosen(fields, "type", &CONTENTS, |check| check(fields, depth))
}

fn is_translatable(fields: &Fields, depth: usize) -> bool {
    fields.required("translate", is_string)
        && fields.optional("with", |arguments| match arguments {
            Tag::ByteArray(_) | Tag::IntArray(_) | Tag::LongArray(_) => true,
            _ => elements(arguments).is_some_and(|arguments| {
                arguments
                    .iter()
                    .all(|argument| is_number(argument) || is_text(argument, depth + 1))
            }),
        })
}

fn is_score(tag: &Tag) -> bool {
    Fields::of(tag).is_some_and(|score| {
        score.required("name", is_string) && score.required("objective", is_string)
    })
}

fn is_selection(fields: &Fields, depth: usize) -> bool {
    fields.required("selector", |tag| holds(tag, is_selector))
        && fields.optional("separator", |separator| is_text(separator, depth + 1))
}

fn is_selector(text: &str) -> bool {
    if let Some(kind) = text.strip_prefix('@') {
        return matches!(kind, "p" | "a" | "r" | "s" | "e" | "n");
    }
    let named = (1..=crate::MAX_USERNAME_LEN).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-.+".contains(&byte));
    named || is_uuid(text)
}

fn is_uuid(text: &str) -> bool {
    text.len() == MAX_UUID_LEN
        && text.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

fn is_nbt_lookup(fields: &Fields) -> bool {
    let is_off = |name| matches!(fields.get(name), None | Some(Tag::Byte(0)));
    fields.required("nbt", |path| holds(path, is_nbt_path))
        && (is_off("interpret") || is_off("plain"))
        && fields.optional("source", is_string)
        && SOURCES
            .iter()
            .filter(|(name, _)| {
                fields.optional("source", |source| holds(source, |source| source == *name))
            })
            .any(|(name, check)| fields.required(name, |value| holds(value, check)))
}

fn is_nbt_path(path: &str) -> bool {
    path.is_empty() || path.split('.').all(is_nbt_path_step)
}

fn is_nbt_path_step(step: &str) -> bool {
    let (name, indexes) = step.split_at(step.find('[').unwrap_or(step.len()));
    let is_index = |index: &str| {
        let digits = index.strip_prefix('-').unwrap_or(index);
        index.is_empty()
            || (1..=9).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())
    };
    let named = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-+".contains(&byte));
    let indexed = indexes.is_empty()
        || indexes
            .strip_prefix('[')
            .and_then(|indexes| indexes.strip_suffix(']'))
            .is_some_and(|indexes| indexes.split("][").all(is_index));
    named && indexed
}

fn is_position(text: &str) -> bool {
    let axes: Vec<&str> = text.split(' ').collect();
    let is_whole = |text: &str| {
        let digits = text.strip_prefix('-').unwrap_or(text);
        digits.bytes().all(|byte| byte.is_ascii_digit()) && text.parse::<i32>().is_ok()
    };
    let is_offset = |text: &str| {
        let digits = text.strip_prefix('-').unwrap_or(text);
        let (whole, part) = digits.split_once('.').unwrap_or((digits, "0"));
        [whole, part]
            .iter()
            .all(|side| (1..=9).contains(&side.len()) && side.bytes().all(|b| b.is_ascii_digit()))
    };
    let follows = |text: &str, mark: char| {
        text.strip_prefix(mark)
            .is_some_and(|offset| offset.is_empty() || is_offset(offset))
    };
    axes.len() == 3
        && (axes.iter().all(|axis| follows(axis, '^'))
            || axes.iter().all(|axis| is_whole(axis) || follows(axis, '~')))
}

fn is_object(fields: &Fields, depth: usize) -> bool {
    chosen(fields, "object", &OBJECTS, |check| check(fields, depth))
        && fields.optional("fallback", |fallback| is_text(fallback, depth + 1))
}

fn is_sprite(fields: &Fields, _: usize) -> bool {
    fields.required("sprite", |sprite| holds(sprite, is_identifier))
        && fields.optional("atlas", |atlas| holds(atlas, is_identifier))
}

fn is_player(fields: &Fields, depth: usize) -> bool {
    fields.optional("hat", is_number)
        && fields.required("player", |player| match player {
            Tag::Text(_) => holds(player, |name| {
                name.len() <= crate::MAX_USERNAME_LEN
                    && name.bytes().all(|byte| byte.is_ascii_graphic())
            }),
            _ => is_stored_component("minecraft:profile", player, depth),
        })
}

fn is_style(fields: &Fields, depth: usize) -> bool {
    [
        "bold",
        "italic",
        "underlined",
        "strikethrough",
        "obfuscated",
    ]
    .iter()
    .all(|name| fields.optional(name, is_number))
        && fields.optional("color", |color| holds(color, is_color))
        && fields.optional("shadow_color", |color| is_number(color) || is_quad(color))
        && fields.optional("insertion", is_string)
        && fields.optional("font", |font| holds(font, is_identifier))
        && fields.optional("click_event", |event| {
            Fields::of(event).is_some_and(|event| is_click(&event))
        })
        && fields.optional("hover_event", |event| {
            Fields::of(event).is_some_and(|event| is_hover(&event, depth))
        })
}

fn is_color(text: &str) -> bool {
    match text.strip_prefix('#') {
        None => COLORS.contains(&text),
        Some(digits) => {
            digits.bytes().all(|byte| byte.is_ascii_hexdigit())
                && u64::from_str_radix(digits, 16).is_ok_and(|color| color <= MAX_COLOR)
        }
    }
}

fn is_click(event: &Fields) -> bool {
    event.required("action", |action| {
        holds(action, |action| match action {
            "open_url" => event.required("url", |url| holds(url, is_url)),
            "run_command" | "suggest_command" => {
                event.required("command", |command| holds(command, is_typable))
            }
            "change_page" => event.required("page", |page| integer(page).is_some_and(|p| p >= 1)),
            "copy_to_clipboard" => event.required("value", is_string),
            "show_dialog" => event.required("dialog", |dialog| {
                holds(dialog, |dialog| {
                    known_entry(DIALOG_REGISTRY, dialog).is_some()
                })
            }),
            "custom" => event.required("id", |id| holds(id, is_identifier)),
            _ => false,
        })
    })
}

fn is_typable(text: &str) -> bool {
    text.chars()
        .all(|c| c >= ' ' && c != '\u{7F}' && c != '\u{A7}')
}

fn is_hover(event: &Fields, depth: usize) -> bool {
    event.required("action", |action| {
        holds(action, |action| match action {
            "show_text" => event.required("value", |value| is_text(value, depth + 1)),
            "show_item" => {
                event.required("id", |id| holds(id, is_shown_item))
                    && event.optional("count", |count| {
                        integer(count).is_some_and(|count| (1..=MAX_SHOWN_COUNT).contains(&count))
                    })
                    && event.optional("components", |components| {
                        stored_components(components, true, depth)
                    })
            }
            "show_entity" => {
                event.required("id", |id| {
                    holds(id, |id| known_entry(ENTITY_TYPE_REGISTRY, id).is_some())
                }) && event.required("uuid", |uuid| is_quad(uuid) || holds(uuid, is_uuid))
                    && event.optional("name", |name| is_text(name, depth + 1))
            }
            _ => false,
        })
    })
}

fn is_shown_item(name: &str) -> bool {
    identifier(name).is_some_and(|name| name != AIR)
        && known_entry(crate::component_shape::ITEM, name).is_some()
}

fn is_url(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once(':') else {
        return false;
    };
    let (target, fragment) = match rest.split_once('#') {
        None => (rest, ""),
        Some(parts) => parts,
    };
    let known = ["http", "https"]
        .iter()
        .any(|known| scheme.eq_ignore_ascii_case(known));
    if !known || target.is_empty() || !is_encoded(fragment, true) {
        return false;
    }
    if !target.starts_with('/') {
        return is_encoded(target, true);
    }
    let (location, query) = target.split_once('?').unwrap_or((target, ""));
    let Some(remote) = location.strip_prefix("//") else {
        return is_encoded(location, false) && is_encoded(query, true);
    };
    let (authority, path) = remote.split_at(remote.find('/').unwrap_or(remote.len()));
    let elsewhere = target.len() > location.len() || rest.len() > target.len();
    (!remote.is_empty() || elsewhere)
        && is_authority(authority)
        && is_encoded(path, false)
        && is_encoded(query, true)
}

fn is_authority(authority: &str) -> bool {
    let Some((address, port)) = authority
        .strip_prefix('[')
        .and_then(|authority| authority.split_once(']'))
    else {
        return is_encoded(authority, false);
    };
    let port = match port.strip_prefix(':') {
        None => port.is_empty(),
        Some(port) => port.len() <= 5 && port.bytes().all(|byte| byte.is_ascii_digit()),
    };
    port && address.parse::<Ipv6Addr>().is_ok()
}

fn is_encoded(part: &str, open: bool) -> bool {
    let mut chars = part.chars();
    while let Some(c) = chars.next() {
        let allowed = match c {
            '%' => (0..2).all(|_| chars.next().is_some_and(|digit| digit.is_ascii_hexdigit())),
            '[' | ']' | '?' => open,
            '\0'..='\u{7F}' => c.is_ascii_alphanumeric() || "-_.!~*'();/:@&=+$,".contains(c),
            _ => !c.is_control() && !is_space(c),
        };
        if !allowed {
            return false;
        }
    }
    true
}

fn is_space(c: char) -> bool {
    matches!(
        c,
        '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::component_shape::component_type_id;
    use crate::components::ItemComponents;
    use crate::nbtfile::{Compound, TagList, encode_network_nbt};

    const SMALL_STACK: usize = 2 * 1024 * 1024;

    fn compound(fields: Vec<(&str, Tag)>) -> Tag {
        let mut out = Compound::new();
        for (name, tag) in fields {
            out.set(name, tag);
        }
        Tag::Compound(out)
    }

    fn list(items: Vec<Tag>) -> Tag {
        Tag::List(TagList::wrapping(items))
    }

    fn named(name: Tag) -> Tag {
        let shown = compound(vec![
            ("action", Tag::text("show_item")),
            ("id", Tag::text("minecraft:stone")),
            (
                "components",
                compound(vec![("minecraft:custom_name", name)]),
            ),
        ]);
        compound(vec![("text", Tag::text("a")), ("hover_event", shown)])
    }

    fn on_a_small_stack(check: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(SMALL_STACK)
            .spawn(check)
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn deep_texts_never_exhaust_the_stack() {
        on_a_small_stack(|| {
            let within = |levels: usize, wrap: fn(Tag) -> Tag| {
                is_text(&(0..levels).fold(Tag::text("a"), |tag, _| wrap(tag)), 0)
            };
            let in_list = |tag| list(vec![tag]);
            assert!(within(MAX_TEXT_DEPTH, in_list));
            assert!(!within(MAX_TEXT_DEPTH + 1, in_list));
            assert!(within(255, |tag| compound(vec![
                ("text", Tag::text("")),
                ("extra", list(vec![tag])),
            ])));
        });
    }

    #[test]
    fn bundles_and_texts_share_one_depth() {
        on_a_small_stack(|| {
            let bundle = component_type_id("minecraft:bundle_contents").unwrap();
            let named = |levels: usize| {
                let name = (0..levels).fold(Tag::text("a"), |tag, _| list(vec![tag]));
                let mut value = vec![1, 1, 1, 1, 0, 6];
                encode_network_nbt(&name, 1, &mut value).unwrap();
                value
            };
            let within = |bundles: usize, levels: usize| {
                let value = (1..bundles).fold(named(levels), |inner, _| {
                    let mut outer = vec![1, 1, 1, 1, 0, bundle as u8];
                    outer.extend(inner);
                    outer
                });
                ItemComponents::EMPTY.with(bundle, value).is_ok()
            };
            assert!(within(1, 500));
            assert!(within(100, 100));
            assert!(!within(100, 300));
        });
    }

    #[test]
    fn shown_items_nest_eight_times() {
        on_a_small_stack(|| {
            let nested = |levels: usize| (0..levels).fold(Tag::text("a"), |name, _| named(name));
            for levels in 0..=8 {
                assert!(is_text(&nested(levels), 0), "{levels}");
            }
            assert!(!is_text(&nested(9), 0));
            let refused = compound(vec![("text", Tag::text("a")), ("color", Tag::text("roux"))]);
            assert!(!is_text(&named(refused), 0));
        });
    }

    #[test]
    fn a_heavy_shown_item_is_refused() {
        let named_for = |len: usize| named(Tag::text(&"a".repeat(len)));
        assert!(is_text(&named_for(60_000), 0));
        let heavy = list(vec![Tag::text(&"a".repeat(40_000)); 2]);
        assert!(is_text(&heavy, 0));
        assert!(!is_text(&named(heavy), 0));
    }

    #[test]
    fn a_name_written_twice_in_two_encodings_is_refused() {
        let plain = b"\x0a\x08\x00\x04text\x00\x01a\x08\x00\x05color\x00\x03red\x00";
        let doubled =
            b"\x0a\x08\x00\x04text\x00\x01a\x08\x00\x05color\x00\x03red\x08\x00\x06\xC1\xA3olor\x00\x01x\x00";
        let read = |bytes: &[u8]| crate::nbtfile::decode_network_nbt(&mut &bytes[..]).unwrap();
        assert!(is_text(&read(plain), 0));
        assert!(!is_text(&read(doubled), 0));
    }
}
