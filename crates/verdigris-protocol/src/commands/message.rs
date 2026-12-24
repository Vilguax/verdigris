use std::ops::Range;

use super::error::Fault;
use super::reader::{Reader, Reading};
use super::selector::{Selector, filter};
use crate::text::{Arg, Component, Content};

const MAX_MESSAGE_LEN: usize = 256;
const LEFT_AS_TEXT: [&str; 2] = [
    "argument.entity.selector.missing",
    "argument.entity.selector.unknown",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub text: String,
    pub selectors: Vec<(Range<usize>, Selector)>,
}

pub fn message(reader: &mut Reader, allowed: bool) -> Reading<Message> {
    let start = reader.at();
    let text = reader.rest();
    let length = text.encode_utf16().count();
    if length > MAX_MESSAGE_LEN {
        let message = Component::translate("argument.message.too_long")
            .with(Arg::Int(length as i32))
            .with(Arg::Int(MAX_MESSAGE_LEN as i32));
        return Err(Fault::saying(message));
    }
    let mut selectors = Vec::new();
    while allowed && !reader.at_end() {
        reader.take_while(|c| c != '@');
        let sign = reader.at();
        if !reader.accept('@') {
            break;
        }
        match filter(reader) {
            Ok(filter) => {
                let range = sign - start..reader.at() - start;
                selectors.push((range, Selector::Filter(Box::new(filter))));
            }
            Err(fault) if is_plain(&fault) => reader.seek(sign + 1),
            Err(fault) => return Err(fault),
        }
    }
    reader.everything();
    Ok(Message {
        text: text.to_owned(),
        selectors,
    })
}

fn is_plain(fault: &Fault) -> bool {
    match &fault.message.content {
        Content::Translatable { key, .. } => LEFT_AS_TEXT.contains(&key.as_str()),
        Content::Text(_) => false,
    }
}
