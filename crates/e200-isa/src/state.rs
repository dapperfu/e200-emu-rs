use serde::{Deserialize, Serialize};

/// Machine state register bits (e200z4RM, MSR).
pub mod msr {
    pub const UCLE: u32 = 1 << 26;
    pub const SPE: u32 = 1 << 25;
    pub const WE: u32 = 1 << 18;
    pub const CE: u32 = 1 << 17;
    pub const EE: u32 = 1 << 15;
    pub const PR: u32 = 1 << 14;
    pub const FP: u32 = 1 << 13;
    pub const ME: u32 = 1 << 12;
    pub const FE0: u32 = 1 << 11;
    pub const DE: u32 = 1 << 9;
    pub const FE1: u32 = 1 << 8;
    pub const IS: u32 = 1 << 5;
    pub const DS: u32 = 1 << 4;
    pub const PMM: u32 = 1 << 2;
    pub const RI: u32 = 1 << 1;
}

/// XER bits.
pub mod xer {
    pub const SO: u32 = 1 << 31;
    pub const OV: u32 = 1 << 30;
    pub const CA: u32 = 1 << 29;
}

/// Register state that instructions touch directly. SPRs with side effects live in the core.
///
/// Reference: Req: CPU-001, CPU-002, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuState {
    /// Low words are the 32-bit GPRs. High words exist on 64-bit profiles only.
    gpr: [u64; 32],
    pub pc: u32,
    pub lr: u32,
    pub ctr: u32,
    pub cr: u32,
    pub xer: u32,
    pub msr: u32,
    /// SPE and LSP accumulator.
    pub acc: u64,
    pub spefscr: u32,
    pub srr: [u32; 2],
    pub csrr: [u32; 2],
    pub dsrr: [u32; 2],
    pub mcsrr: [u32; 2],
}

impl Default for CpuState {
    fn default() -> Self {
        CpuState {
            gpr: [0; 32],
            pc: 0,
            lr: 0,
            ctr: 0,
            cr: 0,
            xer: 0,
            msr: 0,
            acc: 0,
            spefscr: 0,
            srr: [0; 2],
            csrr: [0; 2],
            dsrr: [0; 2],
            mcsrr: [0; 2],
        }
    }
}

impl CpuState {
    /// Register numbers are masked to 5 bits, so a malformed operand cannot panic.
    pub fn gpr(&self, r: u32) -> u32 {
        self.gpr[(r & 31) as usize] as u32
    }
    /// Writes the low word and keeps the high word.
    pub fn set_gpr(&mut self, r: u32, v: u32) {
        let g = &mut self.gpr[(r & 31) as usize];
        *g = (*g & !0xFFFF_FFFF) | u64::from(v);
    }
    pub fn gpr64(&self, r: u32) -> u64 {
        self.gpr[(r & 31) as usize]
    }
    pub fn set_gpr64(&mut self, r: u32, v: u64) {
        self.gpr[(r & 31) as usize] = v;
    }
    /// CR field 0 to 7, as LT GT EQ SO.
    pub fn cr_field(&self, f: u32) -> u32 {
        (self.cr >> (28 - 4 * (f & 7))) & 0xF
    }
    pub fn set_cr_field(&mut self, f: u32, v: u32) {
        let sh = 28 - 4 * (f & 7);
        self.cr = (self.cr & !(0xF << sh)) | ((v & 0xF) << sh);
    }
    /// CR bit 0 to 31, numbered from the most significant bit.
    pub fn cr_bit(&self, b: u32) -> bool {
        self.cr & (0x8000_0000 >> (b & 31)) != 0
    }
    pub fn set_cr_bit(&mut self, b: u32, v: bool) {
        let m = 0x8000_0000 >> (b & 31);
        if v { self.cr |= m } else { self.cr &= !m }
    }
    /// Sets CR0 from a signed comparison of `v` with zero and XER[SO].
    pub fn record(&mut self, v: u32) {
        let so = u32::from(self.xer & xer::SO != 0);
        let c = match (v as i32).cmp(&0) {
            std::cmp::Ordering::Less => 8,
            std::cmp::Ordering::Greater => 4,
            std::cmp::Ordering::Equal => 2,
        };
        self.set_cr_field(0, c | so);
    }
    pub fn ca(&self) -> bool {
        self.xer & xer::CA != 0
    }
    pub fn set_ca(&mut self, v: bool) {
        if v {
            self.xer |= xer::CA
        } else {
            self.xer &= !xer::CA
        }
    }
    /// Sets OV, and SO when OV is set. SO is sticky.
    pub fn set_ov(&mut self, v: bool) {
        if v {
            self.xer |= xer::OV | xer::SO
        } else {
            self.xer &= !xer::OV
        }
    }
}

/// Why an instruction did not complete normally. The core maps guest exceptions to vectors,
/// save registers and ESR.
///
/// Reference: Req: CPU-023, CPU-025, ISA-029, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Exception {
    Illegal,
    Privileged,
    Trap,
    SystemCall,
    /// SPE, vector or LSP instruction with MSR[SPE] clear.
    SpeUnavailable,
    /// Embedded floating-point data exception.
    EfpData,
    EfpRound,
    FpUnavailable,
    /// An unimplemented operation the architecture defines as such.
    UnimplementedOperation,
    Alignment {
        ea: u32,
        store: bool,
    },
    DataStorage {
        ea: u32,
        store: bool,
        byte_ordering: bool,
        cache_lock: bool,
    },
    DataTlb {
        ea: u32,
        store: bool,
    },
    InsnStorage {
        byte_ordering: bool,
        mismatched_vle: bool,
    },
    InsnTlb,
    /// Bus error on a load, store or fetch.
    MachineCheck {
        ea: Option<u32>,
        store: bool,
    },
    /// Not a guest exception. The emulator lacks this behavior and must stop.
    Unsupported {
        what: String,
    },
}
