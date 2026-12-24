use super::error::Fault;
use super::numbers::{double, integer};
use super::reader::{Reader, Reading};

const LOCAL: char = '^';
const RELATIVE: char = '~';
const BLOCK_CENTER: f64 = 0.5;
const MIXED: &str = "argument.pos.mixed";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Coordinate {
    pub value: f64,
    pub relative: bool,
    whole: bool,
}

impl Coordinate {
    pub fn from(self, origin: f64) -> f64 {
        if self.relative {
            origin + self.value
        } else {
            self.value
        }
    }

    fn centered_from(self, origin: f64) -> f64 {
        let center = if self.whole && !self.relative {
            BLOCK_CENTER
        } else {
            0.0
        };
        self.from(origin) + center
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Coordinates {
    World([Coordinate; 3]),
    Local([f64; 3]),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bearings {
    pub origin: [f64; 3],
    pub eyes: f64,
    pub yaw: f32,
    pub pitch: f32,
}

impl Coordinates {
    pub fn centered(&self, from: &Bearings) -> [f64; 3] {
        let [x, y, z] = from.origin;
        match self {
            Coordinates::World(axes) => [
                axes[0].centered_from(x),
                axes[1].from(y),
                axes[2].centered_from(z),
            ],
            Coordinates::Local(steps) => local(*steps, from),
        }
    }

    pub fn exact(&self, from: &Bearings) -> [f64; 3] {
        let [x, y, z] = from.origin;
        match self {
            Coordinates::World(axes) => [axes[0].from(x), axes[1].from(y), axes[2].from(z)],
            Coordinates::Local(steps) => local(*steps, from),
        }
    }

    pub fn block(&self, from: &Bearings) -> [i32; 3] {
        self.exact(from).map(|axis| axis.floor() as i32)
    }

    pub fn has_relative(&self) -> [bool; 3] {
        match self {
            Coordinates::World(axes) => axes.map(|axis| axis.relative),
            Coordinates::Local(_) => [true; 3],
        }
    }
}

fn local([left, up, forwards]: [f64; 3], from: &Bearings) -> [f64; 3] {
    let quarter = std::f32::consts::FRAC_PI_2;
    let yaw = from.yaw.to_radians() + quarter;
    let pitch = -from.pitch.to_radians();
    let (cos_yaw, sin_yaw) = (
        f64::from(crate::mth::cos(yaw)),
        f64::from(crate::mth::sin(yaw)),
    );
    let flat = |angle: f32| {
        (
            f64::from(crate::mth::cos(angle)),
            f64::from(crate::mth::sin(angle)),
        )
    };
    let (cos_pitch, sin_pitch) = flat(pitch);
    let (cos_above, sin_above) = flat(pitch + quarter);
    let ahead = [cos_yaw * cos_pitch, sin_pitch, sin_yaw * cos_pitch];
    let above = [cos_yaw * cos_above, sin_above, sin_yaw * cos_above];
    let side = [
        -(ahead[1] * above[2] - ahead[2] * above[1]),
        -(ahead[2] * above[0] - ahead[0] * above[2]),
        -(ahead[0] * above[1] - ahead[1] * above[0]),
    ];
    let [x, y, z] = from.origin;
    let origin = [x, y + from.eyes, z];
    [0, 1, 2]
        .map(|axis| origin[axis] + ahead[axis] * forwards + above[axis] * up + side[axis] * left)
}

fn world_axis(reader: &mut Reader, whole_only: bool) -> Reading<Coordinate> {
    if reader.follows(LOCAL) {
        return Err(reader.fault(MIXED, &[]));
    }
    if reader.at_end() {
        let kind = if whole_only { "int" } else { "double" };
        return Err(reader.fault(&format!("argument.pos.missing.{kind}"), &[]));
    }
    let relative = reader.accept(RELATIVE);
    let start = reader.at();
    let value = if reader.peek().is_none_or(|next| next == ' ') {
        0.0
    } else if whole_only && !relative {
        f64::from(integer(reader)?)
    } else {
        double(reader)?
    };
    Ok(Coordinate {
        value,
        relative,
        whole: !reader.since(start).contains('.'),
    })
}

fn next_axis(reader: &mut Reader, start: usize, incomplete: &str) -> Reading<()> {
    if reader.accept(' ') {
        return Ok(());
    }
    reader.seek(start);
    Err(Fault::new(incomplete).at(start))
}

fn three(reader: &mut Reader, whole_only: bool) -> Reading<Coordinates> {
    const INCOMPLETE: &str = "argument.pos3d.incomplete";
    let start = reader.at();
    if reader.follows(LOCAL) {
        let mut steps = [0.0; 3];
        for (index, step) in steps.iter_mut().enumerate() {
            if index > 0 {
                next_axis(reader, start, INCOMPLETE)?;
            }
            *step = local_axis(reader, start)?;
        }
        return Ok(Coordinates::Local(steps));
    }
    let x = world_axis(reader, whole_only)?;
    next_axis(reader, start, INCOMPLETE)?;
    let y = world_axis(reader, whole_only)?;
    next_axis(reader, start, INCOMPLETE)?;
    let z = world_axis(reader, whole_only)?;
    Ok(Coordinates::World([x, y, z]))
}

fn local_axis(reader: &mut Reader, start: usize) -> Reading<f64> {
    if reader.at_end() {
        return Err(reader.fault("argument.pos.missing.double", &[]));
    }
    if !reader.accept(LOCAL) {
        reader.seek(start);
        return Err(reader.fault(MIXED, &[]));
    }
    if reader.peek().is_none_or(|next| next == ' ') {
        return Ok(0.0);
    }
    double(reader)
}

pub fn position(reader: &mut Reader) -> Reading<Coordinates> {
    three(reader, false)
}

pub fn block_position(reader: &mut Reader) -> Reading<Coordinates> {
    three(reader, true)
}

fn two(reader: &mut Reader, whole_only: bool, incomplete: &str) -> Reading<[Coordinate; 2]> {
    let start = reader.at();
    let first = world_axis(reader, whole_only)?;
    next_axis(reader, start, incomplete)?;
    Ok([first, world_axis(reader, whole_only)?])
}

fn flat([x, z]: [Coordinate; 2]) -> Coordinates {
    let level = Coordinate {
        value: 0.0,
        relative: true,
        whole: true,
    };
    Coordinates::World([x, level, z])
}

pub fn column(reader: &mut Reader) -> Reading<Coordinates> {
    two(reader, true, "argument.pos2d.incomplete").map(flat)
}

pub fn flat_position(reader: &mut Reader) -> Reading<Coordinates> {
    two(reader, false, "argument.pos2d.incomplete").map(flat)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Turn {
    pub yaw: Coordinate,
    pub pitch: Coordinate,
}

impl Turn {
    pub fn from(&self, from: &Bearings) -> (f32, f32) {
        let yaw = self.yaw.from(f64::from(from.yaw)) as f32;
        let pitch = self.pitch.from(f64::from(from.pitch)) as f32;
        (yaw, pitch)
    }
}

pub fn rotation(reader: &mut Reader) -> Reading<Turn> {
    let [yaw, pitch] = two(reader, false, "argument.rotation.incomplete")?;
    Ok(Turn { yaw, pitch })
}

pub fn angle(reader: &mut Reader) -> Reading<Coordinate> {
    if reader.at_end() {
        return Err(reader.fault("argument.angle.incomplete", &[]));
    }
    let relative = reader.accept(RELATIVE);
    let value = if reader.peek().is_none_or(|next| next == ' ') {
        0.0
    } else {
        double(reader)?
    };
    Ok(Coordinate {
        value,
        relative,
        whole: false,
    })
}
