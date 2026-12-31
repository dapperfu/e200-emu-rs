//! Results for people, tools and continuous integration.

use crate::format::{Check, Scenario};
use crate::plan::ScenarioError;
use serde::Serialize;
use sim_kernel::SimTime;
use sim_mcu::control::CanFrame;
use sim_trace::{Evidence, Level, State, Trace, hex};
use std::fmt::{self, Write};

/// Most evidence items kept for one assertion: half from the start and half from the end.
const MAX_EVIDENCE: usize = 32;

/// In order of severity. The verdict of a run is the most severe one in it.
///
/// Reference: Req: SCN-017, SAFE-009, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Pass,
    /// The observations do not decide the assertion.
    Inconclusive,
    Fail,
    /// The test itself did not work.
    Error,
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Verdict::Pass => "pass",
            Verdict::Inconclusive => "inconclusive",
            Verdict::Fail => "fail",
            Verdict::Error => "error",
        })
    }
}

/// An observation that led to a verdict: a captured change or a CAN frame.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EvidenceItem {
    pub source: String,
    pub time_ps: String,
    /// Absent for the initial state of a channel and for a CAN frame.
    pub seq: Option<String>,
    pub value: String,
}

impl EvidenceItem {
    pub(crate) fn edge(
        source: &str,
        time: SimTime,
        seq: Option<u64>,
        state: Option<State>,
    ) -> Self {
        let level = Level::of(state);
        let volts = state.and_then(|s| s.microvolts);
        EvidenceItem {
            source: source.into(),
            time_ps: time.0.to_string(),
            seq: seq.map(|s| s.to_string()),
            value: volts.map_or(level.to_string(), |v| crate::Volts(v).to_string()),
        }
    }
    pub(crate) fn frame(network: &str, f: &CanFrame) -> Self {
        let id = if f.extended {
            format!("{:08X}", f.id)
        } else {
            format!("{:03X}", f.id)
        };
        // As in the log format of can-utils: `##` and a digit with BRS as bit 0 and ESI as bit 1.
        let mark = match (f.fd, f.remote) {
            (true, _) => format!("#{}", u8::from(f.brs) | u8::from(f.esi) << 1),
            (_, true) => "R".into(),
            _ => String::new(),
        };
        EvidenceItem {
            source: format!("{network} from {}", f.source),
            time_ps: f.time.0.to_string(),
            seq: None,
            value: format!("{id}#{mark}{}", hex(&f.data)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AssertionResult {
    pub id: String,
    pub requirements: Vec<String>,
    pub check: String,
    pub verdict: Verdict,
    pub expected: String,
    pub observed: String,
    pub evidence: Vec<EvidenceItem>,
    pub evidence_omitted: usize,
}

/// How the run itself ended. Only a run that reached its duration passes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Completion {
    pub verdict: Verdict,
    pub reason: String,
    pub end_time_ps: String,
}

/// A time at which drivers began to fight on a captured channel (SAFE-004).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Contention {
    pub channel: String,
    pub time_ps: String,
}

/// Resets of one kind and cause. A pin shows a reset as a glitch only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Resets {
    pub device: String,
    pub kind: String,
    pub cause: String,
    pub count: String,
    pub first_ps: String,
    pub last_ps: String,
}

impl From<&sim_mcu::control::ResetCount> for Resets {
    fn from(r: &sim_mcu::control::ResetCount) -> Self {
        Resets {
            device: r.device.clone(),
            kind: r.kind.clone(),
            cause: r.cause.clone(),
            count: r.count.to_string(),
            first_ps: r.first.0.to_string(),
            last_ps: r.last.0.to_string(),
        }
    }
}

/// A memory cell that a stimulus made faulty (MEM-012, SAFE-002).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FaultyCell {
    pub time_ps: String,
    pub device: String,
    pub address: u32,
    pub wrong_bits: u8,
}

impl From<&sim_mcu::control::CellFault> for FaultyCell {
    fn from(f: &sim_mcu::control::CellFault) -> Self {
        FaultyCell {
            time_ps: f.time.0.to_string(),
            device: f.device.clone(),
            address: f.address,
            wrong_bits: f.wrong_bits,
        }
    }
}

/// A fault that a stimulus put into a core, with what became of it (SAFE-012).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CoreFaultResult {
    pub id: String,
    pub device: String,
    /// `main` or `checker`.
    pub core: &'static str,
    pub target: String,
    pub mask: String,
    pub mode: &'static str,
    pub time_ps: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub began_ps: Option<String>,
    pub outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detected: Option<Detection>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Detection {
    pub time_ps: String,
    /// Instructions of core 0 since the fault began.
    pub instructions: String,
    pub cause: String,
}

/// Reference: Req: SAFE-012, SCN-023, plans/20261231_155226_lockstep-and-fault-injection.md
impl From<&sim_mcu::control::CoreFaultRecord> for CoreFaultResult {
    fn from(f: &sim_mcu::control::CoreFaultRecord) -> Self {
        use sim_mcu::control::{CoreFaultMode::*, CoreFaultOutcome::*, CoreSide::*};
        CoreFaultResult {
            id: f.name.clone(),
            device: f.device.clone(),
            core: match f.fault.side {
                Main => "main",
                Checker => "checker",
            },
            target: f.fault.target.to_string(),
            mask: format!("0x{:X}", f.fault.mask),
            mode: match f.fault.mode {
                Flip => "flip",
                StuckHigh => "stuck_high",
                StuckLow => "stuck_low",
            },
            time_ps: f.time.0.to_string(),
            began_ps: f.began.map(|t| t.0.to_string()),
            outcome: match f.outcome {
                Waiting => "waiting",
                NotCompared => "not_compared",
                NoEffect => "no_effect",
                Hidden => "hidden",
                Detected { .. } => "detected",
            },
            detected: match &f.outcome {
                Detected {
                    time,
                    instructions,
                    cause,
                } => Some(Detection {
                    time_ps: time.0.to_string(),
                    instructions: instructions.to_string(),
                    cause: cause.clone(),
                }),
                _ => None,
            },
        }
    }
}

/// The result of one scenario.
#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub format: &'static str,
    pub schema: u32,
    pub name: String,
    pub verdict: Verdict,
    pub completion: Completion,
    pub assertions: Vec<AssertionResult>,
    pub contention: Vec<Contention>,
    /// Changes that the simulator dropped before the runner read them.
    pub lost_edges: String,
    pub resets: Vec<Resets>,
    /// Absent in a run without such a fault.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub memory_cell_faults: Vec<FaultyCell>,
    /// Absent in a run without such a fault.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub core_faults: Vec<CoreFaultResult>,
    /// Absent when the scenario was refused.
    pub evidence: Option<Evidence>,
    /// The recorded signals, for [`Report::to_vcd`] and the exports of `sim-trace`.
    #[serde(skip)]
    pub trace: Trace,
}

impl Report {
    /// A report of a scenario that did not run.
    pub(crate) fn refused(name: &str, scenario: Option<&Scenario>, reason: String) -> Self {
        let assertions = scenario.into_iter().flat_map(|s| &s.assertions);
        let not_run = |a: &serde_saphyr::Spanned<crate::Assertion>| AssertionResult {
            id: a.value.id.clone(),
            requirements: a.value.requirements.clone(),
            check: a.value.kind.name().into(),
            verdict: Verdict::Error,
            expected: String::new(),
            observed: "not evaluated".into(),
            evidence: vec![],
            evidence_omitted: 0,
        };
        Report {
            format: "e200-sim-result",
            schema: 1,
            name: scenario.map_or(name, |s| &s.name).into(),
            verdict: Verdict::Error,
            completion: Completion {
                verdict: Verdict::Error,
                reason,
                end_time_ps: "0".into(),
            },
            resets: vec![],
            memory_cell_faults: vec![],
            core_faults: vec![],
            assertions: assertions.map(not_run).collect(),
            contention: vec![],
            lost_edges: "0".into(),
            evidence: None,
            trace: Trace::default(),
        }
    }

    pub(crate) fn invalid(
        name: &str,
        scenario: Option<&Scenario>,
        errors: &[ScenarioError],
    ) -> Self {
        let lines: Vec<_> = errors.iter().map(ToString::to_string).collect();
        Self::refused(name, scenario, lines.join("\n"))
    }

    pub fn to_json(&self) -> String {
        // The report holds only strings, numbers and lists of them, which always serialize.
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }

    pub fn to_vcd(&self) -> String {
        sim_trace::to_vcd(&self.trace, concat!("e200-sim ", env!("CARGO_PKG_VERSION")))
    }
}

pub(crate) fn result(
    id: &str,
    requirements: &[String],
    check: &Check,
    outcome: crate::check::Outcome,
) -> AssertionResult {
    let mut evidence = outcome.evidence;
    let omitted = evidence.len().saturating_sub(MAX_EVIDENCE);
    if omitted > 0 {
        evidence.drain(MAX_EVIDENCE / 2..MAX_EVIDENCE / 2 + omitted);
    }
    AssertionResult {
        id: id.into(),
        requirements: requirements.to_vec(),
        check: check.name().into(),
        verdict: outcome.verdict,
        expected: outcome.expected,
        observed: outcome.observed,
        evidence,
        evidence_omitted: omitted,
    }
}

/// Escapes text for XML 1.0, which has no form for most control characters.
fn xml(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '"' => out += "&quot;",
            '\n' | '\t' | '\r' => {
                let _ = write!(out, "&#{};", u32::from(c));
            }
            c if c < ' ' || matches!(c, '\u{FFFE}' | '\u{FFFF}') => out.push('\u{FFFD}'),
            c => out.push(c),
        }
    }
    out
}

fn case(out: &mut String, suite: &str, name: &str, verdict: Verdict, message: &str) {
    let _ = write!(
        out,
        "    <testcase classname=\"{}\" name=\"{}\"",
        xml(suite),
        xml(name)
    );
    let element = match verdict {
        Verdict::Pass => {
            *out += "/>\n";
            return;
        }
        Verdict::Fail => "failure",
        // JUnit has no undecided state. `skipped` would look like success.
        Verdict::Inconclusive | Verdict::Error => "error",
    };
    let _ = writeln!(
        out,
        ">\n      <{element} type=\"{verdict}\" message=\"{}\"/>\n    </testcase>",
        xml(message)
    );
}

/// JUnit XML with one suite per scenario. The test case `run` tells whether the run completed.
///
/// Purpose: Let continuous integration count every result that is not a pass as a problem.
/// Reference: Req: SCN-020, SAFE-009, plans/20261230_215228_e200-sim-parallel-build.md
pub fn to_junit(reports: &[Report]) -> String {
    let mut out = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites>\n".to_owned();
    for r in reports {
        // An undecided run whose parts all pass, such as one without assertions, needs a reason.
        let parts = r.assertions.iter().map(|a| a.verdict);
        let worst = parts.fold(r.completion.verdict, Verdict::max);
        let run = if worst < r.verdict {
            r.verdict
        } else {
            r.completion.verdict
        };
        let verdicts: Vec<_> = r
            .assertions
            .iter()
            .map(|a| a.verdict)
            .chain([run])
            .collect();
        let failures = verdicts.iter().filter(|v| **v == Verdict::Fail).count();
        let passed = verdicts.iter().filter(|v| **v == Verdict::Pass).count();
        let _ = writeln!(
            out,
            "  <testsuite name=\"{}\" tests=\"{}\" failures=\"{failures}\" errors=\"{}\" skipped=\"0\">",
            xml(&r.name),
            verdicts.len(),
            verdicts.len() - failures - passed
        );
        case(&mut out, &r.name, "run", run, &r.completion.reason);
        for a in &r.assertions {
            let message = format!("expected: {}. observed: {}", a.expected, a.observed);
            case(&mut out, &r.name, &a.id, a.verdict, &message);
        }
        out += "  </testsuite>\n";
    }
    out + "</testsuites>\n"
}
