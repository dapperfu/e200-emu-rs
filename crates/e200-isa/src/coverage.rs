//! Instruction inventory coverage for each core profile.
//!
//! Purpose: Show which documented forms a profile has and which of them the emulator runs.
//! Reference: Req: ISA-006, ISA-008, plans/20261230_215228_e200-sim-parallel-build.md

use crate::{CoreProfile, INSNS, InsnDef};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    /// Implemented, and named in the test evidence that the caller supplied.
    Verified,
    Implemented,
    /// The profile has the form, but the emulator stops on it.
    Unsupported,
    /// The profile lacks a facility that the form needs.
    NotApplicable,
}

/// `verified` holds the ids of forms with passing qualification tests.
pub fn status(def: &InsnDef, profile: &CoreProfile, verified: &BTreeSet<&str>) -> Status {
    if !def.requires.iter().all(|f| profile.has(*f)) {
        Status::NotApplicable
    } else if def.handler.is_none() {
        Status::Unsupported
    } else if verified.contains(def.id) {
        Status::Verified
    } else {
        Status::Implemented
    }
}

/// The inventory group of a form: the part of its id before the first dot.
pub fn group(def: &InsnDef) -> &'static str {
    def.id.split('.').next().unwrap_or(def.id)
}

/// Categories and single instructions of the VLE opcode map (VLEPEM Rev. 0, Table B-3) that are
/// not in the inventory because no e200 core manual lists them. A core that meets one takes the
/// illegal instruction exception.
///
/// Reference: Req: ISA-006, ISA-008, plans/20261230_215228_e200-sim-parallel-build.md
pub const OUTSIDE_E200: &[(&str, &str)] = &[
    ("VEC", "AltiVec vector unit"),
    ("LIM", "legacy integer multiply-accumulate"),
    ("64", "64-bit implementations"),
    ("E.PD", "external process id"),
    ("E.PC", "processor control messages"),
    ("E.CI", "whole-cache invalidate by instruction"),
    ("E.CD", "cache debug reads"),
    ("mfocrf", "single-field CR move"),
    ("mtocrf", "single-field CR move"),
    ("popcntb", "population count"),
    ("mfdcrux", "user-mode DCR access"),
    ("mtdcrux", "user-mode DCR access"),
];

/// Why the inventory leaves out an instruction of the opcode map, if it does.
pub fn outside_e200(category: &str, mnemonic: &str) -> Option<&'static str> {
    OUTSIDE_E200
        .iter()
        .find(|(name, _)| *name == category || *name == mnemonic)
        .map(|(_, reason)| *reason)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub verified: usize,
    pub implemented: usize,
    pub unsupported: usize,
    pub not_applicable: usize,
}

#[derive(Clone, Debug)]
pub struct Report {
    pub profile: &'static str,
    pub groups: BTreeMap<&'static str, Counts>,
    /// Ids of the unsupported forms, in inventory order.
    pub unsupported: Vec<&'static str>,
}

/// Counts every inventory form once for `profile`.
pub fn report(profile: &CoreProfile, verified: &BTreeSet<&str>) -> Report {
    let mut r = Report {
        profile: profile.name,
        groups: BTreeMap::new(),
        unsupported: vec![],
    };
    for d in INSNS {
        let c = r.groups.entry(group(d)).or_default();
        match status(d, profile, verified) {
            Status::Verified => c.verified += 1,
            Status::Implemented => c.implemented += 1,
            Status::Unsupported => {
                c.unsupported += 1;
                r.unsupported.push(d.id);
            }
            Status::NotApplicable => c.not_applicable += 1,
        }
    }
    r
}

/// A Markdown table, followed by the unsupported forms.
impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "## {}\n", self.profile)?;
        writeln!(
            f,
            "| Group | Verified | Implemented | Unsupported | Not applicable |"
        )?;
        writeln!(f, "|---|---|---|---|---|")?;
        for (g, c) in &self.groups {
            writeln!(
                f,
                "| {g} | {} | {} | {} | {} |",
                c.verified, c.implemented, c.unsupported, c.not_applicable
            )?;
        }
        if !self.unsupported.is_empty() {
            writeln!(f, "\nUnsupported: {}", self.unsupported.join(", "))?;
        }
        Ok(())
    }
}
