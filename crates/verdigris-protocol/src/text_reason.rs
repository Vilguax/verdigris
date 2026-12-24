use crate::commands::{COLOR_NAMES, is_selector, snbt_text as write};
use crate::component_text::is_text;
use crate::nbtfile::{Compound, Tag};
use crate::static_registries::ENTITY_TYPE_REGISTRY;

const KINDS: [(&str, &str); 7] = [
    ("text", "text"),
    ("translatable", "translate"),
    ("keybind", "keybind"),
    ("score", "score"),
    ("selector", "selector"),
    ("nbt", "nbt"),
    ("object", "object"),
];
const FLAGS: [&str; 5] = [
    "bold",
    "italic",
    "underlined",
    "strikethrough",
    "obfuscated",
];
const CLICKS: [&str; 8] = [
    "open_url",
    "open_file",
    "run_command",
    "suggest_command",
    "change_page",
    "copy_to_clipboard",
    "show_dialog",
    "custom",
];
const HOVERS: [&str; 3] = ["show_text", "show_item", "show_entity"];
const COLORS: usize = 16;
const EMPTY_LIST: &str = "List must have contents";
const MAX_COLOR: u64 = 0xFF_FFFF;

type Reason = Result<(), String>;

pub fn check_text(tag: &Tag) -> Reason {
    if is_text(tag, 0) {
        return Ok(());
    }
    reason(tag).and_then(|()| Err(neither(tag, "No matching codec found")))
}

fn neither(tag: &Tag, last: &str) -> String {
    let list = match tag {
        Tag::List(_) => EMPTY_LIST.to_owned(),
        _ => format!("Not a list: {}", write(tag)),
    };
    format!(
        "Failed to parse either. First: Failed to parse either. First: Not a string; Second: {list}; Second: {last}"
    )
}

fn reason(tag: &Tag) -> Reason {
    match tag {
        Tag::Text(_) => Ok(()),
        Tag::List(_) => {
            let items = tag.as_list().unwrap_or_default();
            if items.is_empty() {
                return Err(neither(tag, &format!("Not a map: {}", write(tag))));
            }
            all(items.iter().map(|item| reason(item.unwrapped())))
        }
        Tag::Compound(fields) => fields_reason(tag, fields),
        _ => Err(neither(tag, &format!("Not a map: {}", write(tag)))),
    }
}

fn all(reasons: impl Iterator<Item = Reason>) -> Reason {
    let failed: Vec<String> = reasons.filter_map(Result::err).collect();
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failed.join("; "))
    }
}

fn string(tag: &Tag) -> Reason {
    match tag {
        Tag::Text(_) => Ok(()),
        _ => Err("Not a string".to_owned()),
    }
}

fn number(tag: &Tag) -> Reason {
    match tag.as_f64() {
        Some(_) => Ok(()),
        None => Err("Not a number".to_owned()),
    }
}

fn content(tag: &Tag, fields: &Compound) -> Reason {
    let Some(kind) = fields.get("type") else {
        let known = KINDS.iter().any(|(_, key)| {
            let value = fields.get(key);
            value.is_some_and(|value| match *key {
                "text" | "translate" | "keybind" => string(value).is_ok(),
                "score" => value
                    .as_compound()
                    .is_some_and(|score| score.get("name").and(score.get("objective")).is_some()),
                "selector" => value.as_text().is_some_and(|text| is_selector(&text)),
                "with" => value.as_list().is_some(),
                "object" => fields.get("sprite").or(fields.get("player")).is_some(),
                _ => true,
            })
        }) && fields
            .get("with")
            .is_none_or(|with| with.as_list().is_some());
        return if known {
            Ok(())
        } else {
            Err(neither(tag, "No matching codec found"))
        };
    };
    let Some(name) = kind.as_text() else {
        return Err(neither(tag, "Not a string"));
    };
    match KINDS.iter().find(|(known, _)| *known == name) {
        None => Err(neither(tag, &format!("Unknown element id: {name}"))),
        Some((_, key)) if fields.get(key).is_none() => {
            let missing = format!("No key {key} in MapLike[{}]", write(tag));
            Err(neither(tag, &missing))
        }
        Some(_) => Ok(()),
    }
}

fn fields_reason(tag: &Tag, fields: &Compound) -> Reason {
    content(tag, fields)?;
    if let Some(extra) = fields.get("extra") {
        match extra.as_list() {
            None => return Err(format!("Not a list: {}", write(extra))),
            Some([]) => return Err(EMPTY_LIST.to_owned()),
            Some(items) => {
                let read = items.iter().map(|item| reason(item.unwrapped()));
                let good = items.iter().any(|item| reason(item.unwrapped()).is_ok());
                all(read).map_err(|failed| match good {
                    true => failed,
                    false => format!("{failed}; {EMPTY_LIST}"),
                })?;
            }
        }
    }
    let field = |name: &str, check: &dyn Fn(&Tag) -> Reason| fields.get(name).map_or(Ok(()), check);
    field("color", &color)?;
    for flag in FLAGS {
        field(flag, &number)?;
    }
    field("insertion", &string)?;
    field("font", &location)?;
    field("click_event", &click)?;
    field("hover_event", &hover)
}

fn color(tag: &Tag) -> Reason {
    string(tag)?;
    let name = tag.as_text().unwrap_or_default();
    let Some(digits) = name.strip_prefix('#') else {
        let known = COLOR_NAMES[..COLORS].contains(&name.as_str());
        return match known {
            true => Ok(()),
            false => Err(format!("Invalid color name: {name}")),
        };
    };
    match u64::from_str_radix(digits, 16) {
        Ok(value) if value <= MAX_COLOR => Ok(()),
        Ok(_) => Err(format!("Color value out of range: {name}")),
        Err(_) => Err(format!("Invalid color value: {name}")),
    }
}

pub(crate) fn location(tag: &Tag) -> Reason {
    string(tag)?;
    let text = tag.as_text().unwrap_or_default();
    located(&text).map(|_| ())
}

pub(crate) fn located(text: &str) -> Result<String, String> {
    let (namespace, path) = match text.split_once(':') {
        Some(("", path)) => ("minecraft", path),
        Some(parts) => parts,
        None => ("minecraft", text),
    };
    let wrong = |part: &str, allowed: &str, inside: &str| {
        format!(
            "Not a valid resource location: {text} Non [{allowed}] character in {inside} of location: {namespace}:{part}"
        )
    };
    let plain =
        |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '-');
    if !namespace.chars().all(plain) {
        return Err(wrong(path, "a-z0-9_.-", "namespace"));
    }
    if !path.chars().all(|c| plain(c) || c == '/') {
        return Err(wrong(path, "a-z0-9/._-", "path"));
    }
    Ok(format!("{namespace}:{path}"))
}

fn action<'t>(tag: &'t Tag, names: &[&str]) -> Result<(String, &'t Compound), String> {
    let Some(event) = tag.as_compound() else {
        return Err(format!("Not a map: {}", write(tag)));
    };
    let Some(action) = event.get("action") else {
        return Err(format!("No key action in MapLike[{}]", write(tag)));
    };
    string(action)?;
    let action = action.as_text().unwrap_or_default();
    if names.contains(&action.as_str()) {
        Ok((action, event))
    } else {
        Err(format!("Unknown element name:{action}"))
    }
}

fn wanted(tag: &Tag, event: &Compound, key: &str) -> Reason {
    match event.get(key) {
        Some(_) => Ok(()),
        None => Err(format!("No key {key} in MapLike[{}]", write(tag))),
    }
}

fn click(tag: &Tag) -> Reason {
    let (action, event) = action(tag, &CLICKS)?;
    match action.as_str() {
        "open_file" => Err("Click event type not allowed: OPEN_FILE".to_owned()),
        "open_url" => {
            wanted(tag, event, "url")?;
            let url = event.get("url").and_then(Tag::as_text).unwrap_or_default();
            Err(format!("Unsupported protocol in URI: {url}: {url}"))
        }
        "run_command" | "suggest_command" => wanted(tag, event, "command"),
        "change_page" => wanted(tag, event, "page"),
        "copy_to_clipboard" => wanted(tag, event, "value"),
        "show_dialog" => wanted(tag, event, "dialog"),
        _ => wanted(tag, event, "id"),
    }
}

fn hover(tag: &Tag) -> Reason {
    let (action, event) = action(tag, &HOVERS)?;
    let known = |registry: &str| {
        wanted(tag, event, "id")?;
        let id = located(&event.get("id").and_then(Tag::as_text).unwrap_or_default())?;
        match crate::component_nbt::entry_id(registry, &id) {
            Some(_) => Ok(()),
            None => Err(unregistered(registry, &id)),
        }
    };
    match action.as_str() {
        "show_text" => {
            wanted(tag, event, "value")?;
            event.get("value").map_or(Ok(()), reason)
        }
        "show_item" => known(crate::component_shape::ITEM),
        _ => known(ENTITY_TYPE_REGISTRY),
    }
}

pub(crate) fn unregistered(registry: &str, name: &str) -> String {
    format!("Unknown registry key in ResourceKey[minecraft:root / {registry}]: {name}")
}
