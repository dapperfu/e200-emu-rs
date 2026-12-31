//! The parts of the browser build that other crates provide.
//!
//! Purpose: Keep every connection to the device model, the ELF reader, the scenario engine and
//! the trace writer in one place, so that swapping one in changes only this file.
//! Reference: Req: WEB-001, API-002, plans/20261230_215228_e200-sim-parallel-build.md

use serde::Serialize;
use sim_board::definition::{
    Board, PACKAGES, devkit_mpc5744p, devkit_mpc5748g_rev_b, devkit_mpc5748g_rev_d,
};
use sim_mcu::control::*;
use sim_mcu::definition::DefinitionError;
use std::fmt::Write as _;

/// A program with the debug information the views need.
#[derive(Clone, Debug, Default)]
pub struct Program {
    pub image: Image,
    pub symbols: Vec<Symbol>,
    /// Rows of the line table, sorted by address. Empty without DWARF.
    pub lines: Vec<Line>,
    /// Source text by file name, where it comes with the program.
    pub sources: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Symbol {
    pub address: u32,
    pub size: u32,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Line {
    pub address: u32,
    pub file: String,
    pub line: u32,
}

impl Program {
    /// The symbol that covers an address.
    pub fn symbol(&self, address: u32) -> Option<&Symbol> {
        let covers = |s: &&Symbol| address.wrapping_sub(s.address) < s.size;
        self.symbols.iter().find(covers)
    }

    /// The source lines of several addresses, so that debug information is opened only once.
    pub fn source_lines(&self, addresses: &[u32]) -> Vec<Option<Line>> {
        let one = |a: &u32| {
            let after = self.lines.partition_point(|l| l.address <= *a);
            self.lines.get(after.checked_sub(1)?).cloned()
        };
        addresses.iter().map(one).collect()
    }

    pub fn has_lines(&self) -> bool {
        !self.lines.is_empty()
    }

    pub fn source_text(&self, file: &str) -> Option<&str> {
        let found = self.sources.iter().find(|s| s.0 == file);
        found.map(|s| s.1.as_str())
    }
}

/// A finding of the scenario checker. `line` counts from 1 and is 0 when it is not known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub line: usize,
    pub message: String,
}

/// The result of one scenario assertion. `verdict` is `pass`, `fail`, `unsupported` or
/// `inconclusive`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Outcome {
    pub name: String,
    pub verdict: String,
    pub detail: String,
}

fn missing<T>(what: &str) -> Control<T> {
    Err(ControlError::Unsupported {
        message: format!("this build has no {what}"),
    })
}

/// What this build lacks, for the page to show before a user tries it.
pub fn gaps() -> Vec<&'static str> {
    vec![
        "device model: only the scripted demo can run",
        "ELF and DWARF reader",
        "scenario engine",
    ]
}

/// Creates a simulation of a real device.
pub fn build(_config: SimConfig) -> Control<Box<dyn SimControl>> {
    missing("device model. Only the scripted demo can run")
}

pub fn load_elf(_bytes: &[u8]) -> Control<Program> {
    missing("ELF reader")
}

pub fn check_scenario(_text: &str) -> Control<Vec<Problem>> {
    missing("scenario engine, so the text was not checked")
}

pub fn run_scenario(_sim: &mut dyn SimControl, _text: &str) -> Control<Vec<Outcome>> {
    missing("scenario engine")
}

/// The boards a user can select, as `(name, loader)`.
#[allow(clippy::type_complexity)]
pub const BOARDS: [(&str, fn() -> Result<Board, Vec<DefinitionError>>); 3] = [
    ("DEVKIT-MPC5744P Rev E1", devkit_mpc5744p),
    ("DEVKIT-MPC5748G Rev B", devkit_mpc5748g_rev_b),
    ("DEVKIT-MPC5748G Rev D", devkit_mpc5748g_rev_d),
];

pub fn packages() -> &'static [&'static str] {
    &PACKAGES
}

/// Writes captured edges as a VCD file with a 1 ps timescale.
///
/// Constraints: VCD has no value for contention or voltage on a wire. A net in contention is `x`,
/// and a voltage is a second variable of type real.
/// Reference: Req: WEB-014, plans/20261230_215228_e200-sim-parallel-build.md
pub fn vcd(channels: &[String], edges: &[Edge], analog: &[bool]) -> String {
    let mut out = String::from("$timescale 1 ps $end\n$scope module e200_sim $end\n");
    for (i, name) in channels.iter().enumerate() {
        let name: String = name
            .chars()
            .map(|c| if c.is_ascii_graphic() { c } else { '_' })
            .collect();
        let _ = writeln!(out, "$var wire 1 d{i} {name} $end");
        if analog.get(i) == Some(&true) {
            let _ = writeln!(out, "$var real 64 a{i} {name}.volts $end");
        }
    }
    out.push_str("$upscope $end\n$enddefinitions $end\n");
    let mut last = None;
    for e in edges {
        if last != Some(e.time) {
            let _ = writeln!(out, "#{}", e.time.0);
            last = Some(e.time);
        }
        let level = match e.logic {
            _ if e.contention => 'x',
            sim_nets::Logic::Low => '0',
            sim_nets::Logic::High => '1',
            sim_nets::Logic::HighZ => 'z',
            sim_nets::Logic::Unknown => 'x',
        };
        let _ = writeln!(out, "{level}d{}", e.channel);
        if let Some(uv) = e.microvolts {
            let (sign, uv) = (if uv < 0 { "-" } else { "" }, uv.unsigned_abs());
            let _ = writeln!(
                out,
                "r{sign}{}.{:06} a{}",
                uv / 1_000_000,
                uv % 1_000_000,
                e.channel
            );
        }
    }
    out
}
