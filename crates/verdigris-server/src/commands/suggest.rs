use verdigris_protocol::commands::{
    Completion, Completions, Node, SELECTOR_LEVEL, Value, Walk, matching, merge, node_options,
    resources,
};

use super::table::tree;
use crate::access::Profile;
use crate::registry::{PlayerRegistry, Sheet};
use crate::time::{CLOCKS, OVERWORLD_CLOCK, markers, timelines};

#[derive(Debug, Clone, Copy)]
enum Known {
    Names(fn(&PlayerRegistry) -> Vec<String>),
    Resources(fn() -> Vec<&'static str>),
}

const KNOWN: &[(&str, Known)] = &[
    ("deop targets", Known::Names(ops)),
    (
        "op targets",
        Known::Names(|registry| online(registry, is_no_op)),
    ),
    ("pardon targets", Known::Names(banned)),
    ("pardon-ip target", Known::Names(banned_addresses)),
    (
        "time query timeline",
        Known::Resources(|| timelines().collect()),
    ),
    (
        "time set timemarker",
        Known::Resources(|| markers().collect()),
    ),
    (
        "time of clock query timeline",
        Known::Resources(|| timelines().collect()),
    ),
    (
        "time of clock set timemarker",
        Known::Resources(|| markers().collect()),
    ),
    (
        "whitelist add targets",
        Known::Names(|registry| online(registry, is_unlisted)),
    ),
    ("whitelist remove targets", Known::Names(listed)),
];

fn online(registry: &PlayerRegistry, fits: fn(&PlayerRegistry, &Sheet) -> bool) -> Vec<String> {
    let sheets = registry.sheets().into_iter();
    let fitting = sheets.filter(|sheet| fits(registry, sheet));
    fitting.map(|sheet| sheet.name).collect()
}

fn is_no_op(registry: &PlayerRegistry, sheet: &Sheet) -> bool {
    !registry.is_op(sheet.uuid, &sheet.name)
}

fn is_unlisted(registry: &PlayerRegistry, sheet: &Sheet) -> bool {
    let access = registry.access();
    let listed = access.map(|access| access.listed_profiles());
    listed.is_some_and(|listed| listed.iter().all(|profile| profile.uuid != sheet.uuid))
}

fn names(profiles: Vec<Profile>) -> Vec<String> {
    profiles.into_iter().map(|profile| profile.name).collect()
}

fn ops(registry: &PlayerRegistry) -> Vec<String> {
    registry
        .access()
        .map_or_else(Vec::new, |access| names(access.op_profiles()))
}

fn listed(registry: &PlayerRegistry) -> Vec<String> {
    registry
        .access()
        .map_or_else(Vec::new, |access| names(access.listed_profiles()))
}

fn banned(registry: &PlayerRegistry) -> Vec<String> {
    let bans = registry.access().map(|access| access.bans());
    let bans = bans.unwrap_or_default().into_iter();
    bans.map(|ban| ban.profile.name).collect()
}

fn banned_addresses(registry: &PlayerRegistry) -> Vec<String> {
    let bans = registry.access().map(|access| access.ip_bans());
    let bans = bans.unwrap_or_default().into_iter();
    bans.map(|ban| ban.ip.to_string()).collect()
}

fn way_to(walk: &Walk, parent: usize, child: &Node) -> String {
    let mut way = Vec::new();
    for stage in walk.stages.iter().rev() {
        way.clear();
        let reached = stage.nodes.iter().map(|(node, _)| *node);
        for node in std::iter::once(stage.root).chain(reached) {
            way.push(tree().node(node).name.as_str());
            if node == parent {
                way.push(child.name.as_str());
                way.retain(|name| !name.is_empty());
                return way.join(" ");
            }
        }
    }
    child.name.clone()
}

fn is_foreign(walk: &Walk) -> bool {
    let mut arguments = walk.stages.iter().flat_map(|stage| &stage.arguments);
    arguments.any(|(name, value)| {
        let Value::Resource(clock) = value else {
            return false;
        };
        name == "clock" && clock.name != CLOCKS[OVERWORLD_CLOCK]
    })
}

fn options(registry: &PlayerRegistry, walk: &Walk, way: &str, rest: &str) -> Vec<Completion> {
    let known = KNOWN.iter().find(|(known, _)| *known == way);
    match known.map(|(_, known)| known) {
        Some(Known::Names(names)) => {
            let names = names(registry);
            matching(rest, names.iter().map(String::as_str))
        }
        Some(Known::Resources(_)) if is_foreign(walk) => Vec::new(),
        Some(Known::Resources(names)) => resources(rest, "", names()),
        None => Vec::new(),
    }
}

pub(crate) fn complete(registry: &PlayerRegistry, level: u8, input: &str) -> Completions {
    let tree = tree();
    let start = usize::from(input.starts_with('/'));
    let walk = tree.walk(input, start, level);
    let (parent, at) = walk.completed(input);
    let players = registry.player_names();
    let children = tree.node(parent).children.iter().map(|&child| {
        let node = tree.node(child);
        let asks = node
            .argument
            .as_ref()
            .and_then(|a| a.suggestions.as_deref());
        if asks.is_some() {
            let way = way_to(&walk, parent, node);
            return (at, options(registry, &walk, &way, &input[at..]));
        }
        node_options(node, input, at, (&players, level >= SELECTOR_LEVEL))
    });
    merge(input, children.collect())
}
