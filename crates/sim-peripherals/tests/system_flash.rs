//! Flash memory: program and erase sequences of the C55FMC.
#[path = "system_support.rs"]
mod support;

use e200_memory::Width;
use sim_peripherals::system::c55fmc::*;
use sim_peripherals::*;
use std::collections::BTreeMap;
use support::Bench;

/// Sparse array: a missing doubleword is erased, `None` is unknown.
#[derive(Default)]
struct Array(BTreeMap<u32, Option<u64>>);

impl FlashArray for Array {
    fn read(&self, addr: u32) -> u64 {
        self.0.get(&addr).copied().flatten().unwrap_or(u64::MAX)
    }
    /// Without check bits, which belong to the array of the device.
    fn program(&mut self, addr: u32, data: u64) -> bool {
        let new = self.read(addr) & data;
        self.0.insert(addr, Some(new));
        new == data
    }
    fn erase(&mut self, addr: u32, len: u32) {
        self.0.retain(|a, _| *a < addr || *a - addr >= len);
    }
    fn spoil(&mut self, addr: u32, len: u32) {
        self.0
            .extend((addr..addr + len).step_by(8).map(|a| (a, None)));
    }
}

type Flash = Bench<C55fmc<Array>>;

fn flash() -> C55fmc<Array> {
    C55fmc::new(C55fmcConfig::mpc5744p([0; 4]), Array::default())
}
fn unlocked() -> Flash {
    let mut b = Bench::new(flash());
    for off in [0x10, 0x14, 0x18] {
        b.w(off, 0);
    }
    b
}
fn data(b: &mut Flash, addr: u32, v: u64) {
    let r = b.dut.interlock_write(addr, Width::Double, v);
    assert_eq!(r, InterlockResult::Accepted);
}
fn at(b: &Flash, addr: u32) -> u64 {
    b.dut.array().read(addr)
}

const MCR: u32 = 0;
const EHV: u32 = 1;
const ESUS: u32 = 2;
const ERS: u32 = 4;
const PSUS: u32 = 8;
const PGM: u32 = 0x10;
const PECIE: u32 = 0x100;
const PEG: u32 = 0x200;
const DONE: u32 = 0x400;
const IDLE: u32 = PEG | DONE;
const ADR: u32 = 0x50;

fn program(b: &mut Flash, addr: u32, v: u64) -> u32 {
    b.w(MCR, PGM);
    data(b, addr, v);
    b.w(MCR, PGM | EHV);
    b.run_ns(300_000);
    let mcr = b.r(MCR);
    b.w(MCR, PGM);
    b.w(MCR, 0);
    mcr & IDLE
}

/// Verifies MCU-008.
#[test]
fn reset_values_and_absent_blocks() {
    let mut b = Bench::new(flash());
    let values = [0, 8, 0x10, 0x14, 0x18, 0x1C, 0x38, 0x50, 0x54, 0x80].map(|off| b.r(off));
    let expected = [
        0x600,
        0x0460_0802,
        0xBFFF_FFFF,
        0xFFFF,
        0xFFFF_FFFF,
        0xFFFF,
        0,
        0,
        1,
        0,
    ];
    assert_eq!(values, expected);
    for off in [0x10, 0x14, 0x18, 0x1C] {
        b.w(off, 0);
    }
    // Low blocks 0-3, mid 0-1, high 0-5 and large 0-7 exist.
    let locks = [0x10, 0x14, 0x18, 0x1C].map(|off| b.r(off));
    assert_eq!(locks, [0x3FF0_FFFC, 0xFFC0, 0xFFFF_FF00, 0xFFFF]);
    b.w(0x38, u32::MAX);
    assert_eq!(b.r(0x38), 0x000F_0003);
    assert_eq!(b.r(4), 0, "unmapped registers read as zero");
    b.w(4, 1);

    let mut g = Bench::new(C55fmc::new(C55fmcConfig::mpc5748g(), Array::default()));
    for off in [0x10, 0x14, 0x18] {
        g.w(off, 0);
    }
    let locks = [8, 0x10, 0x14, 0x18].map(|off| g.r(off));
    assert_eq!(locks, [0x0B01_0C51, 0x3C00_FC00, 0xFFFC, 0xFFC0_0000]);
}

/// Verifies MEM-011.
#[test]
fn programming_clears_bits_after_the_program_time() {
    let mut b = unlocked();
    b.w(MCR, PGM);
    data(&mut b, 0x0100_0008, 0x1234_5678_9ABC_DEF0);
    b.w(MCR, PGM | EHV | PECIE);
    assert_eq!(b.r(MCR) & DONE, 0);
    b.run_ns(42_999);
    assert_eq!(b.r(MCR) & DONE, 0);
    assert_eq!(at(&b, 0x0100_0008), u64::MAX);
    b.reload_flash();
    b.run_ns(1);
    assert_eq!(b.r(MCR) & IDLE, IDLE);
    assert_eq!(at(&b, 0x0100_0008), 0x1234_5678_9ABC_DEF0);
    assert!(b.irq(0));
    b.w(MCR, PGM | PECIE);
    assert!(!b.irq(0));
    // The next interlock write starts a new operation.
    b.w(MCR, PGM | EHV);
    assert_eq!(b.r(MCR) & EHV, 0, "EHV needs an interlock write");
    data(&mut b, 0x0900_0010, 0); // mirror address
    b.w(MCR, PGM | EHV);
    b.run_ns(43_000);
    assert_eq!(at(&b, 0x0100_0010), 0);
    assert_eq!(b.events, 2);
}

trait Reload {
    fn reload_flash(&mut self);
}
impl Reload for Flash {
    /// Restores the registers around the same array.
    fn reload_flash(&mut self) {
        let array = std::mem::take(self.dut.array_mut());
        self.reload(flash());
        *self.dut.array_mut() = array;
    }
}

/// Verifies MEM-011.
#[test]
fn a_quad_page_programs_at_once() {
    let mut b = unlocked();
    b.w(MCR, PGM);
    for i in 0..16 {
        // Only the first write selects the quad page.
        data(&mut b, 0x0100_0080 + 8 * i, u64::from(i));
    }
    b.w(MCR, PGM | EHV);
    b.run_ns(268_000);
    assert_eq!(b.r(MCR) & IDLE, IDLE);
    assert_eq!((at(&b, 0x0100_0080), at(&b, 0x0100_00F8)), (0, 15));
    // Word writes.
    b.w(MCR, PGM);
    b.w(MCR, 0);
    b.w(MCR, PGM);
    let word = |b: &mut Flash, addr, v| b.dut.interlock_write(addr, Width::Word, v);
    word(&mut b, 0x0100_0104, 0x55);
    b.w(MCR, PGM | EHV);
    b.run_ns(43_000);
    assert_eq!(at(&b, 0x0100_0100), 0xFFFF_FFFF_0000_0055);
    // Two word writes to one word fail (RM 32.4.1.1).
    b.w(MCR, PGM);
    word(&mut b, 0x0100_0200, 1);
    word(&mut b, 0x0100_0200, 1);
    b.w(MCR, PGM | EHV);
    b.run_ns(43_000);
    assert_eq!(b.r(MCR) & IDLE, DONE);
}

/// Verifies MEM-011.
#[test]
fn failures_and_locks_show_in_peg() {
    let mut b = unlocked();
    assert_eq!(program(&mut b, 0x00F9_C010, 0xFF00), IDLE);
    // A one cannot replace a zero; the zeros merge.
    assert_eq!(program(&mut b, 0x00F9_C010, 0x0FF0), DONE);
    assert_eq!(at(&b, 0x00F9_C010), 0x0F00);
    // Low 16 KB block 3, offset 3 * 0x4000 + 0x10.
    assert_eq!(b.r(ADR), 1 << 28 | 1 << 24 | 0xC010);
    b.w(0x10, 1 << 19);
    assert_eq!(program(&mut b, 0x00F9_C010, 0), IDLE, "locked");
    assert_eq!(at(&b, 0x00F9_C010), 0x0F00);

    // UTEST is one-time programmable and has its own lock.
    assert_eq!(program(&mut b, 0x0040_1000, 0xAA), IDLE);
    assert_eq!(program(&mut b, 0x0040_1000, 0x22), DONE);
    assert_eq!(at(&b, 0x0040_1000), 0xAA);
    assert_eq!(b.r(ADR) >> 31, 1);
    b.w(0x10, 1 << 31);
    assert_eq!(program(&mut b, 0x0040_1000, 0x22), IDLE);

    let once = C55fmcConfig::mpc5744p([0, 0, 1, 0]);
    let mut b = Bench::new(C55fmc::new(once, Array::default()));
    b.w(0x18, 0);
    assert_eq!(program(&mut b, 0x0100_0000, 0xF0), IDLE);
    assert_eq!(program(&mut b, 0x0100_0000, 0x70), DONE);
    assert_eq!(at(&b, 0x0100_0000), 0xF0);
}

/// Verifies MEM-011.
#[test]
fn erase_works_on_selected_unlocked_blocks() {
    let mut b = unlocked();
    for addr in [0x0080_0000, 0x0080_7FF8, 0x0080_8000, 0x0100_0000] {
        program(&mut b, addr, 0);
    }
    b.w(0x10, 1 << 17); // lock low block 1
    b.w(MCR, ERS);
    b.w(0x38, 3 << 16 | 1);
    let utest = b.dut.interlock_write(0x0040_0000, Width::Word, 0);
    assert_eq!(utest, InterlockResult::Error);
    b.w(MCR, ERS | EHV);
    assert_eq!(b.r(MCR) & EHV, 0);
    b.dut.interlock_write(0x0080_0000, Width::Word, 0);
    b.w(0x38, 0);
    assert_eq!(b.r(0x38), 3 << 16 | 1, "fixed after the interlock write");
    b.w(MCR, ERS | EHV);
    // 16 KB and 32 KB: 168 ms + 217 ms.
    b.run_ns(384_999_999);
    assert_eq!(b.r(MCR) & DONE, 0);
    b.run_ns(1);
    assert_eq!(b.r(MCR) & IDLE, IDLE);
    let read = [0x0080_0000, 0x0080_7FF8, 0x0080_8000, 0x0100_0000].map(|a| at(&b, a));
    assert_eq!(read, [u64::MAX, 0, u64::MAX, 0]);
    b.w(MCR, ERS);
    b.w(MCR, 0);
    assert_eq!(b.r(MCR), IDLE);
}

/// Verifies MEM-011.
#[test]
fn reads_of_a_busy_partition_fail() {
    let mut b = unlocked();
    b.w(MCR, PGM);
    data(&mut b, 0x0100_0000, 0);
    assert!(b.dut.read_allowed(0x0100_0000));
    b.w(MCR, PGM | EHV);
    assert!(b.dut.read_allowed(0x0110_0000), "partition 7");
    assert_eq!(b.r(MCR) & 0x4000, 0);
    assert!(!b.dut.read_allowed(0x0104_0000), "partition 6");
    assert_eq!(b.r(MCR) & 0x4000, 0x4000);
    let r = b.dut.interlock_write(0x0100_0008, Width::Double, 0);
    assert_eq!(r, InterlockResult::Ignored);
    b.run_ns(43_000);
    assert!(b.dut.read_allowed(0x0104_0000));
    b.w(MCR, 0x4000 | PGM | EHV);
    assert_eq!(b.r(MCR) & 0x4000, 0);
}

/// Verifies MEM-011.
#[test]
fn erase_suspend_allows_a_program() {
    let mut b = unlocked();
    program(&mut b, 0x0080_0000, 0);
    b.w(MCR, ERS);
    b.w(0x38, 1 << 16);
    b.dut.interlock_write(0x0080_0000, Width::Word, 0);
    b.w(MCR, ERS | EHV);
    b.run_ns(100_000_000);
    b.w(MCR, ERS | EHV | ESUS);
    b.w(MCR, ERS | ESUS); // ignored until the suspend is complete
    assert_eq!(b.r(MCR) & (EHV | DONE), EHV);
    b.run_ns(16_000);
    assert_eq!(b.r(MCR) & DONE, DONE);
    b.w(MCR, ERS | ESUS);
    b.w(MCR, ERS | ESUS | PGM);
    // The block that waits for its erase refuses the program.
    data(&mut b, 0x0080_0008, 0);
    b.w(MCR, ERS | ESUS | PGM | EHV);
    b.run_ns(43_000);
    assert_eq!(b.r(MCR) & IDLE, DONE);
    b.w(MCR, ERS | ESUS | PGM);
    data(&mut b, 0x0100_0000, 7);
    b.w(MCR, ERS | ESUS | PGM | EHV);
    b.run_ns(43_000);
    assert_eq!((b.r(MCR) & IDLE, at(&b, 0x0100_0000)), (IDLE, 7));
    b.w(MCR, ERS | ESUS | PGM);
    b.w(MCR, ERS | ESUS);
    b.w(MCR, ERS | ESUS | EHV);
    b.reload_flash();
    b.w(MCR, ERS | EHV);
    b.run_ns(67_999_999);
    assert_eq!(b.r(MCR) & DONE, 0);
    b.run_ns(1);
    assert_eq!((b.r(MCR) & IDLE, at(&b, 0x0080_0000)), (IDLE, u64::MAX));
}

/// Verifies MEM-011.
#[test]
fn program_suspend_and_resume() {
    let mut b = unlocked();
    b.w(MCR, PGM);
    data(&mut b, 0x0100_0000, 7);
    b.w(MCR, PGM | EHV);
    b.run_ns(40_000);
    b.w(MCR, PGM | EHV | PSUS);
    b.run_ns(9_400);
    assert_eq!(b.r(MCR) & (DONE | PSUS), DONE | PSUS);
    assert_eq!(at(&b, 0x0100_0000), u64::MAX);
    assert!(b.dut.read_allowed(0x0100_0000));
    b.w(MCR, PGM | EHV);
    b.run_ns(3_000);
    assert_eq!((b.r(MCR) & IDLE, at(&b, 0x0100_0000)), (IDLE, 7));
}

/// Verifies MEM-011.
#[test]
fn abort_and_reset_leave_unknown_data() {
    let mut b = unlocked();
    b.w(MCR, PGM);
    data(&mut b, 0x0100_0000, 7);
    b.w(MCR, PGM | EHV);
    b.run_ns(1_000);
    b.w(MCR, PGM);
    assert_eq!(b.r(MCR) & DONE, 0);
    b.run_ns(16_000);
    assert_eq!(b.r(MCR) & IDLE, DONE);
    assert_eq!(b.dut.array().0[&0x0100_0000], None);
    data(&mut b, 0x0100_0100, 7);
    b.w(MCR, PGM | EHV);
    b.call(|d, c| d.reset(ResetKind::Functional, c));
    assert_eq!((b.r(MCR), b.r(0x18)), (IDLE, u32::MAX));
    assert_eq!(b.dut.array().0[&0x0100_0100], None);
    assert!(b.queue.is_empty());
}

/// Verifies MEM-011.
#[test]
fn simultaneous_changes_follow_the_priority() {
    let mut b = unlocked();
    b.w(MCR, ERS | PGM);
    assert_eq!(b.r(MCR), IDLE | ERS);
    b.w(MCR, PGM);
    assert_eq!(b.r(MCR), IDLE);
    b.w(MCR, PGM);
    b.w(MCR, PGM | ERS);
    assert_eq!(b.r(MCR), IDLE | PGM);
}

/// Verifies MCU-033, MEM-012.
#[test]
fn ecc_events_capture_the_first_address() {
    let mut b = unlocked();
    b.dut.report_ecc(0x0100_0008, true);
    assert_eq!(b.r(MCR), IDLE, "corrections need UT0[SBCE]");
    b.w(0x54, 0x4000_0000);
    assert_eq!(b.r(0x54), 1, "UT0 is locked");
    b.w(0x54, 0xF9F9_9999);
    b.w(0x54, 0xC000_0000);
    b.dut.report_ecc(0x0104_0008, true);
    assert_eq!((b.r(MCR), b.r(ADR)), (IDLE | 0x2000, 0x0804_0008));
    b.dut.report_ecc(0x0108_0000, false);
    b.dut.report_ecc(0x010C_0000, false);
    assert_eq!((b.r(MCR), b.r(ADR)), (IDLE | 0xA000, 0x0808_0000));
    assert!(b.write_unsupported(0x54, 0x8000_0002));
}
