use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl Direction {
    pub fn opposite(self) -> Direction {
        match self {
            Direction::Down => Direction::Up,
            Direction::Up => Direction::Down,
            Direction::North => Direction::South,
            Direction::South => Direction::North,
            Direction::West => Direction::East,
            Direction::East => Direction::West,
        }
    }

    pub fn from_face(face: i32) -> Option<Direction> {
        match face {
            0 => Some(Direction::Down),
            1 => Some(Direction::Up),
            2 => Some(Direction::North),
            3 => Some(Direction::South),
            4 => Some(Direction::West),
            5 => Some(Direction::East),
            _ => None,
        }
    }

    pub fn is_horizontal(self) -> bool {
        !matches!(self, Direction::Down | Direction::Up)
    }

    pub fn axis(self) -> &'static str {
        match self {
            Direction::Down | Direction::Up => "y",
            Direction::North | Direction::South => "z",
            Direction::West | Direction::East => "x",
        }
    }

    pub fn horizontal_cw(self) -> Direction {
        match self {
            Direction::North => Direction::East,
            Direction::East => Direction::South,
            Direction::South => Direction::West,
            Direction::West => Direction::North,
            other => other,
        }
    }

    pub fn facing_str(self) -> &'static str {
        match self {
            Direction::Down => "down",
            Direction::Up => "up",
            Direction::North => "north",
            Direction::South => "south",
            Direction::West => "west",
            Direction::East => "east",
        }
    }

    pub fn delta(self) -> (i32, i32, i32) {
        match self {
            Direction::Down => (0, -1, 0),
            Direction::Up => (0, 1, 0),
            Direction::North => (0, 0, -1),
            Direction::South => (0, 0, 1),
            Direction::West => (-1, 0, 0),
            Direction::East => (1, 0, 0),
        }
    }
}

pub fn wrap_degrees(degrees: f64) -> f64 {
    let mut value = degrees % 360.0;
    if value >= 180.0 {
        value -= 360.0;
    }
    if value < -180.0 {
        value += 360.0;
    }
    value
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Angle;

impl Angle {
    pub fn from_degrees(degrees: f64) -> u8 {
        ((wrap_degrees(degrees) * 256.0 / 360.0).floor() as i32) as u8
    }
}

const SIN_SCALE: f32 = 10430.378;
const WIDE_SIN_SCALE: f64 = 10430.378350470453;
const DEGREES_PER_RADIAN: f64 = 57.2957763671875;
const INVERSE_ROOT_SEED: u64 = 6910469410427058090;
const ATAN_BIAS_BITS: u64 = 4805340802404319232;

fn sin_table() -> &'static [f32; 65536] {
    static SIN: OnceLock<Box<[f32; 65536]>> = OnceLock::new();
    SIN.get_or_init(|| {
        let mut values = vec![0.0f32; 65536];
        for (index, value) in values.iter_mut().enumerate() {
            *value = ((index as f64) * 2.0 * std::f64::consts::PI / 65536.0).sin() as f32;
        }
        match values.into_boxed_slice().try_into() {
            Ok(array) => array,
            Err(_) => unreachable!(),
        }
    })
}

pub fn sin(x: f32) -> f32 {
    sin_table()[((x * SIN_SCALE) as i32 & 65535) as usize]
}

pub fn cos(x: f32) -> f32 {
    sin_table()[((x * SIN_SCALE + 16384.0) as i32 & 65535) as usize]
}

pub fn sin_wide(x: f64) -> f32 {
    sin_table()[((x * WIDE_SIN_SCALE) as i64 & 65535) as usize]
}

pub fn cos_wide(x: f64) -> f32 {
    sin_table()[((x * WIDE_SIN_SCALE + 16384.0) as i64 & 65535) as usize]
}

fn fast_inverse_root(value: f64) -> f64 {
    let half = 0.5 * value;
    let guess = f64::from_bits(INVERSE_ROOT_SEED.wrapping_sub(value.to_bits() >> 1));
    guess * (1.5 - half * guess * guess)
}

fn atan_table() -> &'static [(f64, f64); 257] {
    static ATAN: OnceLock<Box<[(f64, f64); 257]>> = OnceLock::new();
    ATAN.get_or_init(|| {
        Box::new(std::array::from_fn(|index| {
            let angle = (index as f64 / 256.0).asin();
            (angle, angle.cos())
        }))
    })
}

pub fn atan2(y: f64, x: f64) -> f64 {
    let squared = x * x + y * y;
    if squared.is_nan() {
        return f64::NAN;
    }
    let (low, left) = (y < 0.0, x < 0.0);
    let (mut y, mut x) = (y.abs(), x.abs());
    let steep = y > x;
    if steep {
        std::mem::swap(&mut x, &mut y);
    }
    let scale = fast_inverse_root(squared);
    x *= scale;
    y *= scale;
    let bias = f64::from_bits(ATAN_BIAS_BITS);
    let rounded = bias + y;
    let index = (rounded.to_bits() as u32 as usize).min(256);
    let (angle, cosine) = atan_table()[index];
    let rest = y * cosine - x * (rounded - bias);
    let mut angle = angle + (6.0 + rest * rest) * rest * 0.16666666666666666;
    if steep {
        angle = std::f64::consts::FRAC_PI_2 - angle;
    }
    if left {
        angle = std::f64::consts::PI - angle;
    }
    if low { -angle } else { angle }
}

pub fn atan2_degrees(y: f64, x: f64) -> f64 {
    atan2(y, x) * DEGREES_PER_RADIAN
}

pub fn horizontal_direction(yaw: f32) -> Direction {
    const TABLE: [Direction; 4] = [
        Direction::South,
        Direction::West,
        Direction::North,
        Direction::East,
    ];
    TABLE[(((yaw as f64) / 90.0 + 0.5).floor() as i32 & 3) as usize]
}

pub fn nearest_looking_directions(yaw: f32, pitch: f32) -> [Direction; 6] {
    let radians = (std::f64::consts::PI / 180.0) as f32;
    let f = pitch * radians;
    let g = -yaw * radians;
    let h = sin(f);
    let i = cos(f);
    let j = sin(g);
    let k = cos(g);

    let x_pos = j > 0.0;
    let y_neg = h < 0.0;
    let z_pos = k > 0.0;
    let l = if x_pos { j } else { -j };
    let m = if y_neg { -h } else { h };
    let n = if z_pos { k } else { -k };
    let o = l * i;
    let p = n * i;

    let dx = if x_pos {
        Direction::East
    } else {
        Direction::West
    };
    let dy = if y_neg {
        Direction::Up
    } else {
        Direction::Down
    };
    let dz = if z_pos {
        Direction::South
    } else {
        Direction::North
    };

    let (a, b, c) = if l > n {
        if m > o {
            (dy, dx, dz)
        } else if p > m {
            (dx, dz, dy)
        } else {
            (dx, dy, dz)
        }
    } else if m > p {
        (dy, dz, dx)
    } else if o > m {
        (dz, dx, dy)
    } else {
        (dz, dy, dx)
    };

    [a, b, c, c.opposite(), b.opposite(), a.opposite()]
}

pub fn nearest_looking_direction(yaw: f32, pitch: f32) -> Direction {
    nearest_looking_directions(yaw, pitch)[0]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arc_tangente_tabule() {
        let yaw = |x: f64, z: f64| wrap_degrees(atan2_degrees(z, x) - 90.0) as f32;
        assert_eq!(yaw(0.0, 1.0), -4.941_56e-6);
        assert_eq!(yaw(-1.0, 0.0), 89.999_99);
        for step in 0..3600 {
            let angle = f64::from(step) * 0.1f64.to_radians() - std::f64::consts::PI;
            let (y, x) = (angle.sin() * 3.7, angle.cos() * 3.7);
            assert!((atan2(y, x) - y.atan2(x)).abs() < 1.0e-6, "{angle}");
        }
        assert!(atan2(f64::NAN, 1.0).is_nan());
        assert!(atan2(0.0, 0.0).is_finite());
    }

    #[test]
    fn angle_from_cardinal_degrees() {
        assert_eq!(Angle::from_degrees(0.0), 0);
        assert_eq!(Angle::from_degrees(90.0), 64);
        assert_eq!(Angle::from_degrees(-90.0), 192);
        assert_eq!(Angle::from_degrees(180.0), 128);
    }

    #[test]
    fn angle_wraps_before_encoding() {
        assert_eq!(Angle::from_degrees(360.0), Angle::from_degrees(0.0));
        assert_eq!(Angle::from_degrees(450.0), Angle::from_degrees(90.0));
        assert_eq!(Angle::from_degrees(-270.0), Angle::from_degrees(90.0));
    }

    #[test]
    fn wrap_degrees_normalises_to_half_open_range() {
        assert_eq!(wrap_degrees(0.0), 0.0);
        assert_eq!(wrap_degrees(180.0), -180.0);
        assert_eq!(wrap_degrees(-180.0), -180.0);
        assert_eq!(wrap_degrees(540.0), -180.0);
    }

    #[test]
    fn sin_table_anchors() {
        let table = sin_table();
        assert_eq!(table[0], 0.0);
        assert_eq!(table[16384], 1.0);
    }

    #[test]
    fn horizontal_direction_cardinals() {
        assert_eq!(horizontal_direction(0.0), Direction::South);
        assert_eq!(horizontal_direction(90.0), Direction::West);
        assert_eq!(horizontal_direction(180.0), Direction::North);
        assert_eq!(horizontal_direction(-90.0), Direction::East);
    }

    #[test]
    fn horizontal_direction_rounding_and_wrap() {
        assert_eq!(horizontal_direction(45.0), Direction::West);
        assert_eq!(horizontal_direction(44.9), Direction::South);
        assert_eq!(horizontal_direction(360.0), Direction::South);
        assert_eq!(horizontal_direction(-720.0), Direction::South);
    }

    #[test]
    fn looking_straight_down_is_down_first() {
        assert_eq!(nearest_looking_direction(0.0, 90.0), Direction::Down);
    }

    #[test]
    fn looking_straight_up_is_up_first() {
        assert_eq!(nearest_looking_direction(0.0, -90.0), Direction::Up);
    }

    #[test]
    fn looking_level_south_is_south_first() {
        assert_eq!(nearest_looking_direction(0.0, 0.0), Direction::South);
    }

    #[test]
    fn looking_level_east_is_east_first() {
        assert_eq!(nearest_looking_direction(-90.0, 0.0), Direction::East);
    }

    #[test]
    fn level_south_full_order() {
        assert_eq!(
            nearest_looking_directions(0.0, 0.0),
            [
                Direction::South,
                Direction::Down,
                Direction::West,
                Direction::East,
                Direction::Up,
                Direction::North,
            ]
        );
    }

    #[test]
    fn steep_upward_glance_is_up_first() {
        assert_eq!(nearest_looking_direction(20.0, -80.0), Direction::Up);
    }
}
