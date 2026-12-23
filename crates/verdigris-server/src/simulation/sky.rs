use crate::weather::Weather;

const DAY: i64 = 24_000;
const FULL: f32 = 15.0;
const VEILED: f32 = 4.0;
const RAIN_VEIL: f32 = 0.3125;
const THUNDER_VEIL: f32 = 0.527_343_75;
const NIGHT: f32 = 0.266_666_68;
const DAWN: i64 = 133;
const DUSK: i64 = 11_867;
const NIGHTFALL: i64 = 13_670;
const NIGHT_END: i64 = 22_330;
const BLOSSOMS_OPEN: std::ops::Range<i64> = 12_600..23_401;
const MONSTERS_SAFE: std::ops::Range<i64> = 12_542..23_460;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Sky {
    pub(crate) darkness: u8,
    pub(crate) rain: bool,
    pub(crate) blossoms_open: bool,
    pub(crate) scorching: bool,
}

fn slide(time: i64, from: (i64, f32), to: (i64, f32)) -> f32 {
    let reached = (time - from.0) as f32 / (to.0 - from.0) as f32;
    from.1 + reached * (to.1 - from.1)
}

fn sunlight(time: i64) -> f32 {
    let time = if time < DAWN { time + DAY } else { time };
    match time {
        DAWN..DUSK => 1.0,
        DUSK..NIGHTFALL => slide(time, (DUSK, 1.0), (NIGHTFALL, NIGHT)),
        NIGHTFALL..NIGHT_END => NIGHT,
        _ => slide(time, (NIGHT_END, NIGHT), (DAWN + DAY, 1.0)),
    }
}

impl Sky {
    pub(crate) fn at(clock: i64, weather: Weather) -> Sky {
        let time = clock.rem_euclid(DAY);
        let veil = match weather {
            Weather::Clear => 0.0,
            Weather::Rain => RAIN_VEIL,
            Weather::Thunder => THUNDER_VEIL,
        };
        let clear = sunlight(time) * FULL;
        let left = clear + (VEILED - clear) * veil;
        Sky {
            darkness: (FULL - left) as u8,
            rain: weather != Weather::Clear,
            blossoms_open: BLOSSOMS_OPEN.contains(&time),
            scorching: !MONSTERS_SAFE.contains(&time),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLEAR: &str = "0:0 12031:1 12195:2 12359:3 12523:4 12687:5 12851:6 13015:7 13179:8 \
        13343:9 13507:10 13670:11 22331:10 22494:9 22658:8 22822:7 22986:6 23150:5 23314:4 \
        23478:3 23642:2 23806:1 23970:0";
    const RAIN: &str = "0:3 12002:4 12240:5 12478:6 12717:7 12955:8 13194:9 13432:10 13670:11 \
        22331:10 22569:9 22807:8 23046:7 23284:6 23523:5 23761:4 23999:3";
    const THUNDER: &str = "0:6 64:5 11937:6 12283:7 12630:8 12977:9 13324:10 13670:11 22331:10 \
        22677:9 23024:8 23371:7 23718:6";

    #[test]
    fn darkness_follows_the_official_thresholds() {
        for (weather, thresholds) in [
            (Weather::Clear, CLEAR),
            (Weather::Rain, RAIN),
            (Weather::Thunder, THUNDER),
        ] {
            let steps: Vec<(i64, u8)> = thresholds
                .split_whitespace()
                .map(|step| {
                    let (time, darkness) = step.split_once(':').unwrap();
                    (time.parse().unwrap(), darkness.parse().unwrap())
                })
                .collect();
            let mut previous = None;
            let mut seen = Vec::new();
            for time in 0..DAY {
                let darkness = Sky::at(time + 3 * DAY, weather).darkness;
                if previous.replace(darkness) != Some(darkness) {
                    seen.push((time, darkness));
                }
            }
            assert_eq!(seen, steps, "{weather:?}");
        }
    }

    #[test]
    fn blossoms_open_at_night() {
        let open = |time| Sky::at(time, Weather::Clear).blossoms_open;
        assert_eq!(
            [12_599, 12_600, 23_400, 23_401].map(open),
            [false, true, true, false]
        );
    }
}
