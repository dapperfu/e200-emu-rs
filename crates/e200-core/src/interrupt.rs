use crate::model::{Model, hid0};
use e200_isa::msr;
use serde::{Deserialize, Serialize};

/// An interrupt the core can take.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Interrupt {
    Critical,
    MachineCheck,
    /// The non-maskable input. It uses the machine check vector and save registers.
    NonMaskable,
    DataStorage,
    InsnStorage,
    External,
    Alignment,
    Program,
    FpUnavailable,
    SystemCall,
    Decrementer,
    FixedInterval,
    Watchdog,
    DataTlb,
    InsnTlb,
    Debug,
    SpeUnavailable,
    EfpData,
    EfpRound,
}

/// The save registers and MSR rule an interrupt uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    NonCritical,
    Critical,
    MachineCheck,
    Debug,
}

impl Interrupt {
    /// Interrupt vector offset register number.
    pub fn ivor(self) -> u16 {
        match self {
            Interrupt::Critical => 0,
            Interrupt::MachineCheck | Interrupt::NonMaskable => 1,
            Interrupt::DataStorage => 2,
            Interrupt::InsnStorage => 3,
            Interrupt::External => 4,
            Interrupt::Alignment => 5,
            Interrupt::Program => 6,
            Interrupt::FpUnavailable => 7,
            Interrupt::SystemCall => 8,
            Interrupt::Decrementer => 10,
            Interrupt::FixedInterval => 11,
            Interrupt::Watchdog => 12,
            Interrupt::DataTlb => 13,
            Interrupt::InsnTlb => 14,
            Interrupt::Debug => 15,
            Interrupt::SpeUnavailable => 32,
            Interrupt::EfpData => 33,
            Interrupt::EfpRound => 34,
        }
    }

    pub fn class(self) -> Class {
        match self {
            Interrupt::Critical | Interrupt::Watchdog => Class::Critical,
            Interrupt::MachineCheck | Interrupt::NonMaskable => Class::MachineCheck,
            Interrupt::Debug => Class::Debug,
            _ => Class::NonCritical,
        }
    }

    /// Offset on cores that have no IVORs. `None` when the core has no such interrupt.
    fn fixed_offset(self, m: Model) -> Option<u32> {
        let n = self.ivor();
        if m != Model::Mpc57xx {
            return (n < 16).then_some(u32::from(n) * 16);
        }
        Some(match self {
            Interrupt::SystemCall => 0x80,
            Interrupt::Debug => 0x90,
            Interrupt::EfpData => 0xA0,
            Interrupt::EfpRound => 0xB0,
            _ if n <= 6 => u32::from(n) * 16,
            _ => return None,
        })
    }

    /// Handler address. `ivor` is the content of the IVOR on cores that have them, and
    /// `external` the offset an interrupt controller supplied instead of autovectoring.
    ///
    /// Reference: e200z0CORERM Rev. 0, 5.7; e200z4RM Rev. 0, 5.6; MPC5744PRM Rev. 6, 15.8
    /// Reference: Req: CPU-025, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn vector(self, m: Model, ivpr: u32, ivor: u32, external: Option<u32>) -> Option<u32> {
        if let Some(v) = external {
            return Some(match m {
                Model::Z0 | Model::Z1 => (ivpr & 0xFFFF_F000) | (v & 0xFFC),
                Model::Mpc57xx => (ivpr & 0xFFFF_0000) | ((ivpr | v) & 0xFFFC),
                _ => (ivpr & 0xFFFF_0000) | (v & 0xFFF0),
            });
        }
        Some(match m {
            Model::Z0 | Model::Z1 => (ivpr & 0xFFFF_F000) | self.fixed_offset(m)?,
            Model::Mpc57xx => (ivpr & 0xFFFF_FF00) | self.fixed_offset(m)?,
            _ => (ivpr & 0xFFFF_0000) | (ivor & 0xFFF0),
        })
    }
}

/// Whether debug interrupts use DSRR0 and DSRR1.
pub fn debug_apu(m: Model, hid0: u32) -> bool {
    !m.has_dapuen() || hid0 & hid0::DAPUEN != 0
}

/// MSR after an interrupt entry.
///
/// Purpose: Apply the per-class clearing rules and the HID0 options.
/// Constraints: With the debug facility off, the four HID0 clear options act as ones.
/// Reference: e200z0CORERM Rev. 0, 5.7; e200z3CORERM Rev. 2, 4.6; e200z4RM Rev. 0, 5.7;
/// MPC5744PRM Rev. 6, 15.8.5
/// Reference: Req: CPU-025, plans/20261230_215228_e200-sim-parallel-build.md
pub fn entry_msr(m: Model, class: Class, old: u32, hid0: u32) -> u32 {
    let apu = debug_apu(m, hid0);
    let keep = |bit: u32, clear_option: u32| {
        if apu && hid0 & clear_option == 0 {
            bit
        } else {
            0
        }
    };
    // Cores that save critical and debug state in CSRR also lose RI there.
    let ri_critical = if m.has_mcsrr() { msr::RI } else { 0 };
    old & match class {
        Class::NonCritical => msr::CE | msr::ME | msr::DE | msr::RI,
        Class::Critical => msr::ME | ri_critical | keep(msr::DE, hid0::CICLRDE),
        Class::MachineCheck => keep(msr::DE, hid0::MCCLRDE),
        Class::Debug => {
            msr::ME
                | if apu { msr::RI } else { ri_critical }
                | keep(msr::EE, hid0::DCLREE)
                | keep(msr::CE, hid0::DCLRCE)
        }
    }
}
