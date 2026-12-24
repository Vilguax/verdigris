use verdigris_protocol::commands::Message;
use verdigris_protocol::{Arg, Component};

use super::call::Call;
use super::select::{Wanted, select};

pub(crate) fn joined(names: Vec<Component>) -> Component {
    let mut names = names.into_iter();
    let Some(first) = names.next() else {
        return Component::text("");
    };
    let mut others = names.peekable();
    if others.peek().is_none() {
        return first;
    }
    let mut list = Component::text("");
    list.extra.push(first);
    for name in others {
        list.extra.push(Component::text(", ").color("gray"));
        list.extra.push(name);
    }
    list
}

pub(crate) fn boxed(component: Component) -> Arg {
    Arg::Comp(Box::new(component))
}

pub(crate) fn text(value: impl Into<String>) -> Arg {
    Arg::Str(value.into())
}

impl Call {
    pub(crate) async fn message(&self, name: &str) -> Option<Component> {
        let Message { text, selectors } = self.given::<&Message>(name)?;
        let Some((first, _)) = selectors.first() else {
            return Some(Component::text(text.as_str()));
        };
        let mut shown = Component::text(&text[..first.start]);
        let mut written = first.start;
        for (range, selector) in selectors {
            if range.start > written {
                shown
                    .extra
                    .push(Component::text(&text[written..range.start]));
            }
            let found = select(&self.realm, &self.source, selector, Wanted::Entities).await;
            let names = found.into_iter().map(|being| being.title).collect();
            shown.extra.push(joined(names));
            written = range.end;
        }
        if written < text.len() {
            shown.extra.push(Component::text(&text[written..]));
        }
        Some(shown)
    }
}
