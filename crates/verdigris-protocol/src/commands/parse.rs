use std::ops::Range;

use super::error::Fault;
use super::read::read;
use super::reader::Reader;
use super::tree::{ROOT, Tree};
use super::value::Value;

const UNKNOWN_COMMAND: &str = "command.unknown.command";
const UNKNOWN_ARGUMENT: &str = "command.unknown.argument";
pub const SELECTOR_LEVEL: u8 = 2;
const SEPARATOR: &str = "command.expected.separator";

#[derive(Debug, Clone, PartialEq)]
pub struct Stage {
    pub root: usize,
    pub start: usize,
    pub nodes: Vec<(usize, Range<usize>)>,
    pub arguments: Vec<(String, Value)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Walk {
    pub stages: Vec<Stage>,
    pub at: usize,
    pub faults: Vec<Fault>,
}

impl Walk {
    fn done(stages: Vec<Stage>, at: usize) -> Walk {
        Walk {
            stages,
            at,
            faults: Vec::new(),
        }
    }
}

impl Stage {
    fn new(root: usize, start: usize) -> Stage {
        Stage {
            root,
            start,
            nodes: Vec::new(),
            arguments: Vec::new(),
        }
    }

    pub fn node(&self) -> usize {
        self.nodes.last().map_or(self.root, |(node, _)| *node)
    }
}

struct Step {
    node: usize,
    range: Range<usize>,
    argument: Option<(String, Value)>,
    next: Option<usize>,
}

impl Tree {
    pub fn walk(&self, input: &str, start: usize, level: u8) -> Walk {
        self.follow(input, start, level, vec![Stage::new(ROOT, start)])
    }

    fn follow(&self, input: &str, start: usize, level: u8, mut stages: Vec<Stage>) -> Walk {
        let mut at = start;
        loop {
            let parent = stages.last().map_or(ROOT, Stage::node);
            let (mut steps, faults) = self.steps(parent, input, at, level);
            if steps.len() > 1 {
                let branches = steps.into_iter().map(|step| {
                    let mut stages = stages.clone();
                    let end = step.range.end;
                    match self.enter(step, &mut stages) {
                        Some(next) => self.follow(input, next, level, stages),
                        None => Walk::done(stages, end),
                    }
                });
                let mut branches: Vec<Walk> = branches.collect();
                branches.sort_by_key(|walk| (walk.at < input.len(), !walk.faults.is_empty()));
                return branches.swap_remove(0);
            }
            let Some(step) = steps.pop() else {
                return Walk { stages, at, faults };
            };
            let end = step.range.end;
            match self.enter(step, &mut stages) {
                Some(next) => at = next,
                None => return Walk::done(stages, end),
            }
        }
    }

    fn steps(&self, parent: usize, input: &str, at: usize, level: u8) -> (Vec<Step>, Vec<Fault>) {
        let mut faults = Vec::new();
        let mut steps = Vec::new();
        for child in self.candidates(parent, input, at) {
            if self.node(child).level > level {
                continue;
            }
            match self.step(child, input, at, level) {
                Ok(step) if step.next.is_some() && self.node(child).redirect.is_some() => {
                    return (vec![step], Vec::new());
                }
                Ok(step) => steps.push(step),
                Err(fault) => faults.push(fault),
            }
        }
        (steps, faults)
    }

    fn enter(&self, step: Step, stages: &mut Vec<Stage>) -> Option<usize> {
        if let Some(stage) = stages.last_mut() {
            stage.nodes.push((step.node, step.range));
            stage.arguments.extend(step.argument);
        }
        if let Some((next, target)) = step.next.zip(self.node(step.node).redirect) {
            stages.push(Stage::new(target, next));
        }
        step.next
    }

    fn candidates(&self, parent: usize, input: &str, at: usize) -> Vec<usize> {
        let rest = &input[at..];
        let word = rest.split(' ').next().unwrap_or_default();
        let children = &self.node(parent).children;
        let literal = children.iter().find(|&&child| {
            let node = self.node(child);
            node.argument.is_none() && node.name == word
        });
        match literal {
            Some(&literal) => vec![literal],
            None => children
                .iter()
                .copied()
                .filter(|&child| self.node(child).argument.is_some())
                .collect(),
        }
    }

    fn step(&self, child: usize, input: &str, at: usize, level: u8) -> Result<Step, Fault> {
        let node = self.node(child);
        let mut reader = Reader::new(input, at);
        let argument = match &node.argument {
            None => {
                reader.seek(at + node.name.len());
                None
            }
            Some(argument) => {
                let selectors = level >= SELECTOR_LEVEL;
                let value = read(&mut reader, argument, selectors)?;
                Some((node.name.clone(), value))
            }
        };
        let end = reader.at();
        if !reader.at_end() && !reader.follows(' ') {
            return Err(reader.fault(SEPARATOR, &[]));
        }
        let enough = if node.redirect.is_some() { 1 } else { 2 };
        let more = input[end..].chars().take(enough).count() == enough;
        Ok(Step {
            node: child,
            range: at..end,
            argument,
            next: more.then_some(end + 1),
        })
    }

    pub fn read(&self, input: &str, level: u8) -> Result<Vec<Stage>, Fault> {
        let mut walk = self.walk(input, 0, level);
        if walk.at < input.len() {
            if walk.faults.len() == 1 {
                return Err(walk.faults.remove(0));
            }
            let empty = walk
                .stages
                .first()
                .is_none_or(|stage| stage.nodes.is_empty());
            let key = if empty {
                UNKNOWN_COMMAND
            } else {
                UNKNOWN_ARGUMENT
            };
            return Err(Fault::new(key).at(walk.at));
        }
        let executable = walk
            .stages
            .last()
            .is_some_and(|stage| !stage.nodes.is_empty() && self.node(stage.node()).executable);
        if executable {
            Ok(walk.stages)
        } else {
            Err(Fault::new(UNKNOWN_COMMAND).at(input.len()))
        }
    }
}
