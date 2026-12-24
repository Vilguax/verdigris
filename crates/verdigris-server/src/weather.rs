use verdigris_protocol::nbtfile::{Compound, Tag};
use verdigris_worldgen::lcg::Lcg;

pub(crate) const FILE: &str = "data/minecraft/weather.dat";

const RAIN_START: u8 = 1;
const RAIN_STOP: u8 = 2;
const RAIN_LEVEL: u8 = 7;
const THUNDER_LEVEL: u8 = 8;

const STEP: f32 = 0.01;
const WET: f32 = 0.2;
const WILD: f32 = 0.9;

const FAIR_SPAN: (i32, i32) = (12_000, 180_000);
const RAIN_SPAN: (i32, i32) = (12_000, 24_000);
const THUNDER_SPAN: (i32, i32) = (3_600, 15_600);

pub(crate) type Sign = (u8, f32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sort {
    Clear,
    Rain,
    Thunder,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Front {
    on: bool,
    left: i32,
    level: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Weather {
    fair: i32,
    rain: Front,
    thunder: Front,
}

fn draw((least, most): (i32, i32), dice: &mut Lcg) -> i32 {
    least + dice.next_int_bounded(most - least + 1)
}

impl Front {
    fn settled(on: bool, left: i32) -> Self {
        let level = if on { 1.0 } else { 0.0 };
        Front { on, left, level }
    }

    fn turn(&mut self, span: (i32, i32), dice: &mut Lcg) {
        if self.left > 0 {
            self.left -= 1;
            self.on ^= self.left == 0;
        } else {
            self.left = draw(if self.on { span } else { FAIR_SPAN }, dice);
        }
    }

    fn disperse(&mut self) {
        self.left = i32::from(!self.on);
        self.on = false;
    }

    fn drift(&mut self) -> bool {
        let before = self.level;
        let step = if self.on { STEP } else { -STEP };
        self.level = (before + step).clamp(0.0, 1.0);
        self.level != before
    }
}

impl Weather {
    pub(crate) fn call(&mut self, sort: Sort, ticks: Option<i32>, dice: &mut Lcg) {
        let span = match sort {
            Sort::Clear => FAIR_SPAN,
            Sort::Rain => RAIN_SPAN,
            Sort::Thunder => THUNDER_SPAN,
        };
        let ticks = ticks.unwrap_or_else(|| draw(span, dice));
        let fair = sort == Sort::Clear;
        let (dry, wet) = if fair { (ticks, 0) } else { (0, ticks) };
        self.fair = dry;
        (self.rain.left, self.thunder.left) = (wet, wet);
        self.rain.on = !fair;
        self.thunder.on = sort == Sort::Thunder;
    }

    pub(crate) fn turn(&mut self, dice: &mut Lcg) {
        if self.fair > 0 {
            self.fair -= 1;
            self.thunder.disperse();
            self.rain.disperse();
        } else {
            self.thunder.turn(THUNDER_SPAN, dice);
            self.rain.turn(RAIN_SPAN, dice);
        }
    }

    pub(crate) fn drift(&mut self) -> Vec<Sign> {
        let before = self.rains();
        let (thunder, rain) = (self.thunder.drift(), self.rain.drift());
        let levels = [
            (RAIN_LEVEL, self.rain.level),
            (THUNDER_LEVEL, self.thunder.level),
        ];
        let moved = levels.into_iter().zip([rain, thunder]);
        let mut signs: Vec<Sign> = moved
            .filter_map(|(sign, new)| new.then_some(sign))
            .collect();
        if before != self.rains() {
            let news = if before { RAIN_STOP } else { RAIN_START };
            signs.push((news, 0.0));
            signs.extend(levels);
        }
        signs
    }

    pub(crate) fn rains(&self) -> bool {
        self.rain.level > WET
    }

    pub(crate) fn storms(&self) -> bool {
        self.veils().1 > WILD
    }

    pub(crate) fn veils(&self) -> (f32, f32) {
        (self.rain.level, self.rain.level * self.thunder.level)
    }

    pub(crate) fn greeting(&self) -> Vec<Sign> {
        if !self.rains() {
            return Vec::new();
        }
        let (rain, thunder) = self.veils();
        vec![
            (RAIN_START, 0.0),
            (RAIN_LEVEL, rain),
            (THUNDER_LEVEL, thunder),
        ]
    }

    pub(crate) fn read(stored: &Compound) -> Self {
        let number = |name| stored.get(name).and_then(Tag::as_i32).unwrap_or(0).max(0);
        let front = |on, left| Front::settled(number(on) != 0, number(left));
        Weather {
            fair: number("clear_weather_time"),
            rain: front("raining", "rain_time"),
            thunder: front("thundering", "thunder_time"),
        }
    }

    pub(crate) fn write(&self, stored: &mut Compound) {
        stored.set("clear_weather_time", Tag::Int(self.fair));
        for (on, left, front) in [
            ("raining", "rain_time", self.rain),
            ("thundering", "thunder_time", self.thunder),
        ] {
            stored.set(on, Tag::Byte(front.on.into()));
            stored.set(left, Tag::Int(front.left));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const LONG: i32 = 1_000_000;

    impl Weather {
        pub(crate) fn settled(sort: Sort) -> Self {
            Weather {
                fair: 0,
                rain: Front::settled(sort != Sort::Clear, LONG),
                thunder: Front::settled(sort == Sort::Thunder, LONG),
            }
        }

        fn counters(&self) -> [i32; 5] {
            [
                self.fair,
                self.rain.left,
                self.rain.on.into(),
                self.thunder.left,
                self.thunder.on.into(),
            ]
        }
    }

    fn dice() -> Lcg {
        Lcg::from_seed(4)
    }

    fn signs(weather: &mut Weather, steps: usize) -> Vec<Vec<(u8, i32)>> {
        let hundredths = |(event, level): Sign| (event, (level * 100.0).round() as i32);
        let tick = |_| weather.drift().into_iter().map(hundredths).collect();
        (0..steps).map(tick).collect()
    }

    #[test]
    fn a_called_weather_sets_its_counters() {
        let mut weather = Weather::default();
        for (sort, expected) in [
            (Sort::Thunder, [0, 40, 1, 40, 1]),
            (Sort::Rain, [0, 40, 1, 40, 0]),
            (Sort::Clear, [40, 0, 0, 0, 0]),
        ] {
            weather.call(sort, Some(40), &mut dice());
            assert_eq!(weather.counters(), expected);
        }
        for (sort, (least, most)) in [
            (Sort::Clear, FAIR_SPAN),
            (Sort::Rain, RAIN_SPAN),
            (Sort::Thunder, THUNDER_SPAN),
        ] {
            for seed in 0..200 {
                weather.call(sort, None, &mut Lcg::from_seed(seed));
                let ticks = weather.fair + weather.rain.left;
                assert!((least..=most).contains(&ticks), "{sort:?} {ticks}");
            }
        }
    }

    #[test]
    fn the_end_of_a_clear_spell_brings_rain_and_thunder() {
        let mut weather = Weather::default();
        let mut dice = dice();
        weather.call(Sort::Rain, Some(300), &mut dice);
        weather.call(Sort::Clear, Some(3), &mut dice);
        let mut seen = Vec::new();
        for _ in 0..4 {
            weather.turn(&mut dice);
            seen.push(weather.counters());
        }
        assert_eq!(
            seen,
            [
                [2, 1, 0, 1, 0],
                [1, 1, 0, 1, 0],
                [0, 1, 0, 1, 0],
                [0, 0, 1, 0, 1]
            ]
        );
        weather.turn(&mut dice);
        assert!((12_000..=24_000).contains(&weather.rain.left));
        assert!((3_600..=15_600).contains(&weather.thunder.left));
        let left = weather.rain.left;
        for _ in 0..left {
            weather.turn(&mut dice);
        }
        assert!(!weather.rain.on && weather.rain.left == 0);
        weather.turn(&mut dice);
        assert!((12_000..=180_000).contains(&weather.rain.left));
    }

    #[test]
    fn the_sky_changes_by_hundredths_and_tells_every_step() {
        let mut weather = Weather::default();
        weather.call(Sort::Thunder, Some(LONG), &mut dice());
        let rise = signs(&mut weather, 102);
        assert_eq!(rise[0], [(7, 1), (8, 1)]);
        assert_eq!(rise[19], [(7, 20), (8, 20), (1, 0), (7, 20), (8, 20)]);
        assert_eq!(rise[100], [(7, 100), (8, 100)]);
        assert!(rise[101].is_empty());
        weather.call(Sort::Rain, Some(LONG), &mut dice());
        assert_eq!(signs(&mut weather, 1), [[(8, 99)]]);
        weather.call(Sort::Clear, Some(LONG), &mut dice());
        let fall = signs(&mut weather, 102);
        assert_eq!(fall[0], [(7, 99), (8, 98)]);
        assert_eq!(fall[80], [(7, 19), (8, 18), (2, 0), (7, 19), (8, 18)]);
        assert_eq!(fall[100], [(7, 0)]);
        assert!(fall[101].is_empty());
    }

    #[test]
    fn an_arrival_is_told_the_rain_and_the_thunder_it_carries() {
        let mut weather = Weather::default();
        weather.call(Sort::Thunder, Some(LONG), &mut dice());
        signs(&mut weather, 19);
        assert!(weather.greeting().is_empty());
        signs(&mut weather, 21);
        let told = weather.greeting().into_iter();
        let rounded = told.map(|(event, level)| (event, (level * 100.0).round()));
        let expected = [(1, 0.0), (7, 40.0), (8, 16.0)];
        assert!(rounded.eq(expected));
    }

    #[test]
    fn a_stored_weather_comes_back_established() {
        let mut weather = Weather::default();
        weather.call(Sort::Thunder, Some(500), &mut dice());
        signs(&mut weather, 30);
        let mut stored = Compound::new();
        weather.write(&mut stored);
        assert_eq!(stored.get("raining"), Some(&Tag::Byte(1)));
        assert_eq!(stored.get("thunder_time"), Some(&Tag::Int(500)));
        let read = Weather::read(&stored);
        assert_eq!(read.counters(), weather.counters());
        assert_eq!(read.veils(), (1.0, 1.0));
        assert!(read.rains() && read.storms());
        stored.set("rain_time", Tag::Int(-8));
        assert_eq!(Weather::read(&stored).rain.left, 0);
        assert_eq!(Weather::read(&Compound::new()), Weather::default());
    }
}
