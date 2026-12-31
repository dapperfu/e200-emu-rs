//! Evaluation of assertions over a finished recording.
//!
//! Purpose: Decide each assertion so that missing knowledge never counts as a pass.
//! Rationale: A violation that was seen is a Fail even when other parts of the interval are not
//! known. Without a violation, any doubt makes the result Inconclusive.
//! Reference: Req: SCN-008, SCN-009, SCN-010, SCN-011, SCN-012, SCN-013, SCN-014, SCN-016, SAFE-009, plans/20261230_215228_e200-sim-parallel-build.md

use crate::format::*;
use crate::report::{EvidenceItem, Verdict};
use crate::uart::{Pattern, receive};
use crate::units::{Bounds, Frequency, Percent, SCALE, Time, Tolerance};
use sim_kernel::SimTime;
use sim_mcu::control::{
    CanFrame, CellFault, CoreFaultOutcome, CoreFaultRecord, LedState, ResetCount,
};
use sim_nets::Logic;
use sim_trace::{EdgeKind, Level, Run, Span, State, Trace, Wave, hex};
use std::collections::BTreeMap;

/// Everything the run observed. `end` is the first time that was not fully simulated.
#[derive(Clone, Debug, Default)]
pub struct Record {
    pub trace: Trace,
    pub frames: BTreeMap<String, Vec<CanFrame>>,
    pub end: SimTime,
    pub resets: Vec<ResetCount>,
    pub cells: Vec<CellFault>,
    pub core_faults: Vec<CoreFaultRecord>,
    /// The run reached its duration.
    pub complete: bool,
}

pub struct Outcome {
    pub verdict: Verdict,
    pub expected: String,
    pub observed: String,
    pub evidence: Vec<EvidenceItem>,
}

/// A verdict with what was seen, before the evidence is attached.
type Found = (Verdict, String);

fn pass(text: impl Into<String>) -> Found {
    (Verdict::Pass, text.into())
}
fn fail(text: impl Into<String>) -> Found {
    (Verdict::Fail, text.into())
}
fn unsure(text: impl Into<String>) -> Found {
    (Verdict::Inconclusive, text.into())
}

fn time(ps: u64) -> Time {
    Time(ps)
}
fn span(i: &Interval) -> Span {
    let to = i.to.0.saturating_add(u64::from(i.include_end));
    Span::new(SimTime(i.from.0), SimTime(to))
}
fn high(d: Digital) -> bool {
    d == Digital::High
}

fn resets(record: &Record, c: &Resets) -> Found {
    let wanted = |r: &&ResetCount| {
        r.device == c.device && c.cause.as_ref().is_none_or(|t| r.cause.contains(t))
    };
    let found: Vec<_> = record.resets.iter().filter(wanted).collect();
    let total: u64 = found.iter().map(|r| r.count).sum();
    let list = found.iter().map(|r| {
        let first = time(r.first.0);
        format!("{} {} by {}, first at {first}", r.count, r.kind, r.cause)
    });
    let text = match total {
        0 => "no reset".into(),
        _ => list.collect::<Vec<_>>().join("; "),
    };
    if c.count.max.is_some_and(|max| total > max) {
        fail(text)
    } else if !record.complete {
        unsure(text)
    } else if total < c.count.min {
        fail(text)
    } else {
        pass(text)
    }
}

/// Purpose: Compare what became of a core fault with what was expected.
/// Constraints: A fault that never began or was never compared proves nothing.
/// Reference: Req: SCN-023, SAFE-009, plans/20261231_155226_lockstep-and-fault-injection.md
fn core_fault(record: &Record, c: &CoreFaultCheck) -> Found {
    let Some(f) = record.core_faults.iter().rfind(|f| f.name == c.fault) else {
        return unsure("the fault was not injected");
    };
    let detected = c.outcome == FaultOutcome::Detected;
    match (&f.outcome, f.began) {
        (
            CoreFaultOutcome::Detected {
                time: at,
                cause,
                instructions,
            },
            Some(began),
        ) => {
            let late = time(at.0.saturating_sub(began.0));
            let text = format!("detected after {late}, {instructions} instructions: {cause}");
            match detected && c.within.is_none_or(|w| late <= w) {
                true => pass(text),
                false => fail(text),
            }
        }
        (CoreFaultOutcome::NoEffect, _) if record.complete => {
            let text = "both cores have the same state";
            match c.outcome == FaultOutcome::NoEffect {
                true => pass(text),
                false => fail(text),
            }
        }
        (CoreFaultOutcome::Hidden, _) if record.complete => {
            let text = "the states differ, and no output has shown it";
            match c.outcome == FaultOutcome::Hidden {
                true => pass(text),
                false => fail(text),
            }
        }
        (CoreFaultOutcome::Waiting, _) => unsure("the fault did not begin"),
        (CoreFaultOutcome::NotCompared, _) => unsure("the cores were not compared"),
        _ => unsure("the run ended early"),
    }
}

/// How an observed state compares with the wanted one.
enum Match {
    Yes,
    No(String),
    /// The state does not tell.
    Open(String),
}

fn compare(
    state: Option<State>,
    want: Expect,
    tolerance: Option<Tolerance<crate::Volts>>,
) -> Match {
    let Some(s) = state else {
        return Match::Open("the signal is not observed".into());
    };
    if s.contention {
        return Match::Open("drivers contend, so the level is unknown".into());
    }
    if let Expect::Voltage(v) = want {
        let bounds = Bounds::new(v, tolerance.unwrap_or(Tolerance::Absolute(crate::Volts(0))));
        return match s.microvolts.map(crate::Volts) {
            None => Match::Open("no voltage is known".into()),
            Some(seen) if bounds.contains(seen) => Match::Yes,
            Some(seen) => Match::No(seen.to_string()),
        };
    }
    let seen = Level::of(state);
    if let Expect::Led { lit, by } = want {
        let logic = match seen {
            Level::Known(true) => Logic::High,
            Level::Known(false) => Logic::Low,
            Level::HighZ => Logic::HighZ,
            _ => Logic::Unknown,
        };
        let analog = s.microvolts.is_some();
        let light = by.map(|by| LedState::of(logic, analog, s.contention, high(by)));
        return match light {
            Some(LedState::On) if lit => Match::Yes,
            Some(LedState::Off) if !lit => Match::Yes,
            Some(LedState::On) => Match::No("lit".into()),
            Some(LedState::Off) => Match::No("dark".into()),
            _ => Match::Open("the level does not tell whether the LED is lit".into()),
        };
    }
    let same = match (seen, want) {
        (Level::Known(l), Expect::Digital(d)) => l == high(d),
        (Level::HighZ, Expect::HighZ) => true,
        (Level::Known(_), Expect::HighZ) | (Level::HighZ, Expect::Digital(_)) => false,
        _ if s.microvolts.is_some() => {
            return Match::Open("the signal is analog and has no known digital level".into());
        }
        _ => return Match::Open("the level is unknown".into()),
    };
    if same {
        Match::Yes
    } else {
        Match::No(seen.to_string())
    }
}

fn quoted(lines: &[String]) -> String {
    let all: Vec<_> = lines.iter().map(|l| format!("{l:?}")).collect();
    all.join(", ")
}

fn describe(e: Expect) -> String {
    match e {
        Expect::Digital(Digital::Low) => "low".into(),
        Expect::Digital(Digital::High) => "high".into(),
        Expect::HighZ => "high-z".into(),
        Expect::Voltage(v) => v.to_string(),
        Expect::Led { lit: true, .. } => "lit".into(),
        Expect::Led { lit: false, .. } => "dark".into(),
    }
}
fn with_tolerance(e: Expect, t: Option<Tolerance<crate::Volts>>) -> String {
    let slack = t.map_or(String::new(), |t| format!(" ± {t}"));
    describe(e) + &slack
}

/// One whole cycle from a rising edge to the next.
struct Cycle {
    from: SimTime,
    ps: u64,
    high_ps: u64,
    point: Option<usize>,
}

struct Cycles {
    cycles: Vec<Cycle>,
    /// The longest stretch of known level without a rising edge that is not a whole cycle, at
    /// the start, at the end or next to an unknown level.
    gap: (SimTime, u64),
    doubt: Option<String>,
}

fn doubt(runs: &[Run]) -> Option<String> {
    let d = Run::doubt(runs)?;
    Some(format!("the level is {} at {}", d.level, time(d.at.0)))
}

fn cycles(runs: &[Run]) -> Cycles {
    let mut out = Cycles {
        cycles: vec![],
        gap: (SimTime::ZERO, 0),
        doubt: doubt(runs),
    };
    let mut open: Option<(SimTime, bool, Option<usize>)> = None;
    let mut high_ps = 0u64;
    let mut close = |open: Option<(SimTime, bool, Option<usize>)>, at: SimTime, edge, high_ps| {
        let Some((from, whole, point)) = open else {
            return;
        };
        let ps = Span::new(from, at).ps();
        if whole && edge {
            out.cycles.push(Cycle {
                from,
                ps,
                high_ps,
                point,
            });
        } else if ps > out.gap.1 {
            out.gap = (from, ps);
        }
    };
    for r in runs {
        let Some(is_high) = r.level.known() else {
            close(open.take(), r.span.from, false, high_ps);
            continue;
        };
        if r.starts && is_high {
            close(open, r.span.from, true, high_ps);
            open = Some((r.span.from, true, r.point));
            high_ps = 0;
        } else if open.is_none() {
            open = Some((r.span.from, false, None));
        }
        if is_high {
            high_ps += r.span.ps();
        }
    }
    if let Some(last) = runs.last() {
        close(open, last.span.to, false, high_ps);
    }
    out
}

struct Eval<'a> {
    record: &'a Record,
    evidence: Vec<EvidenceItem>,
}

/// Purpose: Evaluate one assertion whose signals are endpoints.
/// Reference: Req: SCN-017, plans/20261230_215228_e200-sim-parallel-build.md
pub fn evaluate(check: &Check, record: &Record) -> Outcome {
    let mut e = Eval {
        record,
        evidence: vec![],
    };
    let (expected, (verdict, observed)) = match check {
        Check::LevelAt(c) => {
            let want = with_tolerance(c.equals, c.tolerance);
            let found = e.level_at(c);
            (format!("{} is {want} at {}", c.signal, c.at), found)
        }
        Check::LevelThroughout(c) => {
            let want = with_tolerance(c.equals, c.tolerance);
            let found = e.throughout(&c.signal, span(&c.between), c.equals, c.tolerance);
            (
                format!("{} is {want} throughout {}", c.signal, c.between),
                found,
            )
        }
        Check::EdgeCount(c) => {
            let text = format!(
                "{} {} edges of {} in {}",
                c.count, c.edge, c.signal, c.between
            );
            (text, e.count(&c.signal, &c.between, c.edge, c.count))
        }
        Check::Resets(c) => {
            let of = c.cause.as_ref().map(|t| format!(" by {t}"));
            let of = of.unwrap_or_default();
            let text = format!("{} resets of {}{of}", c.count, c.device);
            (text, resets(record, c))
        }
        Check::CoreFault(c) => {
            let outcome = match c.outcome {
                FaultOutcome::Detected => "is detected",
                FaultOutcome::NoEffect => "has no effect",
                FaultOutcome::Hidden => "stays hidden",
            };
            let within = c.within.map_or(String::new(), |t| format!(" within {t}"));
            let text = format!("core fault {} {outcome}{within}", c.fault);
            (text, core_fault(record, c))
        }
        Check::NoEdge(c) => {
            let kind = c.edge.unwrap_or(EdgeKind::Any);
            let none = Count {
                min: 0,
                max: Some(0),
            };
            let text = format!("no {kind} edge of {} in {}", c.signal, c.between);
            (text, e.count(&c.signal, &c.between, kind, none))
        }
        Check::EdgeOrder(c) => {
            let order: Vec<_> = c
                .order
                .iter()
                .map(|o| format!("{} {}", o.signal, o.edge))
                .collect();
            let text = format!("edges in {} in the order {}", c.between, order.join(", "));
            (text, e.order(c))
        }
        Check::PulseWidth(c) => {
            let level = describe(Expect::Digital(c.level));
            let text = format!(
                "every {level} pulse of {} in {} lasts {} ± {}",
                c.signal, c.between, c.equals, c.tolerance
            );
            (text, e.pulse_width(c))
        }
        Check::Period(c) => {
            let text = format!(
                "every period of {} in {} is {} ± {}",
                c.signal, c.between, c.equals, c.tolerance
            );
            (text, e.period(c))
        }
        Check::Frequency(c) => {
            let text = format!(
                "the frequency of {} in {} is {} ± {}",
                c.signal, c.between, c.equals, c.tolerance
            );
            (text, e.frequency(c))
        }
        Check::Duty(c) => {
            let text = format!(
                "the duty cycle of {} in {} is {} ± {} points",
                c.signal, c.between, c.equals, c.tolerance
            );
            (text, e.duty(c))
        }
        Check::Response(c) => e.response(c),
        Check::NeverTogether(c) => {
            let level = describe(Expect::Digital(c.level));
            let text = format!(
                "no two of {} are {level} at once in {}",
                c.signals.join(", "),
                c.between
            );
            (text, e.never_together(c))
        }
        Check::CanFrames(c) => e.can_frames(c),
        Check::UartText(c) => {
            let text = format!(
                "{} sends these lines in this order at {} baud in {}: {}",
                c.signal,
                c.baud,
                c.between,
                quoted(&c.lines)
            );
            (text, e.uart_text(c))
        }
    };
    Outcome {
        verdict,
        expected,
        observed,
        evidence: e.evidence,
    }
}

impl<'a> Eval<'a> {
    /// The recording of a signal. An unrecorded one has no known state at any time.
    fn wave(&self, signal: &str) -> &'a Wave {
        const NONE: &Wave = &Wave {
            start: SimTime::ZERO,
            end: SimTime::ZERO,
            initial: None,
            points: vec![],
        };
        self.record.trace.channel(signal).map_or(NONE, |c| &c.wave)
    }

    /// Adds a recorded change to the evidence, or the initial state when there is no change.
    fn show(&mut self, signal: &str, point: Option<usize>) {
        let wave = self.wave(signal);
        let (time, seq, state) = match point.and_then(|i| wave.points.get(i)) {
            Some(p) => (p.time, Some(p.seq), p.state),
            None => (wave.start, None, wave.initial),
        };
        let item = EvidenceItem::edge(signal, time, seq, state);
        if !self.evidence.contains(&item) {
            self.evidence.push(item);
        }
    }

    fn level_at(&mut self, c: &LevelAt) -> Found {
        let (state, point) = self.wave(&c.signal).state_at(SimTime(c.at.0));
        self.show(&c.signal, point);
        match compare(state, c.equals, c.tolerance) {
            Match::Yes => pass(with_tolerance(c.equals, None)),
            Match::No(seen) => fail(seen),
            Match::Open(why) => unsure(why),
        }
    }

    fn throughout(
        &mut self,
        signal: &str,
        span: Span,
        want: Expect,
        tolerance: Option<Tolerance<crate::Volts>>,
    ) -> Found {
        let mut open = None;
        let states = self.wave(signal).states(span);
        for (at, state, point) in &states {
            match compare(*state, want, tolerance) {
                Match::Yes => {}
                Match::No(seen) => {
                    self.show(signal, *point);
                    return fail(format!("{seen} at {}", time(at.0)));
                }
                Match::Open(why) => {
                    open.get_or_insert((*at, *point, why));
                }
            }
        }
        if let Some((at, point, why)) = open {
            self.show(signal, point);
            return unsure(format!("{why} at {}", time(at.0)));
        }
        self.show(signal, states.first().and_then(|s| s.2));
        pass(format!("{} throughout", describe(want)))
    }

    fn count(&mut self, signal: &str, between: &Interval, kind: EdgeKind, want: Count) -> Found {
        let runs = self.wave(signal).runs(span(between));
        let edges = Run::edges(&runs, kind);
        edges.iter().for_each(|r| self.show(signal, r.point));
        let n = edges.len() as u64;
        let seen = format!("{n} edges");
        if want.max.is_some_and(|max| n > max) {
            return fail(seen);
        }
        match doubt(&runs) {
            Some(why) => unsure(format!("{seen}, but {why}")),
            None if n < want.min => fail(seen),
            None => pass(seen),
        }
    }

    fn order(&mut self, c: &EdgeOrder) -> Found {
        let mut seen: Vec<(SimTime, u64, &str, bool, Option<usize>)> = vec![];
        let mut open = None;
        let mut done = vec![];
        for want in &c.order {
            if done.contains(&want.signal.as_str()) {
                continue;
            }
            done.push(&want.signal);
            let wave = self.wave(&want.signal);
            let runs = wave.runs(span(&c.between));
            open = open.or(doubt(&runs).map(|why| format!("{}: {why}", want.signal)));
            let kinds = c.order.iter().filter(|o| o.signal == want.signal);
            let kinds: Vec<_> = kinds.map(|o| o.edge).collect();
            for r in Run::edges(&runs, EdgeKind::Any) {
                let rising = r.level == Level::Known(true);
                if kinds.iter().any(|k| fits(*k, rising)) {
                    let seq = r.point.map_or(0, |i| wave.points[i].seq);
                    seen.push((r.span.from, seq, &want.signal, rising, r.point));
                }
            }
        }
        seen.sort();
        seen.iter().for_each(|s| self.show(s.2, s.4));
        if let Some(why) = open {
            return unsure(why);
        }
        for (i, s) in seen.iter().enumerate() {
            let edge = if s.3 { "rising" } else { "falling" };
            let text = format!("edge {} is {} {edge} at {}", i + 1, s.2, time(s.0.0));
            let Some(want) = c.order.get(i) else {
                return fail(format!("{text}, after the end of the order"));
            };
            if want.signal != s.2 || !fits(want.edge, s.3) {
                return fail(text);
            }
            if i > 0 && seen[i - 1].0 == s.0 {
                return fail(format!("{text}, at the same time as the edge before it"));
            }
        }
        if seen.len() < c.order.len() {
            return fail(format!("only {} edges", seen.len()));
        }
        pass("the edges came in this order")
    }

    fn pulse_width(&mut self, c: &PulseWidth) -> Found {
        let bounds = Bounds::new(c.equals, c.tolerance);
        let runs = self.wave(&c.signal).runs(span(&c.between));
        let level = Level::Known(high(c.level));
        let mut range: Option<(&Run, &Run)> = None;
        let mut whole = 0;
        for r in runs.iter().filter(|r| r.level == level) {
            let ps = r.span.ps();
            let at = time(r.span.from.0);
            if r.whole() {
                whole += 1;
                let (short, long) = range.unwrap_or((r, r));
                range = Some((
                    if ps < short.span.ps() { r } else { short },
                    if ps > long.span.ps() { r } else { long },
                ));
                if !bounds.contains(time(ps)) {
                    self.pulse(&c.signal, &runs, r);
                    return fail(format!("{} at {at}", time(ps)));
                }
            } else if i128::from(ps) * SCALE > bounds.high {
                self.show(&c.signal, r.point);
                return fail(format!("at least {} at {at}", time(ps)));
            }
        }
        if let Some((short, long)) = range {
            self.pulse(&c.signal, &runs, short);
            self.pulse(&c.signal, &runs, long);
        }
        match (doubt(&runs), range) {
            (Some(why), _) => unsure(why),
            (None, None) => unsure("no whole pulse in the interval"),
            (None, Some((short, long))) => pass(format!(
                "{whole} pulses of {} to {}",
                time(short.span.ps()),
                time(long.span.ps())
            )),
        }
    }

    /// Shows both edges of a whole pulse.
    fn pulse(&mut self, signal: &str, runs: &[Run], r: &Run) {
        self.show(signal, r.point);
        if let Some(next) = runs
            .iter()
            .find(|n| n.span.from >= r.span.to && n.starts && *n != r)
        {
            self.show(signal, next.point);
        }
    }

    fn cycles(&mut self, signal: &str, between: &Interval) -> Cycles {
        let runs = self.wave(signal).runs(span(between));
        let found = cycles(&runs);
        let rising = Run::edges(&runs, EdgeKind::Rising);
        for r in rising.first().into_iter().chain(rising.last()) {
            self.show(signal, r.point);
        }
        found
    }

    fn period(&mut self, c: &Period) -> Found {
        let bounds = Bounds::new(c.equals, c.tolerance);
        let found = self.cycles(&c.signal, &c.between);
        if let Some(bad) = found.cycles.iter().find(|c| !bounds.contains(time(c.ps))) {
            self.show(&c.signal, bad.point);
            return fail(format!("{} at {}", time(bad.ps), time(bad.from.0)));
        }
        let (from, gap) = found.gap;
        if i128::from(gap) * SCALE > bounds.high {
            let (gap, from) = (time(gap), time(from.0));
            return fail(format!("no rising edge for {gap} after {from}"));
        }
        if let Some(why) = found.doubt {
            return unsure(why);
        }
        let all = || found.cycles.iter().map(|c| c.ps);
        match (all().min(), all().max()) {
            (Some(min), Some(max)) => pass(format!(
                "{} periods of {} to {}",
                found.cycles.len(),
                time(min),
                time(max)
            )),
            _ => unsure("no whole period in the interval"),
        }
    }

    /// The mean over all whole cycles. A silence of more than two periods fails, because the
    /// mean would not show that the signal stopped.
    fn frequency(&mut self, c: &FrequencyCheck) -> Found {
        /// Millihertz times picoseconds in one cycle.
        const CYCLE: i128 = 1_000_000_000_000_000;
        let bounds = Bounds::new(c.equals, c.tolerance);
        let found = self.cycles(&c.signal, &c.between);
        let (from, gap) = found.gap;
        if i128::from(gap).saturating_mul(bounds.low) > 2 * CYCLE * SCALE {
            let (gap, from) = (time(gap), time(from.0));
            return fail(format!("no rising edge for {gap} after {from}"));
        }
        if let Some(why) = found.doubt {
            return unsure(why);
        }
        let n = found.cycles.len() as i128;
        let total: i128 = found.cycles.iter().map(|c| i128::from(c.ps)).sum();
        if total == 0 {
            return unsure("no whole cycle in the interval");
        }
        let mean = u64::try_from(n * CYCLE / total).unwrap_or(u64::MAX);
        let text = format!("{} over {n} cycles", Frequency(mean));
        let scaled = n * CYCLE * SCALE;
        if scaled >= bounds.low.saturating_mul(total) && scaled <= bounds.high.saturating_mul(total)
        {
            pass(text)
        } else {
            fail(text)
        }
    }

    /// High time over all whole cycles.
    fn duty(&mut self, c: &Duty) -> Found {
        let bounds = Bounds::new(c.equals, Tolerance::Absolute(c.tolerance));
        let found = self.cycles(&c.signal, &c.between);
        if let Some(why) = found.doubt {
            return unsure(why);
        }
        let total: i128 = found.cycles.iter().map(|c| i128::from(c.ps)).sum();
        let high: i128 = found.cycles.iter().map(|c| i128::from(c.high_ps)).sum();
        let longest = found.cycles.iter().map(|c| c.ps).max().unwrap_or(0);
        if total == 0 {
            return unsure("no whole cycle in the interval");
        }
        let (from, gap) = found.gap;
        if gap / 2 > longest {
            let (gap, from) = (time(gap), time(from.0));
            return unsure(format!("no rising edge for {gap} after {from}"));
        }
        let ppm = high * SCALE / total;
        let mean = Percent(u32::try_from(ppm).unwrap_or(u32::MAX));
        let text = format!("{mean} over {} cycles", found.cycles.len());
        // Both sides are in parts per million, times SCALE, times the total.
        let scaled = high * SCALE * SCALE;
        if scaled >= bounds.low * total && scaled <= bounds.high * total {
            pass(text)
        } else {
            fail(text)
        }
    }

    fn response(&mut self, c: &Response) -> (String, Found) {
        let target = match (c.becomes, c.edge) {
            (Some(e), _) => format!("{} is {}", c.signal, describe(e)),
            (None, kind) => {
                let kind = kind.unwrap_or(EdgeKind::Any);
                format!("{} has a {kind} edge", c.signal)
            }
        };
        let from = c.not_before.map_or(String::new(), |t| format!("{t} to "));
        let stays = c
            .stays_until
            .map_or(String::new(), |t| format!(" and stays so until {t}"));
        let expect = |after: String| format!("{target} {from}{} after {after}{stays}", c.within);
        match &c.after {
            After::Stimulus(id) => (
                expect(id.clone()),
                (Verdict::Error, "the stimulus was not resolved".into()),
            ),
            After::Time(t) => (expect(t.to_string()), self.respond(c, SimTime(t.0), None)),
            After::Edge(e) => {
                let text = expect(format!(
                    "every {} edge of {} in {}",
                    e.edge, e.signal, e.between
                ));
                let runs = self.wave(&e.signal).runs(span(&e.between));
                let edges = Run::edges(&runs, e.edge);
                let mut worst: Option<Found> = None;
                for r in &edges {
                    self.show(&e.signal, r.point);
                    let own = r.point.filter(|_| e.signal == c.signal);
                    let found = self.respond(c, r.span.from, own);
                    if worst.as_ref().is_none_or(|w| found.0 > w.0) {
                        worst = Some(found);
                    }
                }
                let n = edges.len();
                let found = match (worst, doubt(&runs)) {
                    (Some((Verdict::Fail, text)), _) => fail(text),
                    (_, Some(why)) => unsure(format!("{}: {why}", e.signal)),
                    (None, None) => unsure("the trigger edge never came"),
                    (Some((Verdict::Pass, _)), None) => pass(format!("all {n} edges answered")),
                    (Some(other), None) => other,
                };
                (text, found)
            }
        }
    }

    /// The response to one trigger. `own` is the trigger itself, when it is on the same signal.
    fn respond(&mut self, c: &Response, start: SimTime, own: Option<usize>) -> Found {
        let at = |t: SimTime| time(t.0.saturating_sub(start.0));
        let deadline = SimTime(start.0.saturating_add(c.within.0));
        let window = Span::new(start, SimTime(deadline.0.saturating_add(1)));
        let earliest = start.0.saturating_add(c.not_before.map_or(0, |t| t.0));
        let wave = self.wave(&c.signal);
        let late = |t: Time| format!("no response within {} after {t}", c.within);
        let (first, open) = if let Some(want) = c.becomes {
            let states = wave.states(window);
            let matches = |s: &(_, _, _)| matches!(compare(s.1, want, None), Match::Yes);
            let open = states.iter().find_map(|s| match compare(s.1, want, None) {
                Match::Open(why) => Some((s.0, why)),
                _ => None,
            });
            let first = if let Some(until) = c.stays_until {
                let rest = Span::new(deadline, SimTime(until.0));
                let found = self.throughout(&c.signal, rest, want, None);
                if found.0 != Verdict::Pass {
                    return found;
                }
                // The response is the last time the level was reached.
                let last = states
                    .iter()
                    .rposition(|s| !matches(s))
                    .map_or(0, |i| i + 1);
                states.get(last).map(|s| (s.0, s.2))
            } else {
                states.iter().find(|s| matches(s)).map(|s| (s.0, s.2))
            };
            (first, open)
        } else {
            let runs = wave.runs(window);
            let edges = Run::edges(&runs, c.edge.unwrap_or(EdgeKind::Any));
            let first = edges.iter().find(|r| own.is_none() || r.point != own);
            let open = Run::doubt(&runs).map(|d| (d.at, format!("the level is {}", d.level)));
            (first.map(|r| (r.span.from, r.point)), open)
        };
        match (first, open) {
            // An unknown level before the first response may hide an earlier one.
            (first, Some((t, why))) if first.is_none_or(|f| t < f.0 && c.not_before.is_some()) => {
                unsure(format!("{why} {} after {}", at(t), time(start.0)))
            }
            (None, _) => {
                self.show(&c.signal, wave.state_at(deadline).1);
                fail(late(time(start.0)))
            }
            (Some((t, point)), _) => {
                self.show(&c.signal, point);
                let text = format!("{} after {}", at(t), time(start.0));
                if t.0 < earliest {
                    fail(text)
                } else {
                    pass(text)
                }
            }
        }
    }

    fn never_together(&mut self, c: &NeverTogether) -> Found {
        let level = Level::Known(high(c.level));
        let runs: Vec<_> = c
            .signals
            .iter()
            .map(|s| self.wave(s).runs(span(&c.between)))
            .collect();
        // HighZ is not the level, so only an unknown one leaves the question open.
        let maybe = |l: Level| l == level || !matches!(l, Level::Known(_) | Level::HighZ);
        let mut open = None;
        for i in 0..runs.len() {
            for j in i + 1..runs.len() {
                let (mut a, mut b) = (0, 0);
                while let (Some(x), Some(y)) = (runs[i].get(a), runs[j].get(b)) {
                    let from = x.span.from.max(y.span.from);
                    let overlap = from < x.span.to.min(y.span.to);
                    if overlap && maybe(x.level) && maybe(y.level) {
                        let names = format!("{} and {}", c.signals[i], c.signals[j]);
                        if x.level == level && y.level == level {
                            self.show(&c.signals[i], x.point);
                            self.show(&c.signals[j], y.point);
                            return fail(format!("{names} at {}", time(from.0)));
                        }
                        open.get_or_insert(format!(
                            "{names} are {} and {} at {}",
                            x.level,
                            y.level,
                            time(from.0)
                        ));
                    }
                    if x.span.to <= y.span.to {
                        a += 1
                    } else {
                        b += 1
                    }
                }
            }
        }
        open.map_or_else(|| pass("never at once"), unsure)
    }

    /// Purpose: Compare the text on a UART pin with the expected lines.
    ///
    /// Other lines may come between them. A line counts only with its line feed.
    ///
    /// Reference: Req: SCN-009, SCN-013, SCN-014, plans/20261230_215228_e200-sim-parallel-build.md
    fn uart_text(&mut self, c: &UartText) -> Found {
        let runs = self.wave(&c.signal).runs(span(&c.between));
        let got = receive(&runs, c);
        if let Some((start, what)) = got.error {
            self.show(&c.signal, start.point);
            let at = time(start.span.from.0);
            return fail(format!("{what} in the character at {at}"));
        }
        let mut wanted = vec![];
        for line in &c.lines {
            match line.parse::<Pattern>() {
                Ok(p) => wanted.push(p),
                Err(why) => return (Verdict::Error, why.into()),
            }
        }
        let mut found = 0;
        let mut lines = vec![];
        for line in got.bytes.split_inclusive(|r| r.byte == b'\n') {
            let text: String = line.iter().map(|r| char::from(r.byte)).collect();
            let Some(text) = text.strip_suffix('\n') else {
                break;
            };
            let text = text.strip_suffix('\r').unwrap_or(text);
            if wanted.get(found).is_some_and(|p| p.fits(text)) {
                found += 1;
                self.show(&c.signal, line[0].start.point);
            }
            lines.push(text.to_owned());
        }
        let seen = format!(
            "{found} of {} expected lines among {}",
            wanted.len(),
            lines.len()
        );
        if let Some(why) = doubt(&runs) {
            return unsure(format!("{seen}, but {why}"));
        }
        match c.lines.get(found) {
            None => pass(seen),
            Some(next) => {
                let last = quoted(&lines[lines.len().saturating_sub(3)..]);
                let next = quoted(std::slice::from_ref(next));
                fail(format!("{seen}, {next} did not come. Last lines: {last}"))
            }
        }
    }

    fn can_frames(&mut self, c: &CanFrames) -> (String, Found) {
        let count = c.count.unwrap_or(Count { min: 1, max: None });
        let mut text = format!("{count} frames with id 0x{:X}", c.id);
        if let Some(d) = &c.data {
            text += &format!(" and data {}", hex(&d.0));
        }
        if let Some(m) = &c.mask {
            text += &format!(" under mask {}", hex(&m.0));
        }
        for (name, flag) in [("fd", c.fd), ("brs", c.brs), ("esi", c.esi)] {
            if let Some(on) = flag {
                text += &format!(" and {name} {on}");
            }
        }
        text += &format!(" on {} in {}", c.network, c.between);
        if let (Some(p), Some(t)) = (c.period, c.tolerance) {
            text += &format!(", each {p} ± {t} after the one before");
        }
        (text, self.frames(c, count))
    }

    fn frames(&mut self, c: &CanFrames, count: Count) -> Found {
        let within = span(&c.between);
        let Some(all) = self.record.frames.get(&c.network) else {
            return unsure("the network was not observed");
        };
        let same_id = |f: &&CanFrame| {
            f.time >= within.from
                && f.time < within.to
                && f.time < self.record.end
                && f.id == c.id
                && f.extended == c.extended.unwrap_or(false)
        };
        let fits = |f: &&CanFrame| {
            let flags = [(c.fd, f.fd), (c.brs, f.brs), (c.esi, f.esi)];
            flags.iter().all(|(want, is)| want.is_none_or(|w| w == *is))
                && c.data
                    .as_ref()
                    .is_none_or(|d| masked(f, &d.0, c.mask.as_ref()))
        };
        let with_id: Vec<_> = all.iter().filter(same_id).collect();
        let found: Vec<_> = with_id.iter().copied().filter(fits).collect();
        // Without a match, the other frames with this identifier show what came instead.
        let shown = if found.is_empty() { &with_id } else { &found };
        let items = shown.iter().map(|f| EvidenceItem::frame(&c.network, f));
        self.evidence.extend(items);
        let n = found.len() as u64;
        let others = with_id.len() as u64 - n;
        let flags = c.fd.or(c.brs).or(c.esi).map_or("", |_| " or flags");
        let seen = format!("{n} frames, {others} more with other data{flags}");
        if count.max.is_some_and(|max| n > max) {
            return fail(seen);
        }
        if let (Some(period), Some(tolerance)) = (c.period, c.tolerance) {
            let bounds = Bounds::new(period, tolerance);
            let steps = found
                .windows(2)
                .map(|w| (w[0].time, Span::new(w[0].time, w[1].time).ps()));
            for (at, ps) in steps {
                if !bounds.contains(time(ps)) {
                    return fail(format!("{} between frames at {}", time(ps), time(at.0)));
                }
            }
            let known_to = within.to.min(self.record.end);
            let first = found.first().map_or(known_to, |f| f.time);
            let last = found.last().map_or(within.from, |f| f.time);
            for (from, to) in [(within.from, first), (last, known_to)] {
                let ps = Span::new(from, to).ps();
                if i128::from(ps) * SCALE > bounds.high {
                    return fail(format!("no frame for {} after {}", time(ps), time(from.0)));
                }
            }
        }
        if within.to > self.record.end {
            let end = time(self.record.end.0);
            return unsure(format!("{seen}, but the run ended at {end}"));
        }
        if n < count.min {
            return fail(seen);
        }
        if c.period.is_some() && n < 2 {
            return unsure(format!("{seen}, too few for a period"));
        }
        pass(seen)
    }
}

fn fits(kind: EdgeKind, rising: bool) -> bool {
    match kind {
        EdgeKind::Rising => rising,
        EdgeKind::Falling => !rising,
        EdgeKind::Any => true,
    }
}

fn masked(frame: &CanFrame, data: &[u8], mask: Option<&HexBytes>) -> bool {
    let bits = |i: usize| mask.map_or(0xFF, |m| m.0.get(i).copied().unwrap_or(0));
    !frame.remote
        && frame.data.len() == data.len()
        && frame
            .data
            .iter()
            .zip(data)
            .enumerate()
            .all(|(i, (a, b))| (a ^ b) & bits(i) == 0)
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
