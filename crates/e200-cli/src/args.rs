//! A small command line reader. One table per command drives both parsing and help.

use crate::exit::{Result, config};
use sim_kernel::SimTime;
use std::fmt::Write;

pub struct Opt {
    pub name: &'static str,
    /// Placeholder of the value. Empty for a switch.
    pub value: &'static str,
    /// Whether the option may be given more than once.
    pub many: bool,
    pub help: &'static str,
}

pub const fn opt(name: &'static str, value: &'static str, help: &'static str) -> Opt {
    Opt {
        name,
        value,
        many: false,
        help,
    }
}
pub const fn many(name: &'static str, value: &'static str, help: &'static str) -> Opt {
    Opt {
        name,
        value,
        many: true,
        help,
    }
}

pub struct Command {
    pub name: &'static str,
    /// Positional arguments as shown in the help, with their least and greatest number.
    pub operands: (&'static str, usize, usize),
    pub about: &'static str,
    /// Paragraph below the options.
    pub notes: &'static str,
    pub options: &'static [&'static [Opt]],
}

impl Command {
    fn options(&self) -> impl Iterator<Item = &'static Opt> {
        self.options.iter().copied().flatten()
    }

    /// Reference: Req: CLI-008, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn help(&self) -> String {
        let mut out = format!("{}\n\nUsage: e200-sim {}", self.about, self.name);
        if !self.operands.0.is_empty() {
            let _ = write!(out, " {}", self.operands.0);
        }
        out += " [OPTIONS]\n\nOptions:\n";
        for o in self.options() {
            let left = format!("--{} {}", o.name, o.value);
            let again = if o.many { " May be repeated." } else { "" };
            let _ = writeln!(out, "  {left:<28} {}{again}", o.help);
        }
        if !self.notes.is_empty() {
            let _ = writeln!(out, "\n{}", self.notes);
        }
        out
    }

    pub fn parse(&self, args: impl IntoIterator<Item = String>) -> Result<Args> {
        let mut out = Args::default();
        let mut args = args.into_iter();
        let mut plain = false;
        while let Some(a) = args.next() {
            if plain || !a.starts_with("--") {
                if !plain && a.starts_with('-') && a.len() > 1 {
                    return Err(config(format!("unknown option {a}")));
                }
                out.operands.push(a);
                continue;
            }
            if a == "--" {
                plain = true;
                continue;
            }
            let (name, joined) = match a[2..].split_once('=') {
                Some((n, v)) => (n, Some(v.to_owned())),
                None => (&a[2..], None),
            };
            let Some(o) = self.options().find(|o| o.name == name) else {
                return Err(config(format!(
                    "unknown option --{name}. See 'e200-sim {} --help'",
                    self.name
                )));
            };
            if !o.many && out.flag(o.name) {
                return Err(config(format!("--{name} is given twice")));
            }
            let value = match (o.value.is_empty(), joined) {
                (true, None) => String::new(),
                (true, Some(_)) => return Err(config(format!("--{name} takes no value"))),
                (false, Some(v)) => v,
                (false, None) => args
                    .next()
                    .ok_or_else(|| config(format!("--{name} needs a value: {}", o.value)))?,
            };
            out.values.push((o.name, value));
        }
        let (shown, least, most) = self.operands;
        let n = out.operands.len();
        if n < least {
            return Err(config(format!("missing argument: {shown}")));
        }
        if n > most {
            return Err(config(format!(
                "unexpected argument '{}'",
                out.operands[most]
            )));
        }
        Ok(out)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Args {
    pub operands: Vec<String>,
    values: Vec<(&'static str, String)>,
}

impl Args {
    pub fn flag(&self, name: &str) -> bool {
        self.get(name).is_some()
    }
    pub fn get(&self, name: &str) -> Option<&str> {
        self.all(name).next()
    }
    pub fn all(&self, name: &str) -> impl Iterator<Item = &str> {
        self.values
            .iter()
            .filter(move |(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    }
    /// Reads the value of an option with `read`, which returns `None` for a wrong one.
    pub fn read<T>(
        &self,
        name: &str,
        expected: &str,
        read: impl Fn(&str) -> Option<T>,
    ) -> Result<Option<T>> {
        self.get(name)
            .map(|v| read(v).ok_or_else(|| wrong(name, v, expected)))
            .transpose()
    }
    pub fn number(&self, name: &str) -> Result<Option<u64>> {
        self.read(name, "a number", number)
    }
}

pub fn wrong(name: &str, value: &str, expected: &str) -> crate::exit::Failure {
    config(format!("--{name} {value}: expected {expected}"))
}

/// A decimal or 0x number. Underscores may separate digits.
pub fn number(text: &str) -> Option<u64> {
    let plain: String = text.chars().filter(|c| *c != '_').collect();
    let (digits, radix) = match plain.strip_prefix("0x") {
        Some(hex) => (hex, 16),
        None => (plain.as_str(), 10),
    };
    // from_str_radix would accept a sign.
    if !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    u64::from_str_radix(digits, radix).ok()
}

pub fn address(text: &str) -> Option<u32> {
    u32::try_from(number(text)?).ok()
}

/// The syntax of scenario files: a decimal number with s, ms, us, ns or ps.
pub fn time(text: &str) -> Option<SimTime> {
    text.parse::<sim_scenario::Time>()
        .ok()
        .map(|t| SimTime(t.0))
}

/// Whole Hz, as a plain number or in the syntax of scenario files.
pub fn frequency(text: &str) -> Option<u32> {
    if let Some(hz) = address(text) {
        return Some(hz);
    }
    let milli = text.parse::<sim_scenario::Frequency>().ok()?.0;
    u32::try_from(milli / 1000)
        .ok()
        .filter(|_| milli % 1000 == 0)
}

/// Two numbers joined by `separator`.
pub fn pair(text: &str, separator: char) -> Option<(u32, u32)> {
    let (a, b) = text.split_once(separator)?;
    Some((address(a)?, address(b)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST: Command = Command {
        name: "x",
        operands: ("FILE", 1, 1),
        about: "",
        notes: "",
        options: &[&[
            opt("on", "", ""),
            opt("one", "V", ""),
            many("some", "V", ""),
        ]],
    };

    fn parse(line: &str) -> std::result::Result<Args, String> {
        let words = line.split_whitespace().map(String::from);
        TEST.parse(words).map_err(|e| e.message)
    }

    #[test]
    fn options_and_operands_mix() {
        let a = parse("--some=1 f --on --some 2 --one -3").unwrap();
        assert_eq!(a.operands, ["f"]);
        assert_eq!(a.all("some").collect::<Vec<_>>(), ["1", "2"]);
        assert!(a.flag("on") && a.get("one") == Some("-3"));
        assert_eq!(parse("-- --on").unwrap().operands, ["--on"]);
    }

    #[test]
    fn wrong_lines_are_refused() {
        for (line, text) in [
            ("", "missing argument"),
            ("a b", "unexpected argument 'b'"),
            ("a --no", "unknown option --no"),
            ("a -x", "unknown option -x"),
            ("a --one", "needs a value"),
            ("a --one 1 --one 2", "twice"),
            ("a --on=1", "takes no value"),
        ] {
            let e = parse(line).unwrap_err();
            assert!(e.contains(text), "{line}: {e}");
        }
    }

    #[test]
    fn quantities_are_exact_or_refused() {
        assert_eq!(number("1_000"), Some(1000));
        assert_eq!(number("0xFFFF_FFFF"), Some(0xFFFF_FFFF));
        assert_eq!(number("+1"), None);
        assert_eq!(number(""), None);
        assert_eq!(address("0x100000000"), None);
        assert_eq!(time("15us"), Some(SimTime(15_000_000)));
        assert_eq!(time("0.5ns"), Some(SimTime(500)));
        assert_eq!(time("0.5ps"), None);
        assert_eq!(time("-1s"), None);
        assert_eq!(time("5"), None);
        assert_eq!(time("ms"), None);
        assert_eq!(time("99999999999s"), None);
        assert_eq!(pair("0x10-0x1F", '-'), Some((16, 31)));
    }
}
