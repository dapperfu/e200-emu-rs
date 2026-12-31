//! Verifies ISA-006, ISA-008.
mod common;

use e200_isa::{INSNS, PROFILES, coverage};
use std::collections::BTreeSet;

#[test]
fn every_form_is_counted_once_per_profile() {
    let none = BTreeSet::new();
    for p in PROFILES {
        let r = coverage::report(p, &none);
        let total: usize = r
            .groups
            .values()
            .map(|c| c.verified + c.implemented + c.unsupported + c.not_applicable)
            .sum();
        assert_eq!(total, INSNS.len());
        assert!(r.groups.values().all(|c| c.verified == 0));
    }
}

/// The only base form that the emulator stops on. A new gap has to be added here on purpose.
#[test]
fn unsupported_base_forms_are_known() {
    let r = coverage::report(common::everything(), &BTreeSet::new());
    let base = |id: &&&str| {
        ["booke.", "vle16.", "vle32."]
            .iter()
            .any(|g| id.starts_with(g))
    };
    let gaps: Vec<_> = r.unsupported.iter().filter(base).collect();
    assert_eq!(gaps, [&"vle32.e_dni"]);
    assert!(r.to_string().contains("e_dni"));
}

#[test]
fn verified_needs_evidence() {
    let evidence = BTreeSet::from(["vle16.se_add", "vle32.e_dni"]);
    let r = coverage::report(common::everything(), &evidence);
    assert_eq!(r.groups["vle16"].verified, 1);
    // Evidence for a form without a handler does not count.
    assert_eq!(r.groups["vle32"].verified, 0);
}
