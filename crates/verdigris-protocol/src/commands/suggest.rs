use super::block::{block_state, block_test};
use super::item::{item_input, item_test};
use super::parse::Walk;
use super::position::{block_position, column, flat_position, position};
use super::read::{COLOR_NAMES, read};
use super::reader::Reader;
use super::selector::kind_options;
use super::tree::{Argument, Node, Properties, ROOT};
use crate::text::Component;

pub const MAX_COMPLETIONS: usize = 1000;

#[derive(Debug, Clone, PartialEq)]
pub struct Completion {
    pub text: String,
    pub tooltip: Option<Component>,
}

impl Completion {
    pub fn plain(text: &str) -> Completion {
        Completion {
            text: text.to_owned(),
            tooltip: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Completions {
    pub start: usize,
    pub length: usize,
    pub options: Vec<Completion>,
}

fn is_within(rest: &str, candidate: &str) -> bool {
    candidate.starts_with(rest)
        || candidate
            .char_indices()
            .filter(|(_, c)| matches!(c, '.' | '_' | '/'))
            .any(|(index, _)| candidate[index + 1..].starts_with(rest))
}

pub fn matching<'n>(rest: &str, names: impl IntoIterator<Item = &'n str>) -> Vec<Completion> {
    let rest = rest.to_lowercase();
    let names = names.into_iter();
    names
        .filter(|name| is_within(&rest, &name.to_lowercase()))
        .map(Completion::plain)
        .collect()
}

pub fn starting<'n>(rest: &str, names: impl IntoIterator<Item = &'n str>) -> Vec<Completion> {
    let rest = rest.to_lowercase();
    let names = names.into_iter();
    names
        .filter(|name| name.to_lowercase().starts_with(&rest))
        .map(Completion::plain)
        .collect()
}

pub fn prefixed(prefix: &str, options: Vec<Completion>) -> Vec<Completion> {
    let marked = options.into_iter().map(|option| Completion {
        text: format!("{prefix}{}", option.text),
        tooltip: option.tooltip,
    });
    marked.collect()
}

fn without_common<'r>(rest: &'r str, prefix: &str) -> Option<&'r str> {
    if rest.is_empty() || prefix.is_empty() {
        return Some(rest);
    }
    let common = rest
        .bytes()
        .zip(prefix.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    (common > 0).then(|| &rest[common..])
}

pub fn resources<'n>(
    rest: &str,
    prefix: &str,
    names: impl IntoIterator<Item = &'n str>,
) -> Vec<Completion> {
    let lowered = rest.to_lowercase();
    let Some(rest) = without_common(&lowered, prefix) else {
        return Vec::new();
    };
    let whole = rest.contains(':');
    let fits = |name: &&str| match name.split_once(':') {
        Some((namespace, path)) if !whole => is_within(rest, namespace) || is_within(rest, path),
        _ => is_within(rest, name),
    };
    let names = names.into_iter().filter(fits);
    names
        .map(|name| Completion::plain(&format!("{prefix}{name}")))
        .collect()
}

fn coordinates(rest: &str, axes: usize, fits: impl Fn(&str) -> bool) -> Vec<Completion> {
    let mark = if rest.starts_with('^') { "^" } else { "~" };
    let mut written: Vec<&str> = rest.trim_end_matches(' ').split(' ').collect();
    if rest.is_empty() {
        written.clear();
    }
    let known = written.len();
    let mut options = Vec::new();
    if known >= axes {
        return options;
    }
    while written.len() < axes {
        written.push(mark);
    }
    if fits(&written.join(" ")) {
        for shown in known + 1..=axes {
            options.push(Completion::plain(&written[..shown].join(" ")));
        }
    }
    options
}

fn whole<T>(read: impl Fn(&mut Reader) -> super::reader::Reading<T>) -> impl Fn(&str) -> bool {
    move |text| {
        let mut reader = Reader::new(text, 0);
        read(&mut reader).is_ok() && reader.at_end()
    }
}

fn hinted<T>(
    input: &str,
    at: usize,
    read: impl FnOnce(&mut Reader) -> super::reader::Reading<T>,
) -> (usize, Vec<Completion>) {
    let mut reader = Reader::hinting(input, at);
    let _ = read(&mut reader);
    match reader.into_hint() {
        Some(hint) => (hint.at, hint.options),
        None => (at, Vec::new()),
    }
}

fn targets(
    input: &str,
    at: usize,
    argument: &Argument,
    (names, selectors): (&[String], bool),
) -> (usize, Vec<Completion>) {
    let rest = &input[at..];
    if rest.is_empty() {
        let mut options = starting(rest, names.iter().map(String::as_str));
        if selectors {
            options.extend(kind_options(rest));
        }
        return (at, options);
    }
    if !rest.starts_with('@') {
        return (at, starting(rest, names.iter().map(String::as_str)));
    }
    if !selectors {
        return (at, Vec::new());
    }
    hinted(input, at, |reader| read(reader, argument, true))
}

pub fn node_options(
    node: &Node,
    input: &str,
    at: usize,
    known: (&[String], bool),
) -> (usize, Vec<Completion>) {
    let rest = &input[at..];
    let Some(argument) = &node.argument else {
        return (at, starting(rest, [node.name.as_str()]));
    };
    let options = match argument.kind.as_str() {
        "minecraft:entity" | "minecraft:game_profile" | "minecraft:score_holder" => {
            return targets(input, at, argument, known);
        }
        "minecraft:block_state" => return hinted(input, at, block_state),
        "minecraft:block_predicate" => return hinted(input, at, block_test),
        "minecraft:item_stack" => return hinted(input, at, item_input),
        "minecraft:item_predicate" => return hinted(input, at, item_test),
        "minecraft:vec3" => coordinates(rest, 3, whole(position)),
        "minecraft:block_pos" => coordinates(rest, 3, whole(block_position)),
        "minecraft:vec2" => coordinates(rest, 2, whole(flat_position)),
        "minecraft:column_pos" => coordinates(rest, 2, whole(column)),
        "minecraft:team_color" => matching(rest, COLOR_NAMES),
        "minecraft:hex_color" => matching(rest, ["F00", "FF0000"]),
        "brigadier:bool" => starting(rest, ["true", "false"]),
        "brigadier:string" if argument.properties != Properties::None => Vec::new(),
        "minecraft:message" => Vec::new(),
        _ => return hinted(input, at, |reader| read(reader, argument, true)),
    };
    (at, options)
}

fn order(option: &Completion) -> String {
    option.text.to_lowercase()
}

pub fn merge(input: &str, found: Vec<(usize, Vec<Completion>)>) -> Completions {
    let written = |at: usize| &input[at..];
    let mut found: Vec<(usize, Vec<Completion>)> = found
        .into_iter()
        .map(|(at, mut options)| {
            options.retain(|option| option.text != written(at));
            (at, options)
        })
        .filter(|(_, options)| !options.is_empty())
        .collect();
    let Some(start) = found.iter().map(|(at, _)| *at).min() else {
        return Completions::default();
    };
    let mut options: Vec<Completion> = Vec::new();
    for (at, group) in &mut found {
        options.extend(prefixed(&input[start..*at], std::mem::take(group)));
    }
    options.sort_by_key(order);
    options.dedup();
    options.truncate(MAX_COMPLETIONS);
    let units = |text: &str| text.encode_utf16().count();
    Completions {
        start: units(&input[..start]),
        length: units(&input[start..]),
        options,
    }
}

impl Walk {
    pub fn completed(&self, input: &str) -> (usize, usize) {
        let cursor = input.len();
        let mut last = (ROOT, 0);
        for stage in &self.stages {
            let end = stage
                .nodes
                .last()
                .map_or(stage.start, |(_, range)| range.end);
            if end < cursor {
                last = match stage.nodes.last() {
                    Some((node, range)) => (*node, range.end + 1),
                    None => (stage.root, stage.start),
                };
                continue;
            }
            let mut before = stage.root;
            for (node, range) in &stage.nodes {
                if range.start <= cursor && cursor <= range.end {
                    return (before, range.start);
                }
                before = *node;
            }
            return (before, stage.start);
        }
        (last.0, last.1.min(cursor))
    }
}
