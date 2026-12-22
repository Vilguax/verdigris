#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Difficulty {
    Peaceful,
    Easy,
    #[default]
    Normal,
    Hard,
}

impl Difficulty {
    pub fn id(self) -> i32 {
        match self {
            Difficulty::Peaceful => 0,
            Difficulty::Easy => 1,
            Difficulty::Normal => 2,
            Difficulty::Hard => 3,
        }
    }

    pub fn scale_mob_damage(self, amount: f32) -> f32 {
        match self {
            Difficulty::Peaceful => 0.0,
            Difficulty::Easy => (amount / 2.0 + 1.0).min(amount),
            Difficulty::Normal => amount,
            Difficulty::Hard => amount * 1.5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DifficultyState {
    pub value: Difficulty,
    pub locked: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normale_deverrouillee_par_defaut() {
        let state = DifficultyState::default();
        assert_eq!(state.value, Difficulty::Normal);
        assert_eq!(state.value.id(), 2);
        assert!(!state.locked);
    }

    #[test]
    fn echelle_des_degats_de_mob() {
        assert_eq!(Difficulty::Peaceful.scale_mob_damage(6.0), 0.0);
        assert_eq!(Difficulty::Easy.scale_mob_damage(6.0), 4.0);
        assert_eq!(Difficulty::Easy.scale_mob_damage(1.0), 1.0);
        assert_eq!(Difficulty::Normal.scale_mob_damage(6.0), 6.0);
        assert_eq!(Difficulty::Hard.scale_mob_damage(6.0), 9.0);
    }
}
