use verdigris_worldgen::lcg::Lcg;
use verdigris_worldgen::xoroshiro::Xoroshiro;

use crate::dice;
use crate::loot::Draw;

pub(crate) trait Dice: dice::Dice {
    fn bounded(&mut self, bound: i32) -> i32;
}

impl Dice for Random {
    fn bounded(&mut self, bound: i32) -> i32 {
        Random::bounded(self, bound)
    }
}

impl dice::Dice for Random {
    fn float(&mut self) -> f32 {
        Random::float(self)
    }

    fn double(&mut self) -> f64 {
        Random::double(self)
    }
}

impl Draw for Random {
    fn below(&mut self, bound: i32) -> i32 {
        self.bounded(bound)
    }

    fn unit(&mut self) -> f32 {
        self.float()
    }

    fn coin(&mut self) -> bool {
        self.boolean()
    }
}

impl Dice for Xoroshiro {
    fn bounded(&mut self, bound: i32) -> i32 {
        self.next_int_bounded(bound)
    }
}

impl dice::Dice for Xoroshiro {
    fn float(&mut self) -> f32 {
        self.next_float()
    }

    fn double(&mut self) -> f64 {
        self.next_double()
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Random {
    source: Lcg,
    spare: Option<f64>,
}

impl Random {
    pub(crate) fn seeded(seed: i64) -> Self {
        Random {
            source: Lcg::from_seed(seed),
            spare: None,
        }
    }

    pub(crate) fn bounded(&mut self, bound: i32) -> i32 {
        self.source.next_int_bounded(bound)
    }

    pub(crate) fn boolean(&mut self) -> bool {
        self.source.next_boolean()
    }

    pub(crate) fn float(&mut self) -> f32 {
        self.source.next_float()
    }

    pub(crate) fn double(&mut self) -> f64 {
        self.source.next_double()
    }

    pub(crate) fn gauss(&mut self) -> f64 {
        if let Some(spare) = self.spare.take() {
            return spare;
        }
        loop {
            let first = 2.0 * self.double() - 1.0;
            let second = 2.0 * self.double() - 1.0;
            let squared = first * first + second * second;
            if squared < 1.0 && squared != 0.0 {
                let scale = (-2.0 * squared.ln() / squared).sqrt();
                self.spare = Some(second * scale);
                return first * scale;
            }
        }
    }

    pub(crate) fn pitch(&mut self, base: f32, spread: f32) -> f32 {
        (self.float() - self.float()) * spread + base
    }
}

#[cfg(test)]
impl Random {
    pub(crate) fn state(&self) -> u64 {
        self.source.state()
    }

    pub(crate) fn long(&mut self) -> i64 {
        self.source.next_long()
    }

    pub(crate) fn skip(&mut self, draws: usize) {
        for _ in 0..draws {
            self.source.next_float();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_reserve_de_la_gaussienne_sert_au_tirage_suivant() {
        let mut dice = Random::seeded(42);
        let first = dice.gauss();
        let after = dice.state();
        assert!((first - 1.141_905_315_473_054_7).abs() < 1.0e-12, "{first}");
        let second = dice.gauss();
        assert!(
            (second - 0.919_407_948_982_787_9).abs() < 1.0e-12,
            "{second}"
        );
        assert_eq!(dice.state(), after);
        dice.gauss();
        assert_ne!(dice.state(), after);
    }
}
