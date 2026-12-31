//! The receiver behind the `uart_text` check.
//!
//! Purpose: Turn the level of a pin into characters, as an asynchronous receiver does.
//! Rationale: Only the part before the first level that is neither Low nor High is read. After it
//! the receiver could take any bit for a start bit, so later characters would prove nothing.
//! Reference: Req: SCN-009, SCN-013, SCN-014, plans/20261230_215228_e200-sim-parallel-build.md

use crate::format::{UartFormat, UartText};
use sim_trace::{Level, Run};

pub struct Received {
    pub byte: u8,
    /// The run that is the beginning of the start bit.
    pub start: Run,
}

pub struct Reception {
    pub bytes: Vec<Received>,
    /// The first frame with a wrong parity or stop bit. Nothing after it is read.
    pub error: Option<(Run, &'static str)>,
}

/// Reads frames that lie wholly in `runs`. A falling edge begins a frame, and every bit is read in
/// its middle.
pub fn receive(runs: &[Run], c: &UartText) -> Reception {
    const SECOND: u128 = 1_000_000_000_000;
    let (data, parity) = match c.format.unwrap_or(UartFormat::N8) {
        UartFormat::N8 => (8, None),
        UartFormat::E8 => (8, Some(false)),
        UartFormat::O8 => (8, Some(true)),
        UartFormat::E7 => (7, Some(false)),
        UartFormat::O7 => (7, Some(true)),
    };
    let stop = data + 1 + u128::from(parity.is_some());
    let mut out = Reception {
        bytes: vec![],
        error: None,
    };
    let mut free = 0;
    for (i, start) in runs.iter().enumerate() {
        if start.level.known().is_none() {
            break;
        }
        let from = u128::from(start.span.from.0);
        if !start.starts || start.level != Level::Known(false) || from < free {
            continue;
        }
        let middle = |bit: u128| from + (2 * bit + 1) * SECOND / (2 * u128::from(c.baud.max(1)));
        let read = |bit: u128| {
            let holds = |r: &&Run| middle(bit) < u128::from(r.span.to.0);
            runs[i..].iter().find(holds)?.level.known()
        };
        let Some(levels) = (0..=stop).map(read).collect::<Option<Vec<_>>>() else {
            break;
        };
        let ones = |bits: &[bool]| bits.iter().filter(|b| **b).count();
        let (body, last) = levels[1..].split_at(stop as usize - 1);
        // A start bit that is over before its middle is a disturbance or a wrong bit rate.
        let wrong = if levels[0] {
            Some("the start bit is too short")
        } else if !last[0] {
            Some("framing error")
        } else if parity.is_some_and(|odd| (ones(body) % 2 == 1) != odd) {
            Some("parity error")
        } else {
            None
        };
        if let Some(wrong) = wrong {
            out.error = Some((*start, wrong));
            break;
        }
        let bits = body[..data as usize].iter().enumerate();
        out.bytes.push(Received {
            byte: bits.fold(0, |byte, (n, bit)| byte | u8::from(*bit) << n),
            start: *start,
        });
        free = middle(stop);
    }
    out
}

/// One place of a line pattern: any character, or one of a set.
enum Place {
    Any,
    OneOf(String),
}

/// A line pattern: `?` is any character, `[23]` is one of these, and the rest is literal.
pub struct Pattern(Vec<Place>);

impl std::str::FromStr for Pattern {
    type Err = &'static str;
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let mut places = vec![];
        let mut rest = text.chars();
        while let Some(c) = rest.next() {
            places.push(match c {
                '?' => Place::Any,
                '[' => {
                    let (set, after) = rest.as_str().split_once(']').ok_or("a `[` has no `]`")?;
                    if set.is_empty() {
                        return Err("`[]` allows no character");
                    }
                    rest = after.chars();
                    Place::OneOf(set.into())
                }
                c if c.is_control() => return Err("a line has no control characters"),
                c => Place::OneOf(c.into()),
            });
        }
        Ok(Self(places))
    }
}

impl Pattern {
    pub fn fits(&self, line: &str) -> bool {
        let mut chars = line.chars();
        let all = self.0.iter().all(|place| match (place, chars.next()) {
            (Place::Any, Some(_)) => true,
            (Place::OneOf(set), Some(c)) => set.contains(c),
            (_, None) => false,
        });
        all && chars.next().is_none()
    }
}
