use std::time::{SystemTime, UNIX_EPOCH};

const DAY: i64 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Date {
    pub(crate) epoch: i64,
    offset_minutes: i32,
}

impl Date {
    pub(crate) fn utc(epoch: i64) -> Date {
        Date {
            epoch,
            offset_minutes: 0,
        }
    }

    pub(crate) fn now() -> Date {
        let epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs() as i64);
        Date::utc(epoch)
    }

    pub(crate) fn parse(text: &str) -> Option<Date> {
        let mut parts = text.split_whitespace();
        let (day, time, zone) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        let [year, month, date] = numbers(day, '-')?;
        let [hour, minute, second] = numbers(time, ':')?;
        let valid = (1..=9999).contains(&year)
            && (1..=12).contains(&month)
            && (1..=days_in_month(year, month)).contains(&date)
            && hour < 24
            && minute < 60
            && second < 60;
        if !valid {
            return None;
        }
        let offset_minutes = parse_zone(zone)?;
        let local = days_from_civil(year, month, date) * DAY + hour * 3600 + minute * 60 + second;
        Some(Date {
            epoch: local - i64::from(offset_minutes) * 60,
            offset_minutes,
        })
    }

    pub(crate) fn next_month(self) -> Date {
        let local = self.epoch + i64::from(self.offset_minutes) * 60;
        let (year, month, date) = civil_from_days(local.div_euclid(DAY));
        let (year, month) = if month == 12 {
            (year + 1, 1)
        } else {
            (year, month + 1)
        };
        let date = date.min(days_in_month(year, month));
        let shifted = days_from_civil(year, month, date) * DAY + local.rem_euclid(DAY);
        Date {
            epoch: shifted - i64::from(self.offset_minutes) * 60,
            offset_minutes: self.offset_minutes,
        }
    }
}

impl Date {
    fn local(&self) -> (String, String) {
        let local = self.epoch + i64::from(self.offset_minutes) * 60;
        let (year, month, date) = civil_from_days(local.div_euclid(DAY));
        let seconds = local.rem_euclid(DAY);
        (
            format!("{year:04}-{month:02}-{date:02}"),
            format!(
                "{:02}:{:02}:{:02}",
                seconds / 3600,
                seconds / 60 % 60,
                seconds % 60
            ),
        )
    }

    fn offset(&self) -> (char, i32, i32) {
        let sign = if self.offset_minutes < 0 { '-' } else { '+' };
        let offset = self.offset_minutes.abs();
        (sign, offset / 60, offset % 60)
    }

    pub(crate) fn sentence(&self) -> String {
        let (day, time) = self.local();
        let zone = match self.offset() {
            (_, 0, 0) => String::new(),
            (sign, hours, minutes) => format!("{sign}{hours:02}:{minutes:02}"),
        };
        format!("{day} at {time} GMT{zone}")
    }
}

impl std::fmt::Display for Date {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (day, time) = self.local();
        let (sign, hours, minutes) = self.offset();
        write!(f, "{day} {time} {sign}{hours:02}{minutes:02}")
    }
}

fn numbers(text: &str, separator: char) -> Option<[i64; 3]> {
    let mut parts = text.split(separator).map(|part| {
        let digits =
            !part.is_empty() && part.len() <= 4 && part.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| part.parse::<i64>().ok()).flatten()
    });
    let numbers = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(numbers)
}

fn parse_zone(zone: &str) -> Option<i32> {
    let (sign, digits) = match zone.split_at_checked(1)? {
        ("+", digits) => (1, digits),
        ("-", digits) => (-1, digits),
        _ => return None,
    };
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: i32 = digits.parse().ok()?;
    let (hours, minutes) = (value / 100, value % 100);
    (hours < 24 && minutes < 60).then_some(sign * (hours * 60 + minutes))
}

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn days_from_civil(year: i64, month: i64, date: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + date - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let date = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, date)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_written_by_vanilla_are_read_and_written_back() {
        for (text, epoch) in [
            ("2026-10-31 09:59:34 +0100", 1_793_437_174),
            ("1970-01-01 00:00:00 +0000", 0),
            ("2024-02-29 23:59:59 -0330", 1_709_263_799),
            ("2030-01-01 00:00:00 +0000", 1_893_456_000),
        ] {
            let date = Date::parse(text).unwrap();
            assert_eq!(date.epoch, epoch, "{text}");
            assert_eq!(date.to_string(), text);
        }
    }

    #[test]
    fn unreadable_dates_are_refused() {
        for text in [
            "",
            "forever",
            "2026-10-31",
            "2026-10-31 09:59:34",
            "2026-02-29 00:00:00 +0000",
            "2026-13-01 00:00:00 +0000",
            "2026-01-01 24:00:00 +0000",
            "2026-01-01 00:00:00 0000",
            "2026-01-01 00:00:00 +1",
            "2026-01-01 00:00:00 é000",
            "2026-01-01 00:00:00 +0000 x",
            "99999999999999999999-01-01 00:00:00 +0000",
        ] {
            assert_eq!(Date::parse(text), None, "{text}");
        }
    }

    #[test]
    fn a_month_later_stays_inside_the_month() {
        for (from, to) in [
            ("2026-12-22 10:56:06 +0100", "2027-01-22 10:56:06 +0100"),
            ("2027-01-31 08:00:00 +0000", "2027-02-28 08:00:00 +0000"),
            ("2028-01-31 08:00:00 +0000", "2028-02-29 08:00:00 +0000"),
        ] {
            assert_eq!(Date::parse(from).unwrap().next_month().to_string(), to);
        }
    }

    #[test]
    fn every_day_of_four_centuries_round_trips() {
        for day in -100_000..150_000 {
            let (year, month, date) = civil_from_days(day);
            assert_eq!(days_from_civil(year, month, date), day);
        }
    }
}
