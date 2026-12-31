//! eMIOS tests. The module clock is 80 MHz, so one cycle is 12500 ps. Values come from
//! MPC5748GRM chapter 35 and are worked out by hand. An output and FLAG follow a match by one
//! cycle; a pin edge is captured 3 cycles after it.
mod motor_harness;
use e200_memory::{BusErrorKind, Width};
use motor_harness::Bench;
use sim_nets::Logic;
use sim_peripherals::Peripheral;
use sim_peripherals::motor::emios::{self, Emios};

const CYC: u64 = 12_500;
const MCR: u32 = 0x00;
const GFLAG: u32 = 0x04;
const OUDIS: u32 = 0x08;
const UCDIS: u32 = 0x0C;
const GTBE: u32 = 1 << 28;
const GPREN: u32 = 1 << 26;
/// Counters on, global prescaler at 1.
const RUN: u32 = GTBE | GPREN;
const FREN: u32 = 1 << 31;
const ODIS: u32 = 1 << 30;
const UCPREN: u32 = 1 << 25;
const DMA: u32 = 1 << 24;
const FCK: u32 = 1 << 18;
const FEN: u32 = 1 << 17;
const FORCMA: u32 = 1 << 13;
const FORCMB: u32 = 1 << 12;
const OWN: u32 = 3 << 9;
const EDSEL: u32 = 1 << 8;
const EDPOL: u32 = 1 << 7;
const SAIC: u32 = 2;
const SAOC: u32 = 3;
const IPWM: u32 = 4;
const IPM: u32 = 5;
const MCB: u32 = 0x50;
const OPWFMB: u32 = 0x58;
const OPWMB: u32 = 0x60;
const OPWMT: u32 = 0x26;

const fn a(n: u32) -> u32 {
    0x20 + 0x20 * n
}
const fn b(n: u32) -> u32 {
    a(n) + 0x4
}
const fn cnt(n: u32) -> u32 {
    a(n) + 0x8
}
const fn c(n: u32) -> u32 {
    a(n) + 0xC
}
const fn s(n: u32) -> u32 {
    a(n) + 0x10
}
const fn alta(n: u32) -> u32 {
    a(n) + 0x14
}

fn bench() -> Bench<Emios> {
    Bench::clocked(Emios::emios0(), 80_000_000)
}
fn at(d: &mut Bench<Emios>, cycle: u64) {
    d.run_to(cycle * CYC);
}
/// Output changes in cycles.
fn edges(d: &Bench<Emios>, n: u16) -> Vec<(u64, bool)> {
    let e = d.edges(emios::pin(n)).into_iter();
    e.filter_map(|(t, v)| Some((t / CYC, v?))).collect()
}
fn flags(d: &Bench<Emios>, n: u16) -> Vec<u64> {
    let t = d.triggers(emios::flag(n)).into_iter();
    t.filter(|e| e.1).map(|e| e.0 / CYC).collect()
}
fn set_pin(d: &mut Bench<Emios>, n: u16, high: bool) {
    let level = if high { Logic::High } else { Logic::Low };
    d.pin(emios::pin(n), level);
}
/// Starts channel `n` from GPIO with count, A and B.
fn setup(d: &mut Bench<Emios>, n: u32, count: u32, regs: [u32; 2], control: u32) {
    if count != 0 {
        d.w32(cnt(n), count);
    }
    d.w32(a(n), regs[0]);
    d.w32(b(n), regs[1]);
    d.w32(c(n), control);
}

/// Verifies MCU-008.
#[test]
fn reset_values_and_holes() {
    let mut d = bench();
    for off in [MCR, GFLAG, OUDIS, UCDIS] {
        assert_eq!(d.r32(off), 0);
    }
    for n in 0..32 {
        for reg in [0, 4, 0xC, 0x10, 0x14, 0x18] {
            assert_eq!(d.r32(a(n) + reg), 0);
        }
    }
    for off in [0x10, 0x1C, 0x3C, 0x420] {
        assert!(d.try_read(off, Width::Word).is_err(), "{off:#x}");
    }
    assert!(
        d.try_read(cnt(17), Width::Word).is_err(),
        "type Y has no counter"
    );
}

/// Channel 23 of the emios_Z4_1 example: GPRE 79, A 19, B 200, EDPOL 1.
#[test]
fn opwfmb_of_the_example() {
    let mut d = bench();
    d.w32(MCR, 79 << 8);
    setup(&mut d, 23, 1, [19, 200], UCPREN | EDPOL | OPWFMB);
    assert_eq!(edges(&d, 23), [(0, true)], "EDPOL at mode entry");
    at(&mut d, 1000);
    d.w32(MCR, RUN | 79 << 8);
    let before = d.events;
    at(&mut d, 1000 + 3 * 16_000 + 10);
    // One count is 80 cycles, one period 16000. A sets the output 19 counts into the period.
    let t = |n: u64| 1000 + 16_000 * n + 1;
    let expect = [
        (0, true),
        (t(1), false),
        (t(1) + 1520, true),
        (t(2), false),
        (t(2) + 1520, true),
        (t(3), false),
    ];
    assert_eq!(edges(&d, 23), expect);
    assert_eq!(flags(&d, 23), [t(1)]);
    assert!(
        d.events - before <= 16,
        "compare points only: {}",
        d.events - before
    );
    assert_eq!(d.r32(s(23)), 1 << 31 | 1, "FLAG was never cleared: overrun");
}

/// Verifies MCU-009.
#[test]
fn opwfmb_duty_limits_and_buffered_update() {
    // B = 8, EDPOL = 0: low from the A match to the end of the period.
    let mut d = bench();
    setup(&mut d, 0, 1, [4, 8], UCPREN | OPWFMB);
    d.w32(MCR, RUN);
    at(&mut d, 2);
    d.w32(a(0), 8); // 100 percent from the next period
    assert_eq!(d.r32(a(0)), 4, "A1 is read, A2 waits");
    at(&mut d, 10);
    assert_eq!(d.r32(a(0)), 8);
    assert_eq!(edges(&d, 0), [(0, false), (9, true)]);
    at(&mut d, 18);
    d.w32(a(0), 0); // 0 percent
    at(&mut d, 60);
    assert_eq!(edges(&d, 0), [(0, false), (9, true), (25, false)]);
    // OU holds the new values back.
    d.w32(OUDIS, 1);
    d.w32(a(0), 3);
    at(&mut d, 80);
    assert_eq!(d.r32(a(0)), 0);
    d.w32(OUDIS, 0);
    at(&mut d, 90);
    assert_eq!(d.r32(a(0)), 3);
}

/// 1 kHz and 40 percent on OPWMB with the MCB time base of channel 23.
#[test]
fn opwmb_on_counter_bus_a() {
    let mut d = bench();
    d.w32(MCR, 79 << 8);
    setup(&mut d, 23, 1, [1000, 0], UCPREN | MCB);
    setup(&mut d, 18, 0, [250, 650], EDPOL | OPWMB);
    d.w32(MCR, RUN | 79 << 8);
    at(&mut d, 160_000);
    // Rises after 250 us, falls after 650 us, one cycle late.
    let expect = [
        (0, true),
        (52_001, false),
        (100_001, true),
        (132_001, false),
    ];
    assert_eq!(edges(&d, 18), expect);
    assert_eq!(flags(&d, 18), [52_001], "FLAG on B only");
    assert_eq!(flags(&d, 23), [80_001], "cycle boundary");
}

#[test]
fn opwmb_precedence_rules() {
    let run = |ab: [u32; 2]| {
        let mut d = bench();
        setup(&mut d, 23, 1, [10, 0], UCPREN | MCB);
        setup(&mut d, 17, 0, ab, EDPOL | OPWMB);
        d.w32(MCR, RUN);
        at(&mut d, 35);
        edges(&d, 17)
    };
    // B before A masks A; A = B gives the B level; A = 0 beats B at the period end.
    assert_eq!(run([7, 3]), [(0, true), (4, false)]);
    assert_eq!(run([5, 5]), [(0, true), (6, false)]);
    assert_eq!(run([0, 10]), [(0, true)]);
    assert_eq!(run([0, 4])[..3], [(0, true), (5, false), (11, true)]);
}

#[test]
fn mcb_periods() {
    // Up: period A. Up/down: 2A - 2, FLAG at the top, or at both ends.
    let run = |mode: u32| {
        let mut d = bench();
        setup(&mut d, 8, 1, [6, 0], UCPREN | mode);
        d.w32(MCR, RUN);
        let mut seen = Vec::new();
        for t in 1..=24 {
            at(&mut d, t);
            seen.push(d.r32(cnt(8)));
            if d.r32(s(8)) & 1 != 0 {
                d.w32(s(8), 1);
            }
        }
        (seen, flags(&d, 8))
    };
    let (seen, f) = run(MCB);
    assert_eq!(seen[..12], [2, 3, 4, 5, 6, 1, 2, 3, 4, 5, 6, 1]);
    assert_eq!(f, [7, 13, 19]);
    let (seen, f) = run(0x54);
    assert_eq!(seen[..12], [2, 3, 4, 5, 6, 5, 4, 3, 2, 1, 2, 3]);
    assert_eq!(f, [6, 16]);
    assert_eq!(run(0x56).1, [6, 11, 16, 21]);
}

#[test]
fn mc_periods() {
    let run = |control: u32, count: u64| {
        let mut d = bench();
        setup(&mut d, 16, 0, [3, 0], UCPREN | control);
        d.w32(MCR, RUN);
        let read = |t| {
            at(&mut d, t);
            d.r32(cnt(16))
        };
        (1..=count).map(read).collect::<Vec<_>>()
    };
    // Figure 35-43: prescaler 1.
    assert_eq!(run(0x10, 8), [1, 2, 3, 0, 1, 2, 3, 0]);
    assert_eq!(run(0x12, 8), [1, 2, 3, 0, 1, 2, 3, 0]);
    assert_eq!(run(0x14, 8), [1, 2, 3, 2, 1, 0, 1, 2]);
    // Prescaler 2, clear on match start: 3 lasts one clock, 0 skips a pulse (Figure 35-45).
    let start = run(0x10 | 1 << 26, 16);
    assert_eq!(start, [0, 1, 1, 2, 2, 3, 0, 0, 0, 1, 1, 2, 2, 3, 0, 0]);
    let end = run(0x12 | 1 << 26, 10);
    assert_eq!(end, [0, 1, 1, 2, 2, 3, 3, 0, 0, 1]);
}

#[test]
fn mcb_counts_pin_edges() {
    let mut d = bench();
    d.w32(MCR, GTBE);
    setup(&mut d, 0, 1, [3, 0], EDPOL | MCB | 1);
    for k in 0..4 {
        set_pin(&mut d, 0, true);
        at(&mut d, 20 * k + 10);
        set_pin(&mut d, 0, false);
        at(&mut d, 20 * k + 20);
    }
    // 1 to 2, 3, 1, 2; the third rising edge at 40 ends the period.
    assert_eq!(d.r32(cnt(0)), 2);
    assert_eq!(flags(&d, 0), [44]);
}

#[test]
fn opwmcb_dead_time() {
    // Up/down base on bus B with A = 100: period 198 cycles, starting at count 1.
    let run = |mode: u32, ab: [u32; 2]| {
        let mut d = bench();
        setup(&mut d, 0, 1, [100, 0], UCPREN | 0x54);
        setup(&mut d, 1, 0, ab, UCPREN | EDPOL | 1 << 9 | mode);
        d.w32(MCR, RUN);
        at(&mut d, 198);
        (edges(&d, 1), flags(&d, 1))
    };
    // A = 60 ends 60 cycles after the start going up; coming down, count 60 is reached
    // at 99 + 40 and left at 140.
    let (lead, f) = run(0x5D, [60, 5]);
    assert_eq!(lead, [(0, false), (66, true), (141, false)]);
    assert_eq!(f, [141]);
    let (trail, _) = run(0x5C, [60, 5]);
    assert_eq!(trail, [(0, false), (61, true), (146, false)]);
    // A = 1: set in each period and never cleared.
    let (full, _) = run(0x5C, [1, 5]);
    assert_eq!(full, [(0, false), (2, true)]);
}

#[test]
fn opwmt_edges_and_trigger() {
    let mut d = bench();
    setup(&mut d, 23, 1, [100, 0], UCPREN | MCB);
    d.w32(a(20), 30);
    d.w32(alta(20), 50);
    d.w32(b(20), 80);
    d.w32(c(20), EDPOL | OPWMT);
    assert_eq!(d.r32(alta(20)), 50);
    d.w32(MCR, RUN);
    at(&mut d, 40);
    d.w32(b(20), 30); // 0 percent from the next A match
    at(&mut d, 250);
    // Count x is reached x - 1 cycles after the start.
    assert_eq!(edges(&d, 20), [(0, false), (30, true), (80, false)]);
    assert_eq!(flags(&d, 20)[0], 50);
    d.w32(b(20), 101); // 100 percent
    at(&mut d, 600);
    assert_eq!(edges(&d, 20)[3..], [(330, true)]);
}

#[test]
fn saoc_and_daoc() {
    let mut d = bench();
    setup(&mut d, 0, 0, [100, 0], UCPREN | OWN | EDPOL | SAOC);
    setup(&mut d, 8, 0, [40, 0], UCPREN | OWN | EDSEL | SAOC);
    setup(&mut d, 1, 0, [0, 0], UCPREN | OWN | EDPOL | 7);
    d.w32(MCR, RUN);
    d.w32(a(1), 200);
    d.w32(b(1), 260);
    at(&mut d, 65_536 + 150);
    assert_eq!(edges(&d, 0), [(0, false), (101, true)]);
    // EDPOL 0 starts high, then toggles at each match of the free-running counter.
    assert_eq!(edges(&d, 8), [(0, true), (41, false), (65_577, true)]);
    assert_eq!(edges(&d, 1), [(0, false), (201, true), (261, false)]);
    assert_eq!(flags(&d, 1), [201]);
    assert_eq!(d.r32(s(1)) >> 31, 1, "B match came with FLAG still set");
    at(&mut d, 65_536 + 400);
    assert_eq!(edges(&d, 1).len(), 3, "each write gives one match");
    assert_eq!(d.r32(s(0)) >> 15 & 1, 1, "OVFL");
}

/// Channels 5 and 6 of the example: IPM and IPWM, filter 4 periods, module clock.
#[test]
fn period_and_pulse_width_capture() {
    let mut d = bench();
    let filter = 2 << 19 | FCK;
    d.w32(c(6), UCPREN | OWN | filter | EDPOL | IPWM);
    d.w32(c(5), UCPREN | OWN | filter | EDPOL | IPM);
    d.w32(MCR, RUN);
    // High for 300 of every 1000 cycles.
    for k in 0..3 {
        for (t, level) in [(100, true), (400, false)] {
            at(&mut d, 1000 * k + t);
            set_pin(&mut d, 5, level);
            set_pin(&mut d, 6, level);
        }
        if k == 0 {
            at(&mut d, 500);
            assert_eq!(flags(&d, 5), [] as [u64; 0], "one edge is no period");
            assert_eq!(flags(&d, 6), [400 + 3 + 4 + 1]);
            assert_eq!(d.r32(b(6)), 107);
        }
    }
    at(&mut d, 2500);
    assert_eq!((d.r32(a(5)), d.r32(b(5))), (2107, 1107));
    assert_eq!((d.r32(a(6)), d.r32(b(6))), (2407, 2107));
}

#[test]
fn reading_a_holds_b() {
    let mut d = bench();
    d.w32(c(6), UCPREN | OWN | EDPOL | IPWM);
    d.w32(MCR, RUN);
    let pulse = |d: &mut Bench<Emios>, t| {
        at(d, t);
        set_pin(d, 6, true);
        at(d, t + 50);
        set_pin(d, 6, false);
    };
    pulse(&mut d, 97);
    at(&mut d, 160);
    assert_eq!(d.r32(a(6)), 150);
    pulse(&mut d, 197);
    at(&mut d, 260);
    assert_eq!(d.r32(b(6)), 100, "belongs to the A that was read");
    assert_eq!(d.r32(b(6)), 200);
}

#[test]
fn filter_drops_short_pulses() {
    let mut d = bench();
    // IF 8: 16 periods of the global prescaler output, here 4 cycles each.
    d.w32(MCR, RUN | 3 << 8);
    d.w32(c(9), 8 << 19 | EDPOL | SAIC);
    set_pin(&mut d, 9, true);
    at(&mut d, 60);
    set_pin(&mut d, 9, false);
    at(&mut d, 200);
    assert!(flags(&d, 9).is_empty());
    set_pin(&mut d, 9, true);
    at(&mut d, 400);
    // Synchronized at 203; the 16th pulse after it is at 200 + 64.
    assert_eq!(flags(&d, 9), [265]);
    assert_eq!(d.r32(s(9)) >> 2 & 1, 1, "UCIN");
}

#[test]
fn saic_edge_selection() {
    for (control, expect) in [(0, 1), (EDPOL, 2), (EDSEL, 3)] {
        let mut d = bench();
        d.w32(MCR, RUN);
        d.w32(c(17), control | SAIC);
        for (k, level) in [true, false, true].into_iter().enumerate() {
            at(&mut d, 100 * (k as u64 + 1));
            set_pin(&mut d, 17, level);
            at(&mut d, 100 * (k as u64 + 1) + 50);
            d.w32(s(17), 1);
        }
        assert_eq!(flags(&d, 17).len(), expect);
    }
}

#[test]
fn output_disable_input() {
    // Channel 9 in SAIC drives output disable input 1 of the PWM channel 0.
    let mut d = bench();
    setup(&mut d, 0, 1, [400, 1000], UCPREN | ODIS | 1 << 28 | OPWFMB);
    d.w32(c(9), EDPOL | SAIC);
    d.w32(MCR, RUN);
    at(&mut d, 1100);
    set_pin(&mut d, 9, true);
    at(&mut d, 3500);
    // Capture at 1103, FLAG at 1104, output at EDPOL at 1105 and held.
    assert_eq!(edges(&d, 0), [(0, false), (1001, true), (1105, false)]);
    assert!(!flags(&d, 0).is_empty(), "matches go on");
    d.w32(s(9), 1);
    at(&mut d, 4500);
    assert_eq!(edges(&d, 0)[3..], [(4001, true), (4401, false)]);
}

#[test]
fn forced_matches() {
    let mut d = bench();
    setup(&mut d, 0, 1, [400, 1000], UCPREN | EDPOL | OPWFMB);
    d.w32(MCR, RUN);
    at(&mut d, 100);
    let control = UCPREN | EDPOL | OPWFMB;
    d.w32(c(0), control | FORCMB);
    assert_eq!(d.r32(c(0)), control, "force bits read 0");
    assert_eq!(d.r32(cnt(0)), 1);
    at(&mut d, 200);
    d.w32(c(0), control | FORCMA);
    at(&mut d, 1200);
    // The period restarted at 100.
    assert_eq!(
        edges(&d, 0),
        [(0, true), (100, false), (200, true), (1101, false)]
    );
    assert_eq!(flags(&d, 0), [1101]);
}

/// Verifies MCU-010.
#[test]
fn interrupt_dma_and_bctu_clear() {
    let mut d = bench();
    setup(&mut d, 0, 1, [100, 0], UCPREN | FEN | MCB);
    setup(&mut d, 8, 1, [100, 0], UCPREN | FEN | DMA | MCB);
    d.w32(MCR, RUN);
    at(&mut d, 150);
    assert_eq!(d.irqs(emios::irq(0)), [(101 * CYC, true)]);
    assert_eq!(d.dma(emios::dma(8)), [(101 * CYC, true)]);
    assert_eq!(d.r32(GFLAG), 0x101);
    d.dma_done(emios::dma(8));
    d.trigger(emios::flag(0), true);
    assert_eq!(d.r32(GFLAG), 0);
    assert_eq!(d.irqs(emios::irq(0)).len(), 2);
}

#[test]
fn prescaler_ratios() {
    let mut d = bench();
    // Global 5, channel 3: 15 cycles. Channel 8 uses the module clock and ratio 16.
    d.w32(MCR, 4 << 8);
    setup(&mut d, 0, 1, [50_000, 0], UCPREN | 2 << 26 | MCB);
    assert_eq!(d.r32(a(0) + 0x18), 2 << 16, "UCPRE is mirrored");
    setup(&mut d, 8, 1, [50_000, 0], MCB);
    d.w32(a(8) + 0x18, 15 << 16 | 1 << 14);
    d.w32(c(8), UCPREN | 3 << 26 | MCB);
    d.w32(MCR, RUN | 4 << 8);
    at(&mut d, 1500);
    assert_eq!(d.r32(cnt(0)), 101);
    assert_eq!(d.r32(cnt(8)), 1 + 1500 / 16);
    // GTBE stops the counters, not the prescalers.
    d.w32(MCR, GPREN | 4 << 8);
    at(&mut d, 1522);
    assert_eq!(d.r32(cnt(0)), 101);
    d.w32(MCR, RUN | 4 << 8);
    at(&mut d, 1530);
    assert_eq!(d.r32(cnt(0)), 102);
}

#[test]
fn disable_and_freeze_hold_the_counter() {
    let mut d = bench();
    setup(&mut d, 0, 1, [500, 0], UCPREN | FREN | MCB);
    d.w32(MCR, RUN | 1 << 29);
    at(&mut d, 100);
    d.w32(UCDIS, 1);
    at(&mut d, 200);
    assert_eq!(d.r32(cnt(0)), 101);
    d.w32(UCDIS, 0);
    at(&mut d, 250);
    d.freeze(true);
    at(&mut d, 1000);
    assert_eq!(d.r32(cnt(0)), 151);
    d.w32(cnt(0), 300);
    d.freeze(false);
    at(&mut d, 1010);
    assert_eq!(d.r32(cnt(0)), 310);
}

/// Verifies MCU-033.
#[test]
fn refused_settings() {
    let mut d = bench();
    d.w32(a(8), 5);
    for (off, v) in [
        (c(17), IPM),     // type Y
        (c(9), MCB),      // type H
        (c(0), 0x5C),     // type X
        (c(0), MCB),      // A = 0
        (c(8), OPWFMB),   // B = 0
        (c(8), 0x26 + 1), // reserved mode
        (c(17), OWN | SAIC),
        (c(8), 3 << 19),
        (MCR, 1 << 27),
    ] {
        let e = d.try_write(off, Width::Word, v).unwrap_err();
        assert!(
            matches!(e.kind, BusErrorKind::Unsupported { .. }),
            "{off:#x} {v:#x}"
        );
        assert_eq!(d.r32(off), 0);
    }
    d.w32(MCR, 1 << 30);
    assert!(d.try_read(c(0), Width::Word).is_err());
    assert_eq!(d.r32(MCR), 1 << 30);
    let mut e1 = Bench::clocked(Emios::emios1(), 80_000_000);
    e1.w32(c(5), IPM);
    assert!(e1.try_write(c(5), Width::Word, 0x5C).is_err());
}

#[test]
fn state_restores_inside_a_period() {
    let mut d = bench();
    setup(&mut d, 0, 1, [300, 1000], UCPREN | 1 << 26 | EDPOL | OPWFMB);
    d.w32(MCR, RUN | 2 << 8);
    at(&mut d, 777);
    let mut r = Bench::new(Emios::emios0());
    r.dut.load(&d.dut.save()).unwrap();
    (r.now, r.queue) = (d.now, d.queue.clone());
    d.log.clear();
    for x in [&mut d, &mut r] {
        at(x, 20_000);
    }
    assert_eq!(edges(&d, 0), edges(&r, 0));
    // Six cycles for each count.
    assert_eq!(edges(&d, 0)[..2], [(6001, false), (7801, true)]);
    assert!(r.dut.load(&[1]).is_err());
}

#[test]
fn reset_releases_the_pins() {
    let mut d = bench();
    d.w32(c(3), EDPOL | 1);
    assert_eq!(edges(&d, 3), [(0, true)]);
    d.reset();
    assert_eq!(d.edges(emios::pin(3)).last(), Some(&(0, None)));
    at(&mut d, 1000);
    assert!(d.queue.is_empty());
}
