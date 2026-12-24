use serde_json::{Map, Value};

use crate::primitives::write_string;
use crate::text::{Arg, Component, Content};

pub fn component_json(component: &Component) -> Value {
    if let Content::Text(value) = &component.content
        && component.style.is_empty()
        && component.extra.is_empty()
    {
        return Value::from(value.as_str());
    }
    let mut object = Map::new();
    match &component.content {
        Content::Text(value) => {
            object.insert("text".to_owned(), Value::from(value.as_str()));
        }
        Content::Translatable { key, args } => {
            object.insert("translate".to_owned(), Value::from(key.as_str()));
            if !args.is_empty() {
                let args = args.iter().map(argument_json).collect();
                object.insert("with".to_owned(), Value::Array(args));
            }
        }
    }
    let style = &component.style;
    if let Some(color) = &style.color {
        object.insert("color".to_owned(), Value::from(color.as_str()));
    }
    for (name, flag) in [
        ("bold", style.bold),
        ("italic", style.italic),
        ("underlined", style.underlined),
        ("strikethrough", style.strikethrough),
        ("obfuscated", style.obfuscated),
    ] {
        if let Some(flag) = flag {
            object.insert(name.to_owned(), Value::from(flag));
        }
    }
    if !component.extra.is_empty() {
        let extra = component.extra.iter().map(component_json).collect();
        object.insert("extra".to_owned(), Value::Array(extra));
    }
    Value::Object(object)
}

fn argument_json(arg: &Arg) -> Value {
    match arg {
        Arg::Str(value) => Value::from(value.as_str()),
        Arg::Int(value) => Value::from(*value),
        Arg::Long(value) => Value::from(*value),
        Arg::Float(value) => Value::from(*value),
        Arg::Double(value) => Value::from(*value),
        Arg::Comp(component) => component_json(component),
    }
}

pub fn login_refusal_payload(reason: &Component) -> Vec<u8> {
    let mut payload = Vec::new();
    write_string(&component_json(reason).to_string(), &mut payload);
    payload
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_translations_keep_the_vanilla_layout() {
        let default = Component::translate("multiplayer.disconnect.banned.reason.default");
        let reason = Component::translate("multiplayer.disconnect.banned.reason")
            .with(Arg::Comp(Box::new(default)));
        assert_eq!(
            component_json(&reason).to_string(),
            "{\"translate\":\"multiplayer.disconnect.banned.reason\",\"with\":[{\"translate\":\
             \"multiplayer.disconnect.banned.reason.default\"}]}"
        );
    }

    #[test]
    fn plain_text_is_a_string_and_is_escaped() {
        assert_eq!(
            component_json(&Component::text("dit \"non\"\n")).to_string(),
            "\"dit \\\"non\\\"\\n\""
        );
        let reason = Component::translate("multiplayer.disconnect.banned.reason")
            .with(Arg::Str("Spam".to_owned()))
            .with(Arg::Int(3));
        assert_eq!(component_json(&reason)["with"].to_string(), "[\"Spam\",3]");
    }

    #[test]
    fn style_and_siblings_are_written() {
        let mut component = Component::text("a").color("red");
        component.style.italic = Some(false);
        component.extra.push(Component::translate("b"));
        assert_eq!(
            component_json(&component).to_string(),
            "{\"color\":\"red\",\"extra\":[{\"translate\":\"b\"}],\"italic\":false,\"text\":\"a\"}"
        );
    }

    #[test]
    fn the_payload_is_a_length_prefixed_string() {
        assert_eq!(login_refusal_payload(&Component::text("ab")), b"\x04\"ab\"");
    }
}
