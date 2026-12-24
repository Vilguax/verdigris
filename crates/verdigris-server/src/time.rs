use std::ops::RangeInclusive;

use verdigris_protocol::nbtfile::{Compound, Tag};

pub const TIME_PERIOD: i64 = 24_000;
pub(crate) const FILE: &str = "data/minecraft/world_clocks.dat";

const LATEST: i64 = i64::MAX / 2;
const RATES: RangeInclusive<f32> = 1e-5..=1_000.0;

const MARKERS: [(&str, i64, &str); 4] = [
    ("day", 1_000, "minecraft:day"),
    ("noon", 6_000, "minecraft:noon"),
    ("night", 13_000, "minecraft:night"),
    ("midnight", 18_000, "minecraft:midnight"),
];

pub(crate) const OVERWORLD_CLOCK: usize = 0;
pub(crate) const THE_END_CLOCK: usize = 1;
pub(crate) const CLOCKS: [&str; 2] = ["minecraft:overworld", "minecraft:the_end"];

const TIMELINES: [(&str, Option<i64>); 4] = [
    ("minecraft:day", Some(TIME_PERIOD)),
    ("minecraft:early_game", None),
    ("minecraft:moon", Some(8 * TIME_PERIOD)),
    ("minecraft:villager_schedule", Some(TIME_PERIOD)),
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Clock {
    pub(crate) total: i64,
    pub(crate) partial: f32,
    pub(crate) rate: f32,
    pub(crate) paused: bool,
}

pub(crate) fn stored_ticks(tag: Option<&Tag>) -> i64 {
    let ticks = tag.and_then(Tag::as_i64).unwrap_or(0);
    ticks.clamp(0, LATEST)
}

impl Clock {
    pub(crate) const START: Clock = Clock {
        total: 0,
        partial: 0.0,
        rate: 1.0,
        paused: false,
    };

    pub(crate) fn advance(&mut self) {
        if self.paused {
            return;
        }
        let passed = self.partial + self.rate;
        let whole = passed.floor();
        self.partial = passed - whole;
        self.total = self.total.wrapping_add(whole as i64);
    }

    pub(crate) fn move_to(&mut self, total: i64) {
        self.total = total;
        self.partial = 0.0;
    }

    pub(crate) fn add(&mut self, ticks: i64) {
        self.total = self.total.saturating_add(ticks).max(0);
    }

    pub(crate) fn told(&self, id: usize, advances: bool) -> (i32, i64, f32, f32) {
        let rate = if self.paused || !advances {
            0.0
        } else {
            self.rate
        };
        (id as i32, self.total, self.partial, rate)
    }

    pub(crate) fn read(stored: &Compound) -> Self {
        let number = |name| Some(stored.get(name)?.as_f64()? as f32);
        let partial = number("partial_tick").filter(|part| (0.0..1.0).contains(part));
        let rate = number("rate").filter(|rate| RATES.contains(rate));
        Clock {
            total: stored_ticks(stored.get("total_ticks")),
            partial: partial.unwrap_or(Self::START.partial),
            rate: rate.unwrap_or(Self::START.rate),
            paused: number("paused").is_some_and(|paused| paused != 0.0),
        }
    }

    pub(crate) fn write(&self, stored: &mut Compound) {
        stored.set("total_ticks", Tag::Long(self.total));
        let (partial, rate) = (self.partial, self.rate);
        for (name, value, told) in [
            ("partial_tick", Tag::Float(partial), partial != 0.0),
            ("rate", Tag::Float(rate), rate != Self::START.rate),
            ("paused", Tag::Byte(1), self.paused),
        ] {
            if told {
                stored.set(name, value);
            } else {
                stored.remove(name);
            }
        }
    }
}

pub(crate) fn markers() -> impl Iterator<Item = &'static str> {
    MARKERS.iter().map(|(_, _, canonical)| *canonical)
}

pub(crate) fn timelines() -> impl Iterator<Item = &'static str> {
    TIMELINES.iter().map(|(name, _)| *name)
}

pub(crate) fn timeline(name: &str) -> Option<Option<i64>> {
    let found = TIMELINES.iter().find(|(known, _)| *known == name);
    found.map(|(_, period)| *period)
}

fn strip_namespace(token: &str) -> &str {
    token.strip_prefix("minecraft:").unwrap_or(token)
}

pub fn parse_marker(token: &str) -> Option<i64> {
    let key = strip_namespace(token);
    MARKERS
        .iter()
        .find(|(name, _, _)| *name == key)
        .map(|(_, ticks, _)| *ticks)
}

pub fn canonical_marker(token: &str) -> Option<&'static str> {
    let key = strip_namespace(token);
    MARKERS
        .iter()
        .find(|(name, _, _)| *name == key)
        .map(|(_, _, canonical)| *canonical)
}

pub fn move_to_marker(total: i64, marker: i64) -> Option<i64> {
    let offset = (marker - total.rem_euclid(TIME_PERIOD)).rem_euclid(TIME_PERIOD);
    if offset == 0 {
        None
    } else {
        Some(total + offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_keeps_its_fraction_like_the_official_one() {
        let mut clock = Clock {
            total: 30_000,
            rate: 0.3,
            ..Clock::START
        };
        for _ in 0..10 {
            clock.advance();
        }
        assert_eq!((clock.total, clock.partial), (30_003, 2.384_185_8e-7));
        clock.rate = 0.7;
        for _ in 0..5 {
            clock.advance();
        }
        assert_eq!((clock.total, clock.partial), (30_006, 0.500_000_1));
        clock.add(0);
        assert_eq!(clock.partial, 0.500_000_1, "un ajout garde la fraction");
        clock.add(-99_999_999);
        assert_eq!(clock.total, 0);
        clock.move_to(5);
        assert_eq!((clock.total, clock.partial), (5, 0.0));
        clock.paused = true;
        clock.advance();
        assert_eq!(clock.told(OVERWORLD_CLOCK, true), (0, 5, 0.0, 0.0));
        clock.paused = false;
        assert_eq!(clock.told(OVERWORLD_CLOCK, true), (0, 5, 0.0, 0.7));
        assert_eq!(clock.told(OVERWORLD_CLOCK, false), (0, 5, 0.0, 0.0));
    }

    #[test]
    fn a_clock_is_stored_like_the_official_one() {
        let clock = Clock {
            total: 5_000_000_000,
            partial: 0.25,
            rate: 0.5,
            paused: true,
        };
        let mut stored = Compound::new();
        stored.set("inconnu", Tag::Int(3));
        clock.write(&mut stored);
        assert_eq!(stored.get("total_ticks"), Some(&Tag::Long(5_000_000_000)));
        assert_eq!(stored.get("partial_tick"), Some(&Tag::Float(0.25)));
        assert_eq!(stored.get("rate"), Some(&Tag::Float(0.5)));
        assert_eq!(stored.get("paused"), Some(&Tag::Byte(1)));
        assert_eq!(Clock::read(&stored), clock);
        Clock::START.write(&mut stored);
        assert_eq!(
            stored.len(),
            2,
            "le reste est absent tant qu'il ne dit rien"
        );
        assert_eq!(Clock::read(&stored), Clock::START);

        stored.set("total_ticks", Tag::Long(i64::MAX));
        stored.set("partial_tick", Tag::Float(7.0));
        stored.set("rate", Tag::Float(f32::NAN));
        let read = Clock::read(&stored);
        assert_eq!((read.total, read.partial, read.rate), (LATEST, 0.0, 1.0));
        stored.set("total_ticks", Tag::Long(-1));
        assert_eq!(Clock::read(&stored).total, 0);
    }

    #[test]
    fn parse_marker_accepts_bare_and_namespaced() {
        assert_eq!(parse_marker("minecraft:day"), Some(1_000));
        assert_eq!(parse_marker("day"), Some(1_000));
        assert_eq!(parse_marker("noon"), Some(6_000));
        assert_eq!(parse_marker("night"), Some(13_000));
        assert_eq!(parse_marker("minecraft:midnight"), Some(18_000));
    }

    #[test]
    fn parse_marker_unknown_is_none() {
        assert_eq!(parse_marker("foo"), None);
        assert_eq!(parse_marker("minecraft:foo"), None);
    }

    #[test]
    fn canonical_marker_normalises_prefix() {
        assert_eq!(canonical_marker("day"), Some("minecraft:day"));
        assert_eq!(canonical_marker("minecraft:night"), Some("minecraft:night"));
        assert_eq!(canonical_marker("foo"), None);
    }

    #[test]
    fn move_to_marker_advances_to_next_occurrence() {
        assert_eq!(move_to_marker(2_650, 1_000), Some(25_000));
    }

    #[test]
    fn move_to_marker_zero_gap_is_none() {
        assert_eq!(move_to_marker(1_000, 1_000), None);
        assert_eq!(move_to_marker(25_000, 1_000), None);
    }

    #[test]
    fn move_to_marker_always_lands_on_period_offset() {
        for total in [0_i64, 500, 13_000, 23_999, 48_123] {
            if let Some(target) = move_to_marker(total, 6_000) {
                assert_eq!(target.rem_euclid(TIME_PERIOD), 6_000);
                assert!(target > total);
            }
        }
    }
}
