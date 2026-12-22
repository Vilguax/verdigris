use crate::knockback::normalized;

const RADIUS: f64 = 3.5;
const LIFT: f64 = 0.7f32 as f64;
const HEAVY_FALL: f64 = 5.0;

pub(crate) const REBOUND: f64 = 0.01f32 as f64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wave {
    center: [f64; 3],
    heavy: bool,
}

impl Wave {
    pub(crate) fn of(center: [f64; 3], fall: f64) -> Self {
        Wave {
            center,
            heavy: fall > HEAVY_FALL,
        }
    }

    pub(crate) fn push(&self, feet: [f64; 3], resistance: f64) -> Option<[f64; 3]> {
        let away = [0, 1, 2].map(|axis| feet[axis] - self.center[axis]);
        let squared: f64 = away.iter().map(|value| value * value).sum();
        if squared > RADIUS * RADIUS {
            return None;
        }
        let weight = if self.heavy { 2.0 } else { 1.0 };
        let force = (RADIUS - squared.sqrt()) * LIFT * weight * (1.0 - resistance);
        let [x, _, z] = normalized(away);
        (force > 0.0).then_some([x * force, LIFT, z * force])
    }
}

pub(crate) fn sound(target_on_ground: bool, fall: f64) -> &'static str {
    if !target_on_ground {
        "minecraft:item.mace.smash_air"
    } else if fall > HEAVY_FALL {
        "minecraft:item.mace.smash_ground_heavy"
    } else {
        "minecraft:item.mace.smash_ground"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn onde_selon_la_distance_et_la_chute() {
        let light = Wave::of([0.0, 64.0, 0.0], 5.0);
        let heavy = Wave::of([0.0, 64.0, 0.0], 5.1);
        let near = [1.0, 64.0, 0.0];
        assert_eq!(light.push(near, 0.0), Some([2.5 * LIFT, LIFT, 0.0]));
        assert_eq!(heavy.push(near, 0.0), Some([5.0 * LIFT, LIFT, 0.0]));
        assert_eq!(light.push(near, 1.0), None);
        assert_eq!(light.push([3.5, 64.0, 0.0], 0.0), None);
        assert_eq!(light.push([0.0, 67.6, 0.0], 0.0), None);
        assert_eq!(light.push([f64::NAN, 64.0, 0.0], 0.0), None);
    }

    #[test]
    fn son_selon_la_cible() {
        assert_eq!(sound(false, 9.0), "minecraft:item.mace.smash_air");
        assert_eq!(sound(true, 9.0), "minecraft:item.mace.smash_ground_heavy");
        assert_eq!(sound(true, 5.0), "minecraft:item.mace.smash_ground");
    }
}
