use crate::text::{Arg, ClickEvent, Component, Content, Style};

const SHOWN_BEFORE: usize = 10;

#[derive(Debug, Clone, PartialEq)]
pub struct Fault {
    pub message: Box<Component>,
    pub at: Option<usize>,
}

impl Fault {
    pub fn saying(message: Component) -> Fault {
        Fault {
            message: Box::new(message),
            at: None,
        }
    }

    pub fn new(key: &str) -> Fault {
        Fault::saying(Component::translate(key))
    }

    pub fn with(key: &str, args: &[&str]) -> Fault {
        let message = args.iter().fold(Component::translate(key), |message, arg| {
            message.with(Arg::Str((*arg).to_owned()))
        });
        Fault::saying(message)
    }

    pub fn literal(expected: &str) -> Fault {
        Fault::with("argument.literal.incorrect", &[expected])
    }

    pub fn dispatched(reason: impl Into<String>) -> Fault {
        Fault::saying(Component::translate("command.exception").with(Arg::Str(reason.into())))
    }

    pub fn at(mut self, offset: usize) -> Fault {
        self.at = Some(offset);
        self
    }

    pub fn or_at(self, offset: usize) -> Fault {
        match self.at {
            Some(_) => self,
            None => self.at(offset),
        }
    }

    pub fn lines(&self, input: &str) -> Vec<Component> {
        let mut lines = vec![Component::clone(&self.message)];
        if let Some(at) = self.at {
            lines.push(context(input, at));
        }
        lines
    }
}

fn split_before(input: &str, at: usize) -> (&str, &str, bool) {
    let at = at.min(input.len());
    let (before, after) = input.split_at(at);
    let mut units = 0;
    let mut start = before.len();
    for (index, character) in before.char_indices().rev() {
        units += character.len_utf16();
        if units > SHOWN_BEFORE {
            return (&before[start..], after, true);
        }
        start = index;
    }
    (before, after, false)
}

fn context(input: &str, at: usize) -> Component {
    let (before, after, cut) = split_before(input, at);
    let mut line = Component::text("").color("gray");
    line.style.click = Some(ClickEvent {
        action: "suggest_command".to_owned(),
        value: format!("/{input}"),
    });
    if cut {
        line.extra.push(Component::text("..."));
    }
    if !before.is_empty() {
        line.extra.push(Component::text(before));
    }
    if !after.is_empty() {
        let mut rest = Component::text(after).color("red");
        rest.style.underlined = Some(true);
        line.extra.push(rest);
    }
    let mut here = Component::translate("command.context.here");
    here.style = Style {
        color: Some("red".to_owned()),
        italic: Some(true),
        ..Style::default()
    };
    line.extra.push(here);
    line
}

pub fn failure_line(message: Component) -> Component {
    let mut line = Component::text("").color("red");
    line.extra.push(message);
    line
}

impl Fault {
    pub fn plain(&self, input: &str) -> String {
        let message = match &self.message.content {
            Content::Text(text) => text.clone(),
            Content::Translatable { key, args } => {
                let shown = args.iter().find_map(|arg| match arg {
                    Arg::Str(text) => Some(text.as_str()),
                    _ => None,
                });
                match (key.as_str(), shown) {
                    ("argument.literal.incorrect", Some(literal)) => {
                        format!("Expected literal {literal}")
                    }
                    ("snbt.parser.expected_unquoted_string", _) => {
                        "Expected a valid unquoted string".to_owned()
                    }
                    ("snbt.parser.invalid_string_contents", _) => {
                        "Invalid string contents".to_owned()
                    }
                    _ => key.clone(),
                }
            }
        };
        let Some(at) = self.at else {
            return message;
        };
        let (before, _, cut) = split_before(input, at);
        let dots = if cut { "..." } else { "" };
        let position = input[..at.min(input.len())].encode_utf16().count();
        format!("{message} at position {position}: {dots}{before}<--[HERE]")
    }
}
