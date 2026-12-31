//! Register protection, semaphores, clock monitors and fault collection.
#[path = "system_support.rs"]
mod support;

use e200_memory::Width;
use sim_nets::{Drive, Logic};
use sim_peripherals::system::{reg_prot::*, *};
use sim_peripherals::*;
use support::Bench;

fn triggers<P: Peripheral>(b: &Bench<P>, source: u16) -> Vec<(u64, bool)> {
    b.log
        .iter()
        .filter_map(|(t, e)| match e {
            Effect::Trigger { source: s, level } if *s == source => Some((t.0 / 1000, *level)),
            _ => None,
        })
        .collect()
}

// Register protection, MPC5744P RM chapter 71.

fn protected() -> Protected<Siul2> {
    // Unit sizes as in figure 71-7: 0x18 as 16 bits, 0x1A free, 0x1B as 8 bits.
    let units = [(0x18, 1, 2), (0x1B, 1, 1), (0x28, 2, 4), (0x30, 1, 4)];
    let ranges = units.map(|(off, n, size)| Range { off, n, size });
    Protected::new(Siul2::new(Siul2Config::mpc5744p(false)), &ranges)
}

#[test]
fn mirror_writes_lock_the_register() {
    let mut b = Bench::new(protected());
    b.w(0x28, 0x1234);
    b.w(0x2028, 0x5678);
    assert_eq!((b.r(0x28), b.r(0x2028)), (0x5678, 0x5678));
    assert_eq!(b.r8(0x380A), 0x0F);
    assert!(b.write_denied(0x28, Width::Word, 0) && b.write_denied(0x202B, Width::Byte, 0));
    assert_eq!(b.r(0x28), 0x5678);
    b.reload(protected());
    assert!(b.write_denied(0x28, Width::Word, 0));
    // The enable bit of the first byte governs a 32-bit unit.
    b.w8(0x380A, 0x70);
    assert!(b.write_denied(0x28, Width::Word, 0));
    b.w8(0x380A, 0x80);
    b.w(0x28, 1);
    b.w(0x2020, 5); // unprotected: the mirror only writes
    b.w(0x20, 6);
}

/// Verifies MEM-006.
#[test]
fn lock_registers_follow_the_unit_sizes() {
    let mut b = Bench::new(protected());
    b.w8(0x3806, 0x99); // figure 71-7: SLB0 is copied to SLB1, SLB2 stays 0
    assert_eq!(b.r8(0x3806), 0x0D);
    // One locked byte blocks the whole access.
    assert!(b.write_denied(0x1A, Width::Half, 0));
    b.w8(0x1A, 0xFF);
    assert_eq!(b.r(0x18), 0x0000_FF00);
    // A 32-bit lock register without a protected byte does not exist.
    assert!(b.denied(0x3810, Width::Word) && b.write_denied(0x3810, Width::Byte, 0xFF));
    for off in [0x1800, 0x1FFC, 0x3E00, 0x3FF8, 0x4000] {
        assert!(b.denied(off, Width::Word), "{off:X}");
    }
}

/// Verifies MEM-006, MEM-007.
#[test]
fn hard_lock_and_user_mode() {
    let mut b = Bench::new(protected());
    b.dut.set_user_mode(true);
    assert!(b.write_denied(0x28, Width::Word, 1));
    assert_eq!(b.r(0x28), 0);
    b.dut.set_user_mode(false);
    b.w(0x3FFC, 0x0080_0000);
    b.dut.set_user_mode(true);
    b.w(0x28, 1);
    assert!(b.write_denied(0x380A, Width::Byte, 0xFF));
    b.dut.set_user_mode(false);
    b.w8(0x3FFC, 0x80);
    assert_eq!(b.r(0x3FFC), 0x8080_0000);
    b.w(0x3FFC, 0);
    assert_eq!(b.r(0x3FFC), 0x8000_0000, "only a reset clears HLB");
    assert!(b.write_denied(0x380A, Width::Byte, 0xFF) && b.write_denied(0x2028, Width::Word, 1));
    b.w(0x28, 2);
    b.call(|d, c| d.reset(ResetKind::Functional, c));
    assert_eq!(b.r(0x3FFC), 0);
}

/// Verifies MEM-006.
#[test]
fn device_tables_name_the_protected_registers() {
    let mut b = Bench::new(Protected::new(
        Siul2::new(Siul2Config::mpc5744p(false)),
        ranges(MPC5744P, "SIUL2"),
    ));
    b.w(0x2240, 0);
    assert!(b.write_denied(0x240, Width::Word, 1));
    assert!(ranges(MPC5748G, "STM").is_empty());
}

// Semaphores, MPC5748G RM chapter 19.

/// Verifies MCU-008.
#[test]
fn gates_belong_to_the_locking_core() {
    let mut b = Bench::new(Sema42::new());
    let write = |b: &mut Bench<Sema42>, master, off, v| {
        b.dut.set_master(master);
        b.w8(off, v);
    };
    write(&mut b, 0, 3, 2); // the lock value of another core
    assert_eq!(b.r8(3), 0);
    write(&mut b, 1, 3, 2);
    write(&mut b, 0, 3, 1);
    write(&mut b, 0, 3, 0);
    assert_eq!(b.r(0), 2);
    write(&mut b, 1, 3, 0);
    assert_eq!(b.r8(3), 0);
    assert!(b.write_denied(0, Width::Word, 0) && b.denied(0x40, Width::Byte));
}

/// Verifies MCU-008.
#[test]
fn gate_reset_needs_two_writes_of_one_master() {
    let mut b = Bench::new(Sema42::new());
    b.dut.set_master(2);
    b.w8(5, 3);
    b.w8(6, 3);
    b.dut.set_master(1);
    b.w16(0x40, 0xE200);
    assert_eq!(
        b.r16(0x40),
        0x1100,
        "waiting for the second write of master 1"
    );
    b.dut.set_master(2);
    b.w16(0x40, 0x1D05);
    assert_eq!((b.r8(5), b.r16(0x40)), (3, 0x0200));
    b.w16(0x40, 0xE200);
    b.reload(Sema42::new());
    b.w16(0x40, 0x1D05);
    assert_eq!((b.r8(5), b.r8(6), b.r16(0x40)), (0, 3, 0x0205));
    b.w16(0x40, 0xE200);
    b.w16(0x40, 0x1DFF);
    assert_eq!(b.r8(6), 0);
}

// Clock monitor, MPC5744P RM 13.7 and chapter 26.

fn cmu0() -> Bench<Cmu> {
    let mut b = Bench::new(Cmu::new(CmuConfig::MPC5744P_CMU0));
    b.clock(cmu::CLOCK_REFERENCE, 16_000_000);
    b.clock(cmu::CLOCK_CRYSTAL, 40_000_000);
    b.clock(cmu::CLOCK_MONITORED, 200_000_000);
    b.call(|d, c| d.trigger(cmu::MONITORED_ON, true, c));
    b.call(|d, c| d.trigger(cmu::CRYSTAL_ON, true, c));
    b
}

/// Verifies MCU-008, MCU-033.
#[test]
fn cmu_registers_depend_on_the_instance() {
    let mut b = cmu0();
    let values = [0, 4, 8, 0xC, 0x10, 0x18].map(|off| b.r(off));
    assert_eq!(values, [6, 0, 0xFFF, 0, 0, 0]);
    // No exception for a missing register: MPC5744PRM Rev. 6, 7.11.1.4.
    assert_eq!(b.r(0x14), 0);
    assert!(b.write_unsupported(0, 0x106));
    let mut b = Bench::new(Cmu::new(CmuConfig::MPC5744P_CMU));
    b.w(0x18, 1);
    assert_eq!((b.r(4), b.r(0x18)), (0, 0));
    let mut g = Bench::new(Cmu::new(CmuConfig::MPC5748G));
    assert!(g.denied(0x14, Width::Word));
    b.w(0, u32::MAX);
    assert_eq!(b.r(0), 7);
}

#[test]
fn frequency_limits_raise_events() {
    // RM 26.5.3: a 16 MHz reference and a 200 MHz clock compare as HFREF = 800.
    let mut b = cmu0();
    b.w(8, 800);
    b.w(0xC, 800);
    b.w(0, 7);
    assert_eq!(b.r(0x10), 0);
    b.w(8, 799);
    assert_eq!(b.r(0x10), 4);
    b.w(8, 842);
    b.w(0x10, 4);
    assert_eq!(b.r(0x10), 0);
    b.w(0xC, 801);
    assert_eq!(b.r(0x10), 2);
    assert_eq!(triggers(&b, cmu::FHH), [(0, true), (0, false)]);
    assert_eq!(triggers(&b, cmu::FLL), [(0, true)]);
    b.w(0, 6);
    assert_eq!(triggers(&b, cmu::FLL).last(), Some(&(0, false)));
}

#[test]
fn crystal_loss_raises_olr() {
    let mut b = cmu0();
    b.clock(cmu::CLOCK_CRYSTAL, 2_000_000);
    assert_eq!(b.r(0x10), 0, "the limit is 16 MHz / 8");
    b.clock(cmu::CLOCK_CRYSTAL, 1_999_999);
    assert_eq!(b.r(0x10), 1);
    assert_eq!(triggers(&b, cmu::OLR), [(0, true)]);
    b.call(|d, c| d.trigger(cmu::CRYSTAL_ON, false, c));
    b.w(0x10, 1);
    assert_eq!(b.r(0x10), 0);
}

#[test]
fn frequency_meter_counts_crystal_cycles() {
    let mut b = cmu0();
    b.w(0x18, 1600); // 100 us of the 16 MHz clock
    b.w(0, 0x0080_0006);
    b.run_ns(99_999);
    assert_eq!(b.r(0), 0x0080_0006);
    b.w(0, 6);
    assert_eq!(b.r(0), 0x0080_0006, "software cannot stop the measurement");
    b.reload(Cmu::new(CmuConfig::MPC5744P_CMU0));
    b.run_ns(1);
    assert_eq!((b.r(0), b.r(4), b.events), (6, 4000, 1));
}

// Fault collection, MPC5744P RM 7.12.3 and chapter 69.

const CTRL: u32 = 0;
const CFG: u32 = 8;
const NCFS_CFG0: u32 = 0x4C;
const NCF_S0: u32 = 0x80;
const NCF_E0: u32 = 0x94;
const NCF_TOE0: u32 = 0xA4;
const NCF_TO: u32 = 0xB4;
const STAT: u32 = 0xC0;
const IRQ_STAT: u32 = 0xE0;
const ALARM_EN0: u32 = 0xFC;
const NMI_EN0: u32 = 0x10C;
const EOUT_EN0: u32 = 0x11C;

fn fccu() -> Bench<Fccu> {
    let mut b = Bench::new(Fccu::new(FccuConfig::mpc5744p(8)));
    b.clock(fccu::CLOCK_SAFE, 16_000_000);
    b
}
fn configure(b: &mut Bench<Fccu>, writes: &[(u32, u32)]) {
    b.w(0xF0, 0xBC);
    b.w(4, 0x9137_56AF);
    b.w(CTRL, 1);
    assert_eq!((b.r(CTRL) & 0xC0, b.r(STAT) & 7), (0xC0, 1));
    for (off, v) in writes {
        b.w(*off, *v);
    }
    b.w(4, 0x825A_132B);
    b.w(CTRL, 2);
    assert_eq!(b.r(CTRL) & 0xC0, 0xC0);
}
fn fault(b: &mut Bench<Fccu>, n: u16, level: bool) {
    b.call(|d, c| d.trigger(n, level, c));
}
fn clear(b: &mut Bench<Fccu>, word: u32, bits: u32) {
    b.w(0x90, 0xAB34_98FE);
    b.w(NCF_S0 + 4 * word, bits);
}

/// Verifies MCU-008, MCU-031.
#[test]
fn fccu_reset_values_and_configuration_lock() {
    let mut b = fccu();
    for (off, v) in [
        (0, 0xC0),
        (CFG, 8),
        (0x1C, 0xFFFF_FFFF),
        (0x20, 0xFF7F_FFFF),
        (0x24, 0x7FF),
        (NCFS_CFG0, 0),
        (NCF_E0, 0xFFFF_FFFF),
        (0x98, 0x0778_003F),
        (0x9C, 0x720),
        (0xAC, 0x7FF),
        (NCF_TO, 0xFFFF),
        (0xB8, 6),
        (STAT, 0),
        (0xF8, 0),
    ] {
        assert_eq!(b.r(off), v, "{off:X}");
    }
    assert!(b.write_denied(CFG, Width::Word, 0));
    // No exception for a missing register: MPC5744PRM Rev. 6, 7.11.1.4. NXP's
    // FLASH_ECC_Error_Injection clears a fourth status register that does not exist.
    b.w(0x90, 0xAB34_98FE);
    b.w(0x8C, u32::MAX);
    assert_eq!((b.r(0x8C), b.r(CTRL)), (0, 0xC0));
    // Locked after reset.
    b.w(4, 0x9137_56AF);
    b.w(CTRL, 1);
    assert_eq!((b.r(CTRL), b.r(STAT)), (0x80, 0));
    b.w(0xF0, 0xBC);
    b.w(CTRL, 1);
    assert_eq!(b.r(CTRL), 0x80, "the key is missing");
    b.w(CTRL, 15);
    assert_eq!(b.r(CTRL), 0);
    configure(&mut b, &[(NCF_TO, 100)]);
    assert_eq!(b.r(NCF_TO), 100);
    b.w(0xF4, 0xFF);
    b.w(4, 0x9137_56AF);
    b.w(CTRL, 1);
    assert_eq!(b.r(CTRL), 0x80, "locked until the next reset");
    let mut g = Bench::new(Fccu::new(FccuConfig::MPC5748G));
    assert!(g.denied(0x8C, Width::Word));
    let values = [CFG, NCFS_CFG0, 0x54, NCF_E0, 0x98, 0xF8].map(|off| g.r(off));
    assert_eq!(values, [8, 0x0008_2000, 8, 0x240, 2, 0x270F_0000]);
}

/// Verifies MCU-031.
#[test]
fn configuration_timeout_restores_the_defaults() {
    let mut b = fccu();
    b.w(0xE4, 1);
    b.w(0xF0, 0xBC);
    b.w(4, 0x9137_56AF);
    b.w(CTRL, 1);
    b.w(NCF_E0, 0);
    assert!(b.write_denied(0xB8, Width::Word, 0));
    // 2^(6 + 10) cycles of 62.5 ns = 4.096 ms.
    b.run_ns(4_095_999);
    b.w(CTRL, 19);
    assert_eq!((b.r(STAT) & 7, b.r(0xE8)), (1, 1));
    b.run_ns(1);
    assert_eq!((b.r(STAT) & 7, b.r(NCF_E0)), (0, u32::MAX));
    assert!(b.irq(1));
    b.w(IRQ_STAT, 1);
    assert!(!b.irq(1));
    assert_eq!(b.events, 1);
}

/// Verifies MCU-031.
#[test]
fn alarm_becomes_a_fault_after_the_timeout() {
    let mut b = fccu();
    configure(
        &mut b,
        &[
            (NCF_TO, 1600), // 100 us
            (ALARM_EN0, 1 << 7),
            (NMI_EN0, 1 << 7),
            (EOUT_EN0, 1 << 7),
        ],
    );
    fault(&mut b, 7, true);
    assert_eq!((b.r(STAT) & 7, b.r(0xC4), b.r(NCF_S0)), (2, 8, 1 << 7));
    assert!(b.irq(0));
    // Recovery in time.
    fault(&mut b, 7, false);
    clear(&mut b, 0, 1 << 7);
    assert_eq!((b.r(STAT) & 7, b.irq(0)), (0, false));
    fault(&mut b, 7, true);
    b.run_ns(60_000);
    b.w(CTRL, 17);
    assert_eq!(b.r(0xE8), 640);
    b.reload(Fccu::new(FccuConfig::mpc5744p(8)));
    b.run_ns(39_999);
    assert_eq!(b.r(STAT) & 7, 2);
    b.run_ns(1);
    assert_eq!((b.r(STAT) & 7, b.r(0xC8)), (3, 0x208));
    assert_eq!(b.r(IRQ_STAT), 6);
    assert_eq!(triggers(&b, fccu::NMI), [(100_000, true)]);
    // The flag stays while the source is active, and needs the key.
    clear(&mut b, 0, 1 << 7);
    assert_eq!(b.r(NCF_S0), 1 << 7);
    fault(&mut b, 7, false);
    b.w(NCF_S0, 1 << 7);
    assert_eq!((b.r(CTRL), b.r(NCF_S0)), (0x80, 1 << 7));
    clear(&mut b, 0, 1 << 7);
    assert_eq!((b.r(STAT) & 7, b.r(NCF_S0)), (0, 0));
    b.w(CTRL, 13);
    assert_eq!((b.r(0xC4), b.r(0xC8)), (0, 0));
}

/// Verifies MCU-031.
#[test]
fn hard_faults_request_resets() {
    let mut b = fccu();
    // NCF[14] short, NCF[15] long, both without a timeout.
    configure(
        &mut b,
        &[(NCF_TOE0, 0), (NCFS_CFG0, 0x9000_0000), (0x1C, !(1 << 15))],
    );
    fault(&mut b, 14, true);
    assert_eq!((b.r(STAT) & 7, b.r(0xCC)), (3, 0x20F));
    assert_eq!(triggers(&b, fccu::SHORT_RESET), [(0, true), (0, false)]);
    fault(&mut b, 15, true);
    assert_eq!(triggers(&b, fccu::LONG_RESET), [(0, true), (0, false)]);
    // NCF[15] is hardware-recoverable: it clears with its input.
    fault(&mut b, 15, false);
    assert_eq!(b.r(NCF_S0), 1 << 14);
    // A functional reset keeps the state, a destructive one clears the configuration.
    fault(&mut b, 14, false);
    b.call(|d, c| d.reset(ResetKind::Functional, c));
    assert_eq!((b.r(NCF_S0), b.r(NCF_TOE0)), (1 << 14, 0));
    b.call(|d, c| d.reset(ResetKind::Destructive, c));
    assert_eq!((b.r(NCF_S0), b.r(NCF_TOE0)), (0, u32::MAX));
}

/// Verifies MCU-031.
#[test]
fn faults_in_the_configuration_state_wait() {
    let mut b = fccu();
    b.w(0xF0, 0xBC);
    b.w(4, 0x9137_56AF);
    b.w(CTRL, 1);
    b.w(NCF_TOE0, 0);
    b.w(NCFS_CFG0, 1);
    fault(&mut b, 0, true);
    assert_eq!((b.r(STAT) & 7, b.r(NCF_S0)), (1, 1));
    assert!(triggers(&b, fccu::SHORT_RESET).is_empty());
    b.w(4, 0x825A_132B);
    b.w(CTRL, 2);
    assert_eq!(b.r(STAT) & 7, 3);
    assert_eq!(triggers(&b, fccu::SHORT_RESET).len(), 2);
}

/// Verifies MCU-031, MCU-033.
#[test]
fn fake_faults_and_masked_faults() {
    let mut b = fccu();
    configure(&mut b, &[(NCF_E0, 0)]);
    fault(&mut b, 3, true);
    assert_eq!(
        (b.r(STAT) & 7, b.r(NCF_S0)),
        (0, 8),
        "masked: only the flag"
    );
    b.w(0xDC, 5);
    assert_eq!((b.r(STAT) & 7, b.r(NCF_S0)), (2, 0x28));
    clear(&mut b, 0, 0x20);
    assert_eq!((b.r(STAT) & 7, b.r(NCF_S0)), (0, 8));
    assert!(b.write_unsupported(0xDC, 0x7F));
    assert!(b.write_unsupported(CTRL, 8));
}

fn pins(b: &Bench<Fccu>) -> Vec<(u64, u16, Drive)> {
    b.log
        .iter()
        .filter_map(|(t, e)| match e {
            Effect::Output { port, drive } => Some((t.0 / 1000, port.0, *drive)),
            _ => None,
        })
        .collect()
}

/// Verifies MCU-031.
#[test]
fn bistable_error_pins_hold_the_fault() {
    let (low, high) = (Drive::strong(false), Drive::strong(true));
    let mut b = fccu();
    configure(
        &mut b,
        &[
            (CFG, 0x0100_0088),
            (NCF_TOE0, 0),
            (EOUT_EN0, 1),
            (0xF8, 50), // T_min = 300 us
        ],
    );
    assert_eq!(pins(&b), [(0, 0, high), (0, 1, low)]);
    assert_eq!(b.r(STAT), 0x10);
    fault(&mut b, 0, true);
    fault(&mut b, 0, false);
    clear(&mut b, 0, 1);
    assert_eq!(
        b.r(STAT),
        0x28,
        "normal state, but the pins still show the fault"
    );
    b.run_ns(400_000);
    assert_eq!(
        pins(&b)[2..],
        [
            (0, 0, low),
            (0, 1, high),
            (300_000, 0, high),
            (300_000, 1, low)
        ]
    );
    assert_eq!(b.events, 1, "static pins need no events");
}

/// Verifies MCU-031.
#[test]
fn dual_rail_pins_toggle_at_the_programmed_rate() {
    let mut b = fccu();
    // Prescaler 0: 16 MHz / 4096, so a half period lasts 128 us.
    configure(&mut b, &[(CFG, 0x0100_0000), (NCF_TOE0, 0)]);
    b.run_ns(256_000);
    let edges: Vec<_> = pins(&b).iter().map(|p| p.0).collect();
    assert_eq!(edges, [0, 0, 128_000, 128_000, 256_000, 256_000]);
    // Slow switching: the fault shows with the next half period.
    fault(&mut b, 0, true);
    assert_eq!(b.r(STAT) & 0x30, 0x20);
    b.run_ns(128_000);
    assert_eq!(b.r(STAT) & 0x30, 0x30);
    b.run_ns(128_000);
    assert_eq!(b.r(STAT) & 0x30, 0);
}

#[test]
fn error_pin_test_mode() {
    let mut b = fccu();
    configure(&mut b, &[(CFG, 0x0100_0148)]); // Test 0: EOUT1 out, EOUT0 in
    b.w(0xBC, 2);
    b.call(|d, c| d.input(Port(0), Logic::High, c));
    assert_eq!(b.r(0xBC), 0x32);
    assert_eq!(pins(&b).last(), Some(&(0, 1, Drive::strong(true))));
}

/// Verifies MCU-031.
#[test]
fn output_supervision_needs_a_reaction() {
    let mut b = fccu();
    // NCF[1] has no reaction, NCF[2] has one: the FOSU acts on the first.
    configure(&mut b, &[(CFG, 0x88), (NCF_TOE0, 0), (NMI_EN0, 4)]);
    fault(&mut b, 1, true);
    b.run_ns(4_095_937);
    assert!(triggers(&b, fccu::FOSU_RESET).is_empty());
    b.run_ns(1);
    assert_eq!(triggers(&b, fccu::FOSU_RESET).len(), 2);
    let mut b = fccu();
    configure(&mut b, &[(CFG, 0x88), (NCF_TOE0, 0), (NMI_EN0, 4)]);
    fault(&mut b, 1, true);
    fault(&mut b, 2, true);
    b.run_ns(5_000_000);
    assert!(triggers(&b, fccu::FOSU_RESET).is_empty());
}

#[test]
fn chip_mode_history() {
    let mut b = fccu();
    for m in [0, 3, 4] {
        fault(&mut b, fccu::CHIP_MODE + m, true);
    }
    assert_eq!(b.r(0xEC), 0x0080_8384);
}

/// Verifies MCU-031. MPC5748GRM Rev. 7.1, Table 76-2, NCF[54].
#[test]
fn error_input_pin_of_the_mpc5748g() {
    let mut b = Bench::new(Fccu::new(FccuConfig::MPC5748G));
    let pin = |b: &mut Bench<Fccu>, l| b.call(|d, c| d.input(fccu::ERROR_INPUT, l, c));
    let faults = |b: &mut Bench<Fccu>| {
        b.w(CTRL, 10);
        (b.r(NCF_S0), b.r(NCF_S0 + 4))
    };
    pin(&mut b, Logic::Low);
    assert_eq!(faults(&mut b), (0, 0));
    pin(&mut b, Logic::High);
    pin(&mut b, Logic::Low);
    assert_eq!(faults(&mut b), (0, 1 << 22), "the flag stays");
}
