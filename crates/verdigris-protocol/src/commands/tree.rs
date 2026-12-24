use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::Value as Json;

use crate::primitives::{write_f32, write_f64, write_i32, write_i64, write_string};
use crate::varint::write_var_int;

const LITERAL: u8 = 0x01;
const ARGUMENT: u8 = 0x02;
const EXECUTABLE: u8 = 0x04;
const REDIRECT: u8 = 0x08;
const SUGGESTIONS: u8 = 0x10;
const RESTRICTED: u8 = 0x20;
const HAS_MIN: u8 = 0x01;
const HAS_MAX: u8 = 0x02;
const FLAG_SINGLE: u8 = 0x01;
const FLAG_PLAYERS: u8 = 0x02;
pub const ROOT: usize = 0;

#[derive(Deserialize)]
struct RawTree {
    game_version: String,
    arguments: Vec<String>,
    commands: Vec<RawNode>,
}

#[derive(Deserialize)]
struct RawNode {
    n: String,
    #[serde(default)]
    l: u8,
    #[serde(default)]
    x: u8,
    g: Option<u32>,
    r: Option<String>,
    t: Option<String>,
    p: Option<Json>,
    s: Option<String>,
    #[serde(default)]
    c: Vec<RawNode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phrase {
    Word,
    Quotable,
    Greedy,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Properties {
    None,
    Float(Option<f32>, Option<f32>),
    Double(Option<f64>, Option<f64>),
    Integer(Option<i32>, Option<i32>),
    Long(Option<i64>, Option<i64>),
    Text(Phrase),
    Targets { single: bool, players: bool },
    Ticks(i32),
    Registry(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Argument {
    pub id: i32,
    pub kind: String,
    pub properties: Properties,
    pub suggestions: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub name: String,
    pub level: u8,
    pub executable: bool,
    pub argument: Option<Argument>,
    pub children: Vec<usize>,
    pub redirect: Option<usize>,
    shared: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tree {
    nodes: Vec<Node>,
}

static FULL: LazyLock<Tree> = LazyLock::new(|| {
    let raw: RawTree = serde_json::from_str(include_str!("../../data/26.3/commands.json"))
        .expect("embedded 26.3/commands.json is valid");
    assert_eq!(raw.game_version, crate::GAME_VERSION);
    let mut tree = Tree {
        nodes: vec![Node::root()],
    };
    let mut redirects = Vec::new();
    for command in &raw.commands {
        tree.insert(ROOT, command, &raw.arguments, &mut redirects);
    }
    for (from, target) in redirects {
        let index = if target.is_empty() {
            ROOT
        } else {
            tree.root_named(&target)
                .unwrap_or_else(|| panic!("redirection vers {target} absente"))
        };
        tree.nodes[from].redirect = Some(index);
    }
    tree
});

pub fn full_tree() -> &'static Tree {
    &FULL
}

impl Node {
    fn root() -> Node {
        Node {
            name: String::new(),
            level: 0,
            executable: false,
            argument: None,
            children: Vec::new(),
            redirect: None,
            shared: None,
        }
    }
}

fn bounds<T>(raw: Option<&Json>, read: impl Fn(&Json) -> Option<T>) -> (Option<T>, Option<T>) {
    let side = |index: usize| raw.and_then(|raw| raw.get(index)).and_then(&read);
    (side(0), side(1))
}

fn properties(kind: &str, raw: Option<&Json>) -> Properties {
    let flags = || raw.and_then(Json::as_u64).unwrap_or(0) as u8;
    match kind {
        "brigadier:float" => {
            let (min, max) = bounds(raw, |value| value.as_f64().map(|value| value as f32));
            Properties::Float(min, max)
        }
        "brigadier:double" => {
            let (min, max) = bounds(raw, Json::as_f64);
            Properties::Double(min, max)
        }
        "brigadier:integer" => {
            let (min, max) = bounds(raw, |value| value.as_i64().map(|value| value as i32));
            Properties::Integer(min, max)
        }
        "brigadier:long" => {
            let (min, max) = bounds(raw, Json::as_i64);
            Properties::Long(min, max)
        }
        "brigadier:string" => Properties::Text(match raw.and_then(Json::as_str) {
            Some("phrase") => Phrase::Quotable,
            Some("greedy") => Phrase::Greedy,
            _ => Phrase::Word,
        }),
        "minecraft:entity" => Properties::Targets {
            single: flags() & FLAG_SINGLE != 0,
            players: flags() & FLAG_PLAYERS != 0,
        },
        "minecraft:score_holder" => Properties::Targets {
            single: flags() & FLAG_SINGLE == 0,
            players: false,
        },
        "minecraft:time" => {
            Properties::Ticks(raw.and_then(Json::as_i64).map_or(0, |min| min as i32))
        }
        _ => match raw.and_then(Json::as_str) {
            Some(registry) => Properties::Registry(registry.to_owned()),
            None => Properties::None,
        },
    }
}

impl Tree {
    fn insert(
        &mut self,
        parent: usize,
        raw: &RawNode,
        kinds: &[String],
        redirects: &mut Vec<(usize, String)>,
    ) {
        let index = self.nodes.len();
        let argument = raw.t.as_ref().map(|kind| Argument {
            id: kinds
                .iter()
                .position(|known| known == kind)
                .unwrap_or_else(|| panic!("type d'argument inconnu {kind}")) as i32,
            kind: kind.clone(),
            properties: properties(kind, raw.p.as_ref()),
            suggestions: raw.s.clone(),
        });
        self.nodes.push(Node {
            name: raw.n.clone(),
            level: raw.l,
            executable: raw.x != 0,
            argument,
            children: Vec::new(),
            redirect: None,
            shared: raw.g,
        });
        self.nodes[parent].children.push(index);
        if let Some(target) = &raw.r {
            redirects.push((index, target.clone()));
        }
        for child in &raw.c {
            self.insert(index, child, kinds, redirects);
        }
    }

    pub fn node(&self, index: usize) -> &Node {
        &self.nodes[index]
    }

    pub fn root_named(&self, name: &str) -> Option<usize> {
        self.child_named(ROOT, name)
    }

    pub fn child_named(&self, parent: usize, name: &str) -> Option<usize> {
        let children = &self.nodes[parent].children;
        children
            .iter()
            .copied()
            .find(|&child| self.nodes[child].name == name)
    }

    pub fn roots(&self, level: u8) -> Vec<&str> {
        self.visible_children(ROOT, level)
            .map(|index| self.nodes[index].name.as_str())
            .collect()
    }

    pub fn visible_children(&self, index: usize, level: u8) -> impl Iterator<Item = usize> {
        let children = self.nodes[index].children.iter().copied();
        children.filter(move |&child| self.nodes[child].level <= level)
    }

    pub fn restricted(&self, branches: &[&str]) -> Tree {
        let mut kept = vec![false; self.nodes.len()];
        let mut executable = vec![false; self.nodes.len()];
        kept[ROOT] = true;
        for branch in branches {
            let mut at = ROOT;
            for name in branch.split(' ') {
                at = self
                    .child_named(at, name)
                    .unwrap_or_else(|| panic!("branche absente de l'arbre : {branch}"));
                kept[at] = true;
            }
            self.keep_below(at, &mut kept, &mut executable);
        }
        for (index, node) in self.nodes.iter().enumerate() {
            if node.redirect.is_some_and(|target| !kept[target]) {
                assert!(!kept[index], "{} redirige hors de l'arbre", node.name);
            }
        }
        let mut renumbered = vec![ROOT; self.nodes.len()];
        let order: Vec<usize> = (0..self.nodes.len()).filter(|&index| kept[index]).collect();
        for (new, &old) in order.iter().enumerate() {
            renumbered[old] = new;
        }
        let nodes = order.iter().map(|&old| {
            let node = &self.nodes[old];
            let children = node.children.iter().filter(|&&child| kept[child]);
            Node {
                executable: executable[old],
                children: children.map(|&child| renumbered[child]).collect(),
                redirect: node.redirect.map(|target| renumbered[target]),
                ..node.clone()
            }
        });
        Tree {
            nodes: nodes.collect(),
        }
    }

    fn keep_below(&self, index: usize, kept: &mut [bool], executable: &mut [bool]) {
        kept[index] = true;
        executable[index] = self.nodes[index].executable;
        for &child in &self.nodes[index].children {
            self.keep_below(child, kept, executable);
        }
    }

    pub fn payload(&self, level: u8) -> Vec<u8> {
        let mut groups = HashMap::new();
        let sent: Vec<usize> = (0..self.nodes.len())
            .map(|index| match self.nodes[index].shared {
                Some(group) => *groups.entry(group).or_insert(index),
                None => index,
            })
            .collect();
        let mut numbers: Vec<Option<i32>> = vec![None; self.nodes.len()];
        let mut order = vec![ROOT];
        numbers[ROOT] = Some(0);
        let mut next = 0;
        while let Some(&index) = order.get(next) {
            next += 1;
            let children = self.visible_children(index, level);
            for reached in children.chain(self.shown_redirect(index, level)) {
                let reached = sent[reached];
                if numbers[reached].is_none() {
                    numbers[reached] = Some(order.len() as i32);
                    order.push(reached);
                }
            }
        }
        for (index, &first) in sent.iter().enumerate() {
            numbers[index] = numbers[first];
        }
        let mut out = Vec::new();
        write_var_int(order.len() as i32, &mut out);
        for &index in &order {
            self.write_node(index, level, &numbers, &mut out);
        }
        write_var_int(0, &mut out);
        out
    }

    fn shown_redirect(&self, index: usize, level: u8) -> Option<usize> {
        let target = self.nodes[index].redirect?;
        (self.nodes[target].level <= level).then_some(target)
    }

    fn write_node(&self, index: usize, level: u8, numbers: &[Option<i32>], out: &mut Vec<u8>) {
        let node = &self.nodes[index];
        let redirect = self.shown_redirect(index, level).and_then(|at| numbers[at]);
        let suggestions = node.argument.as_ref().and_then(|a| a.suggestions.as_ref());
        let mut flags = match (&node.argument, index) {
            (Some(_), _) => ARGUMENT,
            (None, ROOT) => 0,
            (None, _) => LITERAL,
        };
        for (set, flag) in [
            (node.executable, EXECUTABLE),
            (redirect.is_some(), REDIRECT),
            (suggestions.is_some(), SUGGESTIONS),
            (node.level > 0, RESTRICTED),
        ] {
            if set {
                flags |= flag;
            }
        }
        out.push(flags);
        let children: Vec<i32> = self
            .visible_children(index, level)
            .filter_map(|child| numbers[child])
            .collect();
        write_var_int(children.len() as i32, out);
        for child in children {
            write_var_int(child, out);
        }
        if let Some(target) = redirect {
            write_var_int(target, out);
        }
        if index != ROOT {
            write_string(&node.name, out);
        }
        if let Some(argument) = &node.argument {
            write_var_int(argument.id, out);
            write_properties(&argument.kind, &argument.properties, out);
        }
        if let Some(provider) = suggestions {
            write_string(provider, out);
        }
    }

    pub fn usages(&self, index: usize, level: u8) -> Vec<String> {
        self.visible_children(index, level)
            .map(|child| self.usage(child, self.nodes[index].executable, false, level))
            .collect()
    }

    fn usage(&self, index: usize, optional: bool, deep: bool, level: u8) -> String {
        let node = &self.nodes[index];
        let own = self.usage_text(index);
        let own = if optional { format!("[{own}]") } else { own };
        if deep {
            return own;
        }
        if let Some(target) = node.redirect {
            let target = match target {
                ROOT => "...".to_owned(),
                target => format!("-> {}", self.usage_text(target)),
            };
            return format!("{own} {target}");
        }
        let children: Vec<usize> = self.visible_children(index, level).collect();
        match children.as_slice() {
            [] => own,
            [only] => format!(
                "{own} {}",
                self.usage(*only, node.executable, node.executable, level)
            ),
            several => {
                let mut shown: Vec<String> = Vec::new();
                for &child in several {
                    let text = self.usage(child, node.executable, true, level);
                    if !shown.contains(&text) {
                        shown.push(text);
                    }
                }
                match shown.as_slice() {
                    [only] if node.executable => format!("{own} [{only}]"),
                    [only] => format!("{own} {only}"),
                    _ => {
                        let names: Vec<String> = several
                            .iter()
                            .map(|&child| self.usage_text(child))
                            .collect();
                        let (open, close) = if node.executable {
                            ('[', ']')
                        } else {
                            ('(', ')')
                        };
                        format!("{own} {open}{}{close}", names.join("|"))
                    }
                }
            }
        }
    }

    fn usage_text(&self, index: usize) -> String {
        let node = &self.nodes[index];
        match node.argument {
            Some(_) => format!("<{}>", node.name),
            None => node.name.clone(),
        }
    }
}

fn write_bounds<T>(
    min: Option<T>,
    max: Option<T>,
    write: impl Fn(T, &mut Vec<u8>),
    out: &mut Vec<u8>,
) {
    let flag = |present: bool, flag: u8| if present { flag } else { 0 };
    out.push(flag(min.is_some(), HAS_MIN) | flag(max.is_some(), HAS_MAX));
    for bound in [min, max].into_iter().flatten() {
        write(bound, out);
    }
}

fn write_properties(kind: &str, properties: &Properties, out: &mut Vec<u8>) {
    match properties {
        Properties::None => {}
        Properties::Float(min, max) => write_bounds(*min, *max, write_f32, out),
        Properties::Double(min, max) => write_bounds(*min, *max, write_f64, out),
        Properties::Integer(min, max) => write_bounds(*min, *max, write_i32, out),
        Properties::Long(min, max) => write_bounds(*min, *max, write_i64, out),
        Properties::Text(phrase) => write_var_int(*phrase as i32, out),
        Properties::Targets { single, players } => {
            let holders = kind == "minecraft:score_holder";
            let first = if *single != holders { FLAG_SINGLE } else { 0 };
            out.push(first | if *players { FLAG_PLAYERS } else { 0 });
        }
        Properties::Ticks(min) => write_i32(*min, out),
        Properties::Registry(registry) => write_string(registry, out),
    }
}
