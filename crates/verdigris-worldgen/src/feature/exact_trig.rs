use std::ops::{Add, Mul};

const HALF_PI: [f64; 4] = [
    f64::from_bits(0x3ff921fb54400000),
    f64::from_bits(0x3dd0b4611a600000),
    f64::from_bits(0x3ba3198a2e000000),
    f64::from_bits(0x397b839a252049c1),
];
const SPLITTER: f64 = 134_217_729.0;
const TERMS: u32 = 16;

#[derive(Clone, Copy)]
struct Pair(f64, f64);

fn sum(a: f64, b: f64) -> Pair {
    let total = a + b;
    let from_b = total - a;
    Pair(total, (a - (total - from_b)) + (b - from_b))
}

fn split(a: f64) -> (f64, f64) {
    let scaled = SPLITTER * a;
    let high = scaled - (scaled - a);
    (high, a - high)
}

fn product(a: f64, b: f64) -> Pair {
    let total = a * b;
    let ((ah, al), (bh, bl)) = (split(a), split(b));
    Pair(total, ((ah * bh - total) + ah * bl + al * bh) + al * bl)
}

impl Pair {
    fn over(self, divisor: f64) -> Self {
        let first = self.0 / divisor;
        let back = product(first, -divisor);
        let rest = self + back;
        sum(first, rest.0 / divisor)
    }

    fn negated(self) -> Self {
        Self(-self.0, -self.1)
    }
}

impl Add for Pair {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        let high = sum(self.0, other.0);
        let low = sum(self.1, other.1);
        let carried = sum(high.0, high.1 + low.0);
        sum(carried.0, carried.1 + low.1)
    }
}

impl Mul for Pair {
    type Output = Self;

    fn mul(self, other: Self) -> Self {
        let high = product(self.0, other.0);
        sum(high.0, high.1 + (self.0 * other.1 + self.1 * other.0))
    }
}

fn series(first: Pair, square: Pair, start: u32) -> f64 {
    let mut terms = [first; TERMS as usize];
    for i in 1..TERMS {
        let n = start + 2 * i;
        let divisor = f64::from(n * (n - 1));
        terms[i as usize] = (terms[i as usize - 1] * square).over(divisor).negated();
    }
    let total = terms
        .into_iter()
        .rev()
        .fold(Pair(0.0, 0.0), |total, term| total + term);
    total.0
}

pub fn sin_cos(angle: f64) -> (f64, f64) {
    let turns = (angle / HALF_PI[0]).round();
    let rest = HALF_PI[1..]
        .iter()
        .fold(Pair(angle - turns * HALF_PI[0], 0.0), |rest, part| {
            rest + product(-turns, *part)
        });
    let square = rest * rest;
    let sine = series(rest, square, 1);
    let cosine = series(Pair(1.0, 0.0), square, 0);
    match (turns as i64).rem_euclid(4) {
        0 => (sine, cosine),
        1 => (cosine, -sine),
        2 => (-sine, -cosine),
        _ => (-cosine, sine),
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, PI};

    use super::sin_cos;
    use crate::carver::sincos::tests::sha256;

    #[test]
    fn known_angles_are_rounded_to_nearest() {
        for (angle, sine, cosine) in [
            (0x0000000000000000, 0x0000000000000000, 0x3ff0000000000000),
            (0x3e112e0be826d695, 0x3e112e0be826d695, 0x3ff0000000000000),
            (0x3fe0000000000000, 0x3fdeaee8744b05f0, 0x3fec1528065b7d50),
            (0x3fe921fb54442d18, 0x3fe6a09e667f3bcc, 0x3fe6a09e667f3bcd),
            (0x3ff0000000000000, 0x3feaed548f090cee, 0x3fe14a280fb5068c),
            (0x3ff921fb54442d18, 0x3ff0000000000000, 0x3c91a62633145c07),
            (0x4008000000000000, 0x3fc210386db6d55b, 0xbfefae04be85e5d2),
            (0x400921fb54442d18, 0x3ca1a62633145c07, 0xbff0000000000000),
            (0x4012d97c7f3321d2, 0xbff0000000000000, 0xbcaa79394c9e8a0a),
            (0x401921fb54442d18, 0xbcb1a62633145c07, 0x3ff0000000000000),
            (0x401f666666666666, 0x3fefffef60637603, 0x3f704f08e852fb24),
            (0x401f6a7a2955385e, 0x3ff0000000000000, 0x3cb60fafbfd97309),
        ] {
            let (s, c) = sin_cos(f64::from_bits(angle));
            assert_eq!((s.to_bits(), c.to_bits()), (sine, cosine), "{angle:#x}");
        }
    }

    #[test]
    fn twenty_thousand_angles_match_the_decimal_reference() {
        let mut bytes = Vec::new();
        let mut state = 0u64;
        for i in 0..20_000 {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let turn = (state >> 11) as f64 / (1u64 << 53) as f64;
            let base = turn * 2.0 * PI;
            let angle = if i % 2 == 1 { base + FRAC_PI_2 } else { base };
            let (s, c) = sin_cos(angle);
            bytes.extend(s.to_bits().to_be_bytes());
            bytes.extend(c.to_bits().to_be_bytes());
        }
        let hex: String = sha256(&bytes).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "0c07c28b0edf61b179dcfb6aaa9c609c3531236f08629e635ee8b6108b7ee2b8"
        );
    }
}
