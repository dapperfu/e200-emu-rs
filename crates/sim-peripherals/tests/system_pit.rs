//! PIT against MPC5744P RM Rev. 6 chapter 44 and MPC5748G RM chapter 51.
mod system_support;
use sim_kernel::SimTime;
use sim_peripherals::Effect;
use sim_peripherals::system::{CLOCK_PIT, CLOCK_RTI, Pit, PitConfig};
use system_support::Bench;

const fn ldval(n: u32) -> u32 {
    0x100 + 16 * n
}
const fn cval(n: u32) -> u32 {
    ldval(n) + 4
}
const fn tctrl(n: u32) -> u32 {
    ldval(n) + 8
}
const fn tflg(n: u32) -> u32 {
    ldval(n) + 12
}

fn p(hz: u64) -> Bench<Pit> {
    let mut b = Bench::new(Pit::new(PitConfig::MPC5744P));
    b.clock(CLOCK_PIT, hz);
    b
}

/// Verifies MCU-008.
#[test]
fn reset_values_and_reserved_space() {
    let mut b = p(50_000_000);
    for off in [0, 0xE0, 0xE4, 0x100, 0x104, 0x108, 0x10C, 0x13C] {
        assert_eq!(b.r(off), 0);
    }
    b.w(0x140, 5);
    assert_eq!(b.r(0x140), 0, "reserved registers read as 0");
    let mut g = Bench::new(Pit::new(PitConfig::MPC5748G));
    assert_eq!(g.r(0), 6);
    g.w(0, u32::MAX);
    assert_eq!(g.r(0), 7);
}

/// The worked example of RM 44.5: a 50 MHz clock and periods of 5.12 ms and 30 ms.
/// Verifies MCU-008, MCU-014.
#[test]
fn manual_example_periods() {
    let mut b = p(50_000_000);
    b.w(ldval(1), 0x0003_E7FF);
    b.w(tctrl(1), 2);
    b.w(tctrl(1), 3);
    b.w(ldval(3), 0x0016_E35F);
    b.w(tctrl(3), 1);
    b.run_to(SimTime(5_120_000_000 - 1));
    assert!(!b.irq(1));
    assert_eq!(b.r(cval(1)), 0);
    b.run_to(SimTime(5_120_000_000));
    assert!(b.irq(1));
    assert_eq!(b.r(tflg(1)), 1);
    assert_eq!(b.r(cval(1)), 0x0003_E7FF);
    b.w(tflg(1), 0);
    assert!(b.irq(1));
    b.w(tflg(1), 1);
    assert!(!b.irq(1));
    b.run_to(SimTime(30_000_000_000));
    assert_eq!(b.r(tflg(3)), 1);
    assert!(!b.irq(3));
    // Five periods of timer 1 and one of timer 3, and nothing per clock.
    assert_eq!(b.events, 6);
    let first = &b.log[..2];
    assert_eq!(
        first[0].1,
        Effect::Trigger {
            source: 1,
            level: true
        }
    );
    assert_eq!(
        first[1].1,
        Effect::Trigger {
            source: 1,
            level: false
        }
    );
}

/// RM 44.6: 100 MHz, 6 s times 10 is one minute.
/// Verifies MCU-014.
#[test]
fn chained_minute() {
    let mut b = p(100_000_000);
    b.w(ldval(2), 9);
    b.w(tctrl(2), 7);
    b.w(ldval(1), 0x23C3_45FF);
    b.w(tctrl(1), 1);
    let minute = 60_000_000_000_000;
    b.run_to(SimTime(minute - 1));
    assert!(!b.irq(2));
    assert_eq!(b.r(cval(2)), 0);
    b.run_to(SimTime(minute));
    assert!(b.irq(2));
    assert_eq!(b.r(cval(2)), 9);
    assert_eq!(b.events, 10);
}

/// Verifies MCU-014.
#[test]
fn lifetime_timer_latches_the_low_word() {
    let mut b = p(100_000_000);
    for n in [1, 0] {
        b.w(ldval(n), u32::MAX);
    }
    b.w(tctrl(1), 5);
    b.w(tctrl(0), 1);
    let ticks = 0x1_0000_0005u64;
    b.run_to(SimTime(ticks * 10_000));
    assert_eq!(b.r(0xE0), 0xFFFF_FFFE);
    b.run_ns(1000);
    assert_eq!(b.r(0xE4), u32::MAX - 5);
    assert_eq!(b.r(cval(0)), u32::MAX - 105);
}

/// Verifies MCU-014.
#[test]
fn load_value_applies_after_the_expiry_or_a_restart() {
    let mut b = p(1_000_000);
    b.w(ldval(0), 9);
    b.w(tctrl(0), 1);
    b.run_ns(4_000);
    b.w(ldval(0), 99);
    assert_eq!(b.r(cval(0)), 5);
    b.run_ns(6_000);
    assert_eq!(b.r(cval(0)), 99);
    b.w(ldval(0), 19);
    b.w(tctrl(0), 0);
    b.w(tctrl(0), 1);
    assert_eq!(b.r(cval(0)), 19);
}

/// Verifies MCU-014.
#[test]
fn module_disable_freeze_and_clock_loss_pause_the_count() {
    let mut b = p(1_000_000);
    b.w(ldval(0), 99);
    b.w(tctrl(0), 1);
    b.run_ns(10_000);
    b.w(0, 2);
    b.run_ns(500_000);
    assert_eq!(b.r(cval(0)), 89);
    b.w(0, 1);
    b.run_ns(10_000);
    b.call(|d, c| sim_peripherals::Peripheral::freeze(d, true, c));
    b.run_ns(500_000);
    assert_eq!(b.r(cval(0)), 79);
    b.call(|d, c| sim_peripherals::Peripheral::freeze(d, false, c));
    b.clock(CLOCK_PIT, 2_000_000);
    b.run_ns(5_000);
    assert_eq!(b.r(cval(0)), 69);
    b.clock(CLOCK_PIT, 0);
    b.run_ns(500_000);
    assert_eq!(b.r(cval(0)), 69);
    b.clock(CLOCK_PIT, 1_000_000);
    b.run_ns(69_000);
    assert_eq!(b.r(tflg(0)), 0);
    b.run_ns(1_000);
    assert_eq!(b.r(tflg(0)), 1);
}

/// MPC5748G RM 51.6: a 10 MHz RTI clock and LDVAL 004C_4B3Fh give 500 ms.
/// Verifies MCU-014.
#[test]
fn rti_runs_from_its_own_clock() {
    let mut b = Bench::new(Pit::new(PitConfig::MPC5748G));
    b.clock(CLOCK_RTI, 10_000_000);
    b.w(0, 2);
    b.w(0xF0, 0x004C_4B3F);
    b.w(0xF8, 3);
    b.run_to(SimTime(500_000_000_000 - 1));
    assert!(!b.irq(16));
    b.run_to(SimTime(500_000_000_000));
    assert!(b.irq(16));
    b.w(0xFC, 1);
    assert!(!b.irq(16));
    // Channel 0 cannot be chained to the RTI.
    b.clock(CLOCK_PIT, 40_000_000);
    b.w(0, 0);
    b.w(ldval(0), 39);
    b.w(tctrl(0), 5);
    b.run_ns(500);
    assert_eq!(b.r(cval(0)), 19);
}

#[test]
fn reload_in_the_middle_of_a_period() {
    let mut b = p(80_000_000);
    b.w(ldval(0), 79_999);
    b.w(tctrl(0), 3);
    b.run_ns(400_000);
    b.reload(Pit::new(PitConfig::MPC5744P));
    assert_eq!(b.r(cval(0)), 79_999 - 32_000);
    b.run_ns(599_999);
    assert!(!b.irq(0));
    b.run_ns(1);
    assert!(b.irq(0));
}
