//! eTimer tests. The clock is 100 MHz, so one tick is 10000 ps. Expected values follow the
//! figures and formulas of MPC5744PRM chapter 39.
mod motor_harness;
use e200_memory::Width;
use motor_harness::Bench;
use sim_nets::Logic;
use sim_peripherals::motor::ETimer;
use sim_peripherals::motor::etimer as et;
use sim_peripherals::{Peripheral, Port};

const T: u64 = 10_000;
const COMP1: u32 = 0;
const COMP2: u32 = 2;
const CAPT1: u32 = 4;
const CAPT2: u32 = 6;
const LOAD: u32 = 8;
const HOLD: u32 = 0xA;
const CNTR: u32 = 0xC;
const CTRL1: u32 = 0xE;
const CTRL2: u32 = 0x10;
const CTRL3: u32 = 0x12;
const STS: u32 = 0x14;
const INTDMA: u32 = 0x16;
const CMPLD1: u32 = 0x18;
const CMPLD2: u32 = 0x1A;
const CCCTRL: u32 = 0x1C;
const FILT: u32 = 0x1E;
const ENBL: u32 = 0x10C;
/// CTRL1: count mode 1 on the undivided bus clock.
const COUNT: u32 = 1 << 13 | 24 << 8;
const LENGTH: u32 = 1 << 6;
const ONCE: u32 = 1 << 7;
const OEN: u32 = 1 << 15;

fn bench() -> Bench<ETimer> {
    Bench::clocked(ETimer::new(true, 4), 100_000_000)
}
fn ch(n: u32, reg: u32) -> u32 {
    0x20 * n + reg
}
fn set(b: &mut Bench<ETimer>, regs: &[(u32, u32)]) {
    for &(off, v) in regs {
        b.w16(off, v);
    }
}
fn at(b: &mut Bench<ETimer>, tick: u64) {
    b.run_to(tick * T);
}
fn drive(b: &mut Bench<ETimer>, port: Port, high: bool) {
    b.pin(port, if high { Logic::High } else { Logic::Low });
}
/// Output edges in ticks.
fn edges(b: &Bench<ETimer>, n: u16) -> Vec<(u64, Option<bool>)> {
    b.edges(et::tio(n))
        .into_iter()
        .map(|(t, l)| (t / T, l))
        .collect()
}

/// Verifies MCU-008.
#[test]
fn reset_values_and_map() {
    let mut b = bench();
    for n in 0..6 {
        for reg in (0..0x20).step_by(2) {
            let v = if reg == CTRL3 { 0x0F00 } else { 0 };
            assert_eq!(b.r16(ch(n, reg)), v);
        }
    }
    assert_eq!(b.r16(ENBL), 0x3F);
    assert!(b.try_read(0xC0, Width::Half).is_err());
    assert!(b.try_read(0x118, Width::Half).is_err());
    assert!(b.try_write(CAPT1, Width::Half, 0).is_err());
    let mut b = Bench::new(ETimer::new(false, 2));
    assert!(b.try_read(0x100, Width::Half).is_err());
    assert!(b.try_read(0x114, Width::Half).is_err());
    assert_eq!(b.r16(0x112), 0);
}

/// The settings of the eTimer example: divide by 128, count to 0x9896, interrupt on COMP1.
/// Verifies MCU-010, MCU-023.
#[test]
fn periodic_interrupt() {
    let mut b = bench();
    b.w16(ENBL, 0);
    set(
        &mut b,
        &[
            (CTRL1, 0x3F40),
            (COMP1, 0x9896),
            (INTDMA, 2),
            (CCCTRL, 0x0240),
        ],
    );
    b.w16(ENBL, 3);
    let period = (0x9896 + 1) * 128;
    at(&mut b, period - 1);
    assert_eq!(b.r16(CNTR), 0x9896);
    assert_eq!(b.r16(STS), 0);
    at(&mut b, period);
    assert_eq!(b.r16(CNTR), 0);
    assert_eq!(b.r16(STS), 3);
    assert_eq!(b.irqs(et::irq_channel(0)), [(period * T, true)]);
    b.w16(STS, 2);
    assert_eq!(b.irqs(et::irq_channel(0)).len(), 2);
    at(&mut b, 2 * period);
    assert_eq!(
        b.irqs(et::irq_channel(0)).last(),
        Some(&(2 * period * T, true))
    );
    assert_eq!(b.events, 2, "no event for plain counts");
}

/// Figure 39-8: COMP1 = 3 then 1, COMP2 = 2 then 4, counting from 0.
/// Verifies MCU-009, MCU-023.
#[test]
fn variable_frequency_pwm_figure() {
    let mut b = bench();
    set(
        &mut b,
        &[
            (COMP1, 3),
            (COMP2, 2),
            (CMPLD1, 1),
            (CMPLD2, 4),
            (CCCTRL, 0b101 << 13 | 0b010 << 10),
            (CTRL2, OEN | 4),
            (CTRL1, COUNT | LENGTH),
        ],
    );
    at(&mut b, 20);
    // Low for 4 counts, high for 3, then low for 2 and high for 5.
    assert_eq!(
        edges(&b, 0),
        [
            (0, Some(false)),
            (4, Some(true)),
            (7, Some(false)),
            (9, Some(true)),
            (14, Some(false)),
            (16, Some(true)),
        ]
    );
    assert_eq!((b.r16(COMP1), b.r16(COMP2)), (1, 4));
}

/// 1 kHz with 40 percent duty: high for 40000 ticks of 100000, prescaler 2.
/// Verifies MCU-023.
#[test]
fn pwm_1khz() {
    let mut b = bench();
    set(
        &mut b,
        &[
            (COMP1, 29_999),
            (COMP2, 19_999),
            (CTRL2, OEN | 4),
            (CTRL1, 1 << 13 | 25 << 8 | LENGTH),
        ],
    );
    b.run_to(3_000_000_000);
    let e = b.edges(et::tio(0));
    assert_eq!(
        e[1..5],
        [
            (600_000_000, Some(true)),
            (1_000_000_000, Some(false)),
            (1_600_000_000, Some(true)),
            (2_000_000_000, Some(false)),
        ]
    );
}

/// Verifies MCU-023.
#[test]
fn fixed_frequency_pwm_and_overflow() {
    let mut b = bench();
    set(
        &mut b,
        &[(COMP1, 100), (COMP2, 100), (CTRL2, OEN | 7), (CTRL1, COUNT)],
    );
    at(&mut b, 65_536 + 200);
    assert_eq!(
        edges(&b, 0),
        [
            (0, Some(false)),
            (101, Some(true)),
            (65_536, Some(false)),
            (65_637, Some(true))
        ]
    );
    // The channel also sees its own pin as secondary input.
    assert_eq!(b.r16(STS), 0x3F);
}

/// Figure 39-6: LOAD = 0 and COMP1 = 4 give four pulses.
/// Verifies MCU-023.
#[test]
fn pulse_output() {
    let mut b = bench();
    set(
        &mut b,
        &[
            (COMP1, 4),
            (COMP2, 4),
            (CTRL2, OEN | 15),
            (CTRL1, 1 << 13 | 26 << 8 | LENGTH | ONCE),
        ],
    );
    at(&mut b, 100);
    let expected: Vec<_> = (1..=4)
        .flat_map(|k| [(4 * k, Some(true)), (4 * k + 2, Some(false))])
        .collect();
    assert_eq!(edges(&b, 0)[1..], expected);
    assert_eq!(b.r16(CTRL1) >> 13, 0, "ONCE clears CNTMODE");
    assert_eq!(b.r16(CNTR), 0);
    assert!(b.try_write(CTRL1, Width::Half, COUNT).is_err());
}

/// Verifies MCU-023.
#[test]
fn counting_down_and_compare_direction() {
    let mut b = bench();
    // COMP1 when counting up, COMP2 when counting down.
    set(
        &mut b,
        &[
            (CNTR, 5),
            (COMP1, 3),
            (COMP2, 2),
            (LOAD, 9),
            (CCCTRL, 2 << 8),
            (CTRL1, COUNT | LENGTH | 1 << 5),
        ],
    );
    at(&mut b, 3);
    assert_eq!((b.r16(CNTR), b.r16(STS)), (2, 0));
    at(&mut b, 4);
    assert_eq!((b.r16(CNTR), b.r16(STS)), (9, 5));
}

/// Verifies MCU-023.
#[test]
fn edge_gated_and_signed_count() {
    let mut b = bench();
    let pin = et::tio(1);
    b.w16(CTRL1, 2 << 13 | 1 << 8); // both edges of pin 1
    b.w16(ch(2, CTRL1), 3 << 13 | 24 << 8 | 1); // clock while pin 1 is high
    b.w16(ch(3, CTRL1), 5 << 13 | 24 << 8 | 1); // pin 1 high counts down
    for x in [COMP1, COMP2] {
        b.w16(x, 0x8000);
        b.w16(ch(2, x), 0x8000);
        b.w16(ch(3, x), 0x8000);
    }
    at(&mut b, 100);
    drive(&mut b, pin, true);
    at(&mut b, 130);
    drive(&mut b, pin, false);
    at(&mut b, 150);
    assert_eq!(b.r16(CNTR), 2);
    assert_eq!(b.r16(ch(2, CNTR)), 30);
    assert_eq!(b.r16(ch(3, CNTR)), 100 - 30 + 20);
    assert_eq!(b.r16(ch(2, STS)), 0x30, "both input edges");
}

/// Figure 39-3: phase A leads phase B while counting up.
/// Verifies MCU-023.
#[test]
fn quadrature_counts_and_reverses() {
    let mut b = bench();
    let (a, q) = (et::aux(0), et::aux(1));
    set(&mut b, &[(CNTR, 100), (CTRL1, 4 << 13 | 8 << 8 | 9)]);
    let steps = [(true, false), (true, true), (false, true), (false, false)];
    let mut t = 10;
    for &(pa, pq) in steps.iter().chain(&steps) {
        at(&mut b, t);
        drive(&mut b, a, pa);
        drive(&mut b, q, pq);
        t += 10;
    }
    assert_eq!(b.r16(CNTR), 108);
    for &(pa, pq) in steps.iter().rev().skip(1) {
        at(&mut b, t);
        drive(&mut b, q, pq);
        drive(&mut b, a, pa);
        t += 10;
    }
    assert_eq!(b.r16(CNTR), 105);
}

#[test]
fn watchdog_detects_a_stalled_encoder() {
    let mut b = bench();
    let (a, q) = (et::aux(0), et::aux(1));
    set(&mut b, &[(0x100, 50), (0x102, 0), (INTDMA, 1 << 9)]);
    b.w16(CTRL1, 4 << 13 | 8 << 8 | 9);
    at(&mut b, 40);
    drive(&mut b, a, true); // reload
    at(&mut b, 60);
    drive(&mut b, a, false); // back to the previous value: no reload
    at(&mut b, 80);
    drive(&mut b, a, true);
    at(&mut b, 89);
    assert_eq!(b.r16(STS) >> 9, 0);
    at(&mut b, 90);
    assert_eq!(b.irqs(et::IRQ_WATCHDOG), [(90 * T, true)]);
    b.w16(STS, 1 << 9);
    assert_eq!(b.r16(STS) >> 9, 1, "needs a new time-out first");
    b.w16(0x100, 70);
    b.w16(STS, 1 << 9);
    assert_eq!(b.r16(STS) >> 9, 0);
    drive(&mut b, q, true);
    at(&mut b, 160);
    assert_eq!(b.r16(STS) >> 9, 1);
}

/// Figure 39-4 and the one-shot mode of Figure 39-5.
/// Verifies MCU-023.
#[test]
fn triggered_count_and_one_shot() {
    let mut b = bench();
    let pin = et::tio(3);
    set(
        &mut b,
        &[
            (COMP1, 4),
            (COMP2, 4),
            (CTRL2, OEN | 5),
            (CTRL1, 6 << 13 | 24 << 8 | LENGTH | 3),
        ],
    );
    at(&mut b, 100);
    assert_eq!(b.r16(CNTR), 0);
    drive(&mut b, pin, true);
    at(&mut b, 102);
    drive(&mut b, pin, false);
    drive(&mut b, pin, true); // the second trigger stops it
    at(&mut b, 200);
    assert_eq!(b.r16(CNTR), 2);
    drive(&mut b, pin, false);
    drive(&mut b, pin, true);
    at(&mut b, 300);
    assert_eq!(b.r16(CNTR), 0);
    assert_eq!(edges(&b, 0), [(0, Some(false)), (203, Some(true))]);
    drive(&mut b, pin, false);
    drive(&mut b, pin, true);
    assert_eq!(edges(&b, 0).last(), Some(&(300, Some(false))));
}

/// The cascade and capture settings of the frequency measurement example.
/// Verifies MCU-023.
#[test]
fn cascaded_capture_measures_a_long_pulse() {
    let mut b = bench();
    b.w16(ENBL, 0);
    for (n, ctrl1) in [(0, 0x3801), (1, 0xF001)] {
        b.w16(ch(n, CTRL1), ctrl1);
        b.w16(ch(n, COMP1), 0xFFFF);
        b.w16(ch(n, CCCTRL), 0x0264);
        b.w16(ch(n, CTRL3), 1);
    }
    b.w16(ENBL, 3);
    b.w16(ch(0, CCCTRL), 0x0265);
    b.w16(ch(1, CCCTRL), 0x0265);
    let times = [70_000u64, 200_000, 262_143, 262_144];
    for (i, &t) in times.iter().enumerate() {
        assert_eq!(b.r16(STS) & 0x80, 0);
        at(&mut b, t);
        drive(&mut b, et::tio(1), i % 2 == 0);
    }
    assert_eq!(b.r16(STS) & 0xC0, 0xC0, "two words in each FIFO");
    assert_eq!(b.r16(CTRL3) >> 2 & 0x3F, 0b010_010);
    for (i, &t) in times.iter().enumerate() {
        let reg = if i % 2 == 0 { CAPT1 } else { CAPT2 };
        let value = u64::from(b.r16(ch(1, reg))) << 16 | u64::from(b.r16(ch(0, reg)));
        assert_eq!(value, t);
    }
    assert_eq!(b.r16(CTRL3) >> 2 & 0x3F, 0);
    // Coherent read of the pair through HOLD.
    at(&mut b, 0x5_1234);
    assert_eq!(b.r16(CNTR), 0x1234);
    assert_eq!(b.r16(ch(1, HOLD)), 5);
}

/// Verifies MCU-023.
#[test]
fn one_shot_capture_and_reload() {
    let mut b = bench();
    set(
        &mut b,
        &[
            (COMP1, 0xFFFF),
            (COMP2, 0xFFFF),
            (LOAD, 7),
            (CTRL3, 1 << 13),
            (CTRL1, COUNT | 2),
            (CCCTRL, 2 << 4 | 1 << 6 | 3),
        ],
    );
    for (t, level) in [(10, true), (25, false), (40, true)] {
        at(&mut b, t);
        drive(&mut b, et::tio(2), level);
    }
    assert_eq!(b.r16(CAPT1), 10);
    assert_eq!(b.r16(CAPT2), 7 + 15, "capture 1 reloaded the counter");
    assert_eq!(b.r16(CCCTRL) & 1, 0);
    assert_eq!(b.r16(CTRL3) >> 2 & 0x3F, 0, "no third capture");
    assert_eq!(b.r16(CNTR), 7 + 30);
}

/// Latency `(FILT_CNT + 3) * FILT_PER + 2` = (2 + 3) * 4 + 2 = 22 clocks.
/// Verifies MCU-023.
#[test]
fn input_filter() {
    let mut b = bench();
    set(
        &mut b,
        &[(FILT, 2 << 8 | 4), (CTRL1, COUNT), (INTDMA, 0x20)],
    );
    at(&mut b, 100);
    drive(&mut b, et::tio(0), true);
    at(&mut b, 121);
    drive(&mut b, et::tio(0), false);
    at(&mut b, 200);
    assert_eq!(b.r16(STS) & 0x30, 0, "a 21-clock pulse is rejected");
    drive(&mut b, et::tio(0), true);
    at(&mut b, 300);
    assert_eq!(b.irqs(et::irq_channel(0)), [(222 * T, true)]);
    assert_eq!(b.r16(CTRL2), 1 << 13);
}

/// Verifies MCU-023.
#[test]
fn master_reinitializes_and_forces_other_channels() {
    let mut b = bench();
    set(&mut b, &[(COMP1, 9), (COMP2, 9), (CTRL2, 1 << 4)]);
    set(
        &mut b,
        &[
            (ch(4, COMP1), 0x8000),
            (ch(4, COMP2), 0x8000),
            (ch(4, LOAD), 50),
            (ch(4, CTRL2), OEN | 1 << 12 | 1 << 10 | 1 << 8),
        ],
    );
    b.w16(ENBL, 0);
    b.w16(CTRL1, COUNT | LENGTH);
    b.w16(ch(4, CTRL1), COUNT);
    b.w16(ENBL, 0x3F);
    at(&mut b, 9);
    assert_eq!(b.r16(ch(4, CNTR)), 9);
    at(&mut b, 10);
    assert_eq!(b.r16(ch(4, CNTR)), 50);
    assert_eq!(edges(&b, 4), [(0, Some(false)), (10, Some(true))]);
}

/// Verifies MCU-023.
#[test]
fn ripple_counts_one_clock_later() {
    let mut b = bench();
    set(&mut b, &[(COMP1, 4), (COMP2, 4), (CTRL2, 3)]);
    set(
        &mut b,
        &[
            (ch(1, COMP1), 9),
            (ch(1, COMP2), 9),
            (ch(1, CTRL1), 1 << 13 | 16 << 8),
            (CTRL1, COUNT | LENGTH),
        ],
    );
    at(&mut b, 5);
    assert_eq!(b.triggers(et::output(0)), [(5 * T, true)]);
    assert_eq!(b.r16(ch(1, CNTR)), 0);
    at(&mut b, 6);
    assert_eq!(b.r16(ch(1, CNTR)), 1);
    at(&mut b, 16);
    assert_eq!(b.r16(ch(1, CNTR)), 2);
}

#[test]
fn redundant_channels_must_agree() {
    let mut b = bench();
    set(&mut b, &[(CTRL2, OEN | 1 << 14), (INTDMA, 1 << 8)]);
    b.w16(CTRL2, OEN | 1 << 14 | 1 << 12 | 1 << 11); // force the output high
    assert_eq!(b.irqs(et::IRQ_REDUNDANT), [(0, true)]);
    assert_eq!(edges(&b, 0), [(0, Some(false))], "held inactive");
    b.w16(ch(1, CTRL2), 1 << 12 | 1 << 11);
    b.w16(STS, 1 << 8);
    assert_eq!(edges(&b, 0).last(), Some(&(0, Some(true))));
    assert_eq!(b.r16(STS), 0);
}

/// Verifies MCU-010.
#[test]
fn dma_requests_follow_dreq() {
    let mut b = bench();
    set(&mut b, &[(0x110, 1 << 15), (0x112, 1 << 15 | 2)]);
    set(
        &mut b,
        &[
            (COMP1, 9),
            (COMP2, 0x8000),
            (CMPLD1, 19),
            (INTDMA, 1 << 14 | 1 << 12),
            (CCCTRL, 2 << 10 | 2 << 4 | 1),
            (CTRL1, COUNT | 1),
        ],
    );
    at(&mut b, 5);
    drive(&mut b, et::tio(1), true);
    assert_eq!(b.dma(et::dma(0)), [(5 * T, true)]);
    b.w16(STS, 0x40);
    assert_eq!(b.r16(STS) & 0x40, 0x40, "only the DMA clears it");
    assert_eq!(b.r16(CAPT1), 5);
    b.dma_done(et::dma(0));
    assert_eq!(b.dma(et::dma(0)).last(), Some(&(5 * T, false)));
    at(&mut b, 10);
    assert_eq!(b.r16(COMP1), 19);
    assert_eq!(b.dma(et::dma(1)), [(10 * T, true)]);
    b.dma_done(et::dma(1));
    assert_eq!(b.dma(et::dma(1)).len(), 2);
}

#[test]
fn debug_halt_and_stop_release() {
    let mut b = bench();
    set(
        &mut b,
        &[(COMP1, 0x8000), (COMP2, 0x8000), (CTRL3, 1 << 15 | 3)],
    );
    b.w16(CTRL2, OEN | 1 << 12 | 1 << 11);
    b.w16(CTRL1, COUNT);
    at(&mut b, 10);
    b.freeze(true);
    at(&mut b, 100);
    assert_eq!(b.r16(CNTR), 10);
    assert_eq!(edges(&b, 0).last(), Some(&(10, Some(false))));
    b.freeze(false);
    assert_eq!(edges(&b, 0).last(), Some(&(100, Some(true))));
    at(&mut b, 105);
    assert_eq!(b.r16(CNTR), 15);
    b.clock(0, None);
    assert_eq!(edges(&b, 0).last(), Some(&(105, None)));
}

/// Verifies MCU-033.
#[test]
fn reserved_encodings_are_refused() {
    let mut b = bench();
    for (off, v) in [
        (CTRL1, 1 << 13 | 6 << 8),
        (CTRL1, 7 << 13 | 24 << 8),
        (CTRL1, 2 << 13 | 24 << 8),
        (CTRL2, 11),
        (CTRL2, 3 << 8),
        (CCCTRL, 1 << 10),
    ] {
        assert!(b.try_write(off, Width::Half, v).is_err(), "{off:#x} {v:#x}");
        assert_eq!(b.r16(off), 0);
    }
}

/// Two pins that toggle each other must not hang the model.
#[test]
fn feedback_loop_advances_in_time() {
    let mut b = bench();
    for n in 0..2 {
        b.w16(ch(n, CTRL2), OEN | 3);
        b.w16(ch(n, CTRL1), 2 << 13 | (1 - n) << 8 | LENGTH);
    }
    b.w16(ch(0, CTRL2), OEN | 3 | 1 << 12 | 1 << 11);
    at(&mut b, 50);
    assert!(b.events < 120);
}

#[test]
fn restored_state_continues_identically() {
    let mut a = bench();
    set(
        &mut a,
        &[
            (COMP1, 29),
            (COMP2, 19),
            (CTRL2, OEN | 4),
            (CTRL1, 1 << 13 | 25 << 8 | LENGTH),
        ],
    );
    at(&mut a, 77);
    let saved = a.dut.save();
    let mut b = Bench::new(ETimer::new(true, 4));
    b.dut.load(&saved).unwrap();
    b.now = a.now;
    b.queue = a.queue.clone();
    a.log.clear();
    for x in [&mut a, &mut b] {
        x.run_to(1000 * T);
        assert_eq!(x.r16(CNTR), 0);
    }
    assert!(a.log.len() > 10);
    assert_eq!(a.log, b.log);
    assert_eq!(a.dut.save(), b.dut.save());
}
