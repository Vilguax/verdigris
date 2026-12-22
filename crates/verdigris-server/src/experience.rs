use std::sync::Arc;

use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::survival::{
    packet_ids::clientbound as survival_ids, set_experience_payload,
};
use verdigris_protocol::{
    Arg, Component, GameMode, argument_error_component, failure, parse_integer,
    player_display_name, remove_entities_payload, take_item_entity_payload,
};

use crate::console::Lines;
use crate::registry::{PlayerHandle, PlayerRegistry};
use crate::survival::{Noise, play_sound_to_all, send};
use crate::transport::ClientStream as TcpStream;
use crate::{
    Framing, Session, resolve_targets, send_lines, send_system_line, send_unknown_command,
};

const LEVEL_UP_SOUND: &str = "minecraft:entity.player.levelup";
const LEVEL_UP_STEP: i32 = 5;
const LEVEL_UP_PAUSE: i32 = 100;
const LEVEL_UP_VOLUME: f32 = 0.75;
const FULL_VOLUME_LEVEL: i32 = 30;
const PICKUP_PAUSE: i32 = 2;
const DEATH_POINTS_PER_LEVEL: i32 = 7;
const DEATH_POINTS_MAX: i32 = 100;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Experience {
    level: i32,
    progress: f32,
    total: i32,
    announced: Option<i32>,
    fanfare: Option<f32>,
    last_fanfare: i32,
    age: i32,
    pickup_pause: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct News {
    pub fanfare: Option<f32>,
    pub bar: Option<(f32, i32, i32)>,
}

pub fn points_to_next_level(level: i32) -> i32 {
    let (base, first, step) = match level {
        30.. => (112i32, 30, 9i32),
        15.. => (37, 15, 5),
        _ => (7, 0, 2),
    };
    base.wrapping_add((level - first).wrapping_mul(step))
}

impl Experience {
    pub fn restored(level: i32, progress: f32, total: i32) -> Self {
        let progress = if progress.is_finite() { progress } else { 0.0 };
        Experience {
            level: level.max(0),
            progress: progress.clamp(0.0, 1.0),
            total: total.max(0),
            ..Experience::default()
        }
    }

    pub fn stored(&self) -> (i32, f32, i32) {
        (self.level, self.progress, self.total)
    }

    pub fn level(&self) -> i32 {
        self.level
    }

    pub fn points(&self) -> i32 {
        (self.progress * self.needed()) as i32
    }

    fn needed(&self) -> f32 {
        points_to_next_level(self.level) as f32
    }

    pub fn give_points(&mut self, points: i32) {
        self.progress += points as f32 / self.needed();
        self.total = self.total.wrapping_add(points).max(0);
        while self.progress < 0.0 {
            let owed = self.progress * self.needed();
            let floor = self.level == 0;
            self.give_levels(-1);
            self.progress = if floor {
                0.0
            } else {
                1.0 + owed / self.needed()
            };
        }
        while self.progress >= 1.0 {
            let rest = (self.progress - 1.0) * self.needed();
            self.give_levels(1);
            self.progress = rest / self.needed();
        }
        if !self.progress.is_finite() {
            self.progress = 0.0;
        }
    }

    pub fn give_levels(&mut self, levels: i32) {
        self.announced = None;
        self.level = self.level.saturating_add(levels);
        if self.level < 0 {
            self.level = 0;
            self.progress = 0.0;
            self.total = 0;
        }
        if levels > 0
            && self.level % LEVEL_UP_STEP == 0
            && self.last_fanfare < self.age - LEVEL_UP_PAUSE
        {
            let loudness = self.level.min(FULL_VOLUME_LEVEL) as f32 / FULL_VOLUME_LEVEL as f32;
            self.fanfare = Some(loudness * LEVEL_UP_VOLUME);
            self.last_fanfare = self.age;
        }
    }

    pub fn set_levels(&mut self, levels: i32) {
        self.announced = None;
        self.level = levels.max(0);
    }

    pub fn set_points(&mut self, points: i32) -> bool {
        let needed = points_to_next_level(self.level);
        if points >= needed {
            return false;
        }
        self.announced = None;
        self.progress = points.max(0) as f32 / needed as f32;
        true
    }

    pub fn left_at_death(&self) -> i32 {
        let points = self.level.wrapping_mul(DEATH_POINTS_PER_LEVEL);
        points.min(DEATH_POINTS_MAX)
    }

    pub fn advance(&mut self) {
        self.age = self.age.saturating_add(1);
        self.pickup_pause = (self.pickup_pause - 1).max(0);
    }

    pub fn can_pick_up(&self) -> bool {
        self.pickup_pause == 0
    }

    pub fn pick_up(&mut self, points: i32) {
        self.pickup_pause = PICKUP_PAUSE;
        self.give_points(points);
    }

    pub fn announce(&mut self) -> (f32, i32, i32) {
        self.announced = Some(self.total);
        (self.progress, self.level, self.total)
    }

    pub fn take_news(&mut self) -> News {
        News {
            fanfare: self.fanfare.take(),
            bar: (self.announced != Some(self.total)).then(|| self.announce()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unit {
    Points,
    Levels,
}

impl Unit {
    fn parse(token: Option<&str>) -> Option<Self> {
        match token? {
            "points" => Some(Unit::Points),
            "levels" => Some(Unit::Levels),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Unit::Points => "points",
            Unit::Levels => "levels",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    Add,
    Set,
}

impl Change {
    fn name(self) -> &'static str {
        match self {
            Change::Add => "add",
            Change::Set => "set",
        }
    }

    fn apply(self, experience: &mut Experience, amount: i32, unit: Unit) -> bool {
        match (self, unit) {
            (Change::Add, Unit::Points) => experience.give_points(amount),
            (Change::Add, Unit::Levels) => experience.give_levels(amount),
            (Change::Set, Unit::Points) => return experience.set_points(amount),
            (Change::Set, Unit::Levels) => experience.set_levels(amount),
        }
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Order<'a> {
    Change {
        change: Change,
        selector: &'a str,
        amount: i32,
        unit: Unit,
    },
    Query {
        selector: &'a str,
        unit: Unit,
    },
}

impl Order<'_> {
    pub(crate) fn selector(&self) -> &str {
        let (Order::Change { selector, .. } | Order::Query { selector, .. }) = self;
        selector
    }

    pub(crate) fn is_query(&self) -> bool {
        matches!(self, Order::Query { .. })
    }

    pub(crate) fn run(&self, registry: &PlayerRegistry, targets: &[PlayerHandle]) -> Lines {
        match (*self, targets) {
            (
                Order::Change {
                    change,
                    amount,
                    unit,
                    ..
                },
                _,
            ) => change_all(registry, targets, change, amount, unit),
            (Order::Query { selector, unit }, [target]) if selector != "@a" => {
                Ok(vec![query(registry, target, unit)])
            }
            (Order::Query { selector, .. }, _) => {
                let key = "argument.player.toomany";
                Err(vec![argument_error_component(key, selector)])
            }
        }
    }
}

pub(crate) fn parse_order(command: &str) -> Option<Order<'_>> {
    let mut tokens = command.split_whitespace().skip(1);
    let action = tokens.next()?;
    let selector = tokens.next()?;
    let order = match action {
        "query" => Order::Query {
            selector,
            unit: Unit::parse(tokens.next())?,
        },
        "add" | "set" => {
            let (change, least) = match action {
                "add" => (Change::Add, i32::MIN),
                _ => (Change::Set, 0),
            };
            let amount = parse_integer(tokens.next()?, least).ok()?;
            let unit = match tokens.next() {
                None => Unit::Points,
                token => Unit::parse(token)?,
            };
            Order::Change {
                change,
                selector,
                amount,
                unit,
            }
        }
        _ => return None,
    };
    tokens.next().is_none().then_some(order)
}

fn feedback(change: Change, amount: i32, unit: Unit, reached: &[&PlayerHandle]) -> Component {
    let (change, unit) = (change.name(), unit.name());
    let (count, whom) = match reached {
        [only] => ("single", shown_name(only)),
        many => ("multiple", Arg::Int(many.len() as i32)),
    };
    Component::translate(format!(
        "commands.experience.{change}.{unit}.success.{count}"
    ))
    .with(Arg::Int(amount))
    .with(whom)
}

fn shown_name(player: &PlayerHandle) -> Arg {
    Arg::Comp(Box::new(player_display_name(&player.name, player.uuid)))
}

fn change_all(
    registry: &PlayerRegistry,
    targets: &[PlayerHandle],
    change: Change,
    amount: i32,
    unit: Unit,
) -> Lines {
    let reached: Vec<&PlayerHandle> = targets
        .iter()
        .filter(|target| {
            registry
                .with_experience(target.uuid, |xp| change.apply(xp, amount, unit))
                .unwrap_or(true)
        })
        .collect();
    if reached.is_empty() {
        let refusal = Component::translate("commands.experience.set.points.invalid");
        return Err(vec![failure(refusal)]);
    }
    Ok(vec![feedback(change, amount, unit, &reached)])
}

fn query(registry: &PlayerRegistry, target: &PlayerHandle, unit: Unit) -> Component {
    let value = registry
        .with_experience(target.uuid, |xp| match unit {
            Unit::Points => xp.points(),
            Unit::Levels => xp.level(),
        })
        .unwrap_or_default();
    Component::translate(format!("commands.experience.query.{}", unit.name()))
        .with(shown_name(target))
        .with(Arg::Int(value))
}

pub(crate) async fn handle_command(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &Session<'_>,
    command: &str,
) -> bool {
    let Some(order) = parse_order(command) else {
        return send_unknown_command(stream, framing, command).await;
    };
    let selector = order.selector();
    let targets = resolve_targets(session, selector);
    if targets.is_empty() {
        let error = argument_error_component("argument.entity.notfound.player", selector);
        return send_system_line(stream, framing, &error).await;
    }
    let (Ok(lines) | Err(lines)) = order.run(&session.registry, &targets);
    send_lines(stream, framing, lines).await
}

pub(crate) async fn tick(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    let (registry, uuid) = (Arc::clone(&session.registry), session.uuid);
    let ready = registry.with_experience(uuid, |xp| {
        xp.advance();
        xp.can_pick_up()
    });
    if ready == Some(true) && pick_up_orb(stream, framing, session).await {
        return true;
    }
    let news = registry.with_experience(uuid, Experience::take_news);
    let News { fanfare, bar } = news.unwrap_or_default();
    if let Some(volume) = fanfare {
        let noise = Noise {
            volume,
            ..Noise::of_player(LEVEL_UP_SOUND)
        };
        if play_sound_to_all(stream, framing, session, noise).await {
            return true;
        }
    }
    let Some((progress, level, total)) = bar else {
        return false;
    };
    let payload = set_experience_payload(progress, level, total);
    send(stream, framing, survival_ids::SET_EXPERIENCE, &payload).await
}

async fn pick_up_orb(stream: &mut TcpStream, framing: &Framing, session: &Session<'_>) -> bool {
    if session.player.mode == GameMode::Spectator || session.player.survival.vitals.is_dead() {
        return false;
    }
    let (registry, collector) = (&session.registry, session.entity_id);
    let area = session.player.reach_box();
    let Some(orb) = registry.orbs.absorb(&area, collector) else {
        return false;
    };
    registry.with_experience(session.uuid, |xp| xp.pick_up(orb.value));
    let taken = take_item_entity_payload(orb.id, collector, 1);
    let removed = remove_entities_payload(&[orb.id]);
    let mut packets = vec![(play_cb::TAKE_ITEM_ENTITY, taken)];
    if orb.emptied {
        packets.push((play_cb::REMOVE_ENTITIES, removed));
    }
    for (id, payload) in packets {
        if send(stream, framing, id, &payload).await {
            return true;
        }
    }
    false
}

pub(crate) fn bar_payload(session: &Session<'_>) -> Vec<u8> {
    let bar = session
        .registry
        .with_experience(session.uuid, Experience::announce);
    let (progress, level, total) = bar.unwrap_or_default();
    set_experience_payload(progress, level, total)
}

pub(crate) fn spill(session: &Session<'_>) {
    let registry = &session.registry;
    let points = registry.with_experience(session.uuid, |xp| xp.left_at_death());
    let (x, y, z) = session.player.pos;
    registry.drop_experience([x, y, z], points.unwrap_or_default());
}

pub(crate) fn lose(session: &Session<'_>) {
    session
        .registry
        .with_experience(session.uuid, |xp| *xp = Experience::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(level: i32, progress: f32, total: i32) -> Experience {
        Experience {
            level,
            progress,
            total,
            ..Experience::default()
        }
    }

    fn state(xp: &Experience) -> (i32, u32, i32) {
        (xp.level, xp.progress.to_bits(), xp.total)
    }

    fn aged(mut xp: Experience, ticks: i32) -> Experience {
        for _ in 0..ticks {
            xp.advance();
        }
        xp
    }

    #[test]
    fn needs_match_the_official_server() {
        for (level, needed) in [
            (0, 7),
            (1, 9),
            (14, 35),
            (15, 37),
            (16, 42),
            (29, 107),
            (30, 112),
            (31, 121),
            (32, 130),
            (100, 742),
            (21863, 196_609),
            (238_609_312, -2_147_483_646),
        ] {
            assert_eq!(points_to_next_level(level), needed, "niveau {level}");
        }
    }

    #[test]
    fn a_death_leaves_what_the_official_server_leaves() {
        for (level, points) in [
            (0, 0),
            (1, 7),
            (14, 98),
            (15, 100),
            (1000, 100),
            (400_000_000, -1_494_967_296),
            (i32::MAX, 100),
        ] {
            assert_eq!(at(level, 0.5, 0).left_at_death(), points, "niveau {level}");
        }
    }

    #[test]
    fn points_given_match_the_official_server_to_the_bit() {
        for (gifts, expected) in [
            (&[7][..], (1, 0, 7)),
            (&[100], (7, 0x3edb_6db2, 100)),
            (&[7, 100], (7, 0x3f43_0c31, 107)),
            (&[7, -5], (0, 0x3e92_4924, 2)),
            (&[1395], (30, 0, 1395)),
            (&[1_000_000], (489, 0x3e90_97e9, 1_000_000)),
            (&[i32::MAX], (21863, 0x3ebc_bc42, i32::MAX)),
            (&[i32::MAX, 1000], (21863, 0x3ebf_56ec, 0)),
            (&[-5], (0, 0, 0)),
        ] {
            let mut xp = Experience::default();
            for &points in gifts {
                xp.give_points(points);
            }
            assert_eq!(state(&xp), expected, "{gifts:?}");
        }
        let mut xp = at(9, 0.0, 0);
        xp.give_points(30);
        assert_eq!(state(&xp), (10, 0x3e3d_a132, 30));
        let mut xp = at(30, 0.0, 0);
        xp.give_points(-3);
        assert_eq!(state(&xp), (29, 0.971_962_63f32.to_bits(), 0));
    }

    #[test]
    fn levels_move_alone_and_stop_at_both_ends() {
        let mut xp = at(1, 0.5, 11);
        xp.give_levels(4);
        assert_eq!(state(&xp), (5, 0.5f32.to_bits(), 11));
        xp.set_levels(20);
        assert_eq!(state(&xp), (20, 0.5f32.to_bits(), 11));
        xp.give_levels(i32::MAX);
        assert_eq!(state(&xp), (i32::MAX, 0.5f32.to_bits(), 11));
        xp.give_levels(i32::MIN);
        assert_eq!(state(&xp), (0, 0, 0));
        let mut xp = at(1, 0.0, 7);
        xp.give_levels(-1);
        assert_eq!(state(&xp), (0, 0, 7));
    }

    #[test]
    fn points_are_set_below_the_next_level_only() {
        let mut xp = at(30, 0.0, 9);
        assert!(!xp.set_points(112));
        assert_eq!(state(&xp), (30, 0, 9));
        assert!(xp.set_points(111));
        assert_eq!(state(&xp), (30, 0x3f7d_b6db, 9));
        for (progress, points) in [(0.5, 69), (0.991_071_4, 137), (0.428_571_28, 59)] {
            assert_eq!(at(33, progress, 0).points(), points);
        }
    }

    #[test]
    fn extreme_levels_never_hang_nor_leave_a_broken_bar() {
        for level in [
            238_609_311,
            238_609_312,
            477_218_606,
            1_431_655_783,
            i32::MAX,
        ] {
            for points in [i32::MIN, -1, 0, 1, i32::MAX] {
                let mut xp = at(level, 0.0, 0);
                xp.give_points(points);
                assert!(xp.progress.is_finite(), "{level} {points}");
            }
        }
    }

    #[test]
    fn the_bar_is_sent_once_per_change() {
        let mut xp = Experience::default();
        assert_eq!(xp.take_news().bar, Some((0.0, 0, 0)));
        assert_eq!(xp.take_news(), News::default());
        xp.give_points(3);
        xp.give_points(4);
        assert_eq!(xp.take_news().bar, Some((0.0, 1, 7)));
        xp.give_points(0);
        assert_eq!(xp.take_news().bar, None);
        xp.set_levels(1);
        assert_eq!(xp.take_news().bar, Some((0.0, 1, 7)));
        assert!(xp.set_points(4));
        assert!(xp.take_news().bar.is_some());
    }

    #[test]
    fn a_fanfare_every_five_levels_and_a_hundred_ticks_apart() {
        let mut xp = aged(Experience::default(), 100);
        xp.give_points(100);
        assert_eq!(xp.take_news().fanfare, None);

        let mut xp = aged(Experience::default(), 101);
        xp.give_points(100);
        assert_eq!(xp.take_news().fanfare, Some(0.125));
        xp.give_levels(3);
        assert_eq!((xp.level, xp.take_news().fanfare), (10, None));
        let mut xp = aged(xp, 100);
        xp.give_levels(5);
        assert_eq!(xp.take_news().fanfare, None);
        let mut xp = aged(xp, 1);
        xp.give_levels(25);
        assert_eq!((xp.level, xp.take_news().fanfare), (40, Some(0.75)));

        let mut xp = aged(at(4, 0.0, 0), 500);
        xp.give_levels(7);
        assert_eq!(xp.take_news().fanfare, None);
        xp.set_levels(15);
        assert_eq!(xp.take_news().fanfare, None);
        xp.give_levels(-5);
        assert_eq!((xp.level, xp.take_news().fanfare), (10, None));
    }

    #[test]
    fn orders_are_read_like_the_command_tree() {
        let change = |change, amount, unit| Order::Change {
            change,
            selector: "@s",
            amount,
            unit,
        };
        for (command, expected) in [
            ("xp add @s -7", change(Change::Add, -7, Unit::Points)),
            (
                "experience add @s 3 levels",
                change(Change::Add, 3, Unit::Levels),
            ),
            ("xp set @s 0 points", change(Change::Set, 0, Unit::Points)),
        ] {
            assert_eq!(parse_order(command), Some(expected), "{command}");
        }
        let unit = Unit::Levels;
        let query = Order::Query {
            selector: "Bob",
            unit,
        };
        assert_eq!(parse_order("xp query Bob levels"), Some(query));
        for refused in [
            "xp",
            "xp add",
            "xp add @s",
            "xp add @s 2147483648",
            "xp add @s 1 orbs",
            "xp add @s 1 levels now",
            "xp set @s -1",
            "xp query @s",
            "xp query @s points now",
            "xp give @s 1",
        ] {
            assert_eq!(parse_order(refused), None, "{refused}");
        }
    }
}
