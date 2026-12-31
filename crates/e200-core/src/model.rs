use e200_isa::{CoreProfile, Feature, msr};
use e200_memory::PageSizes;
use serde::{Deserialize, Serialize};

/// Cores that share one system register and exception model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Model {
    /// e200z0 and z0h: fixed vectors, no MMU, no timers.
    Z0,
    Z1,
    Z3,
    Z6,
    /// e200z4 with an MMU (z446n3).
    Z4,
    /// e200z7 with an MMU (z759n3, z760n3).
    Z7,
    /// The MPC57xx cores: fixed vectors, no IVORs, no timers, no MMU.
    Mpc57xx,
}

/// HID0 bits.
pub mod hid0 {
    pub const EMCP: u32 = 1 << 31;
    pub const LOW_POWER: u32 = 7 << 21;
    pub const ICR: u32 = 1 << 17;
    pub const TBEN: u32 = 1 << 14;
    pub const SEL_TBCLK: u32 = 1 << 13;
    pub const DCLREE: u32 = 1 << 12;
    pub const DCLRCE: u32 = 1 << 11;
    pub const CICLRDE: u32 = 1 << 10;
    pub const MCCLRDE: u32 = 1 << 9;
    pub const DAPUEN: u32 = 1 << 8;
}

impl Model {
    /// `None` for a family that has no system model here.
    pub fn of(p: &CoreProfile) -> Option<Model> {
        Some(match (p.family, p.has(Feature::Mmu)) {
            ("e200z0", _) => Model::Z0,
            ("e200z1", _) => Model::Z1,
            ("e200z3", _) => Model::Z3,
            ("e200z6", _) => Model::Z6,
            ("e200z4", true) => Model::Z4,
            ("e200z7", true) => Model::Z7,
            ("e200z2" | "e200z4" | "e200z7", false) => Model::Mpc57xx,
            _ => return None,
        })
    }

    /// Machine check has its own save registers, and MCSR bits stay pending until ME is set.
    pub fn has_mcsrr(self) -> bool {
        matches!(self, Model::Z4 | Model::Z7 | Model::Mpc57xx)
    }
    pub fn has_ivors(self) -> bool {
        matches!(self, Model::Z3 | Model::Z6 | Model::Z4 | Model::Z7)
    }
    pub fn has_timers(self) -> bool {
        !matches!(self, Model::Z0 | Model::Mpc57xx)
    }
    /// The debug save registers are used only while HID0[DAPUEN] is set.
    pub fn has_dapuen(self) -> bool {
        self != Model::Mpc57xx
    }

    /// Implemented MSR bits, from the MSR figure of each core manual.
    pub fn msr_mask(self) -> u32 {
        let base = msr::WE
            | msr::CE
            | msr::EE
            | msr::PR
            | msr::FP
            | msr::ME
            | msr::FE0
            | msr::DE
            | msr::FE1
            | msr::IS
            | msr::DS;
        base | match self {
            Model::Z0 => msr::UCLE | msr::RI,
            Model::Z1 => msr::UCLE,
            Model::Z6 => msr::UCLE | msr::SPE,
            Model::Z3 | Model::Z4 => msr::UCLE | msr::SPE | msr::RI,
            Model::Z7 => msr::UCLE | msr::SPE | msr::PMM | msr::RI,
            Model::Mpc57xx => msr::SPE | msr::PMM | msr::RI,
        }
    }

    pub fn page_sizes(self, entries: u8) -> PageSizes {
        match self {
            Model::Z4 | Model::Z7 => PageSizes::PowersOfTwo,
            Model::Z1 => PageSizes::PowersOfFour { max: 11 },
            // The 8-entry e200z335 goes to 4 GB, the others to 256 MB.
            _ if entries == 8 => PageSizes::PowersOfFour { max: 11 },
            _ => PageSizes::PowersOfFour { max: 9 },
        }
    }
}
