use super::error::Fault;
use super::snbt::Grammar;
use crate::nbtfile::Tag;

const FAILURE: &str = "snbt.parser.number_parse_failure";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Suffix {
    Byte,
    Short,
    Int,
    Long,
}

#[derive(Debug, Clone)]
pub(super) struct Integral {
    negative: bool,
    radix: u32,
    digits: String,
    signed: Option<bool>,
    pub(super) suffix: Option<Suffix>,
}

impl Integral {
    fn is_signed(&self) -> bool {
        self.signed.unwrap_or(self.radix == 10)
    }

    pub(super) fn value(&self, suffix: Suffix) -> Result<i64, Fault> {
        if self.is_signed() {
            self.signed_value(suffix)
        } else if self.negative {
            Err(Fault::new("snbt.parser.expected_non_negative_number"))
        } else {
            self.unsigned_value(suffix)
        }
    }

    fn unreadable(&self, text: &str) -> Fault {
        let radix = match self.radix {
            10 => String::new(),
            radix => format!(" under radix {radix}"),
        };
        Fault::with(FAILURE, &[&format!("For input string: \"{text}\"{radix}")])
    }

    fn signed_value(&self, suffix: Suffix) -> Result<i64, Fault> {
        let sign = if self.negative { "-" } else { "" };
        let text = format!("{sign}{}", self.digits);
        let value = i64::from_str_radix(&text, self.radix).map_err(|_| self.unreadable(&text))?;
        let range = match suffix {
            Suffix::Byte => i64::from(i8::MIN)..=i64::from(i8::MAX),
            Suffix::Short => i64::from(i16::MIN)..=i64::from(i16::MAX),
            Suffix::Int => i64::from(i32::MIN)..=i64::from(i32::MAX),
            Suffix::Long => return Ok(value),
        };
        if range.contains(&value) {
            return Ok(value);
        }
        if suffix == Suffix::Int || i32::try_from(value).is_err() {
            return Err(self.unreadable(&text));
        }
        let shown = format!("Value out of range. Value:\"{text}\" Radix:{}", self.radix);
        Err(Fault::with(FAILURE, &[&shown]))
    }

    fn unsigned_value(&self, suffix: Suffix) -> Result<i64, Fault> {
        let value = u64::from_str_radix(&self.digits, self.radix);
        let exceeds = |kind: &str| {
            let shown = format!(
                "String value {} exceeds range of unsigned {kind}.",
                self.digits
            );
            Fault::with(FAILURE, &[&shown])
        };
        let narrow = |max: u32| {
            let value = value
                .as_ref()
                .ok()
                .and_then(|&value| i32::try_from(value).ok())
                .ok_or_else(|| self.unreadable(&self.digits))?;
            if value as u32 > max {
                let shown = format!("out of range: {value}");
                return Err(Fault::with(FAILURE, &[&shown]));
            }
            Ok(value)
        };
        match suffix {
            Suffix::Byte => narrow(u32::from(u8::MAX)).map(|value| i64::from(value as i8)),
            Suffix::Short => narrow(u32::from(u16::MAX)).map(|value| i64::from(value as i16)),
            Suffix::Int => value
                .ok()
                .and_then(|value| u32::try_from(value).ok())
                .map(|value| i64::from(value as i32))
                .ok_or_else(|| exceeds("int")),
            Suffix::Long => value.map(|value| value as i64).map_err(|_| exceeds("long")),
        }
    }
}

impl Grammar<'_, '_> {
    pub(super) fn number(&mut self) -> Option<Tag> {
        let start = self.reader.at();
        match self.decimal() {
            Some(Some(value)) => return Some(value),
            Some(None) => return None,
            None => self.reader.seek(start),
        }
        let number = self.integral()?;
        let suffix = number.suffix.unwrap_or(Suffix::Int);
        match number.value(suffix) {
            Ok(value) => Some(match suffix {
                Suffix::Byte => Tag::Byte(value as i8),
                Suffix::Short => Tag::Short(value as i16),
                Suffix::Int => Tag::Int(value as i32),
                Suffix::Long => Tag::Long(value),
            }),
            Err(fault) => {
                self.note(self.reader.at(), || fault);
                None
            }
        }
    }

    fn sign(&mut self) -> bool {
        !self.literal('+') && self.literal('-')
    }

    fn digits(&mut self, radix: u32, missing: &str) -> Option<String> {
        self.reader.skip_blanks();
        let start = self.reader.at();
        let run = self.reader.take_while(|c| c.is_digit(radix) || c == '_');
        if run.is_empty() {
            self.note(start, || Fault::new(missing));
            return None;
        }
        if run.starts_with('_') || run.ends_with('_') {
            self.reader.seek(start);
            self.note(start, || Fault::new("snbt.parser.undescore_not_allowed"));
            return None;
        }
        Some(run.replace('_', ""))
    }

    fn decimals(&mut self) -> Option<String> {
        self.digits(10, "snbt.parser.expected_decimal_numeral")
    }

    fn exponent(&mut self) -> Option<String> {
        let start = self.reader.at();
        if self.either_case('e') {
            let sign = if self.sign() { "-" } else { "" };
            if let Some(digits) = self.decimals() {
                return Some(format!("e{sign}{digits}"));
            }
        }
        self.reader.seek(start);
        None
    }

    fn float_suffix(&mut self) -> Option<bool> {
        if self.either_case('f') {
            return Some(true);
        }
        self.either_case('d').then_some(false)
    }

    fn decimal(&mut self) -> Option<Option<Tag>> {
        let negative = self.sign();
        let start = self.reader.at();
        let (digits, single) = self
            .pointed()
            .or_else(|| {
                self.reader.seek(start);
                self.leading_point()
            })
            .or_else(|| {
                self.reader.seek(start);
                self.scientific()
            })
            .or_else(|| {
                self.reader.seek(start);
                let digits = self.decimals()?;
                Some((digits, self.float_suffix()?))
            })?;
        let text = if negative {
            format!("-{digits}")
        } else {
            digits
        };
        let value = if single {
            text.parse()
                .ok()
                .filter(|value: &f32| value.is_finite())
                .map(Tag::Float)
        } else {
            text.parse()
                .ok()
                .filter(|value: &f64| value.is_finite())
                .map(Tag::Double)
        };
        if value.is_none() {
            self.note_here("snbt.parser.infinity_not_allowed", &[]);
        }
        Some(value)
    }

    fn tail(&mut self, digits: String) -> (String, bool) {
        let exponent = self.exponent().unwrap_or_default();
        let single = self.float_suffix().unwrap_or(false);
        (digits + &exponent, single)
    }

    fn pointed(&mut self) -> Option<(String, bool)> {
        let whole = self.decimals()?;
        if !self.literal('.') {
            return None;
        }
        let part = self.decimals().unwrap_or_default();
        Some(self.tail(format!("{whole}.{part}")))
    }

    fn leading_point(&mut self) -> Option<(String, bool)> {
        if !self.literal('.') {
            return None;
        }
        let part = self.decimals()?;
        Some(self.tail(format!("0.{part}")))
    }

    fn scientific(&mut self) -> Option<(String, bool)> {
        let whole = self.decimals()?;
        let exponent = self.exponent()?;
        let single = self.float_suffix().unwrap_or(false);
        Some((whole + &exponent, single))
    }

    pub(super) fn integral(&mut self) -> Option<Integral> {
        let negative = self.sign();
        let (radix, digits) = self.magnitude()?;
        let after = self.reader.at();
        let (signed, suffix) = self.integral_suffix();
        if suffix.is_none() {
            self.reader.seek(after);
        }
        Some(Integral {
            negative,
            radix,
            digits,
            signed,
            suffix,
        })
    }

    fn magnitude(&mut self) -> Option<(u32, String)> {
        let start = self.reader.at();
        if !self.literal('0') {
            return self.decimals().map(|digits| (10, digits));
        }
        let after = self.reader.at();
        if self.either_case('x') {
            return self
                .digits(16, "snbt.parser.expected_hex_numeral")
                .map(|digits| (16, digits));
        }
        if self.either_case('b') {
            if let Some(digits) = self.digits(2, "snbt.parser.expected_binary_numeral") {
                return Some((2, digits));
            }
            self.reader.seek(after);
        }
        if self.decimals().is_some() {
            self.note_here("snbt.parser.leading_zero_not_allowed", &[]);
            self.reader.seek(start);
            return None;
        }
        self.reader.seek(after);
        Some((10, "0".to_owned()))
    }

    fn integral_suffix(&mut self) -> (Option<bool>, Option<Suffix>) {
        let start = self.reader.at();
        for (letter, signed) in [('u', false), ('s', true)] {
            if self.either_case(letter) {
                if let Some(suffix) = self.width() {
                    return (Some(signed), Some(suffix));
                }
                self.reader.seek(start);
            }
        }
        (None, self.width())
    }

    fn width(&mut self) -> Option<Suffix> {
        [
            ('b', Suffix::Byte),
            ('s', Suffix::Short),
            ('i', Suffix::Int),
            ('l', Suffix::Long),
        ]
        .into_iter()
        .find(|&(letter, _)| self.either_case(letter))
        .map(|(_, suffix)| suffix)
    }
}
