use verdigris_protocol::mth::atan2_degrees;

use crate::creatures::Random;
use crate::knockback::normalized;
use crate::target::Target;

const SPREAD: f64 = 0.0172275;
const STEEPEST: f32 = 90.0;
const TURN: f32 = 0.2;
const HEART: f64 = 0.3333333333333333;
const ARC: f64 = 0.2_f32 as f64;

pub(crate) fn toward(from: [f64; 3], target: &Target) -> [f64; 3] {
    let [x, y, z] = target.feet;
    let (dx, dz) = (x - from[0], z - from[2]);
    let level = (dx * dx + dz * dz).sqrt();
    let dy = y + target.height * HEART - from[1];
    [dx, dy + level * ARC, dz]
}

pub(crate) fn thrown(toward: [f64; 3], power: f32, spread: f32, dice: &mut Random) -> [f64; 3] {
    let spread = SPREAD * f64::from(spread);
    normalized(toward)
        .map(|side| side + spread * (dice.double() - dice.double()))
        .map(|side| side * f64::from(power))
}

pub(crate) fn angles([x, y, z]: [f64; 3]) -> [f32; 2] {
    let level = (x * x + z * z).sqrt();
    let pitch = atan2_degrees(y, level) as f32;
    [atan2_degrees(x, z) as f32, pitch.clamp(-STEEPEST, STEEPEST)]
}

fn eased(from: f32, to: f32) -> f32 {
    let mut from = from;
    while to - from < -180.0 {
        from -= 360.0;
    }
    while to - from >= 180.0 {
        from += 360.0;
    }
    from + TURN * (to - from)
}

pub(crate) fn turned([yaw, pitch]: [f32; 2], course: [f64; 3]) -> [f32; 2] {
    let wanted = angles(course);
    let pitch = eased(pitch, wanted[1]) % 360.0;
    [eased(yaw, wanted[0]), pitch.clamp(-STEEPEST, STEEPEST)]
}
