use crate::{Point, State, Trace};
use serde::Serialize;
use sim_kernel::SimTime;
use sim_nets::Logic;
use std::fmt::Write;

fn symbol(state: Option<State>) -> &'static str {
    match state.map(|s| s.logic) {
        None => "missing",
        Some(Logic::Low) => "0",
        Some(Logic::High) => "1",
        Some(Logic::HighZ) => "z",
        Some(Logic::Unknown) => "x",
    }
}

/// Rows of a trace: the initial state of every channel, then every change in capture order.
fn rows(trace: &Trace) -> impl Iterator<Item = (SimTime, Option<u64>, &str, Option<State>)> {
    let initial = trace
        .channels
        .iter()
        .map(|c| (c.wave.start, None, c.name.as_str(), c.wave.initial));
    let row = |(i, p): (usize, &Point)| {
        let name = trace.channels[i].name.as_str();
        (p.time, Some(p.seq), name, p.state)
    };
    initial.chain(trace.merged().into_iter().map(row))
}

fn quote(name: &str) -> String {
    if name.contains([',', '"', '\n', '\r']) {
        return format!("\"{}\"", name.replace('"', "\"\""));
    }
    name.into()
}

/// CSV with a header line. `seq` is empty for initial states.
pub fn to_csv(trace: &Trace) -> String {
    let mut out = "time_ps,seq,channel,logic,microvolts,contention\n".to_owned();
    for (time, seq, name, state) in rows(trace) {
        let seq = seq.map_or(String::new(), |s| s.to_string());
        let volts = state.and_then(|s| s.microvolts);
        let volts = volts.map_or(String::new(), |v| v.to_string());
        let contention = u8::from(state.is_some_and(|s| s.contention));
        let _ = writeln!(
            out,
            "{},{seq},{},{},{volts},{contention}",
            time.0,
            quote(name),
            symbol(state)
        );
    }
    out
}

#[derive(Serialize)]
struct Line<'a> {
    time_ps: String,
    seq: Option<String>,
    channel: &'a str,
    logic: &'static str,
    microvolts: Option<String>,
    contention: bool,
}

/// One JSON object per line. Wide integers are decimal strings, so JavaScript keeps them exact.
///
/// Reference: Req: SCN-007, DATA-010, plans/20261230_215228_e200-sim-parallel-build.md
pub fn to_json_lines(trace: &Trace) -> String {
    let mut out = String::new();
    for (time, seq, channel, state) in rows(trace) {
        let line = Line {
            time_ps: time.0.to_string(),
            seq: seq.map(|s| s.to_string()),
            channel,
            logic: symbol(state),
            microvolts: state.and_then(|s| s.microvolts).map(|v| v.to_string()),
            contention: state.is_some_and(|s| s.contention),
        };
        // Strings, options and booleans always serialize.
        out += &serde_json::to_string(&line).unwrap_or_default();
        out.push('\n');
    }
    out
}
