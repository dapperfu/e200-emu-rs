use crate::model::Model;
use e200_isa::{CoreProfile, Flow};
use serde::{Deserialize, Serialize};

/// How instruction cost is counted.
///
/// Reference: Req: MODE-006, MODE-007, MODE-008, MODE-009, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimingMode {
    /// One cycle for each instruction and each interrupt entry. No wait states.
    #[default]
    Functional,
    /// Core manual latency plus bus wait states. Pipelining and dual issue are not modeled.
    InstructionTimed,
    /// Not available. `Core::new` refuses it.
    CycleAccurate,
}

/// What a result obtained in a timing mode can be used for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fidelity {
    Unavailable,
    /// Deterministic order only. The cycle count has no hardware meaning.
    Nominal,
    /// From manual latencies, not compared with hardware.
    Unqualified,
}

impl TimingMode {
    pub fn fidelity(self) -> Fidelity {
        match self {
            TimingMode::Functional => Fidelity::Nominal,
            TimingMode::InstructionTimed => Fidelity::Unqualified,
            TimingMode::CycleAccurate => Fidelity::Unavailable,
        }
    }
}

/// Latencies of one core in cycles. A data-dependent latency uses its documented maximum, so
/// a branch is mispredicted when taken and correctly predicted when not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Latency {
    mul: u32,
    div: u32,
    taken: u32,
    not_taken: u32,
    access: u32,
    multiple: u32,
    /// Words that load and store multiple move in one cycle.
    words_per_cycle: u32,
    msr: u32,
    /// Debug, cache and protection SPRs.
    spr_slow: u32,
    ret: u32,
    sc: u32,
    trap: u32,
    isync: u32,
    fpu: u32,
    fpu_div: u32,
    fpu_sqrt: u32,
    simd_mul: u32,
}

#[rustfmt::skip]
const Z0: Latency = Latency { mul: 4, div: 34, taken: 2, not_taken: 1, access: 1, multiple: 1, words_per_cycle: 1, msr: 2, spr_slow: 2, ret: 3, sc: 3, trap: 3, isync: 3, fpu: 1, fpu_div: 1, fpu_sqrt: 1, simd_mul: 1 };
const Z1: Latency = Latency {
    mul: 1,
    div: 16,
    ..Z0
};
#[rustfmt::skip]
const Z3: Latency = Latency { words_per_cycle: 2, spr_slow: 3, fpu_div: 12, ..Z1 };
#[rustfmt::skip]
const Z6: Latency = Latency { mul: 3, div: 16, taken: 3, not_taken: 3, access: 3, multiple: 3, words_per_cycle: 2, msr: 4, spr_slow: 3, ret: 4, sc: 4, trap: 4, isync: 3, fpu: 3, fpu_div: 12, fpu_sqrt: 1, simd_mul: 3 };
#[rustfmt::skip]
const Z4: Latency = Latency { mul: 2, div: 14, taken: 3, not_taken: 1, access: 2, multiple: 2, words_per_cycle: 2, msr: 3, spr_slow: 4, ret: 3, sc: 4, trap: 4, isync: 3, fpu: 2, fpu_div: 13, fpu_sqrt: 11, simd_mul: 2 };
const Z4_57: Latency = Latency { isync: 6, ..Z4 };
#[rustfmt::skip]
const Z2: Latency = Latency { mul: 4, div: 34, taken: 2, access: 1, ..Z4_57 };
#[rustfmt::skip]
const Z7: Latency = Latency { mul: 4, div: 15, taken: 6, not_taken: 1, access: 3, multiple: 3, words_per_cycle: 2, msr: 6, spr_slow: 4, ret: 6, sc: 4, trap: 4, isync: 6, fpu: 4, fpu_div: 13, fpu_sqrt: 15, simd_mul: 4 };

/// What the executed instruction did, as far as its cost depends on it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Work {
    pub words: u32,
    pub wait_states: u32,
    /// An access to a debug, cache or protection SPR.
    pub slow_spr: bool,
    /// A context synchronization, which refetches.
    pub refetch: bool,
}

/// Latency table of a profile.
///
/// Purpose: Give Instruction-timed mode its costs.
/// Assumptions: isync is not in the z0 and z1 tables, so the z3 value is used. The MPC57xx z7
/// cores use the z759 values, the closest core manual.
/// Reference: e200z0CORERM Rev. 0, table 4-2; e200z1CORERM Rev. 0, table 4-2; e200z3CORERM
/// Rev. 2, tables 6-3, 6-7 and 6-8; e200z6RM Rev. 0, tables 7-1 to 7-7; e200z4RM Rev. 0, tables
/// 4-4, 6-14 and 7-9; MPC5744PRM Rev. 6, 15.4; MPC5748GRM Rev. 7.1, 59.4 and 62.3;
/// e200z759n3CRM Rev. 2, tables 24, 25, 5-14 and 6-5
/// Reference: Req: MODE-008, plans/20261230_215228_e200-sim-parallel-build.md
pub fn latency(p: &CoreProfile, m: Model) -> Latency {
    match (m, p.family) {
        (Model::Z0, _) => Z0,
        (Model::Z1, _) => Z1,
        (Model::Z3, _) => Z3,
        (Model::Z6, _) => Z6,
        (Model::Z4, _) => Z4,
        (Model::Mpc57xx, "e200z2") => Z2,
        (Model::Mpc57xx, "e200z4") => Z4_57,
        (Model::Z7 | Model::Mpc57xx, _) => Z7,
    }
}

impl Latency {
    /// Cost of one instruction. `key` is `InsnDef::timing`; a key without its own latency
    /// costs one cycle.
    pub fn cycles(&self, key: &str, flow: Flow, w: Work) -> u32 {
        let base = match key {
            "mul" => self.mul,
            "div" => self.div,
            "branch" if matches!(flow, Flow::Branch(_)) => self.taken,
            "branch" => self.not_taken,
            "load" | "store" | "reserve" | "spe_load" | "spe_store" => self.access,
            "multiple" => self.multiple + w.words.div_ceil(self.words_per_cycle),
            "msr" => self.msr,
            "spr" if w.slow_spr => self.spr_slow,
            "dcr" | "tlb" => self.spr_slow,
            "return" => self.ret,
            "trap" => self.trap,
            "sync" if w.refetch => self.isync,
            "efpu" => self.fpu,
            "efpu_div" => self.fpu_div,
            "efpu_sqrt" => self.fpu_sqrt,
            "spe_mul" => self.simd_mul,
            "spe_div" => 32,
            // 4 to 14 cycles, like the integer divide (MPC5744PRM table 15-8).
            "lsp_div" => self.div,
            // No manual prints a latency for these. Their throughput is one per cycle, and
            // that is what they cost here (MPC5744PRM tables 15-13, 15-14 and 15-16).
            "lsp_mul" | "lsp_load" | "lsp_store" => 1,
            _ => 1,
        };
        base.saturating_add(w.wait_states)
    }
    /// Cost of an interrupt entry. The manuals give the sc latency, which is the same refetch.
    pub fn entry(&self) -> u32 {
        self.sc
    }
}
