//! SIUL2: identification, GPIO views, pad updates and external interrupts.
#[path = "system_support.rs"]
mod support;

use e200_memory::Width;
use sim_nets::{Drive, Logic};
use sim_peripherals::system::siul2::*;
use sim_peripherals::*;
use support::Bench;

fn siul() -> Bench<Siul2> {
    let mut b = Bench::new(Siul2::new(Siul2Config::mpc5744p(false)));
    b.clock(CLOCK_FILTER, 16_000_000);
    b.dut.take_pad_updates();
    b
}
fn outputs(b: &Bench<Siul2>) -> Vec<(u16, Drive)> {
    b.log
        .iter()
        .filter_map(|(_, e)| match e {
            Effect::Output { port, drive } => Some((port.0, *drive)),
            _ => None,
        })
        .collect()
}
fn pin(b: &mut Bench<Siul2>, port: u16, high: bool) {
    b.call(|d, c| d.input(Port(port), Logic::from_bool(high), c));
}

/// Verifies MCU-008.
#[test]
fn identification_and_reset_values() {
    let mut p = siul();
    assert_eq!((p.r(4), p.r(8)), (0x5744_3413, 0x3900_5000));
    assert!(p.denied(4, Width::Half) && p.write_denied(4, Width::Byte, 0));
    for off in [0x10, 0x18, 0x20, 0x28, 0x30, 0x38, 0x40, 0xC0] {
        assert_eq!(p.r(off), 0);
    }
    assert_eq!(
        (p.r(0x240), p.r(0x4A8), p.r(0xAC0)),
        (0x0084_0000, 0x0084_0000, 0)
    );
    assert!(p.denied(0x4AC, Width::Word) && p.denied(0xDE8, Width::Word));
    assert_eq!(p.r(0xDE4), 0);
    assert!(p.write_denied(0x243, Width::Byte, 1));
    p.w(0x240, u32::MAX);
    assert_eq!(p.r(0x240), 0x33CF_800F);

    let mut g = Bench::new(Siul2::new(Siul2Config::mpc5748g(0)));
    assert_eq!((g.r(4), g.r(8)), (0x5748_0000, 0x4200_4700));
    g.w(0x240 + 4 * 263, u32::MAX);
    assert_eq!(g.r(0x240 + 4 * 263), 0x33CF_000F);
    g.w(0xA40, u32::MAX);
    assert_eq!(g.r(0xA40), 0xF);
}

/// Verifies MCU-011.
#[test]
fn output_registers_are_views_of_the_same_bits() {
    let mut b = siul();
    b.w8(0x1300 + 43, 1); // GPDO of pad 43 = PC11
    assert_eq!(b.r16(0x1704), 0x0010, "PPDO[2][11]");
    assert_eq!(b.r(0x1328), 1);
    b.w(0x1788, 0x0030_0020); // mask pads 42 and 43
    assert_eq!((b.r8(0x1300 + 42), b.r8(0x1300 + 43)), (1, 0));
    b.w16(0x1700, 0x8001);
    assert_eq!((b.r8(0x1300), b.r8(0x130F)), (1, 1));
    let s = Drive::strong;
    assert_eq!(
        outputs(&b),
        [
            (43, s(true)),
            (42, s(true)),
            (43, s(false)),
            (0, s(true)),
            (15, s(true))
        ]
    );
    assert_eq!(b.r(0x1788), 0);
    assert!(b.write_denied(0x178A, Width::Half, 1));
    // Pads that do not exist keep no data: port 9 ends at pad 154.
    b.w16(0x1712, 0xFFFF);
    assert_eq!(b.r16(0x1712), 0xFFE0);
    assert!(b.dut.output_level(154));
}

/// Verifies MCU-011.
#[test]
fn inputs_need_the_input_buffer() {
    let mut b = siul();
    pin(&mut b, 1, true);
    assert_eq!(b.r8(0x1501), 0);
    b.w(0x244, 0x0008_0000);
    assert_eq!(b.r(0x1500), 0x0001_0000);
    assert_eq!(b.r16(0x1740), 0x4000);
    b.w(0x1500, 0);
    assert_eq!(b.r(0x1500), 0x0001_0000);
}

/// Verifies MCU-011.
#[test]
fn pad_updates_report_changes_once() {
    let mut b = Bench::new(Siul2::new(Siul2Config::mpc5744p(false)));
    assert_eq!(b.dut.take_pad_updates().len(), 155 + 202);
    // PC11 as GPIO output with full drive, and IMCR 72 with source 2.
    b.w(0x240 + 4 * 43, 0x3200_0000);
    b.w(0xA40 + 4 * 72, 2);
    b.w(0xA40 + 4 * 72, 2);
    let updates = b.dut.take_pad_updates();
    let [
        PadUpdate::Pad { pad: 43, config },
        PadUpdate::Input { imcr: 72, mux },
    ] = updates[..]
    else {
        panic!("{updates:?}")
    };
    assert!(config.output_enable && !config.input_enable);
    assert_eq!((config.source, config.drive, config.pull), (0, 3, None));
    assert_eq!((mux.source, mux.invert), (2, false));
    assert!(b.dut.take_pad_updates().is_empty());
    // SMC = 0: the output turns off in SAFE mode and comes back.
    b.call(|d, c| d.trigger(OUTPUT_POWER_DOWN, true, c));
    assert_eq!(b.dut.take_pad_updates().len(), 1);
    assert!(!b.dut.pad(43).output_enable);
    b.call(|d, c| d.trigger(OUTPUT_POWER_DOWN, false, c));
    assert!(b.dut.pad(43).output_enable);
    b.w(0x240, 0x0003_0000);
    assert_eq!(b.dut.pad(0).pull, Some(true));
}

/// Verifies MCU-010.
#[test]
fn external_interrupts_select_edges_and_vectors() {
    let mut b = siul();
    b.w(0x28, 1 << 9);
    b.w(0x30, 1 << 10);
    for n in [9, 10] {
        pin(&mut b, EIRQ + n, true);
    }
    assert_eq!(b.r(0x10), 1 << 9, "the flag ignores the enable");
    assert!(!b.irq(1));
    b.w(0x18, 3 << 9);
    assert!(b.irq(1) && !b.irq(0));
    b.w(0x10, 1 << 9);
    assert!(!b.irq(1));
    pin(&mut b, EIRQ + 10, false);
    assert!(b.irq(1));
}

/// Verifies MCU-010.
#[test]
fn dma_requests_clear_their_flag() {
    let mut b = siul();
    b.w(0x28, 1);
    b.w(0x20, 1);
    b.w(0x18, 1);
    pin(&mut b, EIRQ, true);
    let line = DmaLine(0);
    let on = Effect::DmaRequest {
        line,
        asserted: true,
    };
    assert_eq!(b.log.last().unwrap().1, on);
    assert!(!b.irq(0));
    b.call(|d, c| d.dma_done(line, c));
    assert_eq!(b.r(0x10), 0);
}

#[test]
fn glitch_filter_rejects_short_pulses() {
    let mut b = siul();
    b.w(0x28, 1);
    b.w(0x40, 4); // MAXCNT = 4
    b.w(0xC0, 3); // filter clock = 16 MHz / 4 = 250 ns
    b.w(0x38, 1);
    pin(&mut b, EIRQ, true);
    b.run_ns(999);
    pin(&mut b, EIRQ, false);
    b.run_ns(10_000);
    assert_eq!((b.r(0x10), b.events), (0, 0));
    // A longer pulse passes after MAXCNT + 2 filter clocks.
    b.run_to(sim_kernel::SimTime(12_000_000));
    pin(&mut b, EIRQ, true);
    b.run_ns(1_100);
    b.reload(Siul2::new(Siul2Config::mpc5744p(false)));
    pin(&mut b, EIRQ, false);
    b.run_ns(399);
    assert_eq!(b.r(0x10), 0);
    b.run_ns(1);
    assert_eq!(b.r(0x10), 1);
    b.run_ns(10_000);
    assert_eq!(b.events, 4, "two events for each edge");
}

/// Verifies MCU-011, MCU-031. MPC5744PRM Addendum Rev. 2, Table 2-22, NCF[32].
#[test]
fn external_interrupt_0_is_the_error_input() {
    let mut b = siul();
    let levels = |b: &Bench<Siul2>| {
        let all = b.log.iter().filter_map(|(_, e)| match e {
            Effect::Trigger { source, level } => Some((*source, *level)),
            _ => None,
        });
        all.collect::<Vec<_>>()
    };
    pin(&mut b, EIRQ, true);
    pin(&mut b, EIRQ, false);
    assert_eq!(levels(&b), [], "no edge is selected");
    b.w(0x28, 3);
    pin(&mut b, EIRQ + 1, true);
    assert_eq!(levels(&b), [], "another interrupt");
    pin(&mut b, EIRQ, true);
    pin(&mut b, EIRQ, false);
    assert_eq!(levels(&b), [(ERROR_INPUT, true)], "the flag stays");
    b.w(0x10, 1);
    assert_eq!(levels(&b)[1..], [(ERROR_INPUT, false)]);
}
