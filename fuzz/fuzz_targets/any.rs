//! One binary for all targets. `E200_FUZZ_TARGET` names the target.
//!
//! Reference: Req: QUAL-012, plans/20261230_215228_e200-sim-parallel-build.md
#![no_main]

use e200_verify::fuzz::{TARGETS, Target};
use libfuzzer_sys::fuzz_target;
use std::sync::LazyLock;

static TARGET: LazyLock<&'static Target> = LazyLock::new(|| {
    let name = std::env::var("E200_FUZZ_TARGET").unwrap_or_default();
    let names: Vec<_> = TARGETS.iter().map(|t| t.name).collect();
    let found = TARGETS.iter().find(|t| t.name == name);
    found.unwrap_or_else(|| panic!("set E200_FUZZ_TARGET to one of {names:?}"))
});

fuzz_target!(|data: &[u8]| (TARGET.run)(data));
