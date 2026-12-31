//! STM and SWT against MPC5744P RM Rev. 6 chapters 42 and 43, and MPC5748G RM chapters 52, 54.
mod system_support;
use e200_memory::Width;
use sim_kernel::SimTime;
use sim_peripherals::system::{
    CLOCK_FXOSC, CLOCK_SYSTEM, SINK_STOP_MODE, Stm, StmConfig, Swt, SwtConfig,
};
use sim_peripherals::{ClockInput, Effect, Peripheral};
use system_support::Bench;

fn stm(hz: u64) -> Bench<Stm> {
    let mut b = Bench::new(Stm::new(StmConfig::MPC5744P));
    b.clock(CLOCK_SYSTEM, hz);
    b
}

/// Verifies MCU-008.
#[test]
fn stm_reset_and_access_rules() {
    let mut b = stm(50_000_000);
    for off in [0, 4, 0x10, 0x14, 0x18, 0x48] {
        assert_eq!(b.r(off), 0);
    }
    assert!(b.denied(0, Width::Half));
    assert!(b.denied(0xC, Width::Word));
    assert!(b.denied(0x50, Width::Word));
    b.w(0, u32::MAX);
    assert_eq!(b.r(0), 0xFF03);
    let mut g = Bench::new(Stm::new(StmConfig::MPC5748G));
    g.w(0, u32::MAX);
    assert_eq!(g.r(0), 0xFF13);
}

/// Verifies MCU-016.
#[test]
fn stm_prescaler_and_match() {
    let mut b = stm(50_000_000);
    b.w(0x18, 100);
    b.w(0x28, 5_000_000);
    b.w(0x10, 1);
    b.w(0x20, 1);
    // Divide by 50: one count per microsecond.
    b.w(0, 49 << 8 | 1);
    b.run_ns(99_999);
    assert_eq!(b.r(4), 99);
    assert!(!b.irq(0));
    b.run_ns(1);
    assert_eq!(b.r(4), 100);
    assert!(b.irq(0));
    assert_eq!(b.r(0x14), 1);
    b.w(0x14, 1);
    assert!(!b.irq(0));
    b.run_to(SimTime(5_000_000_000_000));
    assert!(b.irq(1));
    assert_eq!(b.events, 2, "two matches, no event per count");
}

/// Verifies MCU-016.
#[test]
fn stm_counter_wraps_and_matches_again() {
    let mut b = stm(1_000_000);
    b.w(4, 0xFFFF_FFFE);
    b.w(0x18, 1);
    b.w(0x10, 1);
    b.w(0, 1);
    b.run_ns(3_000);
    assert_eq!(b.r(4), 1);
    assert!(b.irq(0));
    b.w(0x14, 1);
    b.run_to(SimTime((3 + (1 << 32)) * 1_000_000 - 1));
    assert!(!b.irq(0));
    b.run_ns(1);
    assert!(b.irq(0));
}

/// Verifies MCU-016.
#[test]
fn stm_freeze_clock_select_and_reload() {
    let mut b = Bench::new(Stm::new(StmConfig::MPC5748G));
    b.clock(CLOCK_SYSTEM, 80_000_000);
    b.clock(CLOCK_FXOSC, 40_000_000);
    b.w(0x18, 2000);
    b.w(0x10, 1);
    b.w(0, 0x13);
    b.run_ns(25_000);
    assert_eq!(b.r(4), 1000);
    b.call(|d, c| d.freeze(true, c));
    b.run_ns(25_000);
    assert_eq!(b.r(4), 1000);
    b.call(|d, c| d.freeze(false, c));
    b.w(0, 3);
    b.reload(Stm::new(StmConfig::MPC5748G));
    b.run_ns(12_499);
    assert!(!b.irq(0));
    b.run_ns(1);
    assert!(b.irq(0));
}

const IRC: ClockInput = ClockInput(0);

fn swt(cfg: SwtConfig, hz: u64) -> Bench<Swt> {
    let mut b = Bench::new(Swt::new(cfg));
    b.clock(IRC, hz);
    b
}
fn unlock(b: &mut Bench<Swt>) {
    b.w(0x10, 0xC520);
    b.w(0x10, 0xD928);
}
fn resets(b: &Bench<Swt>) -> usize {
    b.log
        .iter()
        .filter(|(_, e)| {
            *e == Effect::Trigger {
                source: 0,
                level: true,
            }
        })
        .count()
}

/// Verifies MCU-008, MCU-033.
#[test]
fn swt_reset_values() {
    let mut b = swt(SwtConfig::MPC5744P, 16_000_000);
    assert_eq!(
        [b.r(0), b.r(4), b.r(8), b.r(0xC)],
        [0xFF00_011B, 0, 0x0003_FDE0, 0]
    );
    assert_eq!([b.r(0x10), b.r(0x14), b.r(0x18)], [0, 0, 0]);
    let mut g = swt(SwtConfig::MPC5748G_1, 128_000);
    assert_eq!([g.r(0), g.r(8)], [0xFF00_010A, 0xA00]);
    assert!(g.denied(0, Width::Byte));
    unlock(&mut g);
    g.w(0, 0xFF00_010A);
    assert!(g.write_unsupported(0, 0xFF00_0500));
}

/// Verifies MCU-015.
#[test]
fn swt_runs_out_of_reset_and_requests_a_reset() {
    // 261 600 IRC clocks at 16 MHz are 16.35 ms.
    let mut b = swt(SwtConfig::MPC5744P, 16_000_000);
    b.run_ns(16_349_999);
    assert_eq!(resets(&b), 0);
    b.run_ns(1);
    assert_eq!(resets(&b), 1);
    let mut g = swt(SwtConfig::MPC5748G_0, 128_000);
    g.run_ns(20_000_000);
    assert_eq!((g.events, resets(&g)), (1, 1));
}

/// Verifies MCU-015.
#[test]
fn swt_unlock_disable_and_counter_output() {
    let mut b = swt(SwtConfig::MPC5744P, 16_000_000);
    b.run_ns(1_000);
    assert_eq!(b.r(0x14), 0, "CO is cleared while enabled");
    // Locked, RIA set, enabled: the write is an invalid access and requests a reset.
    b.w(8, 5);
    assert_eq!((b.r(8), resets(&b)), (0x0003_FDE0, 1));
    unlock(&mut b);
    assert_eq!(b.r(0), 0xFF00_010B);
    b.w(0, 0xFF00_000A);
    assert_eq!(b.r(0x14), 261_600 - 16);
    assert!(b.queue.is_empty());
    b.w(0, 0xFF00_002A);
    unlock(&mut b);
    assert!(b.write_denied(0, Width::Word, 0), "the hard lock stays");
    assert!(b.write_denied(0x14, Width::Word, 0));
    assert!(b.denied(0x1C, Width::Word));
}

/// Verifies MCU-015.
#[test]
fn swt_fixed_service_and_interrupt_then_reset() {
    let mut b = swt(SwtConfig::MPC5744P, 1_000_000);
    unlock(&mut b);
    b.w(0, 0xFF00_0000);
    b.w(8, 1000);
    b.w(0, 0xFF00_0041);
    b.run_ns(900_000);
    b.w(0x10, 0xA602);
    unlock(&mut b);
    b.w(0x10, 0xB480);
    b.run_ns(999_999);
    assert!(!b.irq(0));
    b.run_ns(1);
    assert!(b.irq(0));
    b.w(4, 1);
    assert!(!b.irq(0));
    b.w(0x10, 0xA602);
    b.w(0x10, 0xB480);
    b.run_ns(1_000_000);
    assert_eq!(
        (b.irq(0), resets(&b)),
        (true, 0),
        "a service restarts the sequence"
    );
    b.w(4, 1);
    b.run_ns(1_000_000);
    assert_eq!(resets(&b), 1, "clearing the flag is not a service");
    assert!(b.write_denied(0x10, Width::Word, 0x1234));
}

/// Verifies MCU-015.
#[test]
fn swt_keyed_service_uses_the_manual_keys() {
    let mut b = swt(SwtConfig::MPC5744P, 1_000_000);
    unlock(&mut b);
    b.w(0, 0xFF00_0000);
    b.w(8, 0x10);
    b.w(0x18, 0x0100);
    b.w(0, 0xFF00_0201);
    b.run_ns(200_000);
    b.w(0x10, 0x1103);
    b.w(0x10, 0x2136);
    assert_eq!(b.r(0x18), 0x2136);
    // Periods below 0x100 count as 0x100.
    b.run_ns(255_999);
    assert_eq!(resets(&b), 0);
    b.w(0x10, 0x3499);
    b.w(0x10, 0x7E2C);
    b.run_ns(256_000);
    assert_eq!(resets(&b), 1);
}

/// Verifies MCU-015.
#[test]
fn swt_window_from_the_manual() {
    // RM 43.4.4.3: TO 5000 and WN 1000 open the window for the last 20 %.
    let mut b = swt(SwtConfig::MPC5744P, 1_000_000);
    unlock(&mut b);
    b.w(0, 0xFF00_0000);
    b.w(8, 5000);
    b.w(0xC, 1000);
    b.w(0, 0xFF00_0081);
    b.run_ns(4_000_000);
    assert!(b.write_denied(0x10, Width::Word, 0xA602));
    b.run_ns(1_000);
    b.w(0x10, 0xA602);
    b.w(0x10, 0xB480);
    b.run_ns(4_999_000);
    assert_eq!(resets(&b), 0);
}

/// Verifies MCU-015.
#[test]
fn swt_pauses_and_survives_a_reload() {
    let mut b = swt(SwtConfig::MPC5744P, 1_000_000);
    unlock(&mut b);
    b.w(0, 0xFF00_0000);
    b.w(8, 1000);
    b.w(0, 0xFF00_0047);
    b.run_ns(400_000);
    b.call(|d, c| d.freeze(true, c));
    b.run_ns(5_000_000);
    b.call(|d, c| d.freeze(false, c));
    b.call(|d, c| d.trigger(SINK_STOP_MODE, true, c));
    b.run_ns(5_000_000);
    b.call(|d, c| d.trigger(SINK_STOP_MODE, false, c));
    b.reload(Swt::new(SwtConfig::MPC5744P));
    b.run_ns(599_999);
    assert!(!b.irq(0));
    b.run_ns(1);
    assert!(b.irq(0));
    assert_eq!(b.events, 1);
}
