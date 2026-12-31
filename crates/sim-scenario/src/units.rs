use serde::de::{Deserialize, Deserializer, Error};
use std::fmt;

/// Unit names with their size in the base unit, largest first.
type Units = &'static [(&'static str, i128)];

const TIME: Units = &[
    ("s", 1_000_000_000_000),
    ("ms", 1_000_000_000),
    ("us", 1_000_000),
    ("µs", 1_000_000),
    ("ns", 1_000),
    ("ps", 1),
];
const VOLTS: Units = &[("V", 1_000_000), ("mV", 1_000), ("uV", 1), ("µV", 1)];
const FREQUENCY: Units = &[
    ("MHz", 1_000_000_000),
    ("kHz", 1_000_000),
    ("Hz", 1_000),
    ("mHz", 1),
];
const PERCENT: Units = &[("%", 10_000)];

/// Reads `text` as a decimal number and a unit, without rounding.
fn parse(text: &str, units: Units) -> Result<i128, String> {
    let names = || {
        let all: Vec<_> = units.iter().map(|u| u.0).collect();
        all.join(", ")
    };
    let split = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .ok_or_else(|| format!("`{text}` needs a unit: {}", names()))?;
    let (number, unit) = text.split_at(split);
    let unit = unit.strip_prefix(' ').unwrap_or(unit);
    let scale = units
        .iter()
        .find(|u| u.0 == unit)
        .ok_or_else(|| format!("`{text}` does not end in one of the units {}", names()))?
        .1;
    let bad = || format!("`{number}` is not a decimal number");
    let (negative, digits) = match number.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, number),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, "0"));
    let plain = |s: &str| !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit());
    if !plain(whole) || !plain(fraction) {
        return Err(bad());
    }
    let whole: i128 = whole.parse().map_err(|_| bad())?;
    let mut value = whole.checked_mul(scale).ok_or_else(bad)?;
    let mut place = scale;
    for digit in fraction.trim_end_matches('0').bytes() {
        if place % 10 != 0 {
            return Err(format!("`{text}` is finer than the resolution"));
        }
        place /= 10;
        value += i128::from(digit - b'0') * place;
    }
    Ok(if negative { -value } else { value })
}

/// The exact value in the largest unit that keeps the whole part above zero.
fn render(value: i128, units: Units) -> String {
    let size = value.unsigned_abs();
    let fits = |u: &&(&str, i128)| size >= u.1.unsigned_abs();
    let (unit, scale) = units.iter().find(fits).or(units.last()).unwrap_or(&("", 1));
    let scale = scale.unsigned_abs();
    let (whole, mut rest) = (size / scale, size % scale);
    let mut fraction = String::new();
    let mut place = scale;
    while rest > 0 {
        place /= 10;
        fraction.push(char::from(b'0' + (rest / place) as u8));
        rest %= place;
    }
    let sign = if value < 0 { "-" } else { "" };
    let dot = if fraction.is_empty() { "" } else { "." };
    format!("{sign}{whole}{dot}{fraction} {unit}")
}

/// Purpose: A quantity that a file gives as a string with a unit and the code holds as an integer.
/// Reference: Req: FILE-003, SCN-006, plans/20261230_215228_e200-sim-parallel-build.md
macro_rules! quantity {
    ($(#[$doc:meta])* $name:ident($int:ty), $units:expr, $what:literal) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        pub struct $name(pub $int);

        impl std::str::FromStr for $name {
            type Err = String;
            fn from_str(text: &str) -> Result<Self, String> {
                let value = parse(text, $units)?;
                let value = <$int>::try_from(value);
                value.map($name).map_err(|_| format!("`{text}` is out of range for {}", $what))
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&render(self.0.into(), $units))
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                String::deserialize(d)?.parse().map_err(D::Error::custom)
            }
        }
    };
}

quantity!(
    /// Picoseconds.
    Time(u64), TIME, "a time"
);
quantity!(
    /// Microvolts.
    Volts(i64), VOLTS, "a voltage"
);
quantity!(
    /// Millihertz.
    Frequency(u64), FREQUENCY, "a frequency"
);
quantity!(
    /// Parts per million, so 1 % is 10 000.
    Percent(u32), PERCENT, "a percentage"
);

/// How far a measured value may be from the expected one. Both limits still pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tolerance<T> {
    /// Relative to the expected value.
    Percent(Percent),
    Absolute(T),
}

impl<T: fmt::Display> fmt::Display for Tolerance<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Tolerance::Percent(p) => p.fmt(f),
            Tolerance::Absolute(v) => v.fmt(f),
        }
    }
}

impl<'de, T: std::str::FromStr<Err = String>> Deserialize<'de> for Tolerance<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        let value = if text.ends_with('%') {
            text.parse().map(Tolerance::Percent)
        } else {
            text.parse().map(Tolerance::Absolute)
        };
        if text.starts_with('-') {
            return Err(D::Error::custom("a tolerance cannot be negative"));
        }
        value.map_err(D::Error::custom)
    }
}

/// Limits of a value, scaled by one million so that percentages stay exact.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    pub low: i128,
    pub high: i128,
}

pub const SCALE: i128 = 1_000_000;

impl Bounds {
    pub fn new<T: Copy + Into<i128>>(expected: T, tolerance: Tolerance<T>) -> Self {
        let expected: i128 = expected.into();
        let slack = match tolerance {
            Tolerance::Percent(p) => expected.abs() * i128::from(p.0),
            Tolerance::Absolute(v) => v.into() * SCALE,
        };
        Bounds {
            low: expected * SCALE - slack,
            high: expected * SCALE + slack,
        }
    }
    pub fn contains(&self, value: impl Into<i128>) -> bool {
        let value = value.into() * SCALE;
        (self.low..=self.high).contains(&value)
    }
}

macro_rules! into_wide {
    ($($name:ident),*) => {$(
        impl From<$name> for i128 {
            fn from(v: $name) -> i128 {
                v.0.into()
            }
        }
    )*};
}
into_wide!(Time, Volts, Frequency, Percent);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_decimals() {
        assert_eq!("50.1ms".parse(), Ok(Time(50_100_000_000)));
        assert_eq!("0.001 ns".parse(), Ok(Time(1)));
        assert_eq!("10µs".parse(), Ok(Time(10_000_000)));
        assert_eq!("0ps".parse(), Ok(Time(0)));
        assert_eq!("-1.65V".parse(), Ok(Volts(-1_650_000)));
        assert_eq!("1 kHz".parse(), Ok(Frequency(1_000_000)));
        assert_eq!("0.5%".parse(), Ok(Percent(5_000)));
        assert_eq!("18446744073709551615ps".parse(), Ok(Time(u64::MAX)));
    }

    #[test]
    fn refused_text() {
        for (text, part) in [
            ("5", "needs a unit"),
            ("5 min", "does not end in one of the units"),
            ("5  ms", "does not end in one of the units"),
            ("ms", "not a decimal number"),
            ("1.ms", "not a decimal number"),
            ("1.2.3ms", "not a decimal number"),
            ("--1ms", "not a decimal number"),
            ("1e3ms", "does not end in one of the units"),
            ("0.0001ns", "finer than the resolution"),
            ("-1ms", "out of range"),
            ("18446744073709551616ps", "out of range"),
            ("", "needs a unit"),
        ] {
            let error = text.parse::<Time>().unwrap_err();
            assert!(error.contains(part), "{text}: {error}");
        }
    }

    #[test]
    fn rendering_reads_back() {
        for (ps, text) in [
            (0, "0 ps"),
            (999, "999 ps"),
            (1_500_000, "1.5 us"),
            (50_100_000_000, "50.1 ms"),
            (1_000_000_000_001, "1.000000000001 s"),
        ] {
            assert_eq!(Time(ps).to_string(), text);
            assert_eq!(text.parse(), Ok(Time(ps)));
        }
        assert_eq!(Volts(-1_650_000).to_string(), "-1.65 V");
        assert_eq!(Percent(400_000).to_string(), "40 %");
        assert_eq!(Frequency(999_999).to_string(), "999.999 Hz");
    }

    #[test]
    fn bounds_include_their_limits() {
        let b = Bounds::new(Time(1000), Tolerance::Percent(Percent(10_000)));
        assert!(b.contains(990) && b.contains(1010));
        assert!(!b.contains(989) && !b.contains(1011));
        let b = Bounds::new(Volts(-100), Tolerance::Absolute(Volts(5)));
        assert!(b.contains(-105) && b.contains(-95) && !b.contains(-94));
    }
}
