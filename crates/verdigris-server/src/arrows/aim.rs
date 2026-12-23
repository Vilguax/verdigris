use std::f64::consts::{FRAC_PI_2, PI, TAU};

use verdigris_protocol::mth::atan2_degrees;

use crate::creatures::Random;
use crate::knockback::{cosine, normalized, radians, sine};
use crate::spear::gaze;

const SPREAD: f64 = 0.0172275;
const STEEPEST: f32 = 90.0;
const TURN: f32 = 0.2;
const HEART: f64 = 0.3333333333333333;
const ARC: f64 = 0.2_f32 as f64;
const FAN: f32 = 10.0;
const QUARTER_TURN: f32 = 90.0;

pub(crate) fn toward(from: [f64; 3], ([x, y, z], height): ([f64; 3], f64)) -> [f64; 3] {
    let (dx, dz) = (x - from[0], z - from[2]);
    let level = (dx * dx + dz * dz).sqrt();
    let dy = y + height * HEART - from[1];
    [dx, dy + level * ARC, dz]
}

pub(crate) fn glance(yaw: f32, pitch: f32) -> [f64; 3] {
    [
        f64::from(-(sine(yaw) as f32) * cosine(pitch) as f32),
        f64::from(-(sine(pitch) as f32)),
        f64::from(cosine(yaw) as f32 * cosine(pitch) as f32),
    ]
}

pub(crate) fn fan(count: usize, level: i32) -> Vec<f32> {
    let gaps = count.saturating_sub(1);
    let step = if gaps == 0 {
        0.0
    } else {
        2.0 * (level as f32 * FAN) / gaps as f32
    };
    let shift = (gaps % 2) as f32 * step / 2.0;
    let angle = |rank: usize| {
        let side = if rank.is_multiple_of(2) { 1.0 } else { -1.0 };
        shift + side * rank.div_ceil(2) as f32 * step
    };
    (0..count).map(angle).collect()
}

fn spun(axis: [f64; 3], degrees: f32) -> [f32; 4] {
    let half = f64::from(radians(degrees)) * 0.5;
    let sine = half.sin();
    let cosine = (1.0 - sine * sine).sqrt();
    let behind = (half + FRAC_PI_2).rem_euclid(TAU) > PI;
    let [x, y, z] = axis.map(|side| (side * sine) as f32);
    [x, y, z, if behind { -cosine } else { cosine } as f32]
}

fn rotated([rx, ry, rz]: [f32; 3], [x, y, z, w]: [f32; 4]) -> [f32; 3] {
    let (xx, yy, zz, ww) = (x * x, y * y, z * z, w * w);
    let (xy, xz, yz) = (x * y, x * z, y * z);
    let (xw, yw, zw) = (x * w, y * w, z * w);
    let k = 1.0 / (xx + yy + zz + ww);
    [
        ((xx - yy - zz + ww) * k) * rx + ((2.0 * (xy - zw) * k) * ry + (2.0 * (xz + yw) * k) * rz),
        (2.0 * (xy + zw) * k) * rx + (((yy - xx - zz + ww) * k) * ry + (2.0 * (yz - xw) * k) * rz),
        (2.0 * (xz - yw) * k) * rx + ((2.0 * (yz + xw) * k) * ry + ((zz - xx - yy + ww) * k) * rz),
    ]
}

pub(crate) fn swung(yaw: f32, pitch: f32, degrees: f32) -> [f64; 3] {
    let ahead = gaze(yaw, pitch).map(|side| side as f32);
    let above = gaze(yaw, pitch - QUARTER_TURN);
    rotated(ahead, spun(above, degrees)).map(f64::from)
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
