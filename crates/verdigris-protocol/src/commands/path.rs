use super::error::Fault;
use super::numbers::integer;
use super::reader::{Reader, Reading};
use super::snbt::compound;
use crate::nbtfile::Compound;

const INVALID: &str = "arguments.nbtpath.node.invalid";

#[derive(Debug, Clone, PartialEq)]
pub enum Element {
    Child(String),
    Object(String, Compound),
    Root(Compound),
    Index(i32),
    Every,
    Matching(Compound),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub element: Element,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Path {
    pub text: String,
    pub steps: Vec<Step>,
}

impl Path {
    pub fn up_to(&self, step: usize) -> &str {
        let end = self
            .steps
            .get(step)
            .map_or(self.text.len(), |step| step.end);
        &self.text[..end]
    }
}

pub fn path(reader: &mut Reader) -> Reading<Path> {
    let start = reader.at();
    let mut steps = Vec::new();
    while reader.peek().is_some_and(|next| next != ' ') {
        let element = element(reader, steps.is_empty())?;
        steps.push(Step {
            element,
            end: reader.at() - start,
        });
        if reader
            .peek()
            .is_some_and(|next| !matches!(next, ' ' | '[' | '{'))
        {
            reader.expect('.')?;
        }
    }
    Ok(Path {
        text: reader.since(start).to_owned(),
        steps,
    })
}

fn element(reader: &mut Reader, first: bool) -> Reading<Element> {
    match reader.peek() {
        Some('"' | '\'') => {
            let name = reader.text()?;
            named(reader, name)
        }
        Some('[') => {
            reader.take();
            indexed(reader)
        }
        Some('{') if first => compound(reader).map(Element::Root),
        Some('{') => Err(reader.fault(INVALID, &[])),
        _ => {
            let name = reader.take_while(is_name).to_owned();
            named(reader, name)
        }
    }
}

fn is_name(c: char) -> bool {
    !matches!(c, ' ' | '"' | '\'' | '[' | ']' | '.' | '{' | '}')
}

fn named(reader: &mut Reader, name: String) -> Reading<Element> {
    if name.is_empty() {
        return Err(reader.fault(INVALID, &[]));
    }
    if reader.follows('{') {
        return Ok(Element::Object(name, compound(reader)?));
    }
    Ok(Element::Child(name))
}

fn indexed(reader: &mut Reader) -> Reading<Element> {
    let element = match reader.peek() {
        None => {
            let length = reader.input().encode_utf16().count();
            let reason = format!("Index {length} out of bounds for length {length}");
            return Err(Fault::dispatched(reason).at(reader.at()));
        }
        Some(']') => Element::Every,
        Some('{') => Element::Matching(compound(reader)?),
        Some(_) => Element::Index(integer(reader)?),
    };
    reader.expect(']')?;
    Ok(element)
}
