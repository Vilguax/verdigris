use verdigris_protocol::mth::{atan2_degrees, cos_wide, sin_wide, wrap_degrees};

use crate::dice::Dice;

pub(crate) const BASE_KNOCKBACK: f32 = 0.4;

const DEGREE: f32 = std::f32::consts::PI / 180.0;
const FLAT: f64 = 1.0e-5f32 as f64;
const LIFT: f64 = 0.4;
const JITTER: f64 = 0.01;

pub(crate) fn sine(degrees: f32) -> f64 {
    f64::from(sin_wide(f64::from(degrees * DEGREE)))
}

pub(crate) fn cosine(degrees: f32) -> f64 {
    f64::from(cos_wide(f64::from(degrees * DEGREE)))
}

pub(crate) fn radians(degrees: f32) -> f32 {
    degrees * DEGREE
}

pub(crate) fn normalized(v: [f64; 3]) -> [f64; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if length < FLAT {
        [0.0; 3]
    } else {
        v.map(|value| value / length)
    }
}

pub(crate) fn behind(yaw: f32) -> [f64; 2] {
    [sine(yaw), -cosine(yaw)]
}

pub(crate) struct Push {
    pub(crate) force: f64,
    pub(crate) toward: [f64; 2],
}

pub(crate) fn pushed(
    velocity: [f64; 3],
    on_ground: bool,
    push: &Push,
    resistance: f64,
    dice: &mut dyn Dice,
) -> Option<[f64; 3]> {
    let force = push.force * (1.0 - resistance);
    if force.is_nan() || force <= 0.0 {
        return None;
    }
    let [mut dx, mut dz] = push.toward;
    while dx * dx + dz * dz < FLAT {
        dx = (dice.double() - dice.double()) * JITTER;
        dz = (dice.double() - dice.double()) * JITTER;
    }
    let away = normalized([dx, 0.0, dz]).map(|value| value * force);
    let lifted = if on_ground {
        LIFT.min(velocity[1] / 2.0 + force)
    } else {
        velocity[1]
    };
    Some([
        velocity[0] / 2.0 - away[0],
        lifted,
        velocity[2] / 2.0 - away[2],
    ])
}

pub(crate) fn tilt(toward: [f64; 2], yaw: f32) -> f32 {
    (atan2_degrees(toward[1], toward[0]) - wrap_degrees(f64::from(yaw))) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dice::tests::{Draw, Script};

    const REST: [f64; 3] = [0.0, -0.0784000015258789, 0.0];

    fn push(force: f32, toward: [f64; 2]) -> Push {
        Push {
            force: f64::from(force),
            toward,
        }
    }

    #[test]
    fn premier_coup_au_sol_puis_sprint() {
        let mut dice = Script::default();
        let base = push(BASE_KNOCKBACK, [0.0, -2.0]);
        let first = pushed(REST, true, &base, 0.0, &mut dice).unwrap();
        assert_eq!(first, [0.0, 0.36080000519752503, 0.4000000059604645]);
        let sprint = push(0.5, behind(0.0));
        let second = pushed(first, true, &sprint, 0.0, &mut dice).unwrap();
        assert_eq!(second[1], 0.4);
        assert!((second[2] - 0.7).abs() < 1.0e-7);
    }

    #[test]
    fn en_l_air_la_vitesse_verticale_reste() {
        let mut dice = Script::default();
        let base = push(BASE_KNOCKBACK, [1.0, 0.0]);
        let hit = pushed([0.2, 0.33, 0.0], false, &base, 0.0, &mut dice).unwrap();
        assert_eq!(hit[1], 0.33);
        assert!(hit[0] < 0.0);
        assert_eq!(pushed(REST, true, &base, 1.0, &mut dice), None);
        let nan = push(f32::NAN, [1.0, 0.0]);
        assert_eq!(pushed(REST, true, &nan, 0.0, &mut dice), None);
    }

    #[test]
    fn direction_nulle_tiree_au_sort() {
        let draws = [0.5, 0.5, 0.25, 0.25, 0.9, 0.1, 0.5, 0.5];
        let mut dice = Script::of(draws.map(Draw::Double));
        let base = push(BASE_KNOCKBACK, [0.0, 0.0]);
        let hit = pushed(REST, true, &base, 0.0, &mut dice).unwrap();
        assert_eq!((hit[0], hit[2]), (-0.4000000059604645, 0.0));
        assert!(dice.0.is_empty());
    }

    #[test]
    fn angle_de_la_secousse() {
        assert_eq!(tilt([0.0, -2.0], 180.0).to_bits(), 0x42b4_0001);
        assert_eq!(tilt([0.0, -2.5], 180.0), 90.000_01);
        assert_eq!(tilt([0.5 - 1.2, 0.5 - 2.5], 180.0), 70.709_946);
        assert_eq!(tilt([0.0, -2.5], -540.0), 90.000_01);
    }
}
