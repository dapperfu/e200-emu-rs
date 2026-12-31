//! Declarative SIL scenarios: the file format, the runner and the results.
//!
//! The format and its semantics are described in `docs/scenarios.html`. This crate reads no files
//! and starts no simulation by itself. The caller supplies both through [`Resolver`] and
//! [`Factory`].
#![forbid(unsafe_code)]

mod check;
mod format;
mod plan;
mod report;
mod run;
mod uart;
mod units;

pub use format::*;
pub use plan::{Action, Plan, ScenarioError, Timed};
pub use report::{
    AssertionResult, Completion, Contention, EvidenceItem, FaultyCell, Report, Verdict, to_junit,
};
pub use run::{Factory, Resolver, run};
pub use units::{Frequency, Percent, Time, Tolerance, Volts};

/// The scenario format as a JSON Schema (draft 2020-12), for editors and other tools.
///
/// Reference: Req: FILE-002, FILE-003, plans/20261230_215228_e200-sim-parallel-build.md
pub const JSON_SCHEMA: &str = include_str!("../schema/scenario.schema.json");
