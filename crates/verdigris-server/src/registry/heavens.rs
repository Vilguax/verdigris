use std::io;
use std::path::Path;

use super::PlayerRegistry;
use crate::ledger::Ledger;
use crate::rules::Rule;
use crate::weather::{self, Sign, Sort, Weather};

#[derive(Debug, Default)]
pub(crate) struct Heavens {
    weather: Ledger,
}

impl PlayerRegistry {
    pub(crate) fn weather(&self) -> Weather {
        self.clock.lock().unwrap().weather
    }

    pub(crate) fn call_weather(&self, sort: Sort, ticks: Option<i32>) {
        let state = &mut *self.clock.lock().unwrap();
        state.weather.call(sort, ticks, &mut state.dice);
    }

    pub(crate) fn tick_weather(&self) -> Vec<Sign> {
        let state = &mut *self.clock.lock().unwrap();
        if self.rules.allows(Rule::AdvanceWeather) {
            state.weather.turn(&mut state.dice);
        }
        state.weather.drift()
    }

    pub(crate) fn open_heavens(&self, world: &Path) -> io::Result<()> {
        if let Some(stored) = self.heavens.weather.open(world, weather::FILE)? {
            self.clock.lock().unwrap().weather = Weather::read(&stored);
        }
        Ok(())
    }

    pub(crate) fn save_weather(&self) -> io::Result<()> {
        let weather = self.weather();
        self.heavens.weather.save(|data| weather.write(data))
    }

    #[cfg(test)]
    pub(crate) fn settle_weather(&self, sort: Sort) {
        self.clock.lock().unwrap().weather = Weather::settled(sort);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPELL: i32 = 5_000;

    fn world(tag: &str) -> std::path::PathBuf {
        let root = format!("verdigris-ciel-{}-{tag}", std::process::id());
        let root = std::env::temp_dir().join(root);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn left(registry: &PlayerRegistry) -> i32 {
        let mut stored = verdigris_protocol::nbtfile::Compound::new();
        registry.weather().write(&mut stored);
        stored.get("rain_time").unwrap().as_i32().unwrap()
    }

    #[test]
    fn the_weather_advances_only_with_the_rule() {
        let registry = PlayerRegistry::new("motd", 20);
        registry.call_weather(Sort::Rain, Some(SPELL));
        for (advances, expected) in [(1, SPELL - 30), (0, SPELL - 30), (1, SPELL - 60)] {
            registry.rules.set(Rule::AdvanceWeather, advances);
            for _ in 0..30 {
                registry.tick_weather();
            }
            assert_eq!(left(&registry), expected);
        }
        assert!(registry.weather().rains(), "le ciel suit même figé");
    }

    #[test]
    fn a_weather_survives_a_restart_in_the_file_of_the_game() {
        let world = world("relance");
        let registry = PlayerRegistry::new("motd", 20);
        registry.open_heavens(&world).unwrap();
        registry.call_weather(Sort::Thunder, Some(SPELL));
        registry.tick_weather();
        registry.save_weather().unwrap();

        let back = PlayerRegistry::new("motd", 20);
        back.open_heavens(&world).unwrap();
        assert_eq!(left(&back), SPELL - 1);
        assert!(back.weather().rains() && back.weather().storms());
        std::fs::remove_dir_all(&world).unwrap();
    }
}
