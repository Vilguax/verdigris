use crate::survival::random_unit;
use crate::teleport::next_rand;

const DOUBLE_STEP: f64 = 1.0 / (1u64 << 53) as f64;

pub trait Dice {
    fn float(&mut self) -> f32;
    fn double(&mut self) -> f64;
}

pub struct Luck<'a>(pub &'a mut u64);

impl Dice for Luck<'_> {
    fn float(&mut self) -> f32 {
        random_unit(self.0)
    }

    fn double(&mut self) -> f64 {
        (next_rand(self.0) >> 11) as f64 * DOUBLE_STEP
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub(crate) enum Draw {
        Float(f32),
        Double(f64),
    }

    #[derive(Debug, Default)]
    pub(crate) struct Script(pub(crate) VecDeque<Draw>);

    impl Script {
        pub(crate) fn of(draws: impl IntoIterator<Item = Draw>) -> Self {
            Script(draws.into_iter().collect())
        }
    }

    impl Dice for Script {
        fn float(&mut self) -> f32 {
            match self.0.pop_front() {
                Some(Draw::Float(value)) => value,
                other => panic!("flottant tire, prevu : {other:?}"),
            }
        }

        fn double(&mut self) -> f64 {
            match self.0.pop_front() {
                Some(Draw::Double(value)) => value,
                other => panic!("double tire, prevu : {other:?}"),
            }
        }
    }

    #[test]
    fn suite_rejouee_dans_l_ordre() {
        let mut script = Script::of([Draw::Float(0.25), Draw::Double(0.5)]);
        assert_eq!((script.float(), script.double()), (0.25, 0.5));
        assert!(script.0.is_empty());
    }

    #[test]
    fn tirages_entre_zero_et_un() {
        let mut state = 12_345;
        let mut luck = Luck(&mut state);
        let mut sum = 0.0;
        for _ in 0..2_000 {
            let (float, double) = (luck.float(), luck.double());
            assert!((0.0..1.0).contains(&float) && (0.0..1.0).contains(&double));
            sum += f64::from(float) + double;
        }
        assert!((1_900.0..2_100.0).contains(&sum), "{sum}");
    }
}
