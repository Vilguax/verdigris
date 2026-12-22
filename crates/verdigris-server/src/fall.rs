use verdigris_protocol::collision::{BlockContact, block_contact};
use verdigris_protocol::damage::{FALL, STALAGMITE};
use verdigris_protocol::{property_of, state_to_block};

pub const SAFE_FALL: f64 = 3.0;
pub const LONG_FALL: f64 = 5.0;
pub const HARD_LANDING: f64 = 4.0;
const FALL_EPSILON: f64 = 1.0e-6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FallPlace {
    Generic,
    Ladder,
    Vines,
    WeepingVines,
    TwistingVines,
    Scaffolding,
    OtherClimbable,
}

impl FallPlace {
    pub fn climbable(state: i32) -> Option<Self> {
        match state_to_block(state).name.as_str() {
            "minecraft:ladder" => Some(FallPlace::Ladder),
            "minecraft:vine" => Some(FallPlace::Vines),
            "minecraft:weeping_vines" | "minecraft:weeping_vines_plant" => {
                Some(FallPlace::WeepingVines)
            }
            "minecraft:twisting_vines" | "minecraft:twisting_vines_plant" => {
                Some(FallPlace::TwistingVines)
            }
            "minecraft:scaffolding" => Some(FallPlace::Scaffolding),
            "minecraft:cave_vines" | "minecraft:cave_vines_plant" => {
                Some(FallPlace::OtherClimbable)
            }
            _ => None,
        }
    }

    pub fn death_message_key(self) -> &'static str {
        match self {
            FallPlace::Generic => "death.fell.accident.generic",
            FallPlace::Ladder => "death.fell.accident.ladder",
            FallPlace::Vines => "death.fell.accident.vines",
            FallPlace::WeepingVines => "death.fell.accident.weeping_vines",
            FallPlace::TwistingVines => "death.fell.accident.twisting_vines",
            FallPlace::Scaffolding => "death.fell.accident.scaffolding",
            FallPlace::OtherClimbable => "death.fell.accident.other_climbable",
        }
    }
}

pub fn breaks_fall(state: i32) -> bool {
    FallPlace::climbable(state).is_some()
        || matches!(
            state_to_block(state).name.as_str(),
            "minecraft:cobweb" | "minecraft:sweet_berry_bush"
        )
}

pub fn slows_body(state: i32) -> bool {
    matches!(
        state_to_block(state).name.as_str(),
        "minecraft:cobweb" | "minecraft:sweet_berry_bush" | "minecraft:powder_snow"
    )
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Landing {
    pub kind: i32,
    extra: f64,
    kept: f64,
    factor: f64,
}

impl Landing {
    const PLAIN: Landing = Landing {
        kind: FALL,
        extra: 0.0,
        kept: 1.0,
        factor: 1.0,
    };

    fn absorbing(factor: f64) -> Self {
        Landing {
            factor,
            ..Landing::PLAIN
        }
    }

    fn halving() -> Self {
        Landing {
            kept: 0.5,
            ..Landing::PLAIN
        }
    }

    pub fn on(state: i32) -> Self {
        match block_contact(state) {
            BlockContact::Bed => return Landing::halving(),
            BlockContact::Honey => return Landing::absorbing(0.2),
            BlockContact::Slime | BlockContact::PowderSnow => return Landing::absorbing(0.0),
            BlockContact::Plain | BlockContact::Cobweb => {}
        }
        match state_to_block(state).name.as_str() {
            "minecraft:hay_block" => Landing::absorbing(0.2),
            "minecraft:shelf_mushroom" => Landing::halving(),
            "minecraft:pointed_dripstone" if is_stalagmite_tip(state) => Landing {
                kind: STALAGMITE,
                extra: 2.5,
                kept: 1.0,
                factor: 2.0,
            },
            _ => Landing::PLAIN,
        }
    }

    pub fn damage(&self, distance: f64) -> f64 {
        let felt = (distance + self.extra) * self.kept;
        ((felt + FALL_EPSILON - SAFE_FALL) * self.factor).floor()
    }
}

fn is_stalagmite_tip(state: i32) -> bool {
    property_of(state, "thickness") == Some("tip")
        && property_of(state, "vertical_direction") == Some("up")
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Fall {
    distance: f64,
    climbed: Option<FallPlace>,
    long: Option<(f64, FallPlace)>,
}

impl Fall {
    pub fn resume(distance: f64) -> Self {
        Fall {
            distance,
            ..Fall::default()
        }
    }

    pub fn distance(&self) -> f64 {
        self.distance
    }

    pub fn stop(&mut self) {
        self.distance = 0.0;
    }

    pub fn halve(&mut self) {
        self.distance /= 2.0;
    }

    pub fn rest(&mut self) {
        self.climbed = None;
        self.stop();
    }

    pub fn hold(&mut self, climbed: FallPlace) {
        self.climbed = Some(climbed);
        self.stop();
    }

    pub fn moved(&mut self, dy: f64, on_ground: bool) -> Option<f64> {
        if dy < 0.0 {
            self.distance -= dy;
        }
        let landed = (on_ground && self.distance > 0.0).then_some(self.distance);
        if on_ground || dy > 0.0 {
            self.stop();
        }
        landed
    }

    pub fn land(&mut self, distance: f64) {
        let place = self.climbed.unwrap_or(FallPlace::Generic);
        self.long = (distance > LONG_FALL).then_some((distance, place));
        self.climbed = None;
    }

    pub fn accident(&self) -> Option<(f64, FallPlace)> {
        self.long
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use verdigris_protocol::{default_state_of_name, state_with};

    fn on(name: &str) -> Landing {
        Landing::on(default_state_of_name(name).expect(name))
    }

    #[test]
    fn degats_selon_le_bloc() {
        for (name, distance, expected) in [
            ("minecraft:stone", 3.0, 0.0),
            ("minecraft:stone", 4.0, 1.0),
            ("minecraft:stone", 10.0, 7.0),
            ("minecraft:stone", 40.0, 37.0),
            ("minecraft:hay_block", 10.0, 1.0),
            ("minecraft:honey_block", 10.0, 1.0),
            ("minecraft:slime_block", 10.0, 0.0),
            ("minecraft:powder_snow", 10.0, 0.0),
            ("minecraft:red_bed", 10.0, 2.0),
            ("minecraft:shelf_mushroom", 10.0, 2.0),
            ("minecraft:sulfur_spike", 4.0, 1.0),
            ("minecraft:oak_fence", 10.0, 7.0),
        ] {
            let landing = on(name);
            assert_eq!(landing.kind, FALL, "{name}");
            assert_eq!(landing.damage(distance), expected, "{name} {distance}");
        }
        assert!(on("minecraft:stone").damage(0.5) < 0.0);
    }

    #[test]
    fn stalagmite_seulement_sur_la_pointe_vers_le_haut() {
        let block = state_to_block(default_state_of_name("minecraft:pointed_dripstone").unwrap());
        let of = |thickness, direction| {
            let state = state_with(
                block.id,
                &[("thickness", thickness), ("vertical_direction", direction)],
            );
            Landing::on(state.unwrap())
        };
        let tip = of("tip", "up");
        assert_eq!((tip.kind, tip.damage(4.0)), (STALAGMITE, 7.0));
        assert_eq!(of("tip", "down"), Landing::PLAIN);
        assert_eq!(of("base", "up"), Landing::PLAIN);
    }

    #[test]
    fn distance_cumulee_puis_rendue_au_sol() {
        let mut fall = Fall::default();
        for _ in 0..9 {
            assert_eq!(fall.moved(-1.0, false), None);
        }
        assert_eq!(fall.moved(-1.0, true), Some(10.0));
        assert_eq!(fall.distance(), 0.0);
        assert_eq!(fall.moved(0.0, true), None);
    }

    #[test]
    fn montee_remet_a_zero() {
        let mut fall = Fall::default();
        fall.moved(-5.0, false);
        assert_eq!(fall.moved(0.1, false), None);
        assert_eq!(fall.moved(-2.0, true), Some(2.0));
        fall.moved(-5.0, false);
        assert_eq!(fall.moved(0.1, true), Some(5.0));
    }

    #[test]
    fn lieu_de_la_chute() {
        let mut fall = Fall::default();
        fall.land(5.0);
        assert_eq!(fall.accident(), None);
        fall.land(5.1);
        assert_eq!(fall.accident(), Some((5.1, FallPlace::Generic)));
        fall.hold(FallPlace::Ladder);
        fall.land(40.0);
        assert_eq!(fall.accident(), Some((40.0, FallPlace::Ladder)));
        fall.land(40.0);
        assert_eq!(fall.accident(), Some((40.0, FallPlace::Generic)));
        fall.hold(FallPlace::Vines);
        fall.rest();
        fall.land(40.0);
        assert_eq!(fall.accident(), Some((40.0, FallPlace::Generic)));
        fall.land(1.0);
        assert_eq!(fall.accident(), None);
    }

    #[test]
    fn blocs_qui_arretent_la_chute() {
        let state = |name: &str| default_state_of_name(name).expect(name);
        for (name, place) in [
            ("minecraft:ladder", FallPlace::Ladder),
            ("minecraft:vine", FallPlace::Vines),
            ("minecraft:scaffolding", FallPlace::Scaffolding),
            ("minecraft:weeping_vines", FallPlace::WeepingVines),
            ("minecraft:weeping_vines_plant", FallPlace::WeepingVines),
            ("minecraft:twisting_vines", FallPlace::TwistingVines),
            ("minecraft:twisting_vines_plant", FallPlace::TwistingVines),
            ("minecraft:cave_vines", FallPlace::OtherClimbable),
            ("minecraft:cave_vines_plant", FallPlace::OtherClimbable),
        ] {
            assert_eq!(FallPlace::climbable(state(name)), Some(place));
            assert!(breaks_fall(state(name)) && !slows_body(state(name)));
        }
        for name in ["minecraft:cobweb", "minecraft:sweet_berry_bush"] {
            assert!(breaks_fall(state(name)) && slows_body(state(name)));
        }
        let snow = state("minecraft:powder_snow");
        assert!(slows_body(snow) && !breaks_fall(snow));
        assert!(!breaks_fall(0) && !slows_body(0));
    }
}
