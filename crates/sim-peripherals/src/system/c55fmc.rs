//! Embedded flash memory (C55FMC): program and erase sequences on a supplied flash array.
//!
//! Sources: MPC5744P Reference Manual Rev. 6, table 5-4, 7.6.3 and chapter 32; MPC5748G
//! Reference Manual, table 3-2 and chapter 74, which adds a mid-size block layout.
//!
//! The registers are the memory-mapped part. The device passes writes to the array address
//! range to `interlock_write`, and asks `read_allowed` before a read of the array. The array
//! contents belong to the device and are not part of `save`. `IrqLine(0)` is the
//! program/erase/suspend interrupt.
use super::regs::*;
use crate::{Capability, CapabilityStatus::*, Ctx, IrqLine, Peripheral, ResetKind, Token};
use e200_memory::Width;
use serde::{Deserialize, Serialize};
use sim_kernel::SimTime;

/// The flash array. Addresses are system addresses, and data is big endian.
pub trait FlashArray: Send {
    /// Reads the aligned doubleword at `addr`.
    fn read(&self, addr: u32) -> u64;
    /// Programs the aligned doubleword at `addr`, which only clears bits. Returns false if a
    /// data or check bit is zero that should be one.
    fn program(&mut self, addr: u32, data: u64) -> bool;
    /// Sets `len` bytes to ones.
    fn erase(&mut self, addr: u32, len: u32);
    /// An abort or a reset left `len` bytes with unknown contents.
    fn spoil(&mut self, addr: u32, len: u32);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Low,
    Mid,
    High,
    Large,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlashBlock {
    pub start: u32,
    pub size: u32,
    pub space: Space,
    /// Bit number in the LOCK, SEL and OPP fields of the space.
    pub bit: u8,
    /// Read-while-write partition.
    pub partition: u8,
}

const fn b(start: u32, size_kb: u32, space: Space, bit: u8, partition: u8) -> FlashBlock {
    FlashBlock {
        start,
        size: size_kb << 10,
        space,
        bit,
        partition,
    }
}

const UTEST: FlashBlock = b(0x0040_0000, 16, Space::Low, 0, 0);

use Space::{High, Large, Low, Mid};

/// MPC5744P blocks. Smaller family members have fewer large blocks.
pub const MPC5744P_BLOCKS: [FlashBlock; 20] = [
    b(0x0080_0000, 16, Low, 0, 0),
    b(0x0080_4000, 16, Low, 1, 0),
    b(0x00F9_8000, 16, Low, 2, 1),
    b(0x00F9_C000, 16, Low, 3, 1),
    b(0x0080_8000, 32, Mid, 0, 2),
    b(0x0081_0000, 32, Mid, 1, 3),
    b(0x00FA_0000, 64, High, 0, 4),
    b(0x00FB_0000, 64, High, 1, 4),
    b(0x00FC_0000, 64, High, 2, 4),
    b(0x00FD_0000, 64, High, 3, 5),
    b(0x00FE_0000, 64, High, 4, 5),
    b(0x00FF_0000, 64, High, 5, 5),
    b(0x0100_0000, 256, Large, 0, 6),
    b(0x0104_0000, 256, Large, 1, 6),
    b(0x0108_0000, 256, Large, 2, 6),
    b(0x010C_0000, 256, Large, 3, 6),
    b(0x0110_0000, 256, Large, 4, 7),
    b(0x0114_0000, 256, Large, 5, 7),
    b(0x0118_0000, 256, Large, 6, 7),
    b(0x011C_0000, 256, Large, 7, 7),
];

/// MPC5748G blocks other than the 22 large ones.
const MPC5748G_SMALL: [FlashBlock; 22] = [
    b(0x00F8_C000, 16, Low, 0, 0),
    b(0x0040_4000, 16, Low, 1, 1),
    b(0x00FC_0000, 32, Low, 2, 0),
    b(0x00FC_8000, 32, Low, 3, 0),
    b(0x00FD_0000, 32, Low, 4, 1),
    b(0x00FD_8000, 32, Low, 5, 1),
    b(0x00FE_0000, 64, Low, 6, 0),
    b(0x0061_0000, 64, Low, 7, 0),
    b(0x00FF_0000, 64, Low, 8, 1),
    b(0x0062_0000, 64, Low, 9, 1),
    b(0x00F8_0000, 16, High, 0, 4),
    b(0x00F8_4000, 16, High, 1, 5),
    b(0x00F9_0000, 16, Mid, 0, 2),
    b(0x00F9_4000, 16, Mid, 1, 2),
    b(0x00F9_8000, 16, Mid, 2, 2),
    b(0x00F9_C000, 16, Mid, 3, 2),
    b(0x00FA_0000, 16, Mid, 4, 3),
    b(0x00FA_4000, 16, Mid, 5, 3),
    b(0x00FA_8000, 16, Mid, 6, 3),
    b(0x00FA_C000, 16, Mid, 7, 3),
    b(0x00FB_0000, 32, Mid, 8, 2),
    b(0x00FB_8000, 32, Mid, 9, 3),
];

/// Durations in picoseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlashTiming {
    pub doubleword: u64,
    pub page: u64,
    pub quad_page: u64,
    /// Erase times of 16, 32, 64 and 256 KB blocks.
    pub erase: [u64; 4],
    pub program_suspend: u64,
    /// Also the time of an abort.
    pub erase_suspend: u64,
}

const US: u64 = 1_000_000;

impl FlashTiming {
    /// Typical values of the MPC5748G Data Sheet Rev. 6, tables 29 and 32, without the four
    /// system clocks of a suspend.
    pub const TYPICAL: Self = FlashTiming {
        doubleword: 43 * US,
        page: 73 * US,
        quad_page: 268 * US,
        erase: [168_000 * US, 217_000 * US, 315_000 * US, 884_000 * US],
        program_suspend: 9_400_000,
        erase_suspend: 16 * US,
    };
}

#[derive(Clone, Debug)]
pub struct C55fmcConfig {
    pub blocks: Vec<FlashBlock>,
    pub mcre: u32,
    pub opp: [u32; 4],
    pub timing: FlashTiming,
    /// Address bits that select a mirror of the array.
    pub mirror: u32,
}

impl C55fmcConfig {
    /// `opp` comes from the OTP records in the UTEST flash.
    pub fn mpc5744p(opp: [u32; 4]) -> Self {
        C55fmcConfig {
            blocks: MPC5744P_BLOCKS.to_vec(),
            mcre: 0x0460_0802,
            opp,
            timing: FlashTiming::TYPICAL,
            mirror: 0x0800_0000,
        }
    }
    pub fn mpc5748g() -> Self {
        let large = (0..22).map(|n: u8| {
            let partition = [6, 6, 7, 7, 8, 8, 9][usize::from(n) / 4];
            let partition = if n >= 19 { 9 } else { partition };
            b(0x0100_0000 + (u32::from(n) << 18), 256, Large, n, partition)
        });
        C55fmcConfig {
            blocks: MPC5748G_SMALL.into_iter().chain(large).collect(),
            mcre: 0x0B01_0C51,
            opp: [0; 4],
            timing: FlashTiming::TYPICAL,
            mirror: 0,
        }
    }
}

const EHV: u32 = 1;
const ESUS: u32 = 2;
const ERS: u32 = 4;
const PSUS: u32 = 8;
const PGM: u32 = 0x10;
const PECIE: u32 = 0x100;
const PEG: u32 = 0x200;
const DONE: u32 = 0x400;
const PEAS: u32 = 0x800;
const SBC: u32 = 1 << 13;
const RWE: u32 = 1 << 14;
const EER: u32 = 1 << 15;

const MCR: usize = 0;
const LOCK: usize = 1;
const SEL: usize = 5;
const UT0: usize = 9;
const ADR: usize = 10;

const UTE: u32 = 1 << 31;
const UTEST_KEY: u32 = 0xF9F9_9999;
/// AISUS, MRE, AIE: the array integrity and margin read checks.
const INTEGRITY: u32 = 0x62;
/// CPR, CPA, CPE.
const FAULT_AREAS: u32 = 0x0007_0000;

const TSLOCK: u32 = 1 << 31;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    Idle,
    Running,
    Suspending,
    Aborting,
}

/// Data of the program interlock writes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Program {
    /// Quad-page address.
    base: u32,
    utest: bool,
    data: [u64; 16],
    /// Words written, one bit for each, and the doublewords written with 64-bit accesses.
    words: u32,
    wide: u16,
    /// A combination of writes that ends with PEG = 0.
    illegal: bool,
}

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    phase: Phase,
    /// End of the phase.
    end: SimTime,
    /// Remaining time of a suspended or running operation: erase and program.
    left: [Option<u64>; 2],
    erase_interlock: bool,
    program: Option<Program>,
    irq: bool,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len()
    }
}

/// Reference: Req: MEM-011, plans/20261230_215228_e200-sim-parallel-build.md
pub struct C55fmc<A> {
    cfg: C55fmcConfig,
    array: A,
    map: Map,
    st: St,
}

impl<A: FlashArray> C55fmc<A> {
    pub fn new(cfg: C55fmcConfig, array: A) -> Self {
        let present = |space| {
            cfg.blocks
                .iter()
                .filter(|b| b.space == space)
                .fold(0u64, |m, b| m | 1 << b.bit)
        };
        let large = present(Large);
        let fields = [
            (present(Low) as u32) << 16 | present(Mid) as u32,
            present(High) as u32,
            large as u32,
            (large >> 32) as u32,
        ];
        let locks = [0xBFFF_FFFF, 0xFFFF, u32::MAX, 0xFFFF];
        let mut regs = vec![Reg::new("MCR", 0, PEG | DONE, 0).clears(0xF000_E000)];
        for i in 0..4 {
            // Bits without a block stay locked.
            let w = fields[i] | if i == 0 { TSLOCK } else { 0 };
            regs.push(Reg::new("LOCK", 0x10 + 4 * i as u32, locks[i], w));
        }
        for (i, w) in (0..).zip(fields) {
            regs.push(Reg::new("SEL", 0x38 + 4 * i, 0, w));
        }
        regs.extend([
            Reg::new("UT0", 0x54, 1, 0xC007_0114),
            Reg::ro("ADR", 0x50, 0),
            Reg::ro("MCRE", 8, cfg.mcre),
            Reg::new("UM", 0x58, 0, u32::MAX).array(9, 4),
            Reg::new("UM9", 0x7C, 0, 1),
        ]);
        for (i, v) in (0..).zip(cfg.opp) {
            regs.push(Reg::ro("OPP", 0x80 + 4 * i, v));
        }
        let map = Map::new(regs, Reserved::Zero);
        C55fmc {
            st: St {
                regs: map.reset_values(),
                phase: Phase::Idle,
                end: SimTime::ZERO,
                left: [None; 2],
                erase_interlock: false,
                program: None,
                irq: false,
            },
            map,
            array,
            cfg,
        }
    }
    pub fn array(&self) -> &A {
        &self.array
    }
    pub fn array_mut(&mut self) -> &mut A {
        &mut self.array
    }

    fn mcr(&self) -> u32 {
        self.val(MCR)
    }
    fn is(&self, bits: u32) -> bool {
        self.mcr() & bits == bits
    }
    fn change(&mut self, bits: u32, on: bool) {
        let v = self.mcr() & !bits | if on { bits } else { 0 };
        self.put(MCR, v);
    }
    fn block(&self, addr: u32) -> Option<FlashBlock> {
        let find = |b: &&FlashBlock| addr.wrapping_sub(b.start) < b.size;
        self.cfg.blocks.iter().find(find).copied()
    }
    /// Bit of a block in register array `first`.
    fn bit(&self, first: usize, b: &FlashBlock) -> bool {
        let (word, bit) = match b.space {
            Low => (0, u32::from(b.bit) + 16),
            Mid => (0, b.bit.into()),
            High => (1, b.bit.into()),
            Large => (2 + usize::from(b.bit) / 32, u32::from(b.bit) % 32),
        };
        let v = if first == usize::MAX {
            self.cfg.opp[word]
        } else {
            self.val(first + word)
        };
        v >> bit & 1 != 0
    }
    fn one_time(&self, b: &FlashBlock) -> bool {
        self.bit(usize::MAX, b)
    }
    fn chosen(&self) -> impl Iterator<Item = &FlashBlock> {
        let chosen = |b: &&FlashBlock| self.bit(SEL, b) && !self.bit(LOCK, b);
        self.cfg.blocks.iter().filter(chosen)
    }
    fn erased_blocks(&self) -> Vec<FlashBlock> {
        self.chosen().copied().collect()
    }
    fn erasing(&self) -> bool {
        self.is(ERS) && !self.is(PGM)
    }

    /// The array takes a write of the software: the interlock write of a program or erase
    /// sequence, or more program data. A write outside of a sequence has no effect.
    pub fn interlock_write(&mut self, addr: u32, width: Width, data: u64) -> InterlockResult {
        let addr = addr & !self.cfg.mirror;
        let utest = addr.wrapping_sub(UTEST.start) < UTEST.size;
        if !matches!(width, Width::Word | Width::Double)
            || !addr.is_multiple_of(width.bytes())
            || !utest && self.block(addr).is_none()
        {
            return InterlockResult::Error;
        }
        if self.is(EHV) || !self.is(DONE) || !(self.is(PGM) || self.is(ERS)) {
            return InterlockResult::Ignored;
        }
        if self.erasing() {
            if utest {
                return InterlockResult::Error;
            }
            self.st.erase_interlock = true;
            return InterlockResult::Accepted;
        }
        let first = self.st.program.is_none();
        let p = self.st.program.get_or_insert(Program {
            base: addr & !0x7F,
            utest,
            data: [u64::MAX; 16],
            words: 0,
            wide: 0,
            illegal: false,
        });
        let (dw, word) = ((addr >> 3 & 15) as usize, addr >> 2 & 31);
        let both = 3 << (2 * dw);
        if width == Width::Double {
            p.illegal |= p.words & both != 0 && p.wide >> dw & 1 == 0;
            p.data[dw] = data;
            p.words |= both;
            p.wide |= 1 << dw;
        } else {
            p.illegal |= p.words >> word & 1 != 0;
            let shift = 32 * (1 - word % 2);
            let mask = u64::from(u32::MAX) << shift;
            p.data[dw] = p.data[dw] & !mask | data << shift & mask;
            p.words |= 1 << word;
        }
        if first {
            self.change(PEAS, utest);
        }
        InterlockResult::Accepted
    }

    /// No program or erase operation is active, so every read is allowed.
    pub fn idle(&self) -> bool {
        self.is(DONE)
    }
    /// Whether the array can serve a read. A read of a busy partition sets RWE and must end
    /// with a bus error.
    pub fn read_allowed(&mut self, addr: u32) -> bool {
        if self.idle() {
            return true;
        }
        let addr = addr & !self.cfg.mirror;
        let partition = match self.block(addr) {
            Some(b) => b.partition,
            None => UTEST.partition,
        };
        let busy = if self.is(PGM) {
            self.st.program.as_ref().is_some_and(|p| {
                let target = if p.utest { None } else { self.block(p.base) };
                target.map_or(UTEST.partition, |b| b.partition) == partition
            })
        } else {
            // The software may run from flash during an erase, so this must be quick.
            self.chosen().any(|b| b.partition == partition)
        };
        if busy {
            self.change(RWE, true);
        }
        !busy
    }
    /// Records an ECC event of an array read. A corrected bit shows only with UT0[SBCE].
    pub fn report_ecc(&mut self, addr: u32, corrected: bool) {
        let mcr = self.mcr();
        if corrected && self.val(UT0) & 1 << 30 == 0 {
            return;
        }
        let held = if corrected { EER | SBC } else { EER };
        if mcr & held == 0 {
            self.put(ADR, self.address_code(addr & !self.cfg.mirror));
        }
        self.change(if corrected { SBC } else { EER }, true);
    }
    /// ADR encodes the region and the offset from its first block of the same size.
    fn address_code(&self, addr: u32) -> u32 {
        let Some(b) = self.block(addr) else {
            return UTE | 1 << 24 | addr & 0x3FF8;
        };
        let index = self
            .cfg
            .blocks
            .iter()
            .filter(|o| o.space == b.space && o.size == b.size && o.bit < b.bit)
            .count() as u32;
        let region = match b.space {
            High => 1 << 30,
            Mid => 1 << 29,
            Low => 1 << 28,
            Large => 0,
        };
        let size = match b.size >> 10 {
            256 => 1 << 27,
            64 => 1 << 26,
            32 => 1 << 25,
            _ => 1 << 24,
        };
        region | size | (index * b.size + addr - b.start) & 0x00FF_FFF8
    }

    fn duration(&self) -> u64 {
        let t = &self.cfg.timing;
        if self.erasing() {
            let class = |b: &FlashBlock| match b.size >> 10 {
                16 => 0,
                32 => 1,
                64 => 2,
                _ => 3,
            };
            return self.erased_blocks().iter().map(|b| t.erase[class(b)]).sum();
        }
        let words = self.st.program.as_ref().map_or(0, |p| p.words);
        let pages = (0..4).filter(|p| words >> (8 * p) & 0xFF != 0).count();
        let doublewords = (0..16).filter(|d| words >> (2 * d) & 3 != 0).count();
        match (pages, doublewords) {
            (_, 0 | 1) => t.doubleword,
            (1, _) => t.page,
            _ => t.quad_page,
        }
    }
    fn begin(&mut self, phase: Phase, time: u64, ctx: &mut Ctx) {
        self.st.phase = phase;
        self.st.end = ctx.now().after(time).unwrap_or(SimTime(u64::MAX));
        self.change(DONE, phase == Phase::Idle);
        ctx.schedule(self.st.end, Token(0));
    }
    /// Stops the high voltage and remembers the remaining time.
    fn interrupt(&mut self, phase: Phase, time: u64, ctx: &mut Ctx) {
        let left = self.st.end.since(ctx.now()).unwrap_or(0);
        self.st.left[usize::from(!self.erasing())] = Some(left);
        self.begin(phase, time, ctx);
    }
    fn resume(&mut self, ctx: &mut Ctx) {
        // Without remaining time, the operation ended before the suspend request.
        if let Some(left) = self.st.left[usize::from(!self.erasing())].take() {
            self.begin(Phase::Running, left, ctx);
        }
    }
    fn finish(&mut self, ctx: &mut Ctx) {
        let phase = std::mem::replace(&mut self.st.phase, Phase::Idle);
        self.change(DONE, true);
        match phase {
            Phase::Idle => return,
            Phase::Suspending => {}
            Phase::Running => {
                let good = if self.erasing() {
                    for b in self.erased_blocks() {
                        self.array.erase(b.start, b.size);
                    }
                    true
                } else {
                    self.program()
                };
                self.change(PEG, good);
            }
            Phase::Aborting => {
                let spoiled = self.spoil();
                // An abort on locked blocks still reports success.
                self.change(PEG, !spoiled);
                self.end_operation();
            }
        }
        if self.is(PECIE) {
            self.set_irq(true, ctx);
        }
    }
    /// The sequence continues with the next interlock write.
    fn end_operation(&mut self) {
        if self.is(PGM) {
            self.st.program = None;
        } else {
            self.st.erase_interlock = false;
        }
    }
    /// Marks the target of the present operation as unknown. Returns whether there was one.
    fn spoil(&mut self) -> bool {
        if self.erasing() {
            let blocks = self.erased_blocks();
            for b in &blocks {
                self.array.spoil(b.start, b.size);
            }
            return !blocks.is_empty();
        }
        let Some(p) = &self.st.program else {
            return false;
        };
        if self.program_locked(p) {
            return false;
        }
        for (dw, addr) in (0..16).zip((p.base..).step_by(8)) {
            if p.words >> (2 * dw) & 3 != 0 {
                self.array.spoil(addr, 8);
            }
        }
        true
    }
    fn program_locked(&self, p: &Program) -> bool {
        if p.utest {
            return self.val(LOCK) & TSLOCK != 0;
        }
        self.block(p.base).is_none_or(|b| self.bit(LOCK, &b))
    }
    fn program(&mut self) -> bool {
        let Some(p) = self.st.program.clone() else {
            return false;
        };
        if self.program_locked(&p) {
            return true;
        }
        let block = if p.utest { None } else { self.block(p.base) };
        let being_erased = self.is(ERS) && block.is_some_and(|b| self.bit(SEL, &b));
        let once = block.is_none_or(|b| self.one_time(&b));
        let targets: Vec<(u32, u64)> = (0..16)
            .filter(|dw| p.words >> (2 * dw) & 3 != 0)
            .map(|dw| (p.base + 8 * dw, p.data[dw as usize]))
            .collect();
        let used = |a: &A, addr: u32| a.read(addr) != u64::MAX;
        let refused = being_erased
            || p.illegal
            || once && targets.iter().any(|(addr, _)| used(&self.array, *addr));
        let mut failed = refused.then_some(p.base);
        if !refused {
            for (addr, data) in targets {
                if !self.array.program(addr, data) {
                    failed = failed.or(Some(addr));
                }
            }
        }
        if let Some(addr) = failed
            && self.mcr() & (EER | SBC) == 0
        {
            self.put(ADR, self.address_code(addr));
        }
        failed.is_none()
    }

    fn set_irq(&mut self, on: bool, ctx: &mut Ctx) {
        if self.st.irq != on {
            self.st.irq = on;
            ctx.irq(IrqLine(0), on);
        }
    }

    /// Applies one change of a control bit when the write locks of MCR allow it.
    fn control(&mut self, bit: u32, on: bool, ctx: &mut Ctx) {
        let done = self.is(DONE);
        let suspended = self.is(PGM | PSUS) || self.is(ERS | ESUS) && !self.is(PGM);
        let allowed = match (bit, on) {
            (ERS, true) => done && !self.is(PGM) && self.val(UT0) & UTE == 0,
            (ERS, false) => done && self.mcr() & (ESUS | EHV) == 0,
            (PGM, true) if self.is(ERS) => done && self.is(ESUS) && !self.is(EHV),
            (PGM, true) => done && self.val(UT0) & UTE == 0,
            (PGM, false) => done && self.mcr() & (PSUS | EHV) == 0,
            (EHV, true) if suspended => done,
            (EHV, true) if self.is(PGM) => done && self.st.program.is_some(),
            (EHV, true) => done && self.is(ERS) && self.st.erase_interlock,
            (EHV, false) => done || self.st.phase == Phase::Running,
            (PSUS, true) => self.is(PGM | EHV) && self.st.phase != Phase::Aborting,
            (PSUS, false) => self.is(PGM | EHV) && done,
            (ESUS, true) => self.is(ERS | EHV) && !self.is(PGM) && self.st.phase != Phase::Aborting,
            _ => self.is(ERS | EHV) && !self.is(PGM) && done,
        };
        if !allowed {
            return;
        }
        let t = self.cfg.timing;
        self.change(bit, on);
        match (bit, on) {
            (ERS, false) => self.st.erase_interlock = false,
            (PGM, false) => {
                self.st.program = None;
                if self.is(ERS) {
                    self.change(PEAS, false);
                }
            }
            (EHV, true) if !suspended => {
                self.set_irq(false, ctx);
                self.begin(Phase::Running, self.duration(), ctx);
            }
            (EHV, false) => {
                self.set_irq(false, ctx);
                if !done {
                    self.begin(Phase::Aborting, t.erase_suspend, ctx);
                } else if !suspended {
                    self.end_operation();
                }
            }
            (PSUS, true) if !done => self.interrupt(Phase::Suspending, t.program_suspend, ctx),
            (ESUS, true) if !done => self.interrupt(Phase::Suspending, t.erase_suspend, ctx),
            (PSUS | ESUS, false) => self.resume(ctx),
            _ => {}
        }
    }

    /// LOCK and SEL are fixed from the interlock write to the end of the operation.
    fn blocks_fixed(&self) -> bool {
        let pending = if self.is(PGM) {
            self.st.program.is_some()
        } else {
            self.st.erase_interlock
        };
        let finished = self.is(EHV | DONE);
        self.mcr() & (PSUS | ESUS) != 0 || pending && !finished
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterlockResult {
    Accepted,
    /// No sequence waits for data, or high voltage is on.
    Ignored,
    /// The access must end with a bus error.
    Error,
}

impl<A: FlashArray> Block for C55fmc<A> {
    block_store!("C55FMC");

    fn steady(&self, _: Hit) -> bool {
        true
    }

    fn set(&mut self, h: Hit, data: u32, lanes: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        match h.reg.name {
            "MCR" => {
                let (old, _) = self.store(h, data, lanes);
                if lanes & PECIE != 0 {
                    self.change(PECIE, data & PECIE != 0);
                    if data & PECIE == 0 {
                        self.set_irq(false, ctx);
                    }
                }
                // Of several changes, only the one with the highest priority counts.
                let changed = (old ^ data) & lanes;
                let first = [ERS, PGM, EHV, ESUS, PSUS]
                    .into_iter()
                    .find(|bit| changed & bit != 0);
                if let Some(bit) = first {
                    self.control(bit, data & bit != 0, ctx);
                }
            }
            "LOCK" | "SEL" if self.blocks_fixed() => {}
            "UT0" => {
                let ut0 = self.val(UT0);
                if ut0 & UTE == 0 {
                    if data == UTEST_KEY && lanes == u32::MAX && self.mcr() & (PGM | ERS) == 0 {
                        self.put(UT0, ut0 | UTE);
                    }
                } else if data & INTEGRITY != 0 {
                    return unsupported("array integrity and margin read checks");
                } else {
                    let (old, mut new) = self.store(h, data, lanes);
                    let areas = new & FAULT_AREAS;
                    if areas.count_ones() > 1 {
                        new = new & !FAULT_AREAS | old & FAULT_AREAS;
                    }
                    self.put(UT0, new);
                }
            }
            "UM" | "UM9" if self.val(UT0) & UTE == 0 => {}
            _ => {
                self.store(h, data, lanes);
            }
        }
        Ok(())
    }
}

impl<A: FlashArray> Peripheral for C55fmc<A> {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        let running = self.st.phase != Phase::Idle;
        let [erase, program] = self.st.left.map(|t| t.is_some());
        if self.is(PGM) && (running || program) {
            self.spoil();
        }
        let running = running && !self.is(PGM);
        self.change(PGM, false);
        if self.is(ERS) && (running || erase) {
            self.spoil();
        }
        self.st.regs = self.map.reset_values();
        self.st.phase = Phase::Idle;
        self.st.left = [None; 2];
        self.st.erase_interlock = false;
        self.st.program = None;
        ctx.cancel(Token(0));
        self.set_irq(false, ctx);
    }
    fn event(&mut self, _token: Token, ctx: &mut Ctx) {
        self.finish(ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![
            cap("program, erase, suspend and abort", Modeled, "RM 32.4.1"),
            cap(
                "program and erase times",
                Partial,
                "Typical values of the MPC5748G Data Sheet Rev. 6, table 29, for both devices",
            ),
            cap(
                "over-programming",
                Partial,
                "The check bits merge as the data does; that they count for PEG is an assumption",
            ),
            cap(
                "interrupt request",
                Partial,
                "The request ends with EHV or PECIE; the manual does not state its end",
            ),
            cap(
                "array integrity and margin read",
                Unsupported,
                "The manual does not publish the MISR function",
            ),
            cap("low power mode", Unsupported, "RM 32.4.2"),
        ]
    }
}
