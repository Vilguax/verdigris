use super::error::Fault;
use super::names::{identifier, registry_names, tag_names};
use super::numbers::{Bounds, boolean, bounds, double, integer};
use super::reader::{Reader, Reading};
use super::snbt::{compound, lenient_uuid};
use super::suggest::{self, Completion};
use crate::MAX_USERNAME_LEN;
use crate::gamemode::GameMode;
use crate::nbtfile::Compound;
use crate::static_registries::{ENTITY_TYPE_REGISTRY, static_registry_id};
use crate::text::Component;

const PLAYER: &str = "minecraft:player";
const NOT_APPLICABLE: &str = "argument.entity.options.inapplicable";
const UNTERMINATED: &str = "argument.entity.options.unterminated";
const KINDS: [(char, &str); 6] = [
    ('p', "nearestPlayer"),
    ('a', "allPlayers"),
    ('r', "randomPlayer"),
    ('s', "self"),
    ('e', "allEntities"),
    ('n', "nearestEntity"),
];
const OPTIONS: [&str; 21] = [
    "name",
    "distance",
    "level",
    "x",
    "y",
    "z",
    "dx",
    "dy",
    "dz",
    "x_rotation",
    "y_rotation",
    "limit",
    "sort",
    "gamemode",
    "team",
    "type",
    "tag",
    "nbt",
    "scores",
    "advancements",
    "predicate",
];
const ORDERS: [&str; 4] = ["nearest", "furthest", "random", "arbitrary"];
const MODES: [GameMode; 4] = [
    GameMode::Survival,
    GameMode::Creative,
    GameMode::Adventure,
    GameMode::Spectator,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Arbitrary,
    Nearest,
    Furthest,
    Random,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Players,
    Entities,
    Myself,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    Whole(bool),
    Criteria(Vec<(String, bool)>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Test {
    Kind(String),
    KindTag(String),
    Name(String),
    Mode(GameMode),
    Team(String),
    Tag(String),
    Nbt(Compound),
    Scores(Vec<(String, Bounds<i32>)>),
    Advancements(Vec<(String, Progress)>),
    Predicate(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub negated: bool,
    pub test: Test,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Filter {
    pub scope: Scope,
    pub alive: bool,
    pub order: Order,
    pub limit: usize,
    pub origin: [Option<f64>; 3],
    pub extent: [Option<f64>; 3],
    pub distance: Option<Bounds<f64>>,
    pub level: Option<Bounds<i32>>,
    pub pitch: Option<Bounds<f32>>,
    pub yaw: Option<Bounds<f32>>,
    pub conditions: Vec<Condition>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Selector {
    Name(String),
    Id(u128),
    Filter(Box<Filter>),
}

impl Selector {
    pub fn limit(&self) -> usize {
        match self {
            Selector::Name(_) | Selector::Id(_) => 1,
            Selector::Filter(filter) => filter.limit,
        }
    }

    pub fn only_players(&self) -> bool {
        match self {
            Selector::Name(_) => true,
            Selector::Id(_) => false,
            Selector::Filter(filter) => filter.scope == Scope::Players,
        }
    }

    pub fn is_myself(&self) -> bool {
        matches!(self, Selector::Filter(filter) if filter.scope == Scope::Myself)
    }
}

impl Filter {
    fn new(kind: char) -> Filter {
        let (scope, limit, order) = match kind {
            'p' => (Scope::Players, 1, Order::Nearest),
            'a' => (Scope::Players, usize::MAX, Order::Arbitrary),
            'r' => (Scope::Players, 1, Order::Random),
            's' => (Scope::Myself, 1, Order::Arbitrary),
            'n' => (Scope::Entities, 1, Order::Nearest),
            _ => (Scope::Entities, usize::MAX, Order::Arbitrary),
        };
        Filter {
            scope,
            alive: matches!(kind, 'e' | 'n'),
            order,
            limit,
            origin: [None; 3],
            extent: [None; 3],
            distance: None,
            level: None,
            pitch: None,
            yaw: None,
            conditions: Vec::new(),
        }
    }

    pub fn is_local(&self) -> bool {
        self.distance.is_some() || self.origin.iter().chain(&self.extent).any(Option::is_some)
    }

    fn holds(&self, negated: bool, wanted: impl Fn(&Test) -> bool) -> bool {
        let mut conditions = self.conditions.iter();
        conditions.any(|condition| condition.negated == negated && wanted(&condition.test))
    }

    fn applies(&self, option: &str, seen: &Seen) -> bool {
        let test: fn(&Test) -> bool = match option {
            "name" => |test| matches!(test, Test::Name(_)),
            "gamemode" => |test| matches!(test, Test::Mode(_)),
            "team" => |test| matches!(test, Test::Team(_)),
            "type" => |test| matches!(test, Test::Kind(_)),
            "scores" => |test| matches!(test, Test::Scores(_)),
            "advancements" => |test| matches!(test, Test::Advancements(_)),
            _ => |_| false,
        };
        if self.holds(false, test) {
            return false;
        }
        match option {
            "x" => self.origin[0].is_none(),
            "y" => self.origin[1].is_none(),
            "z" => self.origin[2].is_none(),
            "dx" => self.extent[0].is_none(),
            "dy" => self.extent[1].is_none(),
            "dz" => self.extent[2].is_none(),
            "distance" => self.distance.is_none(),
            "level" => self.level.is_none(),
            "x_rotation" => self.pitch.is_none(),
            "y_rotation" => self.yaw.is_none(),
            "limit" => self.scope != Scope::Myself && !seen.limit,
            "sort" => self.scope != Scope::Myself && !seen.sort,
            _ => true,
        }
    }
}

#[derive(Default)]
struct Seen {
    limit: bool,
    sort: bool,
}

pub fn selector(reader: &mut Reader, allowed: bool) -> Reading<Selector> {
    let start = reader.at();
    if reader.accept('@') {
        if !allowed {
            return Err(Fault::new("argument.entity.selector.not_allowed").at(start));
        }
        return filter(reader).map(|filter| Selector::Filter(Box::new(filter)));
    }
    let name = reader.text()?;
    if let Some(uuid) = lenient_uuid(&name) {
        return Ok(Selector::Id(uuid));
    }
    if name.is_empty() || name.encode_utf16().count() > MAX_USERNAME_LEN {
        reader.seek(start);
        return Err(reader.fault("argument.entity.invalid", &[]));
    }
    Ok(Selector::Name(name))
}

pub fn kind_options(rest: &str) -> Vec<Completion> {
    let kinds = KINDS.iter().map(|(letter, name)| Completion {
        text: format!("@{letter}"),
        tooltip: Some(Component::translate(format!(
            "argument.entity.selector.{name}"
        ))),
    });
    kinds.filter(|kind| kind.text.starts_with(rest)).collect()
}

pub fn filter(reader: &mut Reader) -> Reading<Filter> {
    let sign = reader.at().saturating_sub(1);
    let shown = &reader.input()[sign..];
    reader.hint(sign, || kind_options(shown));
    let start = reader.at();
    let Some(kind) = reader.take() else {
        return Err(reader.fault("argument.entity.selector.missing", &[]));
    };
    if !KINDS.iter().any(|(letter, _)| *letter == kind) {
        reader.seek(start);
        let shown = format!("@{kind}");
        return Err(reader.fault("argument.entity.selector.unknown", &[&shown]));
    }
    let mut filter = Filter::new(kind);
    let after = reader.at();
    reader.hint(after, || vec![Completion::plain("[")]);
    if reader.accept('[') {
        options(reader, &mut filter)?;
        reader.forget_hint();
    }
    Ok(filter)
}

fn hint_options(reader: &mut Reader, filter: &Filter, seen: &Seen) {
    let at = reader.at();
    let rest = reader.rest().to_ascii_lowercase();
    reader.hint(at, || {
        let usable = OPTIONS
            .iter()
            .filter(|option| option.starts_with(&rest) && filter.applies(option, seen));
        usable
            .map(|option| Completion {
                text: format!("{option}="),
                tooltip: Some(Component::translate(format!(
                    "argument.entity.options.{option}.description"
                ))),
            })
            .collect()
    });
}

fn options(reader: &mut Reader, filter: &mut Filter) -> Reading<()> {
    let mut seen = Seen::default();
    hint_options(reader, filter, &seen);
    reader.skip_blanks();
    while !reader.at_end() && !reader.follows(']') {
        reader.skip_blanks();
        let start = reader.at();
        let name = reader.text()?;
        if !OPTIONS.contains(&name.as_str()) {
            return Err(Fault::with("argument.entity.options.unknown", &[&name]).at(start));
        }
        if !filter.applies(&name, &seen) {
            return Err(Fault::with(NOT_APPLICABLE, &[&name]).at(start));
        }
        reader.skip_blanks();
        if !reader.accept('=') {
            return Err(Fault::with("argument.entity.options.valueless", &[&name]).at(start));
        }
        reader.forget_hint();
        reader.skip_blanks();
        option(reader, &name, filter, &mut seen)?;
        reader.skip_blanks();
        let after = reader.at();
        reader.hint(after, || [",", "]"].map(Completion::plain).into());
        if reader.at_end() {
            break;
        }
        if reader.accept(',') {
            hint_options(reader, filter, &seen);
        } else if !reader.follows(']') {
            return Err(reader.fault(UNTERMINATED, &[]));
        }
    }
    if reader.accept(']') {
        return Ok(());
    }
    Err(reader.fault(UNTERMINATED, &[]))
}

fn negation(reader: &mut Reader) -> bool {
    reader.skip_blanks();
    let negated = reader.accept('!');
    if negated {
        reader.skip_blanks();
    }
    negated
}

fn exclusive(
    reader: &mut Reader,
    filter: &Filter,
    name: &str,
    (start, negated): (usize, bool),
    same: impl Fn(&Test) -> bool,
) -> Reading<()> {
    if !negated && filter.holds(true, same) {
        reader.seek(start);
        return Err(reader.fault(NOT_APPLICABLE, &[name]));
    }
    Ok(())
}

fn option(reader: &mut Reader, name: &str, filter: &mut Filter, seen: &mut Seen) -> Reading<()> {
    let start = reader.at();
    match name {
        "x" => filter.origin[0] = Some(double(reader)?),
        "y" => filter.origin[1] = Some(double(reader)?),
        "z" => filter.origin[2] = Some(double(reader)?),
        "dx" => filter.extent[0] = Some(double(reader)?),
        "dy" => filter.extent[1] = Some(double(reader)?),
        "dz" => filter.extent[2] = Some(double(reader)?),
        "x_rotation" => filter.pitch = Some(bounds(reader, "float", false)?),
        "y_rotation" => filter.yaw = Some(bounds(reader, "float", false)?),
        "distance" => {
            let distance: Bounds<f64> = bounds(reader, "double", true)?;
            if distance.min.is_some_and(|min| min < 0.0)
                || distance.max.is_some_and(|max| max < 0.0)
            {
                let key = "argument.entity.options.distance.negative";
                return Err(Fault::new(key).at(start));
            }
            filter.distance = Some(distance);
        }
        "level" => {
            let level: Bounds<i32> = bounds(reader, "int", true)?;
            if level.min.is_some_and(|min| min < 0) || level.max.is_some_and(|max| max < 0) {
                let key = "argument.entity.options.level.negative";
                return Err(Fault::new(key).at(start));
            }
            filter.level = Some(level);
            only_players(filter);
        }
        "limit" => {
            let limit = integer(reader)?;
            if limit < 1 {
                let key = "argument.entity.options.limit.toosmall";
                return Err(Fault::new(key).at(start));
            }
            filter.limit = limit as usize;
            seen.limit = true;
        }
        "sort" => {
            let rest = reader.rest();
            reader.hint(start, || suggest::matching(rest, ORDERS));
            filter.order = match reader.word() {
                "nearest" => Order::Nearest,
                "furthest" => Order::Furthest,
                "random" => Order::Random,
                "arbitrary" => Order::Arbitrary,
                other => {
                    let key = "argument.entity.options.sort.irreversible";
                    return Err(Fault::with(key, &[other]).at(start));
                }
            };
            seen.sort = true;
        }
        _ => condition(reader, name, filter)?,
    }
    Ok(())
}

fn only_players(filter: &mut Filter) {
    if filter.scope == Scope::Entities {
        filter.scope = Scope::Players;
    }
}

fn condition(reader: &mut Reader, name: &str, filter: &mut Filter) -> Reading<()> {
    let start = reader.at();
    let mut negated = false;
    if !matches!(name, "scores" | "advancements") {
        negated = negation(reader);
    }
    let origin = (start, negated);
    let test = match name {
        "name" => {
            exclusive(reader, filter, name, origin, |t| matches!(t, Test::Name(_)))?;
            Test::Name(reader.text()?)
        }
        "team" => {
            exclusive(reader, filter, name, origin, |t| matches!(t, Test::Team(_)))?;
            Test::Team(reader.word().to_owned())
        }
        "gamemode" => {
            exclusive(reader, filter, name, origin, |t| matches!(t, Test::Mode(_)))?;
            let shown = &reader.input()[start..];
            reader.hint(start, || mode_options(shown));
            let word = reader.word();
            let mode = GameMode::parse(word).ok_or_else(|| {
                let key = "argument.entity.options.mode.invalid";
                Fault::with(key, &[word]).at(start)
            })?;
            only_players(filter);
            Test::Mode(mode)
        }
        "type" => entity_kind(reader, filter, origin)?,
        "tag" => Test::Tag(reader.word().to_owned()),
        "nbt" => Test::Nbt(compound(reader)?),
        "scores" => Test::Scores(scores(reader)?),
        "advancements" => Test::Advancements(advancements(reader)?),
        _ => Test::Predicate(identifier(reader)?),
    };
    filter.conditions.push(Condition { negated, test });
    Ok(())
}

fn mode_options(shown: &str) -> Vec<Completion> {
    let names = MODES.iter().map(|mode| mode.name());
    match shown.strip_prefix('!') {
        Some(rest) => suggest::prefixed("!", suggest::starting(rest, names)),
        None => {
            let mut options = suggest::starting(shown, names.clone());
            if shown.is_empty() {
                options.extend(suggest::prefixed("!", suggest::starting(shown, names)));
            }
            options
        }
    }
}

fn kind_hints(shown: &str) -> Vec<Completion> {
    let kinds = registry_names(ENTITY_TYPE_REGISTRY).unwrap_or_default();
    let tags = tag_names(ENTITY_TYPE_REGISTRY);
    let mut options = suggest::resources(shown, "!", kinds.clone());
    options.extend(suggest::resources(shown, "!#", tags.clone()));
    options.extend(suggest::resources(shown, "", kinds));
    options.extend(suggest::resources(shown, "#", tags));
    options
}

fn entity_kind(reader: &mut Reader, filter: &mut Filter, origin: (usize, bool)) -> Reading<Test> {
    let (start, negated) = origin;
    let shown = &reader.input()[start..];
    reader.hint(start, || kind_hints(shown));
    let any = |test: &Test| matches!(test, Test::Kind(_) | Test::KindTag(_));
    if reader.accept('#') {
        reader.forget_hint();
        return identifier(reader).map(Test::KindTag);
    }
    if !negated && (filter.holds(true, any) || filter.holds(false, any)) {
        reader.seek(start);
        return Err(reader.fault(NOT_APPLICABLE, &["type"]));
    }
    let kind = identifier(reader)?;
    if static_registry_id(ENTITY_TYPE_REGISTRY, &kind).is_none() {
        let key = "argument.entity.options.type.invalid";
        return Err(Fault::with(key, &[&kind]).at(start));
    }
    if kind == PLAYER && !negated {
        only_players(filter);
    }
    Ok(Test::Kind(kind))
}

fn scores(reader: &mut Reader) -> Reading<Vec<(String, Bounds<i32>)>> {
    let mut scores = Vec::new();
    reader.expect('{')?;
    reader.skip_blanks();
    while !reader.at_end() && !reader.follows('}') {
        reader.skip_blanks();
        let objective = reader.word().to_owned();
        reader.skip_blanks();
        reader.expect('=')?;
        reader.skip_blanks();
        scores.push((objective, bounds(reader, "int", true)?));
        reader.skip_blanks();
        reader.accept(',');
    }
    reader.expect('}')?;
    Ok(scores)
}

fn advancements(reader: &mut Reader) -> Reading<Vec<(String, Progress)>> {
    let mut wanted = Vec::new();
    reader.expect('{')?;
    reader.skip_blanks();
    while !reader.at_end() && !reader.follows('}') {
        reader.skip_blanks();
        let name = identifier(reader)?;
        reader.skip_blanks();
        reader.expect('=')?;
        reader.skip_blanks();
        let progress = if reader.accept('{') {
            Progress::Criteria(criteria(reader)?)
        } else {
            Progress::Whole(boolean(reader)?)
        };
        wanted.push((name, progress));
        reader.skip_blanks();
        reader.accept(',');
    }
    reader.expect('}')?;
    Ok(wanted)
}

fn criteria(reader: &mut Reader) -> Reading<Vec<(String, bool)>> {
    let mut criteria = Vec::new();
    reader.skip_blanks();
    while !reader.at_end() && !reader.follows('}') {
        reader.skip_blanks();
        let name = reader.word().to_owned();
        reader.skip_blanks();
        reader.expect('=')?;
        reader.skip_blanks();
        criteria.push((name, boolean(reader)?));
        reader.skip_blanks();
        reader.accept(',');
    }
    reader.skip_blanks();
    reader.expect('}')?;
    reader.skip_blanks();
    Ok(criteria)
}

pub fn is_selector(text: &str) -> bool {
    let mut reader = Reader::new(text, 0);
    selector(&mut reader, true).is_ok() && reader.at_end()
}
