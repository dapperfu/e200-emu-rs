//! CRC, SMPU, MEMU, WKPU and the configuration register blocks.
#[path = "system_support.rs"]
mod support;

use e200_memory::Width;
use sim_nets::Logic;
use sim_peripherals::system::{memu::*, register_blocks::*, wkpu::*, *};
use sim_peripherals::*;
use support::Bench;

fn block(b: RegisterBlock) -> Bench<RegisterBlock> {
    Bench::new(b)
}
fn level(high: bool) -> Logic {
    if high { Logic::High } else { Logic::Low }
}
/// Last level of a trigger source, false before the first change.
fn signal<P>(b: &Bench<P>, wanted: u16) -> bool {
    let mut levels = b.log.iter().filter_map(|(_, e)| match e {
        Effect::Trigger { source, level } if *source == wanted => Some(*level),
        _ => None,
    });
    levels.next_back().unwrap_or(false)
}

/// Published check values of the message "123456789" for each algorithm.
#[test]
fn crc_check_values() {
    let mut b = Bench::new(Crc::new(CrcConfig::MPC5744P));
    assert_eq!([b.r(0), b.r(0x10), b.r(0x20)], [0, 4, 0]);
    assert_eq!([b.r(4), b.r(8), b.r(0xC)], [0, u32::MAX, u32::MAX]);
    let message = |b: &mut Bench<Crc>, base: u32| {
        b.w(base + 4, 0x3132_3334);
        b.w16(base + 4, 0x3536);
        b.w16(base + 6, 0x3738);
        b.w8(base + 5, 0x39);
        b.r(base + 0xC)
    };
    // Ethernet settings (RM 67.7.2): SWAP_BYTEWISE, CRC-32, SWAP and INV.
    b.w(0x10, 0x20 | 4 | 2 | 1);
    assert_eq!(message(&mut b, 0x10), 0xCBF4_3926);
    // CRC-16/CCITT-FALSE with SWAP_BITWISE.
    b.w(0, 0x10);
    assert_eq!(message(&mut b, 0), 0x29B1);
    // CRC-8/SAE-J1850 inverts its output.
    b.w(0x20, 0x10 | 8 | 1);
    assert_eq!(message(&mut b, 0x20), 0x4B);
    b.reload(Crc::new(CrcConfig::MPC5744P));
    assert_eq!(b.r(0xC), 0x29B1);
    assert!(b.write_unsupported(0, 0xC), "reserved polynomial");
    assert!(b.denied(0x30, Width::Word));

    let mut g = Bench::new(Crc::new(CrcConfig::MPC5748G));
    // CRC-8/AUTOSAR.
    g.w(0, 0x10 | 0xC | 1);
    assert_eq!(message(&mut g, 0), 0xDF);
    assert!(g.denied(0x10, Width::Word), "one context");
}

fn access(addr: u32, master: u8, kind: SmpuAccessKind) -> SmpuAccess {
    SmpuAccess {
        addr,
        master,
        supervisor: true,
        kind,
        pid: None,
    }
}

/// Verifies MEM-006.
#[test]
fn smpu_regions_and_error_capture() {
    use SmpuAccessKind::*;
    let mut b = Bench::new(Smpu::new(SmpuConfig::MPC5744P));
    assert_eq!([b.r(0), b.r(4), b.r(0x104)], [0x8002, 0x8004, 0x80]);
    assert!(b.denied(0, Width::Half) && b.denied(0x500, Width::Word));
    assert!(b.dut.check(access(0, 1, Write)).allowed, "disabled");
    // Region 0: master 0 reads and writes, master 1 reads.
    b.w(0x400, 0x4000_0000);
    b.w(0x404, 0x4000_0FFF);
    b.w(0x408, 0b1110 << 28);
    b.w(0x40C, 3);
    b.w(0, 1);
    let ok = b.dut.check(access(0x4000_0FFF, 0, Write));
    assert!(ok.allowed && ok.cache_inhibited);
    assert!(b.dut.check(access(0x4000_0000, 1, Fetch)).allowed);
    assert!(!b.dut.check(access(0x4000_0010, 1, Write)).allowed);
    assert_eq!(b.r(0), 0x4000_8003);
    // Region 0, supervisor data write of master 1.
    let detail = 1 << 31 | 0x80 | 3 << 5 | 1 << 4 | 1;
    assert_eq!([b.r(0x108), b.r(0x10C)], [0x4000_0010, detail]);
    assert!(!b.dut.check(access(0x5000_0000, 1, Read)).allowed, "no hit");
    assert_eq!([b.r(4), b.r(0x108)], [0x4000_8004, 0x4000_0010]);
    b.reload(Smpu::new(SmpuConfig::MPC5744P));
    b.w(0, 0x4000_0001);
    assert_eq!([b.r(0), b.r(4)], [0x8003, 0x8004]);
    // An overlapping region that permits the access wins.
    b.w(0x410, 0x4000_0000);
    b.w(0x414, 0x4000_00FF);
    b.w(0x418, 0b0011 << 28);
    b.w(0x41C, 1);
    let both = b.dut.check(access(0x4000_0010, 1, Write));
    assert!(both.allowed && !both.cache_inhibited);
    // A write to word 0-2 clears VLD, and RO ends all writes.
    b.w(0x418, 0);
    assert_eq!(b.r(0x41C), 0);
    b.w(0x41C, 9);
    b.w(0x410, 1);
    b.w(0x41C, 0);
    assert_eq!([b.r(0x410), b.r(0x41C)], [0x4000_0000, 9]);
}

/// Verifies MEM-006.
#[test]
fn smpu_descriptors_of_the_mpc5748g() {
    use SmpuAccessKind::*;
    let mut b = Bench::new(Smpu::new(SmpuConfig::MPC5748G));
    assert_eq!([b.r(0), b.r(0x108), b.r(0x404)], [0x8008, 0x80, 0xF]);
    b.w(0x400, 0x4000_0000);
    b.w(0x404, 0x4000_0FFF);
    b.w(0x40C, 0x8400_0000);
    assert_eq!(b.r(0x40C), 0, "sets need FMT = 1");
    // Master 0 uses set 1: supervisor read and user read.
    b.w(0x408, 1 << 30);
    b.w(0x40C, 0b100100 << 26 | 0x10);
    b.w(0x410, 0x2A0F_0001);
    b.dut.set_master(2);
    b.w(0x414, 5);
    assert_eq!(b.r(0x414), 0x0200_0005);
    b.w(0, 1);
    let with_pid = |pid, kind| SmpuAccess {
        pid: Some(pid),
        supervisor: false,
        ..access(0x4000_0010, 0, kind)
    };
    assert!(b.dut.check(with_pid(0x25, Read)).allowed, "masked PID bits");
    assert!(!b.dut.check(with_pid(0x25, Fetch)).allowed);
    // PID, user instruction read of master 0, region 0.
    let error = [b.r(0x100), b.r(0x104), b.r(0x108)];
    assert_eq!(error, [0x4000_0010, 0x2500_0000, 0x8000_0080]);
    b.w(0, 0x8000_0001);
    assert!(!b.dut.check(with_pid(0x35, Read)).allowed);
    assert_eq!(b.r(0x108), 0x80, "no hit");
    // Only the owner changes a locked descriptor.
    b.dut.set_master(0);
    b.w(0x414, 0);
    assert_eq!(b.r(0x414), 0x0200_0005);
    b.dut.set_master(2);
    b.w(0x414, 0);
    assert_eq!(b.r(0x414), 0);
}

fn memory_error(kind: MemoryKind, addr: u32, corrected: bool) -> MemoryError {
    MemoryError {
        kind,
        source: 3,
        addr,
        corrected,
    }
}

/// Verifies MEM-012.
#[test]
fn memu_tables_and_overflow() {
    use MemoryKind::*;
    let mut b = Bench::new(Memu::new(MemuConfig::MPC5744P));
    let report = |b: &mut Bench<Memu>, e| b.call(|d, c| d.report(e, c));
    report(&mut b, memory_error(Flash, 0x0100_0000, false));
    // RM 7.12.2: the entry and F_UCE.
    assert_eq!([b.r(0xCC0), b.r(0xCC4)], [1 << 31, 0x0100_0000]);
    assert_eq!(b.r(4), 0x800);
    assert!(signal(&b, 7));
    b.w(4, 0x800);
    assert!(!signal(&b, 7));
    report(&mut b, memory_error(Flash, 0x0100_0000, false));
    assert_eq!(b.r(4), 0, "known address");
    report(&mut b, memory_error(Flash, 0x0100_0008, false));
    assert_eq!([b.r(4), b.r(0xCC8)], [0x200, 1 << 28]);
    assert!(signal(&b, 8));

    for n in 0..10 {
        report(&mut b, memory_error(SystemRam, 0x4000_0000 + n, true));
    }
    assert_eq!([b.r(0x68), b.r(0x6C)], [0x8000_00FF, 0x4000_0009]);
    assert_eq!(b.r(4) & 0x1F, 0x10);
    b.reload(Memu::new(MemuConfig::MPC5744P));
    report(&mut b, memory_error(SystemRam, 0x4000_0100, true));
    assert_eq!([b.r(4) & 0x1F, b.r(0x78)], [0x14, 1 << 28]);
    // The software reset keeps the tables.
    b.w(0, 0x8000);
    assert_eq!([b.r(0), b.r(4), b.r(0x78)], [0, 0, 0]);
    assert_eq!(b.r(0x68), 0x8000_00FF);
    // A software entry and a forced flag report as well.
    b.w(0x620, 1 << 31);
    assert_eq!(b.r(4), 0x10_0000);
    b.w(0xC, 1);
    b.w(4, u32::MAX);
    assert_eq!(b.r(4), 1);
    b.w(0xC, 0);
    b.w(4, 1);
    assert_eq!(b.r(4), 0);
    assert!(b.write_denied(0x10, Width::Word, 0));

    let mut g = Bench::new(Memu::new(MemuConfig::MPC5748G_1));
    // MPC5748GRM Rev. 7.1, Table 75-11 and the note below it.
    report(&mut g, memory_error(SystemRam, 0x4000_0000, false));
    report(&mut g, memory_error(SystemRam, 0x4000_0008, false));
    let system = [0x38, 0x3C, 0x40].map(|off| g.r(off));
    assert_eq!(system, [1 << 31, 0x4000_0000, 1 << 28]);
    report(&mut g, memory_error(PeripheralRam, 0x20, false));
    assert_eq!([g.r(0x628), g.r(0x62C), g.r(0x630)], [1 << 31, 0x20, 0]);
    assert_eq!((g.r(0xC20), g.r(0xC30)), (0, 0));
    assert!(g.denied(0x44, Width::Word) && g.denied(0xC34, Width::Word));
}

/// Verifies MCU-010.
#[test]
fn wkpu_nmi() {
    let mut b = Bench::new(Wkpu::new(WkpuConfig::MPC5744P));
    assert_eq!([b.r(0), b.r(8)], [0, 0]);
    let edge = |b: &mut Bench<Wkpu>, high| b.call(|d, c| d.input(NMI, level(high), c));
    edge(&mut b, true);
    assert_eq!(b.r(0), 0, "disabled");
    // Machine check request, wakeup and falling edges.
    b.w(8, 0x5200_0000);
    edge(&mut b, false);
    assert_eq!(b.r(0), 1 << 31);
    assert!(signal(&b, TO_MACHINE_CHECK) && signal(&b, WAKEUP) && !signal(&b, TO_NMI));
    edge(&mut b, true);
    b.reload(Wkpu::new(WkpuConfig::MPC5744P));
    edge(&mut b, false);
    assert_eq!(b.r(0), 3 << 30);
    b.w(0, 1 << 31);
    assert!(
        signal(&b, TO_MACHINE_CHECK),
        "the overrun flag holds the request"
    );
    b.w(0, 1 << 30);
    assert!(!signal(&b, TO_MACHINE_CHECK) && !signal(&b, WAKEUP));
    b.w8(8, 0x82);
    b.w8(8, 0);
    assert_eq!(b.r(8), 0x8200_0000, "locked");
}

/// Verifies MCU-010.
#[test]
fn wkpu_sources_and_reset_request() {
    let mut b = Bench::new(Wkpu::new(WkpuConfig::MPC5748G));
    assert_eq!(b.r(8), 0x6060_6060);
    assert!(b.denied(0x14, Width::Half));
    let source = |b: &mut Bench<Wkpu>, n, high| {
        b.call(|d, c| d.input(Port(SOURCE + n), level(high), c));
    };
    // Settings of the lp_stop example: rising edges of sources 1 and 6, wakeup from 1.
    b.w(0x28, 0x42);
    b.w(0x1C, 2);
    source(&mut b, 6, true);
    assert_eq!(b.r(0x14), 0x40);
    assert!(!signal(&b, WAKEUP));
    source(&mut b, 1, true);
    assert!(signal(&b, WAKEUP));
    b.w(0x14, 2);
    assert!(!signal(&b, WAKEUP));
    b.w(0x18, 0x40);
    assert!(b.irq(0));
    b.w(0x14, 0x40);
    assert!(!b.irq(0));
    b.w(0x2C, 1 << 31);
    b.w(0x18, 1 << 31);
    source(&mut b, 31, true);
    source(&mut b, 31, false);
    assert!(b.irq(3));

    // One NMI pin serves the cores and the reset request.
    b.w(8, 0x6004_2404);
    b.call(|d, c| d.input(NMI, Logic::High, c));
    assert_eq!(b.r(0), 0x0080_8080);
    assert!(signal(&b, TO_NMI + 1) && signal(&b, TO_CRITICAL + 2));
    assert!(signal(&b, RESET_REQUEST) && !signal(&b, TO_NMI));
}

/// Verifies MCU-008, MCU-033.
#[test]
fn flash_controller_registers() {
    let mut b = block(RegisterBlock::pflash_mpc5744p());
    let values = [0, 8, 0xC, 0x10, 0x14, 0x178].map(|off| b.r(off));
    assert_eq!(values, [0x601, 0, u32::MAX, 0, 0, 0]);
    assert!(b.denied(4, Width::Word) && b.denied(0, Width::Byte));
    b.w(0, u32::MAX);
    assert_eq!(b.r(0), 0xFFFF_EF57);
    b.w(8, 1 << 16);
    b.w(0, 0x600);
    assert_eq!(b.r(0), 0x601, "BFEN is locked");
    b.w(8, 0);
    b.w(0, 0x600);
    assert_eq!(b.r(0), 0x600);
    assert!(b.write_unsupported(0x10, 1), "flash remapping");
    let mut g = block(RegisterBlock::pflash_mpc5748g());
    assert_eq!([4, 0x18, 0x1F8].map(|off| g.r(off)), [1, 1, 0]);
}

/// Verifies MCU-008.
#[test]
fn crossbar_locks_and_priorities() {
    let mut b = block(RegisterBlock::xbar_mpc5744p(0));
    assert_eq!(b.r(0x700), 0x0320_0010);
    assert!(b.write_denied(0, Width::Word, 0x0320_0011), "equal levels");
    assert!(
        b.write_denied(0, Width::Word, 0x0720_0010),
        "level of no master"
    );
    b.w(0, 0x0120_0003);
    assert_eq!(b.r(0), 0x0120_0003);
    b.w(0x10, 1 << 31);
    assert!(b.write_denied(0, Width::Word, 0x0320_0010));
    assert!(b.write_denied(0x10, Width::Word, 0));
    b.w(0x100, 0x0120_0003);

    let mut g = block(RegisterBlock::axbs_mpc5748g(7));
    assert_eq!(
        [0x600, 0x610, 0xF00].map(|off| g.r(off)),
        [0x7654_3210, 0x00FF_0010, 0]
    );
    // Slave port 3 settings of the example start-up code.
    g.w(0x300, 0x7654_3201);
    assert!(g.denied(0x700, Width::Word));
}

/// Verifies MCU-008.
#[test]
fn bridge_and_platform_registers() {
    let mut p = block(RegisterBlock::aips_mpc5744p(0));
    let values = [0, 0x100, 0x10C, 0x140, 0x1BC].map(|off| p.r(off));
    let expected = [
        0x7000_0000,
        0x5400_4040,
        0x0040_0004,
        0x4444_4444,
        0x4444_4444,
    ];
    assert_eq!(values, expected);
    p.w(0, u32::MAX);
    assert_eq!(p.r(0), 0x7F77_77FF);
    let mut a = block(RegisterBlock::aips_a_mpc5748g());
    let values = [0, 4, 0x108, 0x140, 0x1A4, 0x1BC].map(|off| a.r(off));
    let expected = [
        0x7775_0000,
        0x7770_0000,
        0x4000_4440,
        0x4444_4045,
        0x4004_4440,
        0x0004_0000,
    ];
    assert_eq!(values, expected);
    let mut other = block(RegisterBlock::aips_b_mpc5748g());
    assert_eq!(
        [4, 0x148, 0x1B8].map(|off| other.r(off)),
        [0x7770_0050, 0x44, 0x0400_0000]
    );

    let mut m = block(RegisterBlock::pcm_mpc5748g());
    assert_eq!([0, 0x10].map(|off| m.r(off)), [0x0303_0300, 0x1111_1011]);
    let mut r = block(RegisterBlock::pramc());
    r.w(0, u32::MAX);
    assert_eq!(r.r(0), 0x3C1);
}

/// Verifies MCU-008, MCU-033.
#[test]
fn power_and_boot_status() {
    let mut b = block(RegisterBlock::mc_pcu());
    assert_eq!([b.r(0), b.r(0x40)], [0x5FF, 1]);
    assert_eq!([b.r16(0x42), b.r8(0x43)], [1, 1]);
    assert!(b.write_denied(0x40, Width::Word, 0));

    let mut b = block(RegisterBlock::pmc_mpc5744p());
    assert_eq!(
        [0, 0x30, 0x10C, 0x13C].map(|off| b.r(off)),
        [2, 0x7C98, 0x0303, 0x7F]
    );
    assert!(b.write_unsupported(0x70, 1));
    let mut b = block(RegisterBlock::pmcdig_mpc5748g());
    b.w(0, u32::MAX);
    assert_eq!(b.r(0), 0x0011_0111);
    let mut b = block(RegisterBlock::eim_mpc5744p());
    assert!(b.write_unsupported(0, 1));

    let boot = SscmStatus {
        status: 0x6060,
        memconfig: 0x2C5 << 6 | 2 << 1,
        start_address: 0x00FA_0010,
        ..SscmStatus::default()
    };
    let mut b = block(RegisterBlock::sscm_mpc5744p(boot));
    assert_eq!(b.r(0), 0x6060_B144);
    b.w16(0, 0x4000);
    assert_eq!([b.r16(0), b.r(0x28)], [0x2060, 0x00FA_0010]);
    assert_eq!(b.r(0x30), 0, "holes read as zero");
}

/// Verifies MCU-008, MCU-033.
#[test]
fn self_test_and_security_status() {
    let result = SelfTestResult {
        lbist: [0xF, 0xF],
        ..SelfTestResult::default()
    };
    let mut b = block(RegisterBlock::stcu2_mpc5744p(result));
    assert_eq!([0x24, 0x2C, 0x30].map(|off| b.r(off)), [0, 0xF, 0xF]);
    assert!(b.write_unsupported(8, 0));
    assert!(b.write_unsupported(0x1E4, 0));
    let mut b = block(RegisterBlock::stcu2_mpc5748g(result));
    assert_eq!(b.r(0x2C), 0xF);

    let locks = [[u32::MAX, 0xFFFF, u32::MAX, 0x6F1F_FFFF]; 4];
    let mut b = block(RegisterBlock::pass_mpc5748g(1, locks, false));
    b.w(0x100, 0);
    b.w(0x10C, 1 << 31);
    assert_eq!([b.r(0x100), b.r(0x10C)], [0, 0x0F00_0000]);
    assert!(b.write_unsupported(0x20, 0));
    let mut b = block(RegisterBlock::pass_mpc5748g(1, locks, true));
    b.w(0x13C, 1 << 31);
    b.w(0x130, 0);
    assert_eq!(b.r(0x130), u32::MAX, "locked group");
    b.w(0x120, 0);
    assert_eq!(b.r(0x120), 0);

    let mut b = block(RegisterBlock::tdm_mpc5748g(0x00F9_0000));
    assert_eq!([b.r(0), b.r(8)], [0x3F, 0x00F9_0000]);
    b.w(0x14, 0x55AA_5A5A);
    b.w(0x18, 1);
    b.reload(RegisterBlock::tdm_mpc5748g(0x00F9_0000));
    b.w(0x18, 0x55AA_5A5A);
    assert_eq!([b.r(0), b.r(0x18)], [0x3D, 1], "a key is writable once");
    assert!(b.write_denied(0, Width::Word, 0));
}

/// None of these blocks needs events, and each one states its limits.
#[test]
fn capabilities_state_the_limits() {
    let b = block(RegisterBlock::pramc());
    assert!(b.queue.is_empty());
    let c = b.dut.capabilities();
    assert_eq!(c[0].status, CapabilityStatus::Partial);
}
