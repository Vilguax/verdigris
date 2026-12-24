use verdigris_protocol::damage::{
    self, DamageType, Scaling, TAG_BYPASSES_COOLDOWN, TAG_BYPASSES_INVULNERABILITY,
    TAG_IS_DROWNING, TAG_IS_FALL, TAG_IS_FIRE, TAG_IS_FREEZING, TAG_IS_PROJECTILE, damage_type,
    has_damage_tag,
};
use verdigris_protocol::{GameMode, WORLD_MIN_Y};

use crate::condition::Condition;
use crate::difficulty::Difficulty;
use crate::guard::Guard;
use crate::rules::{Rule, RuleSet};

pub const MAX_HEALTH: f32 = 20.0;
pub const MAX_FOOD: i32 = 20;
pub const START_SATURATION: f32 = 5.0;
pub const MAX_SATURATION: f32 = 20.0;
pub const MAX_EXHAUSTION: f32 = 40.0;
pub const EXHAUSTION_STEP: f32 = 4.0;
pub const FAST_REGENERATION_TICKS: i32 = 10;
pub const SLOW_REGENERATION_TICKS: i32 = 80;
pub const SLOW_REGENERATION_FOOD: i32 = 18;
pub const SLOW_REGENERATION_COST: f32 = 6.0;
pub const STARVATION_TICKS: i32 = 80;
pub const SPRINT_COST_PER_METER: f32 = 0.1;
pub const JUMP_COST: f32 = 0.05;
pub const SPRINT_JUMP_COST: f32 = 0.2;
pub const BLOCK_COST: f32 = 0.005;
pub const HURT_COOLDOWN: i32 = 20;
pub const HURT_COOLDOWN_GUARD: i32 = 10;
pub const LOADING_TICKS: i32 = 60;
pub const VOID_Y: f64 = (WORLD_MIN_Y - 64) as f64;
pub const VOID_DAMAGE: f32 = 4.0;
pub const MAX_AIR: i32 = 300;
pub const DROWNING_AIR: i32 = -20;
pub const AIR_RECOVERY: i32 = 4;
pub const DROWNING_DAMAGE: f32 = 2.0;
pub const SUFFOCATION_DAMAGE: f32 = 1.0;
pub const WATER_COST_PER_METER: f32 = 0.01;
pub const FIRE_REST: i32 = -20;
pub const LAVA_FIRE_TICKS: i32 = 300;
pub const CONTACT_FIRE_TICKS: i32 = 160;
pub const LAVA_DAMAGE: f32 = 4.0;
pub const ON_FIRE_DAMAGE: f32 = 1.0;
pub const HOT_FLOOR_DAMAGE: f32 = 1.0;
pub const VANISH_TICKS: u32 = 20;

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

    pub(crate) fn culprit(&self) -> Option<i32> {
        let launched = || has_damage_tag(self.kind, TAG_IS_PROJECTILE);
        self.cause
            .map(|attacker| attacker.entity_id)
            .or_else(|| self.direct.filter(|_| launched()))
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
    pub(crate) set: RuleSet,
}

impl Rules {
    pub fn invulnerable(&self) -> bool {
        matches!(self.mode, GameMode::Creative | GameMode::Spectator)
    }

    fn spares(&self, kind: i32) -> bool {
        let perils = [
            (Rule::DrowningDamage, TAG_IS_DROWNING),
            (Rule::FallDamage, TAG_IS_FALL),
            (Rule::FireDamage, TAG_IS_FIRE),
            (Rule::FreezeDamage, TAG_IS_FREEZING),
        ];
        let mut perils = perils.into_iter();
        perils.any(|(rule, tag)| !self.set.allows(rule) && has_damage_tag(kind, tag))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blow {
    pub full: bool,
    pub died: bool,
    pub wounded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Immersion {
    #[default]
    Dry,
    Wading,
    Submerged,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Env {
    pub y: f64,
    pub submerged: bool,
    pub stifled: bool,
    pub wet: bool,
    pub lava: bool,
    pub flames: f32,
    pub embers: f32,
    pub hot_floor: bool,
    pub flare: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Movement {
    pub delta: [f64; 3],
    pub was_on_ground: bool,
    pub on_ground: bool,
    pub sprinting: bool,
    pub water: Immersion,
}

impl Movement {
    fn horizontal_centimeters(&self) -> i32 {
        let [dx, _, dz] = self.delta;
        ((dx * dx + dz * dz).sqrt() as f32 * 100.0).round() as i32
    }

    fn centimeters(&self) -> i32 {
        let [dx, dy, dz] = self.delta;
        ((dx * dx + dy * dy + dz * dz).sqrt() as f32 * 100.0).round() as i32
    }

    fn cost(&self) -> f32 {
        let (rate, centimeters) = match self.water {
            Immersion::Submerged => (WATER_COST_PER_METER, self.centimeters()),
            Immersion::Wading => (WATER_COST_PER_METER, self.horizontal_centimeters()),
            Immersion::Dry if self.on_ground && self.sprinting => {
                (SPRINT_COST_PER_METER, self.horizontal_centimeters())
            }
            Immersion::Dry => return 0.0,
        };
        rate * centimeters as f32 * 0.01
    }

    pub fn is_jump(&self) -> bool {
        self.was_on_ground && !self.on_ground && self.delta[1] > 0.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    Struck { source: DamageSource, blow: Blow },
    Sizzle,
    Extinguished,
    Bubbles,
    Vanished,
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
    exhaustion: f32,
    food_timer: i32,
    air: i32,
    fire: i32,
    age: u32,
    hurt_cooldown: i32,
    last_hurt: f32,
    loading: i32,
    dead_ticks: u32,
    sent: Option<(f32, i32, bool)>,
}

impl Vitals {
    pub fn new() -> Self {
        Vitals {
            health: MAX_HEALTH,
            absorption: 0.0,
            food: MAX_FOOD,
            saturation: START_SATURATION,
            exhaustion: 0.0,
            food_timer: 0,
            air: MAX_AIR,
            fire: FIRE_REST,
            age: 0,
            hurt_cooldown: 0,
            last_hurt: 0.0,
            loading: LOADING_TICKS,
            dead_ticks: 0,
            sent: None,
        }
    }

    pub fn resume(saved: &Condition) -> Self {
        let dead_ticks = if saved.health > 0.0 {
            0
        } else {
            saved.death_time.min(VANISH_TICKS - 1)
        };
        Vitals {
            health: saved.health,
            food: saved.food,
            saturation: saved.saturation,
            exhaustion: saved.exhaustion,
            food_timer: saved.food_timer,
            air: saved.air,
            fire: saved.fire,
            dead_ticks,
            ..Vitals::new()
        }
    }

    pub fn condition(&self) -> Condition {
        Condition {
            health: self.health,
            food: self.food,
            saturation: self.saturation,
            exhaustion: self.exhaustion,
            food_timer: self.food_timer,
            air: self.air,
            fire: self.fire,
            death_time: self.dead_ticks,
            ..Condition::default()
        }
    }

    pub fn health(&self) -> f32 {
        self.health
    }

    pub fn food(&self) -> i32 {
        self.food
    }

    pub fn eat(&mut self, nutrition: i32, saturation: f32) {
        self.food = (self.food + nutrition).min(MAX_FOOD);
        self.saturation = (self.saturation + saturation).min(self.food as f32);
    }

    pub fn air(&self) -> i32 {
        self.air
    }

    pub fn is_burning(&self) -> bool {
        self.fire > 0
    }

    pub fn ignite(&mut self, ticks: i32) {
        if !self.is_dead() {
            self.fire = self.fire.max(ticks);
        }
    }

    pub fn is_dead(&self) -> bool {
        self.health <= 0.0
    }

    pub fn is_loading(&self) -> bool {
        self.loading > 0
    }

    pub fn finish_loading(&mut self) {
        self.loading = 0;
    }

    pub fn suffer(
        &mut self,
        source: &DamageSource,
        amount: f32,
        rules: Rules,
        guard: &mut dyn Guard,
    ) -> Option<Blow> {
        let kind = damage_type(source.kind)?;
        if self.is_loading() || self.is_dead() || rules.spares(kind.id) {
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
        if amount.is_nan() || amount <= 0.0 || guard.shrugs_off(source) {
            return None;
        }
        let amount = guard.parry(source, amount);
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
        let wounded = self.lose_health(guard.soften(source, applied));
        if wounded {
            self.exhaust(kind.exhaustion, rules);
        }
        if !guarded {
            guard.clang();
        }
        Some(Blow {
            full: !guarded,
            died: self.is_dead(),
            wounded,
        })
    }

    fn lose_health(&mut self, amount: f32) -> bool {
        let lost = (amount - self.absorption).max(0.0);
        self.absorption = (self.absorption - (amount - lost)).max(0.0);
        self.health = (self.health - lost).clamp(0.0, MAX_HEALTH);
        if self.is_dead() {
            self.fire = FIRE_REST;
        }
        lost > 0.0
    }

    fn heal(&mut self, amount: f32) {
        if !self.is_dead() {
            self.health = (self.health + amount).min(MAX_HEALTH);
        }
    }

    fn is_wounded(&self) -> bool {
        self.health > 0.0 && self.health < MAX_HEALTH
    }

    pub fn exhaust(&mut self, amount: f32, rules: Rules) {
        if !rules.invulnerable() {
            self.tire(amount);
        }
    }

    fn tire(&mut self, amount: f32) {
        self.exhaustion = (self.exhaustion + amount).min(MAX_EXHAUSTION);
    }

    pub fn moved(&mut self, movement: &Movement, rules: Rules) {
        if movement.is_jump() {
            let cost = if movement.sprinting {
                SPRINT_JUMP_COST
            } else {
                JUMP_COST
            };
            self.exhaust(cost, rules);
        }
        self.exhaust(movement.cost(), rules);
    }

    pub fn advance(
        &mut self,
        env: &Env,
        rules: Rules,
        guard: &mut dyn Guard,
        events: &mut Vec<Event>,
    ) {
        if self.is_dead() {
            self.dead_ticks = self.dead_ticks.saturating_add(1);
            if self.dead_ticks == VANISH_TICKS {
                events.push(Event::Vanished);
            }
            return;
        }
        self.loading = (self.loading - 1).max(0);
        self.hurt_cooldown = (self.hurt_cooldown - 1).max(0);
        self.burn(env, rules, guard, events);
        if env.y < VOID_Y {
            self.strike(damage::OUT_OF_WORLD, VOID_DAMAGE, rules, guard, events);
        }
        if env.stifled {
            self.strike(damage::IN_WALL, SUFFOCATION_DAMAGE, rules, guard, events);
        }
        if self.is_dead() {
            return;
        }
        self.breathe(env.submerged, rules, guard, events);
        if self.is_dead() {
            return;
        }
        self.age = self.age.wrapping_add(1);
        let heals = rules.set.allows(Rule::NaturalHealthRegeneration);
        if rules.difficulty == Difficulty::Peaceful && heals {
            self.recover_in_peace();
        }
        self.digest(rules, guard, events);
    }

    fn burn(&mut self, env: &Env, rules: Rules, guard: &mut dyn Guard, events: &mut Vec<Event>) {
        if rules.invulnerable() {
            self.fire = FIRE_REST;
            return;
        }
        if self.is_burning() {
            if self.fire % 20 == 0 && !env.lava {
                self.strike(damage::ON_FIRE, ON_FIRE_DAMAGE, rules, guard, events);
            }
            self.fire -= 1;
        }
        if env.lava {
            self.fire = self.fire.max(LAVA_FIRE_TICKS);
            if self.strike(damage::LAVA, LAVA_DAMAGE, rules, guard, events) {
                events.push(Event::Sizzle);
            }
        }
        if env.flames > 0.0 {
            self.catch_fire(env.flare);
            self.strike(damage::IN_FIRE, env.flames, rules, guard, events);
        }
        if env.embers > 0.0 {
            self.strike(damage::CAMPFIRE, env.embers, rules, guard, events);
        }
        if env.hot_floor {
            self.strike(damage::HOT_FLOOR, HOT_FLOOR_DAMAGE, rules, guard, events);
        }
        if env.wet && self.is_burning() {
            events.push(Event::Extinguished);
            self.fire = 0;
        }
        if self.is_dead() || !self.is_burning() && env.flames <= 0.0 {
            self.fire = FIRE_REST;
        }
    }

    fn catch_fire(&mut self, flare: bool) {
        self.fire += 1 + i32::from(flare && self.fire >= 0);
        if self.fire >= 0 {
            self.fire = self.fire.max(CONTACT_FIRE_TICKS);
        }
    }

    fn breathe(
        &mut self,
        submerged: bool,
        rules: Rules,
        guard: &mut dyn Guard,
        events: &mut Vec<Event>,
    ) {
        if !submerged || rules.invulnerable() {
            self.air = (self.air + AIR_RECOVERY).min(MAX_AIR);
            return;
        }
        self.air -= 1;
        if self.air <= DROWNING_AIR {
            self.air = 0;
            events.push(Event::Bubbles);
            self.strike(damage::DROWN, DROWNING_DAMAGE, rules, guard, events);
        }
    }

    fn recover_in_peace(&mut self) {
        if self.age.is_multiple_of(20) {
            self.heal(1.0);
            if self.saturation < MAX_SATURATION {
                self.saturation = (self.saturation + 1.0).min(MAX_SATURATION);
            }
        }
        if self.age.is_multiple_of(10) {
            self.food = (self.food + 1).min(MAX_FOOD);
        }
    }

    fn digest(&mut self, rules: Rules, guard: &mut dyn Guard, events: &mut Vec<Event>) {
        if self.exhaustion > EXHAUSTION_STEP {
            self.exhaustion -= EXHAUSTION_STEP;
            if self.saturation > 0.0 {
                self.saturation = (self.saturation - 1.0).max(0.0);
            } else if rules.difficulty != Difficulty::Peaceful {
                self.food = (self.food - 1).max(0);
            }
        }
        let heals = self.is_wounded() && rules.set.allows(Rule::NaturalHealthRegeneration);
        if heals && self.food >= MAX_FOOD && self.saturation > 0.0 {
            if self.timer_reaches(FAST_REGENERATION_TICKS) {
                let spent = self.saturation.min(SLOW_REGENERATION_COST);
                self.heal(spent / SLOW_REGENERATION_COST);
                self.tire(spent);
            }
        } else if heals && self.food >= SLOW_REGENERATION_FOOD {
            if self.timer_reaches(SLOW_REGENERATION_TICKS) {
                self.heal(1.0);
                self.tire(SLOW_REGENERATION_COST);
            }
        } else if self.food <= 0 {
            if self.timer_reaches(STARVATION_TICKS) && self.starvation_hurts(rules.difficulty) {
                self.strike(damage::STARVE, 1.0, rules, guard, events);
            }
        } else {
            self.food_timer = 0;
        }
    }

    fn timer_reaches(&mut self, ticks: i32) -> bool {
        self.food_timer += 1;
        let reached = self.food_timer >= ticks;
        if reached {
            self.food_timer = 0;
        }
        reached
    }

    fn starvation_hurts(&self, difficulty: Difficulty) -> bool {
        match difficulty {
            Difficulty::Hard => true,
            Difficulty::Normal => self.health > 1.0,
            Difficulty::Peaceful | Difficulty::Easy => self.health > 10.0,
        }
    }

    fn strike(
        &mut self,
        kind: i32,
        amount: f32,
        rules: Rules,
        guard: &mut dyn Guard,
        events: &mut Vec<Event>,
    ) -> bool {
        let source = DamageSource::environment(kind);
        let Some(blow) = self.suffer(&source, amount, rules, guard) else {
            return false;
        };
        events.push(Event::Struck { source, blow });
        true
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
pub(crate) mod tests {
    use super::*;
    use verdigris_protocol::damage::{
        CAMPFIRE, DROWN, FALL, FREEZE, GENERIC_KILL, HOT_FLOOR, IN_FIRE, IN_WALL, LAVA, ON_FIRE,
        OUT_OF_WORLD, STARVE,
    };

    pub(crate) fn primed(health: f32, absorption: f32, cooldown: i32, last: f32) -> Vitals {
        Vitals {
            health,
            absorption,
            hurt_cooldown: cooldown,
            last_hurt: last,
            loading: 0,
            ..Vitals::new()
        }
    }

    pub(crate) fn readings(vitals: &Vitals) -> (f32, f32, i32, f32) {
        (
            vitals.absorption,
            vitals.exhaustion,
            vitals.hurt_cooldown,
            vitals.last_hurt,
        )
    }

    struct Bare;

    impl Guard for Bare {
        fn shrugs_off(&mut self, _: &DamageSource) -> bool {
            false
        }

        fn parry(&mut self, _: &DamageSource, amount: f32) -> f32 {
            amount
        }

        fn soften(&mut self, _: &DamageSource, amount: f32) -> f32 {
            amount
        }

        fn clang(&mut self) {}
    }

    impl Vitals {
        pub fn hurt(&mut self, source: &DamageSource, amount: f32, rules: Rules) -> Option<Blow> {
            self.suffer(source, amount, rules, &mut Bare)
        }

        pub fn tick(&mut self, env: &Env, rules: Rules, events: &mut Vec<Event>) {
            self.advance(env, rules, &mut Bare, events);
        }
    }

    fn rules(mode: GameMode) -> Rules {
        Rules {
            mode,
            difficulty: Difficulty::Normal,
            set: RuleSet::default(),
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

    fn hungry(food: i32) -> Vitals {
        Vitals {
            food,
            saturation: 0.0,
            ..loaded()
        }
    }

    fn in_difficulty(difficulty: Difficulty) -> Rules {
        Rules {
            difficulty,
            ..survival()
        }
    }

    fn at(y: f64) -> Env {
        Env {
            y,
            ..Env::default()
        }
    }

    fn pass(vitals: &mut Vitals, ticks: usize, rules: Rules) -> Vec<Event> {
        let mut events = Vec::new();
        for _ in 0..ticks {
            vitals.tick(&Env::default(), rules, &mut events);
        }
        events
    }

    fn step(dx: f64, dy: f64, ground: (bool, bool), sprinting: bool) -> Movement {
        Movement {
            delta: [dx, dy, 0.0],
            was_on_ground: ground.0,
            on_ground: ground.1,
            sprinting,
            water: Immersion::Dry,
        }
    }

    fn hurt(vitals: &mut Vitals, kind: i32, amount: f32, rules: Rules) -> Option<Blow> {
        vitals.hurt(&DamageSource::environment(kind), amount, rules)
    }

    fn void_blows(vitals: &mut Vitals, mode: GameMode, ticks: usize) -> Vec<(usize, f32)> {
        let mut blows = Vec::new();
        for tick in 1..=ticks {
            let mut events = Vec::new();
            vitals.tick(&at(-200.0), rules(mode), &mut events);
            if matches!(events[..], [Event::Struck { .. }]) {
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
            let mut vitals = hungry(10);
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
            vitals.tick(&at(y), survival(), &mut events);
            assert!(events.is_empty());
        }
        let mut events = Vec::new();
        vitals.tick(&at(-128.01), survival(), &mut events);
        assert_eq!(
            events,
            vec![Event::Struck {
                source: DamageSource::environment(OUT_OF_WORLD),
                blow: Blow {
                    full: true,
                    died: false,
                    wounded: true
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
                    died: true,
                    wounded: true
                })
            );
            assert_eq!(vitals.health(), 0.0);
        }
    }

    #[test]
    fn recharge_garde_le_plus_fort() {
        let mut vitals = hungry(10);
        assert!(hurt(&mut vitals, FALL, 4.0, survival()).is_some_and(|blow| blow.full));
        assert_eq!(hurt(&mut vitals, FALL, 4.0, survival()), None);
        assert_eq!(hurt(&mut vitals, FALL, 3.0, survival()), None);
        assert_eq!(vitals.health(), 16.0);
        assert_eq!(
            hurt(&mut vitals, FALL, 7.0, survival()),
            Some(Blow {
                full: false,
                died: false,
                wounded: true
            })
        );
        assert_eq!(vitals.health(), 13.0);
        assert_eq!(hurt(&mut vitals, FALL, 6.0, survival()), None);
        pass(&mut vitals, 9, survival());
        assert_eq!(hurt(&mut vitals, FALL, 1.0, survival()), None);
        pass(&mut vitals, 1, survival());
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
                died: true,
                wounded: true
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
        pass(&mut vitals, LOADING_TICKS as usize, survival());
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
        let mut vitals = Vitals {
            food: 10,
            ..Vitals::new()
        };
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
            vitals.hurt(&source, 6.0, in_difficulty(difficulty));
            assert_eq!(vitals.health(), expected);
        }
    }

    #[test]
    fn disparition_vingt_ticks_apres_la_mort() {
        let mut vitals = loaded();
        hurt(&mut vitals, GENERIC_KILL, f32::MAX, survival());
        assert!(pass(&mut vitals, 19, survival()).is_empty());
        assert_eq!(pass(&mut vitals, 1, survival()), [Event::Vanished]);
        assert!(pass(&mut vitals, 100, survival()).is_empty());
        assert!(vitals.is_dead());
    }

    #[test]
    fn regeneration_rapide_identique_a_la_capture() {
        let mut vitals = Vitals {
            health: 9.0,
            ..loaded()
        };
        let mut sent = Vec::new();
        for _ in 0..8 {
            pass(&mut vitals, 9, survival());
            let before = vitals.health;
            pass(&mut vitals, 1, survival());
            assert!(vitals.health > before);
            sent.push((vitals.health.to_bits(), vitals.saturation));
        }
        assert_eq!(
            sent,
            [
                (0x411d_5555, 5.0),
                (0x4128_0000, 4.0),
                (0x4130_0000, 3.0),
                (0x4138_0000, 3.0),
                (0x413d_5555, 2.0),
                (0x4140_0000, 1.0),
                (0x4142_aaab, 1.0),
                (0x4145_5556, 1.0),
            ]
        );
    }

    #[test]
    fn regeneration_lente_a_partir_de_dix_huit() {
        let mut vitals = Vitals {
            health: 10.0,
            ..hungry(18)
        };
        pass(&mut vitals, 79, survival());
        assert_eq!(vitals.health, 10.0);
        pass(&mut vitals, 1, survival());
        assert_eq!((vitals.health, vitals.exhaustion), (11.0, 6.0));
        pass(&mut vitals, 1, survival());
        assert_eq!((vitals.food, vitals.exhaustion), (17, 2.0));
        pass(&mut vitals, 200, survival());
        assert_eq!(vitals.health, 11.0);
    }

    #[test]
    fn famine_selon_la_difficulte() {
        for (difficulty, floor) in [
            (Difficulty::Easy, 10.0),
            (Difficulty::Normal, 1.0),
            (Difficulty::Hard, 0.0),
        ] {
            let mut vitals = hungry(0);
            let events = pass(&mut vitals, 80, in_difficulty(difficulty));
            assert_eq!(vitals.health, 19.0);
            assert!(matches!(
                events[..],
                [Event::Struck { source, .. }] if source.kind == STARVE
            ));
            pass(&mut vitals, 80 * 30, in_difficulty(difficulty));
            assert_eq!(vitals.health, floor);
        }
    }

    #[test]
    fn peaceful_ne_perd_jamais_de_faim() {
        let peaceful = in_difficulty(Difficulty::Peaceful);
        let mut vitals = Vitals {
            exhaustion: 40.0,
            health: 5.0,
            ..hungry(3)
        };
        for tick in 1..=200 {
            let before = vitals.food;
            pass(&mut vitals, 1, peaceful);
            assert!(vitals.food >= before, "tick {tick}");
        }
        assert_eq!(vitals.food, 20);
        assert!(vitals.health > 14.0);
    }

    #[test]
    fn peaceful_soigne_un_par_seconde_hors_regeneration() {
        let mut vitals = Vitals {
            health: 5.0,
            ..hungry(1)
        };
        pass(&mut vitals, 19, in_difficulty(Difficulty::Peaceful));
        assert_eq!((vitals.health, vitals.food), (5.0, 2));
        pass(&mut vitals, 1, in_difficulty(Difficulty::Peaceful));
        assert_eq!((vitals.health, vitals.food), (6.0, 3));
        assert_eq!(vitals.saturation, 1.0);
    }

    #[test]
    fn sprint_de_quarante_et_un_metres() {
        let mut vitals = loaded();
        for _ in 0..41 {
            vitals.moved(&step(1.0, 0.0, (true, true), true), survival());
            pass(&mut vitals, 1, survival());
        }
        pass(&mut vitals, 1, survival());
        assert_eq!((vitals.saturation, vitals.food), (4.0, 20));
    }

    #[test]
    fn epuisement_du_saut_et_de_la_marche() {
        let cost = |movement: Movement| {
            let mut vitals = loaded();
            vitals.moved(&movement, survival());
            vitals.exhaustion
        };
        assert_eq!(cost(step(0.0, 0.42, (true, false), false)), 0.05);
        assert_eq!(cost(step(0.3, 0.42, (true, false), true)), 0.2);
        assert_eq!(cost(step(1.0, 0.0, (true, true), false)), 0.0);
        assert_eq!(cost(step(1.0, 0.0, (false, false), true)), 0.0);
        assert_eq!(cost(step(0.0, -0.4, (true, false), false)), 0.0);
        assert_eq!(cost(step(0.004, 0.0, (true, true), true)), 0.0);
        assert!((cost(step(0.127, 0.0, (true, true), true)) - 0.013).abs() < 1e-6);
        assert_eq!(cost(step(1e6, 0.0, (true, true), true)), MAX_EXHAUSTION);
    }

    #[test]
    fn epuisement_dans_l_eau() {
        let cost = |delta: [f64; 3], water: Immersion| {
            let mut vitals = loaded();
            let movement = Movement {
                delta,
                water,
                ..step(0.0, 0.0, (true, true), true)
            };
            vitals.moved(&movement, survival());
            vitals.exhaustion
        };
        for (water, expected) in [
            (Immersion::Submerged, 0.05),
            (Immersion::Wading, 0.03),
            (Immersion::Dry, 0.3),
        ] {
            assert!((cost([3.0, 4.0, 0.0], water) - expected).abs() < 1e-6);
        }
    }

    fn submerged_ticks(vitals: &mut Vitals, ticks: usize, rules: Rules) -> Vec<(usize, Event)> {
        let env = Env {
            submerged: true,
            ..Env::default()
        };
        let mut seen = Vec::new();
        for tick in 1..=ticks {
            let mut events = Vec::new();
            vitals.tick(&env, rules, &mut events);
            seen.extend(events.into_iter().map(|event| (tick, event)));
        }
        seen
    }

    #[test]
    fn noyade_au_tick_320_puis_tous_les_vingt() {
        let mut vitals = hungry(10);
        assert!(submerged_ticks(&mut vitals, 1, survival()).is_empty());
        assert_eq!(vitals.air(), 299);
        assert!(submerged_ticks(&mut vitals, 318, survival()).is_empty());
        assert_eq!(vitals.air(), -19);
        let seen = submerged_ticks(&mut vitals, 41, survival());
        let blow = Event::Struck {
            source: DamageSource::environment(DROWN),
            blow: Blow {
                full: true,
                died: false,
                wounded: true,
            },
        };
        assert_eq!(
            seen,
            [
                (1, Event::Bubbles),
                (1, blow),
                (21, Event::Bubbles),
                (21, blow),
                (41, Event::Bubbles),
                (41, blow),
            ]
        );
        assert_eq!((vitals.health(), vitals.air()), (14.0, 0));
    }

    #[test]
    fn air_repris_par_quatre_hors_de_l_eau() {
        let mut vitals = loaded();
        submerged_ticks(&mut vitals, 309, survival());
        let mut airs = Vec::new();
        for _ in 0..4 {
            pass(&mut vitals, 1, survival());
            airs.push(vitals.air());
        }
        assert_eq!(airs, [-5, -1, 3, 7]);
        pass(&mut vitals, 80, survival());
        assert_eq!(vitals.air(), MAX_AIR);
    }

    #[test]
    fn createur_et_spectateur_respirent_sous_l_eau() {
        for mode in [GameMode::Creative, GameMode::Spectator] {
            let mut vitals = loaded();
            assert!(submerged_ticks(&mut vitals, 400, rules(mode)).is_empty());
            assert_eq!(vitals.air(), MAX_AIR);
        }
    }

    #[test]
    fn suffocation_tous_les_dix_ticks_jusqu_a_la_mort() {
        let env = Env {
            stifled: true,
            ..Env::default()
        };
        let mut vitals = Vitals {
            health: 2.0,
            ..hungry(10)
        };
        let mut blows = Vec::new();
        for tick in 1..=30 {
            let mut events = Vec::new();
            vitals.tick(&env, survival(), &mut events);
            if let [Event::Struck { source, .. }] = events[..] {
                assert_eq!(source.kind, IN_WALL);
                blows.push(tick);
            }
        }
        assert_eq!(blows, [1, 11]);
        assert!(vitals.is_dead());
    }

    #[test]
    fn repas_borne_par_la_faim() {
        let mut vitals = hungry(4);
        vitals.eat(5, 6.0);
        assert_eq!((vitals.food, vitals.saturation), (9, 6.0));
        vitals.eat(1, 14.4);
        assert_eq!((vitals.food, vitals.saturation), (10, 10.0));
        vitals.eat(15, 0.5);
        assert_eq!((vitals.food, vitals.saturation), (20, 10.5));
    }

    fn trace(vitals: &mut Vitals, env: Env, ticks: usize) -> Vec<(usize, i32)> {
        let mut blows = Vec::new();
        for tick in 1..=ticks {
            let mut events = Vec::new();
            vitals.tick(&env, survival(), &mut events);
            blows.extend(events.iter().filter_map(|event| match event {
                Event::Struck { source, .. } => Some((tick, source.kind)),
                _ => None,
            }));
        }
        blows
    }

    #[test]
    fn lave_puis_feu_sur_soi_puis_eau() {
        let mut vitals = hungry(10);
        let lava = Env {
            lava: true,
            ..Env::default()
        };
        let mut events = Vec::new();
        vitals.tick(&lava, survival(), &mut events);
        assert!(matches!(
            events[..],
            [Event::Struck { source, .. }, Event::Sizzle] if source.kind == LAVA
        ));
        assert!(vitals.is_burning());
        assert_eq!(trace(&mut vitals, lava, 20), [(10, LAVA), (20, LAVA)]);
        assert_eq!((vitals.health(), vitals.fire), (8.0, 300));
        assert_eq!(
            trace(&mut vitals, Env::default(), 41),
            [(21, ON_FIRE), (41, ON_FIRE)]
        );
        let water = Env {
            wet: true,
            ..Env::default()
        };
        let mut events = Vec::new();
        vitals.tick(&water, survival(), &mut events);
        assert_eq!(events, [Event::Extinguished]);
        assert_eq!((vitals.is_burning(), vitals.fire), (false, FIRE_REST));
        assert!(trace(&mut vitals, Env::default(), 100).is_empty());
    }

    #[test]
    fn feu_au_contact_enflamme_au_bout_de_vingt_ticks() {
        let mut vitals = hungry(10);
        let flames = Env {
            flames: 1.0,
            flare: true,
            ..Env::default()
        };
        assert_eq!(
            trace(&mut vitals, flames, 19),
            [(1, IN_FIRE), (11, IN_FIRE)]
        );
        assert!(!vitals.is_burning());
        trace(&mut vitals, flames, 1);
        assert_eq!(vitals.fire, CONTACT_FIRE_TICKS);
        assert_eq!(
            trace(&mut vitals, flames, 11),
            [(1, ON_FIRE), (11, IN_FIRE)]
        );
        assert_eq!(vitals.fire, CONTACT_FIRE_TICKS + 11);
        let blows = trace(&mut vitals, Env::default(), 200);
        assert_eq!(blows.len(), 8);
        assert!(blows.iter().all(|&(_, kind)| kind == ON_FIRE));
        assert!(!vitals.is_burning());
    }

    #[test]
    fn feu_quitte_trop_tot_n_allume_pas() {
        let mut vitals = hungry(10);
        let flames = Env {
            flames: 2.0,
            ..Env::default()
        };
        for _ in 0..5 {
            trace(&mut vitals, flames, 15);
            trace(&mut vitals, Env::default(), 1);
            assert_eq!(vitals.fire, FIRE_REST);
        }
    }

    #[test]
    fn braises_et_sol_brulant_sans_flammes() {
        let embers = Env {
            embers: 2.0,
            ..Env::default()
        };
        let floor = Env {
            hot_floor: true,
            ..Env::default()
        };
        for (env, kind, health) in [(embers, CAMPFIRE, 14.0), (floor, HOT_FLOOR, 17.0)] {
            let mut vitals = hungry(10);
            let blows = trace(&mut vitals, env, 25);
            assert_eq!(blows, [(1, kind), (11, kind), (21, kind)]);
            assert_eq!(vitals.health(), health);
            assert!(!vitals.is_burning());
        }
    }

    #[test]
    fn createur_et_mort_ne_brulent_pas() {
        let lava = Env {
            lava: true,
            flames: 1.0,
            ..Env::default()
        };
        let mut vitals = hungry(10);
        let mut events = Vec::new();
        vitals.tick(&lava, rules(GameMode::Creative), &mut events);
        assert!(events.is_empty() && !vitals.is_burning());
        trace(&mut vitals, lava, 45);
        assert!(vitals.is_dead() && !vitals.is_burning());
    }

    #[test]
    fn createur_sans_epuisement() {
        for mode in [GameMode::Creative, GameMode::Spectator] {
            let mut vitals = loaded();
            vitals.moved(&step(300.0, 0.0, (true, true), true), rules(mode));
            vitals.exhaust(BLOCK_COST, rules(mode));
            assert_eq!(vitals.exhaustion, 0.0);
        }
    }

    #[test]
    fn epuisement_du_type_de_degats() {
        let mut vitals = loaded();
        hurt(&mut vitals, FALL, 2.0, survival());
        assert_eq!(vitals.exhaustion, 0.0);
        hurt(&mut vitals, LAVA, 4.0, survival());
        assert_eq!(vitals.exhaustion, 0.1);
        let mut shielded = loaded();
        shielded.absorption = 8.0;
        hurt(&mut shielded, LAVA, 4.0, survival());
        assert_eq!(shielded.exhaustion, 0.0);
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

    fn without(rule: Rule) -> Rules {
        Rules {
            set: RuleSet::default().with(rule, 0),
            ..survival()
        }
    }

    #[test]
    fn une_regle_de_degats_coupee_n_epargne_que_son_genre() {
        let kinds = [
            (Rule::DrowningDamage, DROWN),
            (Rule::FallDamage, FALL),
            (Rule::FireDamage, LAVA),
            (Rule::FreezeDamage, FREEZE),
        ];
        for (rule, _) in kinds {
            for (other, kind) in kinds {
                let mut vitals = loaded();
                assert!(hurt(&mut vitals, kind, 3.0, survival()).is_some());
                let mut vitals = loaded();
                let struck = hurt(&mut vitals, kind, 3.0, without(rule)).is_some();
                assert_eq!(struck, rule != other, "{rule:?} {kind}");
                assert_eq!(vitals.health == MAX_HEALTH, !struck);
            }
        }
    }

    #[test]
    fn sans_la_regle_des_soins_rien_ne_remonte_meme_en_paisible() {
        for (difficulty, food, saturation) in [
            (Difficulty::Normal, 20, 5.0),
            (Difficulty::Normal, 18, 0.0),
            (Difficulty::Peaceful, 10, 0.0),
        ] {
            for heals in [true, false] {
                let mut vitals = Vitals {
                    health: 5.0,
                    saturation,
                    ..hungry(food)
                };
                let set = RuleSet::default().with(Rule::NaturalHealthRegeneration, heals.into());
                let rules = Rules {
                    set,
                    ..in_difficulty(difficulty)
                };
                pass(&mut vitals, 80, rules);
                assert_eq!(vitals.health > 5.0, heals, "{difficulty:?} {food}");
                if !heals {
                    assert_eq!((vitals.food, vitals.exhaustion), (food, 0.0));
                }
            }
        }
    }
}
