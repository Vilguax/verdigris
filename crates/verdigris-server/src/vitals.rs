use verdigris_protocol::damage::{
    self, DamageType, Scaling, TAG_BYPASSES_COOLDOWN, TAG_BYPASSES_INVULNERABILITY, damage_type,
    has_damage_tag,
};
use verdigris_protocol::{GameMode, WORLD_MIN_Y};

use crate::difficulty::Difficulty;

pub const MAX_HEALTH: f32 = 20.0;
pub const MAX_FOOD: i32 = 20;
pub const START_SATURATION: f32 = 5.0;
pub const HURT_COOLDOWN: i32 = 20;
pub const HURT_COOLDOWN_GUARD: i32 = 10;
pub const LOADING_TICKS: i32 = 60;
pub const VOID_Y: f64 = (WORLD_MIN_Y - 64) as f64;
pub const VOID_DAMAGE: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attacker {
    pub entity_id: i32,
    pub is_player: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DamageSource {
    pub kind: i32,
    pub cause: Option<Attacker>,
    pub direct: Option<i32>,
    pub position: Option<[f64; 3]>,
}

impl DamageSource {
    pub fn environment(kind: i32) -> Self {
        DamageSource {
            kind,
            cause: None,
            direct: None,
            position: None,
        }
    }

    fn scales_with_difficulty(&self, damage: &DamageType) -> bool {
        match damage.scaling {
            Scaling::Never => false,
            Scaling::Always => true,
            Scaling::WhenCausedByLivingNonPlayer => {
                self.cause.is_some_and(|attacker| !attacker.is_player)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    pub mode: GameMode,
    pub difficulty: Difficulty,
}

impl Rules {
    pub fn invulnerable(&self) -> bool {
        matches!(self.mode, GameMode::Creative | GameMode::Spectator)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blow {
    pub full: bool,
    pub died: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Env {
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    Struck { source: DamageSource, blow: Blow },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gauges {
    pub health: f32,
    pub food: i32,
    pub saturation: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vitals {
    health: f32,
    absorption: f32,
    food: i32,
    saturation: f32,
    hurt_cooldown: i32,
    last_hurt: f32,
    loading: i32,
    sent: Option<(f32, i32, bool)>,
}

impl Vitals {
    pub fn new() -> Self {
        Vitals {
            health: MAX_HEALTH,
            absorption: 0.0,
            food: MAX_FOOD,
            saturation: START_SATURATION,
            hurt_cooldown: 0,
            last_hurt: 0.0,
            loading: LOADING_TICKS,
            sent: None,
        }
    }

    pub fn health(&self) -> f32 {
        self.health
    }

    pub fn is_dead(&self) -> bool {
        self.health <= 0.0
    }

    pub fn finish_loading(&mut self) {
        self.loading = 0;
    }

    pub fn hurt(&mut self, source: &DamageSource, amount: f32, rules: Rules) -> Option<Blow> {
        let kind = damage_type(source.kind)?;
        if self.loading > 0 || self.is_dead() {
            return None;
        }
        if rules.invulnerable() && !has_damage_tag(kind.id, TAG_BYPASSES_INVULNERABILITY) {
            return None;
        }
        let amount = if source.scales_with_difficulty(kind) {
            rules.difficulty.scale_mob_damage(amount)
        } else {
            amount
        };
        if amount.is_nan() || amount <= 0.0 {
            return None;
        }
        let guarded = self.hurt_cooldown > HURT_COOLDOWN_GUARD
            && !has_damage_tag(kind.id, TAG_BYPASSES_COOLDOWN);
        if guarded && amount <= self.last_hurt {
            return None;
        }
        let applied = if guarded {
            amount - self.last_hurt
        } else {
            self.hurt_cooldown = HURT_COOLDOWN;
            amount
        };
        self.last_hurt = amount;
        self.lose_health(applied);
        Some(Blow {
            full: !guarded,
            died: self.is_dead(),
        })
    }

    fn lose_health(&mut self, amount: f32) {
        let absorbed = amount.min(self.absorption);
        self.absorption -= absorbed;
        self.health = (self.health - (amount - absorbed)).clamp(0.0, MAX_HEALTH);
    }

    pub fn tick(&mut self, env: &Env, rules: Rules, events: &mut Vec<Event>) {
        self.loading = (self.loading - 1).max(0);
        self.hurt_cooldown = (self.hurt_cooldown - 1).max(0);
        if env.y < VOID_Y {
            self.strike(damage::OUT_OF_WORLD, VOID_DAMAGE, rules, events);
        }
    }

    fn strike(&mut self, kind: i32, amount: f32, rules: Rules, events: &mut Vec<Event>) {
        let source = DamageSource::environment(kind);
        if let Some(blow) = self.hurt(&source, amount, rules) {
            events.push(Event::Struck { source, blow });
        }
    }

    pub fn take_gauges(&mut self) -> Option<Gauges> {
        let current = (self.health, self.food, self.saturation == 0.0);
        if self.sent == Some(current) {
            return None;
        }
        self.sent = Some(current);
        Some(Gauges {
            health: self.health,
            food: self.food,
            saturation: self.saturation,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use verdigris_protocol::damage::{FALL, GENERIC_KILL, LAVA, OUT_OF_WORLD};

    fn rules(mode: GameMode) -> Rules {
        Rules {
            mode,
            difficulty: Difficulty::Normal,
        }
    }

    fn survival() -> Rules {
        rules(GameMode::Survival)
    }

    fn loaded() -> Vitals {
        let mut vitals = Vitals::new();
        vitals.finish_loading();
        vitals
    }

    fn hurt(vitals: &mut Vitals, kind: i32, amount: f32, rules: Rules) -> Option<Blow> {
        vitals.hurt(&DamageSource::environment(kind), amount, rules)
    }

    fn void_blows(vitals: &mut Vitals, mode: GameMode, ticks: usize) -> Vec<(usize, f32)> {
        let mut blows = Vec::new();
        for tick in 1..=ticks {
            let mut events = Vec::new();
            vitals.tick(&Env { y: -200.0 }, rules(mode), &mut events);
            if !events.is_empty() {
                blows.push((tick, vitals.health()));
            }
        }
        blows
    }

    #[test]
    fn valeurs_de_depart() {
        let mut vitals = Vitals::new();
        assert_eq!(
            vitals.take_gauges(),
            Some(Gauges {
                health: 20.0,
                food: 20,
                saturation: 5.0
            })
        );
        assert_eq!(vitals.take_gauges(), None);
    }

    #[test]
    fn vide_tous_les_dix_ticks_dans_chaque_mode() {
        for mode in [
            GameMode::Survival,
            GameMode::Adventure,
            GameMode::Creative,
            GameMode::Spectator,
        ] {
            let mut vitals = loaded();
            assert_eq!(
                void_blows(&mut vitals, mode, 80),
                vec![(1, 16.0), (11, 12.0), (21, 8.0), (31, 4.0), (41, 0.0)]
            );
            assert!(vitals.is_dead());
        }
    }

    #[test]
    fn vide_seulement_sous_moins_128() {
        let mut vitals = loaded();
        for y in [-128.0, -100.0, f64::NAN] {
            let mut events = Vec::new();
            vitals.tick(&Env { y }, survival(), &mut events);
            assert!(events.is_empty());
        }
        let mut events = Vec::new();
        vitals.tick(&Env { y: -128.01 }, survival(), &mut events);
        assert_eq!(
            events,
            vec![Event::Struck {
                source: DamageSource::environment(OUT_OF_WORLD),
                blow: Blow {
                    full: true,
                    died: false
                }
            }]
        );
    }

    #[test]
    fn createur_et_spectateur_immunises_sauf_contournement() {
        for mode in [GameMode::Creative, GameMode::Spectator] {
            let mut vitals = loaded();
            assert_eq!(hurt(&mut vitals, FALL, 5.0, rules(mode)), None);
            assert_eq!(hurt(&mut vitals, LAVA, 4.0, rules(mode)), None);
            assert_eq!(vitals.health(), 20.0);
            let blow = hurt(&mut vitals, GENERIC_KILL, f32::MAX, rules(mode));
            assert_eq!(
                blow,
                Some(Blow {
                    full: true,
                    died: true
                })
            );
            assert_eq!(vitals.health(), 0.0);
        }
    }

    #[test]
    fn recharge_garde_le_plus_fort() {
        let mut vitals = loaded();
        assert!(hurt(&mut vitals, FALL, 4.0, survival()).is_some_and(|blow| blow.full));
        assert_eq!(hurt(&mut vitals, FALL, 4.0, survival()), None);
        assert_eq!(hurt(&mut vitals, FALL, 3.0, survival()), None);
        assert_eq!(vitals.health(), 16.0);
        assert_eq!(
            hurt(&mut vitals, FALL, 7.0, survival()),
            Some(Blow {
                full: false,
                died: false
            })
        );
        assert_eq!(vitals.health(), 13.0);
        assert_eq!(hurt(&mut vitals, FALL, 6.0, survival()), None);
        for _ in 0..9 {
            vitals.tick(&Env { y: 0.0 }, survival(), &mut Vec::new());
        }
        assert_eq!(hurt(&mut vitals, FALL, 1.0, survival()), None);
        vitals.tick(&Env { y: 0.0 }, survival(), &mut Vec::new());
        assert!(hurt(&mut vitals, FALL, 1.0, survival()).is_some_and(|blow| blow.full));
        assert_eq!(vitals.health(), 12.0);
    }

    #[test]
    fn coup_partiel_peut_tuer() {
        let mut vitals = loaded();
        hurt(&mut vitals, FALL, 4.0, survival());
        assert_eq!(
            hurt(&mut vitals, GENERIC_KILL, f32::MAX, survival()),
            Some(Blow {
                full: false,
                died: true
            })
        );
    }

    #[test]
    fn mort_non_charge_et_montants_invalides_ignores() {
        let mut vitals = Vitals::new();
        assert_eq!(
            hurt(&mut vitals, GENERIC_KILL, f32::MAX, survival()),
            None,
            "joueur pas encore charge"
        );
        for _ in 0..LOADING_TICKS {
            vitals.tick(&Env { y: 0.0 }, survival(), &mut Vec::new());
        }
        for amount in [0.0, -3.0, f32::NAN] {
            assert_eq!(hurt(&mut vitals, FALL, amount, survival()), None);
        }
        assert_eq!(hurt(&mut vitals, 51, 5.0, survival()), None);
        assert!(hurt(&mut vitals, GENERIC_KILL, f32::MAX, survival()).is_some());
        assert_eq!(
            hurt(&mut vitals, GENERIC_KILL, f32::MAX, survival()),
            None,
            "joueur deja mort"
        );
    }

    #[test]
    fn sans_player_loaded_le_vide_attend_soixante_ticks() {
        let mut vitals = Vitals::new();
        let blows = void_blows(&mut vitals, GameMode::Survival, 80);
        assert_eq!(blows.first(), Some(&(60, 16.0)));
        assert_eq!(blows.get(1), Some(&(70, 12.0)));
    }

    #[test]
    fn absorption_retiree_avant_la_sante() {
        let mut vitals = loaded();
        vitals.absorption = 4.0;
        hurt(&mut vitals, FALL, 3.0, survival());
        assert_eq!((vitals.absorption, vitals.health()), (1.0, 20.0));
        vitals.hurt_cooldown = 0;
        hurt(&mut vitals, FALL, 3.0, survival());
        assert_eq!((vitals.absorption, vitals.health()), (0.0, 18.0));
    }

    #[test]
    fn echelle_de_difficulte_seulement_avec_un_mob() {
        let mob = DamageSource {
            cause: Some(Attacker {
                entity_id: 9,
                is_player: false,
            }),
            direct: Some(9),
            ..DamageSource::environment(FALL)
        };
        let player = DamageSource {
            cause: Some(Attacker {
                entity_id: 9,
                is_player: true,
            }),
            ..mob
        };
        for (difficulty, source, expected) in [
            (Difficulty::Peaceful, mob, 20.0),
            (Difficulty::Easy, mob, 16.0),
            (Difficulty::Normal, mob, 14.0),
            (Difficulty::Hard, mob, 11.0),
            (Difficulty::Hard, player, 14.0),
            (Difficulty::Peaceful, DamageSource::environment(FALL), 14.0),
        ] {
            let mut vitals = loaded();
            let rules = Rules {
                mode: GameMode::Survival,
                difficulty,
            };
            vitals.hurt(&source, 6.0, rules);
            assert_eq!(vitals.health(), expected);
        }
    }

    #[test]
    fn jauges_envoyees_au_changement_seulement() {
        let mut vitals = loaded();
        vitals.take_gauges();
        vitals.saturation = 4.0;
        assert_eq!(vitals.take_gauges(), None);
        vitals.saturation = 0.0;
        assert_eq!(vitals.take_gauges().map(|sent| sent.saturation), Some(0.0));
        vitals.food = 19;
        assert_eq!(vitals.take_gauges().map(|sent| sent.food), Some(19));
        hurt(&mut vitals, FALL, 1.0, survival());
        assert_eq!(vitals.take_gauges().map(|sent| sent.health), Some(19.0));
        assert_eq!(vitals.take_gauges(), None);
    }
}
