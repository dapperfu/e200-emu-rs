//! Verifies QUAL-012: random and changed inputs neither panic nor hang the parsers and the core.

use e200_verify::{fuzz, repo};

#[test]
fn changed_inputs_do_not_panic() {
    for t in &fuzz::TARGETS {
        // Debug builds are slow, so this only shows that every target works. See
        // `e200-verify fuzz` for longer runs.
        let (inputs, failures) =
            fuzz::campaign(&repo::root(), t, 1, fuzz::Until::Inputs(20)).expect("seeds");
        assert!(inputs >= 20 && failures.is_empty(), "{failures:?}");
    }
}

/// Without this, the targets could stop at the first check of each parser.
#[test]
fn the_seeds_are_valid() {
    let read = |f: &str| std::fs::read(repo::root().join(f)).expect("seed");
    let elf = read("crates/e200-debug/tests/data/inline.elf");
    let firmware = e200_debug::Firmware::parse(&elf).expect("ELF");
    assert!(firmware.has_debug_info());
    for f in ["blink5", "buttons-pot-can", "pwm-fault-shutdown"] {
        let text = String::from_utf8(read(&format!("scenarios/{f}.yaml"))).expect("text");
        let scenario = sim_scenario::Scenario::parse(&text).expect("scenario");
        scenario.plan().expect("plan");
    }
}
