//! Reset generation (MC_RGM).
#[path = "system_support.rs"]
mod support;

use e200_memory::Width;
use sim_peripherals::system::mc_rgm::*;
use sim_peripherals::*;
use support::Bench;

const DES: u32 = 0;
const FES: u32 = 0x300;
const FERD: u32 = 0x310;
const FEAR: u32 = 0x320;
const FRET: u32 = 0x604;
const DRET: u32 = 0x608;

/// Pulses a source and returns the requested resets, which also reach the model.
fn pulse(b: &mut Bench<McRgm>, sink: u16) -> Vec<ResetKind> {
    let start = b.log.len();
    b.call(|d, c| d.trigger(sink, true, c));
    b.call(|d, c| d.trigger(sink, false, c));
    let kinds: Vec<_> = b.log[start..]
        .iter()
        .filter_map(|(_, e)| match e {
            Effect::RequestReset { kind, .. } => Some(*kind),
            _ => None,
        })
        .collect();
    for k in &kinds {
        b.call(|d, c| d.reset(*k, c));
    }
    kinds
}

/// Verifies MCU-008.
#[test]
fn reset_values_and_access_rules() {
    let mut p = Bench::new(McRgm::new(McRgmConfig::MPC5744P));
    for (off, v) in [
        (DES, 1),
        (0x10, 0),
        (0x30, 0),
        (FES, 0),
        (FERD, 0),
        (FEAR, 0),
        (0x330, 0x0180_0468),
        (0x340, 0x40),
    ] {
        assert_eq!(p.r(off), v, "offset {off:#X}");
    }
    assert_eq!((p.r8(FRET), p.r8(DRET)), (0xF, 0));
    assert!(p.write_denied(0x30, Width::Word, 0));
    assert!(p.denied(0x14, Width::Word));
    p.w8(3, 1);
    assert_eq!(p.r(DES), 0);

    let mut g = Bench::new(McRgm::new(McRgmConfig::MPC5748G));
    for (off, v) in [
        (DES, 1),
        (FERD, 0x8002),
        (0x330, 0x0003_7FBC),
        (0x340, 0x204),
    ] {
        assert_eq!(g.r(off), v, "offset {off:#X}");
    }
    assert_eq!((g.r8(FRET), g.r8(DRET)), (0xF, 0xF));
    assert!(g.denied(0x10, Width::Word));
}

/// Verifies MCU-007.
#[test]
fn software_resets_leave_their_flags() {
    let mut b = Bench::new(McRgm::new(McRgmConfig::MPC5744P));
    b.w(DES, 1);
    b.w(FEAR, 0x400);
    assert_eq!(pulse(&mut b, mpc5744p::SOFT_FUNC), [ResetKind::Functional]);
    assert_eq!((b.r(FES), b.r(FEAR)), (8, 0x400));
    assert_eq!(pulse(&mut b, mpc5744p::SOFT_DEST), [ResetKind::Destructive]);
    assert_eq!((b.r(DES), b.r(FES), b.r(FEAR)), (8, 8, 0));
    b.call(|d, c| d.reset(ResetKind::PowerOn, c));
    assert_eq!((b.r(DES), b.r(FES)), (1, 0));
}

/// Verifies MCU-007.
#[test]
fn functional_resets_escalate() {
    let mut b = Bench::new(McRgm::new(McRgmConfig::MPC5744P));
    b.w8(FRET, 3);
    for _ in 0..2 {
        assert_eq!(pulse(&mut b, mpc5744p::EXTERNAL), [ResetKind::Functional]);
    }
    b.w8(FRET, 3); // clears the counter
    for _ in 0..2 {
        assert_eq!(pulse(&mut b, mpc5744p::EXTERNAL), [ResetKind::Functional]);
    }
    b.reload(McRgm::new(McRgmConfig::MPC5744P));
    assert_eq!(pulse(&mut b, mpc5744p::EXTERNAL), [ResetKind::Destructive]);
    assert_eq!(b.r(DES), 0x101, "F_EDR and F_POR");
    assert_eq!(b.r8(FRET), 0xF);

    b.w8(DRET, 1);
    assert!(!b.dut.held_in_reset());
    pulse(&mut b, mpc5744p::SOFT_DEST);
    assert!(b.dut.held_in_reset());
    b.call(|d, c| d.reset(ResetKind::PowerOn, c));
    assert!(!b.dut.held_in_reset());
}

/// Verifies MCU-007.
#[test]
fn alternate_events_replace_the_reset() {
    let mut b = Bench::new(McRgm::new(McRgmConfig::MPC5744P));
    let safe = |b: &Bench<McRgm>| {
        b.log.iter().rev().find_map(|(_, e)| match e {
            Effect::Trigger { source: 0, level } => Some(*level),
            _ => None,
        })
    };
    b.w(FERD, 0x0180_0400);
    b.w(FERD, 0);
    assert_eq!(b.r(FERD), 0x0180_0400, "each byte takes one write");
    b.w(FEAR, 0x400);
    b.call(|d, c| d.trigger(mpc5744p::VOLTAGE_FUNC, true, c));
    assert_eq!(safe(&b), Some(true));
    b.w(FES, 0x0100_0000);
    assert_eq!(b.r(FES), 0x0100_0000, "the source is still active");
    b.call(|d, c| d.trigger(mpc5744p::VOLTAGE_FUNC, false, c));
    assert_eq!(safe(&b), Some(true));
    b.w(FES, 0x0100_0000);
    assert_eq!(safe(&b), Some(false));
    assert!(pulse(&mut b, mpc5744p::JTAG).is_empty());
    assert!(b.irq(0));
    b.w(FES, 0x400);
    assert!(!b.irq(0));
}
