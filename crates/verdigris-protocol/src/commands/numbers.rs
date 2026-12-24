use std::fmt::Display;
use std::str::FromStr;

use super::error::Fault;
use super::reader::{Reader, Reading, is_digit};
use super::suggest;
use super::tree::Properties;
use super::value::Value;
use crate::text::{Arg, Component};

const DAY_TICKS: f32 = 24000.0;
const SECOND_TICKS: f32 = 20.0;
const UNITS: [&str; 3] = ["d", "s", "t"];
const PLAIN_MIN: f64 = 1e-3;
const PLAIN_MAX: f64 = 1e7;

fn number<T: FromStr>(reader: &mut Reader, kind: &str) -> Reading<T> {
    let start = reader.at();
    let digits = reader.take_while(is_digit);
    if digits.is_empty() {
        return Err(reader.fault(&format!("parsing.{kind}.expected"), &[]));
    }
    digits.parse().map_err(|_| {
        reader.seek(start);
        reader.fault(&format!("parsing.{kind}.invalid"), &[digits])
    })
}

pub fn integer(reader: &mut Reader) -> Reading<i32> {
    number(reader, "int")
}

pub fn float(reader: &mut Reader) -> Reading<f32> {
    number(reader, "float")
}

pub fn double(reader: &mut Reader) -> Reading<f64> {
    number(reader, "double")
}

pub fn boolean(reader: &mut Reader) -> Reading<bool> {
    let start = reader.at();
    let word = reader.text()?;
    match word.as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        "" => Err(reader.fault("parsing.bool.expected", &[])),
        other => {
            reader.seek(start);
            Err(reader.fault("parsing.bool.invalid", &[other]))
        }
    }
}

fn bounded<T: FromStr + PartialOrd + Copy>(
    reader: &mut Reader,
    kind: &str,
    parsing: &str,
    (min, max): (Option<T>, Option<T>),
    arg: impl Fn(T) -> Arg,
) -> Reading<T> {
    let start = reader.at();
    let value: T = number(reader, parsing)?;
    let outside = [
        (min.filter(|&min| value < min), "low"),
        (max.filter(|&max| value > max), "big"),
    ];
    for (bound, side) in outside {
        if let Some(bound) = bound {
            reader.seek(start);
            let message = Component::translate(format!("argument.{kind}.{side}"))
                .with(arg(bound))
                .with(arg(value));
            return Err(Fault::saying(message).at(start));
        }
    }
    Ok(value)
}

pub fn read(reader: &mut Reader, properties: &Properties) -> Reading<Value> {
    match *properties {
        Properties::Integer(min, max) => {
            bounded(reader, "integer", "int", (min, max), Arg::Int).map(Value::Integer)
        }
        Properties::Long(min, max) => {
            bounded(reader, "long", "long", (min, max), Arg::Long).map(Value::Long)
        }
        Properties::Float(min, max) => {
            bounded(reader, "float", "float", (min, max), Arg::Float).map(Value::Float)
        }
        Properties::Double(min, max) => {
            bounded(reader, "double", "double", (min, max), Arg::Double).map(Value::Double)
        }
        _ => Err(reader.fault("command.unknown.argument", &[])),
    }
}

pub fn ticks(reader: &mut Reader, min: i32) -> Reading<i32> {
    let amount = float(reader)?;
    let after = reader.at();
    let rest = reader.rest();
    reader.hint(after, || suggest::starting(rest, UNITS));
    let unit = match reader.word() {
        "d" => DAY_TICKS,
        "s" => SECOND_TICKS,
        "t" | "" => 1.0,
        _ => return Err(reader.fault("argument.time.invalid_unit", &[])),
    };
    let ticks = (f64::from(amount * unit) + 0.5).floor() as i32;
    if ticks < min {
        let message = Component::translate("argument.time.tick_count_too_low")
            .with(Arg::Int(min))
            .with(Arg::Int(ticks));
        return Err(Fault::saying(message).at(reader.at()));
    }
    Ok(ticks)
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Bounds<T> {
    pub min: Option<T>,
    pub max: Option<T>,
}

impl<T: PartialOrd + Copy> Bounds<T> {
    pub fn contains(&self, value: T) -> bool {
        self.min.is_none_or(|min| value >= min) && self.max.is_none_or(|max| value <= max)
    }
}

pub fn bounds<T: FromStr + PartialOrd + Copy>(
    reader: &mut Reader,
    kind: &str,
    ordered: bool,
) -> Reading<Bounds<T>> {
    let start = reader.at();
    let read = read_bounds(reader, kind).and_then(|bounds| {
        let swapped = ordered && matches!((bounds.min, bounds.max), (Some(a), Some(b)) if a > b);
        match bounds {
            Bounds {
                min: None,
                max: None,
            } => Err(Fault::new("argument.range.empty")),
            _ if swapped => Err(Fault::new("argument.range.swapped")),
            bounds => Ok(bounds),
        }
    });
    read.map_err(|mut fault| {
        reader.seek(start);
        fault.at = Some(start);
        fault
    })
}

fn read_bounds<T: FromStr + Copy>(reader: &mut Reader, kind: &str) -> Reading<Bounds<T>> {
    let min = bound(reader, kind)?;
    let max = if reader.rest().starts_with("..") {
        reader.seek(reader.at() + 2);
        bound(reader, kind)?
    } else {
        min
    };
    Ok(Bounds { min, max })
}

fn bound<T: FromStr>(reader: &mut Reader, kind: &str) -> Reading<Option<T>> {
    let start = reader.at();
    while let Some(c) = reader.peek() {
        let inside =
            c.is_ascii_digit() || c == '-' || (c == '.' && !reader.rest().starts_with(".."));
        if !inside {
            break;
        }
        reader.take();
    }
    let digits = reader.since(start);
    if digits.is_empty() {
        return Ok(None);
    }
    digits
        .parse()
        .map(Some)
        .map_err(|_| reader.fault(&format!("parsing.{kind}.invalid"), &[digits]))
}

fn shown(plain: impl Display, scientific: String, size: f64) -> String {
    if size == 0.0 || (PLAIN_MIN..PLAIN_MAX).contains(&size) {
        let plain = plain.to_string();
        return if plain.contains('.') {
            plain
        } else {
            plain + ".0"
        };
    }
    match scientific.split_once('e') {
        Some((digits, power)) if !digits.contains('.') => format!("{digits}.0E{power}"),
        Some((digits, power)) => format!("{digits}E{power}"),
        None => match scientific.as_str() {
            "inf" => "Infinity".to_owned(),
            "-inf" => "-Infinity".to_owned(),
            _ => scientific,
        },
    }
}

pub fn float_text(value: f32) -> String {
    shown(value, format!("{value:e}"), f64::from(value).abs())
}

pub fn double_text(value: f64) -> String {
    shown(value, format!("{value:e}"), value.abs())
}
