//! Random valid instructions from the instruction inventory.
//!
//! Reference: Req: QUAL-012, QUAL-013, plans/20261230_215228_e200-sim-parallel-build.md

use crate::random::Random;
use e200_isa::{CoreProfile, INSNS, InsnDef};

/// Forms that a single step cannot compare, by the start of their mnemonic.
pub const EXCLUDED: &[(&str, &str)] = &[
    ("wait", "stops both cores until an interrupt"),
    ("dnh", "halts for a debugger"),
    ("e_dn", "halts for a debugger"),
    ("se_dnh", "halts for a debugger"),
    ("mfspr", "SPR contents belong to the core tests"),
    ("mtspr", "SPR contents belong to the core tests"),
    ("mfdcr", "device registers"),
    ("mtdcr", "device registers"),
    ("mfpmr", "performance counters depend on time"),
    ("mtpmr", "performance counters depend on time"),
    ("tlb", "needs translation set up by the test"),
    ("mpu", "needs protection set up by the test"),
    ("dcb", "QEMU has no cache contents"),
    ("icb", "QEMU has no cache contents"),
];

/// Implemented forms of the profile without those whose mnemonic starts with an `excluded` text.
pub fn forms(profile: &CoreProfile, vle: bool, excluded: &[(&str, &str)]) -> Vec<&'static InsnDef> {
    let left_out = |d: &InsnDef| excluded.iter().any(|(m, _)| d.mnemonic.starts_with(m));
    INSNS
        .iter()
        .filter(|d| if vle { d.vle } else { d.booke })
        .filter(|d| d.requires.iter().all(|f| profile.has(*f)))
        .filter(|d| d.handler.is_some() && !left_out(d))
        .collect()
}

/// A random encoding of `def`. Bits that hardware ignores are set in a few cases.
pub fn encoding(def: &InsnDef, random: &mut Random) -> u32 {
    let all = u32::MAX >> (32 - u32::from(def.width));
    let mut free = all & !def.mask;
    if !random.one_in(16) {
        free &= !def.reserved;
    }
    def.value | random.word() & free
}
