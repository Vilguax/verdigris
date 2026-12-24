use verdigris_protocol::commands::{
    Bounds, Condition, Fault, Filter, Order, Progress, Scope, Selector, Test,
};
use verdigris_protocol::nbtfile::{Compound, Tag};
use verdigris_protocol::{Aabb, ENTITY_TYPE_REGISTRY, network_data, static_registry_id};

use super::crowd::Being;
use super::realm::Realm;
use super::source::Source;
use crate::creatures::wrap;
use crate::presence::distance_squared;
use crate::teleport::{next_rand, seed_rng};

const LOWEST_ANGLE: f32 = 0.0;
const HIGHEST_ANGLE: f32 = 359.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wanted {
    Entities,
    Players,
}

pub(crate) async fn found(
    realm: &Realm,
    source: &Source,
    selector: &Selector,
    wanted: Wanted,
) -> Result<Vec<Being>, Fault> {
    let found = select(realm, source, selector, wanted).await;
    if found.is_empty() {
        return Err(Fault::new(match wanted {
            Wanted::Entities => "argument.entity.notfound.entity",
            Wanted::Players => "argument.entity.notfound.player",
        }));
    }
    Ok(found)
}

async fn identified(realm: &Realm, uuid: u128, wanted: Wanted) -> Option<Being> {
    if let Some(sheet) = realm.registry.sheet_of(uuid) {
        return Some(Being::of_player(sheet));
    }
    if wanted == Wanted::Players {
        return None;
    }
    let mut crowd = realm.crowd(true).await.into_iter();
    crowd.find(|being| being.uuid == uuid)
}

pub(crate) async fn select(
    realm: &Realm,
    source: &Source,
    selector: &Selector,
    wanted: Wanted,
) -> Vec<Being> {
    let filter = match selector {
        Selector::Name(name) => {
            let sheet = realm.registry.sheet_named(name);
            return sheet.map(Being::of_player).into_iter().collect();
        }
        Selector::Id(uuid) => return identified(realm, *uuid, wanted).await.into_iter().collect(),
        Selector::Filter(filter) => filter,
    };
    let mut crowd = match (filter.scope, source.entity) {
        (Scope::Myself, None) => Vec::new(),
        (Scope::Myself, Some(uuid)) => {
            let myself = identified(realm, uuid, wanted).await;
            myself.into_iter().collect()
        }
        (Scope::Players, _) => realm.crowd(false).await,
        (Scope::Entities, _) => realm.crowd(wanted == Wanted::Entities).await,
    };
    let origin = std::array::from_fn(|axis| filter.origin[axis].unwrap_or(source.pos[axis]));
    crowd.retain(|being| fits(filter, origin, being));
    let crowd = resembling(realm, filter, crowd).await;
    chosen(filter, origin, crowd)
}

fn squared_within(range: &Bounds<f64>, squared: f64) -> bool {
    range.min.is_none_or(|min| squared >= min * min)
        && range.max.is_none_or(|max| squared <= max * max)
}

fn faces(range: &Bounds<f32>, angle: f32) -> bool {
    let low = wrap(range.min.unwrap_or(LOWEST_ANGLE));
    let high = wrap(range.max.unwrap_or(HIGHEST_ANGLE));
    let angle = wrap(angle);
    if low > high {
        angle >= low || angle <= high
    } else {
        (low..=high).contains(&angle)
    }
}

fn box_of(filter: &Filter, origin: [f64; 3]) -> Option<Aabb> {
    if filter.extent.iter().all(Option::is_none) {
        return None;
    }
    let extent = filter.extent.map(Option::unwrap_or_default);
    Some(Aabb {
        min: std::array::from_fn(|axis| origin[axis] + extent[axis].min(0.0)),
        max: std::array::from_fn(|axis| origin[axis] + extent[axis].max(0.0) + 1.0),
    })
}

fn fits(filter: &Filter, origin: [f64; 3], being: &Being) -> bool {
    let near = |range: &Bounds<f64>| squared_within(range, distance_squared(origin, being.pos));
    let skilled = |range: &Bounds<i32>| {
        let sheet = being.player();
        sheet.is_some_and(|sheet| range.contains(sheet.level))
    };
    (being.alive || !filter.alive)
        && filter.distance.as_ref().is_none_or(near)
        && box_of(filter, origin).is_none_or(|area| area.intersects(&being.bounds))
        && filter.level.as_ref().is_none_or(skilled)
        && (filter.pitch.as_ref()).is_none_or(|range| faces(range, being.pitch))
        && (filter.yaw.as_ref()).is_none_or(|range| faces(range, being.yaw))
        && filter
            .conditions
            .iter()
            .all(|condition| holds(condition, being))
}

fn is_tagged(kind: &str, tag: &str) -> bool {
    let id = static_registry_id(ENTITY_TYPE_REGISTRY, kind);
    let mut groups = network_data().tags.iter();
    let group = groups.find(|group| group.registry == ENTITY_TYPE_REGISTRY);
    let found = group.and_then(|group| group.tags.iter().find(|known| known.name == tag));
    found.is_some_and(|found| id.is_some_and(|id| found.ids.contains(&id)))
}

fn pending(progress: &Progress) -> bool {
    match progress {
        Progress::Whole(done) => !done,
        Progress::Criteria(criteria) => criteria.iter().all(|(_, done)| !done),
    }
}

fn holds(condition: &Condition, being: &Being) -> bool {
    let holds = match &condition.test {
        Test::Kind(kind) => being.kind == kind,
        Test::KindTag(tag) => is_tagged(being.kind, tag),
        Test::Name(name) => being.name() == *name,
        Test::Mode(mode) => {
            let sheet = being.player();
            sheet.is_some_and(|sheet| sheet.mode == mode.game_type())
        }
        Test::Team(team) => team.is_empty(),
        Test::Tag(tag) if tag.is_empty() => being.tags.is_empty(),
        Test::Tag(tag) => being.tags.contains(tag),
        Test::Scores(scores) => return scores.is_empty(),
        Test::Advancements(wanted) => return wanted.iter().all(|(_, progress)| pending(progress)),
        Test::Predicate(_) => return false,
        Test::Nbt(_) => return true,
    };
    holds != condition.negated
}

async fn resembling(realm: &Realm, filter: &Filter, crowd: Vec<Being>) -> Vec<Being> {
    let looks = filter.conditions.iter().filter_map(|condition| {
        let Test::Nbt(wanted) = &condition.test else {
            return None;
        };
        Some((wanted, condition.negated))
    });
    let looks: Vec<(&Compound, bool)> = looks.collect();
    if looks.is_empty() {
        return crowd;
    }
    let mut kept = Vec::new();
    for being in crowd {
        let told = realm.portray(&being).await.unwrap_or_default();
        let alike = |(wanted, negated): &(&Compound, bool)| includes(&told, wanted) != *negated;
        if looks.iter().all(alike) {
            kept.push(being);
        }
    }
    kept
}

fn includes(told: &Compound, wanted: &Compound) -> bool {
    wanted.iter().all(|(name, wanted)| {
        let found = name.to_text().and_then(|name| told.get(&name));
        found.is_some_and(|found| resembles(found, wanted))
    })
}

pub(crate) fn resembles(told: &Tag, wanted: &Tag) -> bool {
    if let (Tag::Compound(told), Tag::Compound(wanted)) = (told, wanted) {
        return includes(told, wanted);
    }
    let (Tag::List(_), Tag::List(_)) = (told, wanted) else {
        return told == wanted;
    };
    let told = told.as_list().unwrap_or_default();
    let wanted = wanted.as_list().unwrap_or_default();
    if wanted.is_empty() {
        return told.is_empty();
    }
    let present = |wanted: &Tag| told.iter().any(|told| resembles(told, wanted));
    wanted.iter().all(present)
}

fn chosen(filter: &Filter, origin: [f64; 3], mut crowd: Vec<Being>) -> Vec<Being> {
    let away = |being: &Being| distance_squared(origin, being.pos);
    match filter.order {
        Order::Arbitrary => {}
        Order::Nearest => crowd.sort_by(|a, b| away(a).total_cmp(&away(b))),
        Order::Furthest => crowd.sort_by(|a, b| away(b).total_cmp(&away(a))),
        Order::Random => {
            let mut dice = seed_rng();
            for last in (1..crowd.len()).rev() {
                let other = (next_rand(&mut dice) % (last as u64 + 1)) as usize;
                crowd.swap(last, other);
            }
        }
    }
    crowd.truncate(filter.limit);
    crowd
}
