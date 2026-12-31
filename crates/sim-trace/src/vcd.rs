use crate::{State, Trace};
use sim_kernel::SimTime;
use sim_nets::Logic;
use std::collections::BTreeSet;
use std::fmt::Write;

/// Short identifier made of the printable characters `!` to `~`.
fn code(mut n: usize) -> String {
    let mut out = String::new();
    loop {
        out.push(char::from(b'!' + (n % 94) as u8));
        n /= 94;
        if n == 0 {
            return out;
        }
        n -= 1;
    }
}

/// Viewers split names at blanks and read brackets as bit selects.
fn clean(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_graphic() && !"[]$".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn unique(used: &mut BTreeSet<String>, name: String) -> String {
    let mut candidate = name.clone();
    let mut n = 2;
    while !used.insert(candidate.clone()) {
        candidate = format!("{name}_{n}");
        n += 1;
    }
    candidate
}

fn volts(microvolts: i64) -> String {
    let sign = if microvolts < 0 { "-" } else { "" };
    let v = microvolts.unsigned_abs();
    format!("{sign}{}.{:06}", v / 1_000_000, v % 1_000_000)
}

struct Codes {
    logic: String,
    contention: String,
    volts: Option<String>,
}

impl Codes {
    /// Writes the parts of `new` that differ from `old`, or all of them without `old`.
    fn change(&self, out: &mut String, old: Option<Option<State>>, new: Option<State>) {
        let logic = |s: Option<State>| match s.map(|s| s.logic) {
            Some(Logic::Low) => '0',
            Some(Logic::High) => '1',
            Some(Logic::HighZ) => 'z',
            Some(Logic::Unknown) | None => 'x',
        };
        let contention = |s: Option<State>| s.map_or('x', |s| if s.contention { '1' } else { '0' });
        if old.map(logic) != Some(logic(new)) {
            let _ = writeln!(out, "{}{}", logic(new), self.logic);
        }
        if old.map(contention) != Some(contention(new)) {
            let _ = writeln!(out, "{}{}", contention(new), self.contention);
        }
        if let (Some(code), Some(v)) = (&self.volts, new.and_then(|s| s.microvolts))
            && old.flatten().and_then(|s| s.microvolts) != Some(v)
        {
            let _ = writeln!(out, "r{} {code}", volts(v));
        }
    }
}

/// Value change dump with a timescale of 1 ps.
///
/// Every channel has a wire and a `_contention` wire. A channel that ever carried a voltage has
/// a `_volts` real too. A real has no unknown value, so it keeps the last voltage while the
/// channel is digital or not observed.
///
/// Purpose: Let any waveform viewer show a run.
/// Constraints: No date section, so equal runs give equal files.
/// Reference: Req: SCN-018, SCN-007, DATA-009, plans/20261230_215228_e200-sim-parallel-build.md
/// Reference: IEEE Std 1364-2005, clause 18.2
pub fn to_vcd(trace: &Trace, version: &str) -> String {
    let version = version.replace('$', "_");
    let mut out = format!("$version {version} $end\n$timescale 1 ps $end\n");
    let mut codes = vec![];
    let mut used = BTreeSet::new();
    let mut next = 0;
    let mut scope = String::new();
    for channel in &trace.channels {
        let (group, name) = channel
            .name
            .split_once(['.', ':'])
            .unwrap_or(("top", &channel.name));
        let (group, name) = (clean(group), clean(name));
        if group != scope {
            if !scope.is_empty() {
                out += "$upscope $end\n";
            }
            let _ = writeln!(out, "$scope module {group} $end");
            scope = group;
        }
        let mut var = |kind: &str, suffix: &str| {
            let id = code(next);
            next += 1;
            let full = unique(&mut used, format!("{scope}.{name}{suffix}"));
            let label = full.get(scope.len() + 1..).unwrap_or(&full);
            let _ = writeln!(out, "$var {kind} {id} {label} $end");
            id
        };
        let wave = &channel.wave;
        let mut states = wave.points.iter().map(|p| p.state).chain([wave.initial]);
        let analog = states.any(|s| s.is_some_and(|s| s.microvolts.is_some()));
        codes.push(Codes {
            logic: var("wire 1", ""),
            contention: var("wire 1", "_contention"),
            volts: analog.then(|| var("real 64", "_volts")),
        });
    }
    if !scope.is_empty() {
        out += "$upscope $end\n";
    }
    out += "$enddefinitions $end\n";

    let (start, end) = trace.bounds();
    let mut state: Vec<_> = trace.channels.iter().map(|c| c.wave.initial).collect();
    let _ = writeln!(out, "#{}\n$dumpvars", start.0);
    for (code, initial) in codes.iter().zip(&state) {
        code.change(&mut out, None, *initial);
    }
    out += "$end\n";
    let mut now = start;
    let mut stamp = |out: &mut String, time: SimTime| {
        if time > now {
            now = time;
            let _ = writeln!(out, "#{}", time.0);
        }
    };
    for (channel, point) in trace.merged() {
        stamp(&mut out, point.time);
        codes[channel].change(&mut out, Some(state[channel]), point.state);
        state[channel] = point.state;
    }
    stamp(&mut out, end);
    out
}
