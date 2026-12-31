//! A core with 64 KB of RAM at address 0. Code starts at 0x100.
#![allow(dead_code)]
use e200_core::{Core, CoreConfig, FlatRam, Interrupt, StepResult, StopReason, TimingMode};
use e200_isa::CoreProfile;

pub const START: u32 = 0x100;
/// Interrupt vector prefix that every test sets.
pub const IVPR: u32 = 0x4000;
pub const Z4: &str = "e200z4251n3";
/// One profile of each core model.
pub const MODELS: [&str; 7] = [
    "e200z0h",
    "e200z1",
    "e200z335",
    "e200z6_vle",
    "e200z446n3",
    "e200z760n3",
    Z4,
];

pub const NOP: u32 = 0x4400;
pub const SE_ILLEGAL: u32 = 0x0000;
pub const SE_SC: u32 = 0x0002;
pub const SE_BLR: u32 = 0x0004;
pub const SE_RFI: u32 = 0x0008;
pub const SE_RFCI: u32 = 0x0009;
pub const SE_RFDI: u32 = 0x000A;
pub const SE_RFMCI: u32 = 0x000B;
/// r5 and the address in r4.
pub const LWZ: u32 = 0x50A4_0000;
pub const LWZ_2: u32 = 0x50A4_0002;
pub const STW: u32 = 0x54A4_0000;
pub const LWARX: u32 = 0x7CA0_2028;
pub const STWCX: u32 = 0x7CA0_212D;
pub const LMW_R29: u32 = 0x1BA4_0800;
pub const EVLDD_R6: u32 = 0x10C4_0301;
pub const EFSADD: u32 = 0x10A6_3AC0;
pub const DCBZ: u32 = 0x7C00_27EC;
pub const TRAP: u32 = 0x7FE0_0008;
pub const WAIT: u32 = 0x7C00_007C;
pub const MTMSR_R3: u32 = 0x7C60_0124;
pub const TLBWE: u32 = 0x7C00_07A4;
pub const MPUWE: u32 = 0x7E00_07A4;
pub const ADDI_R3_1: u32 = 0x1863_8001;

const fn split(n: u32) -> u32 {
    (n & 31) << 16 | (n >> 5) << 11
}
/// mfspr r5,n and mtspr n,r5.
pub const fn mfspr(n: u32) -> u32 {
    0x7CA0_02A6 | split(n)
}
pub const fn mtspr(n: u32) -> u32 {
    0x7CA0_03A6 | split(n)
}

pub struct Rig {
    pub core: Core,
    pub ram: FlatRam,
}

impl Rig {
    pub fn new(name: &str) -> Self {
        Self::timed(name, TimingMode::Functional)
    }
    pub fn timed(name: &str, timing: TimingMode) -> Self {
        let config = CoreConfig {
            reset_vector: START,
            timing,
            ..Default::default()
        };
        let mut r = Rig {
            core: Core::new(CoreProfile::by_name(name).unwrap(), config).unwrap(),
            ram: FlatRam::new(0, 0x1_0000).unwrap(),
        };
        // Cores without IVORs ignore the vector offsets. The others have a 64 KB prefix, so the
        // offsets carry the rest of the address.
        r.set(63, IVPR);
        for n in 0..16 {
            r.core.debug_write_spr(400 + n, IVPR + u32::from(n) * 16);
        }
        if r.core.profile().tlb_entries > 0 {
            r.page(0, 0, 0, 0x3F, 0x20);
        }
        r
    }
    /// Writes one 64 KB entry of TLB1.
    pub fn page(&mut self, entry: u32, ea: u32, real: u32, permissions: u32, attributes: u32) {
        self.mas([
            1 << 28 | entry << 16,
            0xC000_0300,
            ea | attributes,
            real | permissions,
        ]);
        assert!(self.exec(TLBWE).retired);
    }
    pub fn mas(&mut self, values: [u32; 4]) {
        for (n, v) in (624..).zip(values) {
            self.set(n, v);
        }
    }
    /// Writes instructions, or words above 0xFFFF as data.
    pub fn put(&mut self, at: u32, code: &[u32]) {
        let mut bytes = vec![];
        for w in code {
            match w {
                0..=0xFFFF => bytes.extend((*w as u16).to_be_bytes()),
                _ => bytes.extend(w.to_be_bytes()),
            }
        }
        self.ram.load(at, &bytes).unwrap();
    }
    pub fn step(&mut self) -> StepResult {
        self.core.step(&mut self.ram)
    }
    pub fn at(&mut self, pc: u32) -> StepResult {
        self.core.cpu.pc = pc;
        self.step()
    }
    /// Puts one instruction at the start address and runs it.
    pub fn exec(&mut self, word: u32) -> StepResult {
        self.put(START, &[word]);
        self.at(START)
    }
    /// Runs one instruction and returns the interrupt it took, with the ESR.
    pub fn fault(&mut self, word: u32) -> (Interrupt, u32) {
        let r = self.exec(word);
        let taken = r.interrupt.unwrap_or_else(|| panic!("no interrupt: {r:?}"));
        (taken.kind, self.spr(62))
    }
    pub fn spr(&self, n: u16) -> u32 {
        self.core.debug_read_spr(n).unwrap()
    }
    pub fn set(&mut self, n: u16, v: u32) {
        assert!(self.core.debug_write_spr(n, v), "SPR {n}");
    }
}

pub fn unsupported(r: &StepResult) -> bool {
    matches!(
        r.stop.as_ref().map(|s| &s.reason),
        Some(StopReason::Unsupported { .. })
    )
}
