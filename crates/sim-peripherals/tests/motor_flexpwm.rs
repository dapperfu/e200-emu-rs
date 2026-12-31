//! FlexPWM against hand-computed edge times. A 10 MHz clock gives 100 ns per tick.
//! Register facts: MPC5744P Reference Manual Rev 6, chapter 40.
mod motor_harness;
use e200_memory::{BusErrorKind, Width};
use motor_harness::Bench;
use sim_nets::Logic::{High, HighZ, Low};
use sim_peripherals::Peripheral;
use sim_peripherals::motor::FlexPwm;
use sim_peripherals::motor::flexpwm::{self, irqs, out_trig, ports};

const TICK: u64 = 100_000; // ps
const US: u64 = 1_000_000;
const HI: Option<bool> = Some(true);
const LO: Option<bool> = Some(false);

const CTRL2: u32 = 0x04;
const CTRL1: u32 = 0x06;
const STS: u32 = 0x1A;
const INTEN: u32 = 0x1C;
const OUTEN: u32 = 0x140;
const MCTRL: u32 = 0x148;
const FCTRL: u32 = 0x14C;
const FSTS: u32 = 0x14E;
const FFILT: u32 = 0x150;

fn bench() -> Bench<FlexPwm> {
    let mut b = Bench::clocked(FlexPwm::new(), 10_000_000);
    for n in 0..4 {
        b.pin(ports::fault(n), High);
    }
    b.w16(FSTS, 0xF);
    b
}
/// Writes INIT and VAL0 to VAL5 of a submodule.
fn values(b: &mut Bench<FlexPwm>, sub: u32, init: i16, val: [i16; 6]) {
    let base = sub * 0x50;
    b.w16(base + 2, u32::from(init as u16));
    for (i, v) in val.into_iter().enumerate() {
        b.w16(base + 8 + 2 * i as u32, u32::from(v as u16));
    }
}
/// 1 kHz at 40 percent on PWMA0: period 10000 ticks, high for 4000.
fn one_khz(b: &mut Bench<FlexPwm>) {
    values(b, 0, 0, [5000, 9999, 0, 4000, 0, 6000]);
    b.w16(CTRL2, 0x2000);
    b.w16(OUTEN, 0x110);
    b.w16(MCTRL, 0x0001);
    b.w16(MCTRL, 0x0100);
}

/// Verifies MCU-008.
#[test]
fn reset_values() {
    let mut b = Bench::clocked(FlexPwm::new(), 10_000_000);
    for n in 0..4 {
        let base = n * 0x50;
        for (off, v) in [
            (0x00, 0),
            (0x02, 0),
            (0x04, 0),
            (0x06, 0x0400),
            (0x08, 0),
            (0x12, 0),
            (0x18, 0),
            (0x1A, 0),
            (0x1C, 0),
            (0x1E, 0),
            (0x20, 0),
            (0x22, 0xFFFF),
            (0x24, 0x07FF),
            (0x26, 0x07FF),
            (0x30, 0),
            (0x3A, 0),
        ] {
            assert_eq!(b.r16(base + off), v, "sub {n} offset {off:#x}");
        }
    }
    for off in [0x140, 0x142, 0x144, 0x146, 0x148, 0x14A, 0x14C, 0x150] {
        assert_eq!(b.r16(off), 0);
    }
}

/// Verifies MCU-008, MCU-033.
#[test]
fn access_rules() {
    let mut b = bench();
    for (off, w) in [(2, Width::Byte), (0x34, Width::Half), (0x14, Width::Half)] {
        assert_eq!(
            b.try_write(off, w, 0).unwrap_err().kind,
            BusErrorKind::Denied
        );
    }
    assert!(matches!(
        b.try_write(CTRL2, Width::Half, 3).unwrap_err().kind,
        BusErrorKind::Unsupported { .. }
    ));
    b.w32(0x08, 0x1234_5678);
    assert_eq!(
        (b.r16(0x08), b.r16(0x0A), b.r32(0x08)),
        (0x1234, 0x5678, 0x1234_5678)
    );
    b.w16(0x14A, 0xFFFF);
    assert_eq!(b.r16(0x14A), 0);
}

/// Verifies MCU-017.
#[test]
fn one_khz_forty_percent_edges() {
    let mut b = bench();
    one_khz(&mut b);
    b.run_to(2_500 * US);
    let a = [
        (0, HI),
        (400 * US, LO),
        (1000 * US, HI),
        (1400 * US, LO),
        (2000 * US, HI),
        (2400 * US, LO),
    ];
    // The enable write shows the inactive level first.
    assert_eq!(b.edges(ports::pwm_a(0))[1..], a);
    assert_eq!(b.edges(ports::pwm_b(0))[2], (600 * US, LO));
    // Five distinct compare points and the wrap per period, not one event per tick.
    assert!(b.events <= 6 * 3, "{} events", b.events);
    assert_eq!(b.r16(0), 5000);
    b.run_to(2_500 * US + 7 * TICK);
    assert_eq!(b.r16(0), 5007);
}

/// Verifies MCU-019, MCU-020.
#[test]
fn fault_shuts_down_without_cpu_and_recovers() {
    let mut b = bench();
    one_khz(&mut b);
    b.w16(FFILT, 0x0005); // 4 * 5 ticks of filter latency
    b.w16(FCTRL, 0x0001); // manual clearing, interrupt on fault 0
    let fault_at = 2_123_456_789;
    b.run_to(fault_at);
    b.pin(ports::fault(0), Low);
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(fault_at, LO)));
    assert_eq!(b.edges(ports::pwm_b(0)).last(), Some(&(fault_at, LO)));
    assert_eq!(b.r16(FSTS), 0);
    // Tick 21234 has started; the filter answers 20 ticks later.
    let flagged = (21_234 + 20) * TICK;
    b.run_to(3_050 * US);
    assert_eq!(b.irqs(irqs::FAULT), [(flagged, true)]);
    assert_eq!(b.r16(FSTS), 0x0101);
    // The flag is clear but the pin still faults: outputs stay off (combinational path).
    b.w16(FSTS, 0x0001);
    assert_eq!(b.irqs(irqs::FAULT).last(), Some(&(3_050 * US, false)));
    b.run_to(4_050 * US);
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(fault_at, LO)));
    // Released mid-cycle: PWMB returns at the half cycle, PWMA at the next full cycle.
    b.pin(ports::fault(0), High);
    b.run_to(5_100 * US);
    assert_eq!(
        b.edges(ports::pwm_b(0)).iter().rev().nth(2),
        Some(&(4_500 * US, HI))
    );
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(5_000 * US, HI)));
}

/// Verifies MCU-019, MCU-020.
#[test]
fn fault_filter_rejects_short_pulse_but_output_drops() {
    let mut b = bench();
    one_khz(&mut b);
    b.w16(FFILT, 0x070A); // 11 * 10 ticks
    b.w16(FSTS, 0x00F0); // re-enable at full cycles only
    b.run_to(1_100 * US);
    b.pin(ports::fault(0), Low);
    b.run_to(1_100 * US + 109 * TICK);
    b.pin(ports::fault(0), High);
    b.run_to(1_900 * US);
    assert_eq!(b.r16(FSTS), 0x00F0);
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(1_100 * US, LO)));
    b.run_to(2_000 * US);
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(2_000 * US, HI)));
}

/// Verifies MCU-019.
#[test]
fn automatic_and_safe_mode_clearing() {
    // Automatic: the flag stays set, outputs return at the next cycle.
    let mut b = bench();
    one_khz(&mut b);
    b.w16(FSTS, 0x00F0);
    b.w16(FCTRL, 0x0100);
    b.run_to(100 * US);
    b.pin(ports::fault(0), Low);
    b.run_to(110 * US);
    b.pin(ports::fault(0), High);
    b.run_to(1_000 * US);
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(1_000 * US, HI)));
    assert_eq!(b.r16(FSTS) & 0xF, 1);
    // Safe mode: the filtered pin has to be clear too. The pin rises 1 us before the cycle,
    // the filter reports it 40 ticks (4 us) later, so the outputs wait one more cycle.
    b.w16(FCTRL, 0x0010);
    b.w16(FFILT, 0x000A);
    b.run_to(1_100 * US);
    b.pin(ports::fault(0), Low);
    b.run_to(1_200 * US);
    b.w16(FSTS, 0x00F1);
    b.run_to(1_999 * US);
    b.pin(ports::fault(0), High);
    b.run_to(3_000 * US);
    let e = b.edges(ports::pwm_a(0));
    assert_eq!(e[e.len() - 2..], [(1_100 * US, LO), (3_000 * US, HI)]);
}

/// Verifies MCU-017, MCU-019.
#[test]
fn dismap_fault_state_and_polarity() {
    let mut b = bench();
    one_khz(&mut b);
    // PWMA ignores fault 0; PWMB is inverted and forced to logic 1 before polarity.
    b.w16(0x22, 0xFFFE);
    b.w16(0x18, 0x0204);
    b.run_to(100 * US);
    b.pin(ports::fault(0), Low);
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(0, HI)));
    assert_eq!(b.edges(ports::pwm_b(0)).last(), Some(&(0, LO)));
    b.run_to(700 * US);
    // Inactive half of PWMB: without the fault an inverted output would be high.
    assert_eq!(b.edges(ports::pwm_b(0)).last(), Some(&(0, LO)));
    b.w16(0x18, 0x0208);
    assert_eq!(b.edges(ports::pwm_b(0)).last(), Some(&(700 * US, None)));
}

/// Verifies MCU-019.
#[test]
fn unknown_fault_pin_is_a_fault() {
    let mut b = bench();
    one_khz(&mut b);
    b.run_to(10 * US);
    b.pin(ports::fault(3), HighZ);
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(10 * US, LO)));
}

/// Verifies MCU-019.
#[test]
fn fault_test_bit_and_debug_freeze() {
    let mut b = bench();
    one_khz(&mut b);
    b.run_to(10 * US);
    b.freeze(true);
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(10 * US, LO)));
    b.run_to(20 * US);
    b.freeze(false);
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(20 * US, HI)));
    b.w16(FSTS, 0x1000);
    assert_eq!(b.r16(FSTS), 0x1F0F);
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(20 * US, LO)));
}

/// Verifies MCU-018.
#[test]
fn complementary_pair_with_dead_time() {
    let mut b = bench();
    values(&mut b, 0, -500, [0, 499, -200, 200, 0, 0]);
    b.w16(0x24, 10);
    b.w16(0x26, 25);
    b.w16(OUTEN, 0x110);
    b.w16(MCTRL, 0x0001);
    b.w16(MCTRL, 0x0100);
    b.run_to(200 * US);
    // Period 1000 ticks. PWM23 rises at tick 300 and falls at tick 700.
    let a: Vec<_> = b.edges(ports::pwm_a(0))[1..].to_vec();
    // PWMB first shows the fault state of the power-up fault, then its active level.
    let c: Vec<_> = b.edges(ports::pwm_b(0))[2..].to_vec();
    assert_eq!(
        a,
        [
            (310 * TICK, HI),
            (700 * TICK, LO),
            (1310 * TICK, HI),
            (1700 * TICK, LO)
        ]
    );
    assert_eq!(
        c,
        [
            (300 * TICK, LO),
            (725 * TICK, HI),
            (1300 * TICK, LO),
            (1725 * TICK, HI)
        ]
    );
}

/// Verifies MCU-018.
#[test]
fn pulse_shorter_than_dead_time_disappears() {
    let mut b = bench();
    values(&mut b, 0, 0, [500, 999, 300, 308, 0, 0]);
    b.w16(0x24, 10);
    b.w16(0x26, 10);
    b.w16(OUTEN, 0x110);
    b.w16(MCTRL, 0x0001);
    b.w16(MCTRL, 0x0100);
    b.run_to(100 * US);
    assert_eq!(b.edges(ports::pwm_a(0)).len(), 1);
    assert_eq!(
        b.edges(ports::pwm_b(0))[2..],
        [(300 * TICK, LO), (318 * TICK, HI)]
    );
}

/// Verifies MCU-017, MCU-018.
#[test]
fn prescaler_scales_counts_not_dead_time() {
    let mut b = bench();
    values(&mut b, 0, 0, [50, 99, 20, 60, 0, 0]);
    b.w16(CTRL1, 0x0430); // divide by 8
    b.w16(0x24, 3);
    b.w16(0x26, 3);
    b.w16(OUTEN, 0x110);
    b.w16(MCTRL, 0x0001);
    b.w16(MCTRL, 0x0100);
    b.run_to(1000 * TICK);
    assert_eq!(
        b.edges(ports::pwm_a(0))[1..],
        [(163 * TICK, HI), (480 * TICK, LO), (963 * TICK, HI)]
    );
}

/// Verifies MCU-009, MCU-017.
#[test]
fn buffered_update_waits_for_ldok_and_cycle() {
    let mut b = bench();
    one_khz(&mut b);
    b.run_to(100 * US);
    b.w16(0x0E, 2000);
    assert_eq!(b.r16(STS) & 0x4000, 0x4000); // RUF
    b.run_to(1_100 * US);
    // The reload passed without LDOK: old duty, reload error.
    assert_eq!(b.r16(STS) & 0x7000, 0x7000);
    b.w16(MCTRL, 0x0101);
    b.w16(0x0E, 3000); // locked while LDOK is set
    assert_eq!(b.r16(0x0E), 2000);
    b.run_to(1_999 * US);
    assert_eq!(b.r16(MCTRL), 0x0101);
    b.run_to(2_300 * US);
    assert_eq!(b.r16(MCTRL), 0x0100);
    assert_eq!(b.r16(STS) & 0x4000, 0);
    let e = b.edges(ports::pwm_a(0));
    assert_eq!(
        e[e.len() - 3..],
        [(1_400 * US, LO), (2_000 * US, HI), (2_200 * US, LO)]
    );
}

/// Verifies MCU-009, MCU-017.
#[test]
fn cldok_wins_and_ldmod_loads_at_once() {
    let mut b = bench();
    one_khz(&mut b);
    b.w16(0x0E, 1000);
    b.w16(MCTRL, 0x0111);
    assert_eq!(b.r16(MCTRL), 0x0100);
    b.w16(CTRL1, 0x0404);
    b.run_to(50 * US);
    b.w16(MCTRL, 0x0101);
    assert_eq!(b.r16(MCTRL), 0x0100);
    b.run_to(200 * US);
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(100 * US, LO)));
}

/// Verifies MCU-009, MCU-017.
#[test]
fn load_frequency_and_half_cycle_reload() {
    let mut b = bench();
    values(&mut b, 0, 0, [40, 99, 0, 10, 0, 0]);
    b.w16(CTRL1, 0x2400); // every third full cycle
    b.w16(INTEN, 0x1000);
    b.w16(MCTRL, 0x0001);
    b.w16(MCTRL, 0x0100);
    assert_eq!(b.irqs(irqs::reload(0)), [(0, true)]); // setting RUN sets RF
    b.w16(STS, 0x1000);
    b.run_to(1_000 * TICK);
    assert_eq!(b.irqs(irqs::reload(0))[2..], [(300 * TICK, true)]);
    // Half cycles only: the reload moves to VAL0.
    b.w16(CTRL1, 0x0800);
    b.w16(STS, 0x1000);
    b.run_to(1_300 * TICK);
    // The running LDFQ sequence of three finishes first. One opportunity had passed at 1000.
    assert_eq!(b.irqs(irqs::reload(0)).last(), Some(&(1_140 * TICK, true)));
}

/// Verifies MCU-018.
#[test]
fn master_sync_reload_and_clock_drive_other_submodules() {
    let mut b = bench();
    values(&mut b, 0, 0, [50, 99, 0, 0, 0, 0]);
    values(&mut b, 1, 0, [50, 0x7000, 30, 60, 0, 0]);
    b.w16(0x50 + CTRL2, 0x2206); // independent, master sync, master reload, AUX_CLK
    b.w16(CTRL1, 0x0410); // submodule 0 divides by 2 for both
    b.w16(OUTEN, 0x200);
    b.w16(MCTRL, 0x0001);
    b.w16(MCTRL, 0x0100); // RUN of submodule 0 only
    b.run_to(450 * TICK);
    assert_eq!(
        b.edges(ports::pwm_a(1))[1..],
        [
            (60 * TICK, HI),
            (120 * TICK, LO),
            (260 * TICK, HI),
            (320 * TICK, LO)
        ]
    );
    b.w16(0x50 + 0x0E, 40);
    b.w16(MCTRL, 0x0101);
    b.run_to(700 * TICK);
    assert_eq!(b.edges(ports::pwm_a(1)).last(), Some(&(680 * TICK, LO)));
}

/// Verifies MCU-009, MCU-019.
#[test]
fn force_out_applies_buffered_selection() {
    let mut b = bench();
    one_khz(&mut b);
    b.run_to(50 * US);
    b.w16(0x144, 0x0001); // OUT45_0 = 1, OUT23_0 = 0
    b.w16(0x146, 0x000A); // both from software
    b.w16(0x142, 0x0000);
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(0, HI)));
    b.w16(CTRL2, 0x2040);
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(50 * US, LO)));
    b.run_to(700 * US);
    assert_eq!(b.edges(ports::pwm_b(0)).last(), Some(&(0, HI)));
    // The mask waits for FORCE_OUT unless UPDATE_MASK is written.
    b.w16(0x142, 0x0010);
    assert_eq!(b.edges(ports::pwm_b(0)).last(), Some(&(0, HI)));
    b.w16(0x142, 0x1010);
    assert_eq!(b.edges(ports::pwm_b(0)).last(), Some(&(700 * US, LO)));
}

/// Verifies MCU-018.
#[test]
fn force_initializes_counter_and_flip_flops() {
    let mut b = bench();
    one_khz(&mut b);
    b.run_to(700 * US);
    b.w16(CTRL2, 0x28C0); // INDEP, PWM45_INIT, FRCEN, FORCE
    assert_eq!(b.r16(0), 0);
    b.run_to(1_200 * US);
    let e = b.edges(ports::pwm_a(0));
    assert_eq!(e[e.len() - 2..], [(700 * US, HI), (1_100 * US, LO)]);
}

/// Verifies MCU-018.
#[test]
fn external_force_sync_and_clock() {
    let mut b = bench();
    values(&mut b, 0, 0, [2, 3, 0, 2, 0, 0]);
    b.w16(CTRL2, 0x2001);
    b.w16(OUTEN, 0x100);
    b.w16(MCTRL, 0x0001);
    b.w16(MCTRL, 0x0100);
    for i in 1..=10u64 {
        b.run_to(i * US);
        b.trigger(ports::EXT_CLK.0, true);
        b.trigger(ports::EXT_CLK.0, false);
    }
    // Four external edges per period, high for two.
    assert_eq!(
        b.edges(ports::pwm_a(0))[1..],
        [
            (0, HI),
            (2 * US, LO),
            (4 * US, HI),
            (6 * US, LO),
            (8 * US, HI),
            (10 * US, LO)
        ]
    );
    assert_eq!(b.r16(0), 2);

    let mut b = bench();
    values(&mut b, 0, 0, [50, 0x7000, 10, 20, 0, 0]);
    b.w16(CTRL2, 0x2300);
    b.w16(OUTEN, 0x100);
    b.w16(MCTRL, 0x0001);
    b.w16(MCTRL, 0x0100);
    b.run_to(500 * TICK);
    b.pin(ports::EXT_SYNC, High);
    b.run_to(600 * TICK);
    let e = b.edges(ports::pwm_a(0));
    assert_eq!(e[e.len() - 2..], [(510 * TICK, HI), (520 * TICK, LO)]);
}

#[test]
fn output_triggers_last_one_count() {
    let mut b = bench();
    values(&mut b, 0, 0, [50, 99, 30, 40, 0, 0]);
    b.w16(CTRL1, 0x0410);
    b.w16(0x20, 0x000C); // VAL2 on OUT_TRIG0, VAL3 on OUT_TRIG1
    b.w16(MCTRL, 0x0001);
    b.w16(MCTRL, 0x0100);
    b.run_to(150 * TICK);
    assert_eq!(
        b.triggers(out_trig(0, 0)),
        [(60 * TICK, true), (62 * TICK, false)]
    );
    assert_eq!(
        b.triggers(out_trig(0, 1)),
        [(80 * TICK, true), (82 * TICK, false)]
    );
}

/// Verifies MCU-017.
#[test]
fn compare_flags_and_interrupt() {
    let mut b = bench();
    values(&mut b, 0, 0, [50, 99, 30, 40, 60, 70]);
    b.w16(INTEN, 0x0008);
    b.w16(MCTRL, 0x0001);
    b.w16(MCTRL, 0x0100);
    b.run_to(45 * TICK);
    assert_eq!(b.r16(STS) & 0x3F, 0x0C);
    assert_eq!(b.irqs(irqs::compare(0)), [(40 * TICK, true)]);
    b.w16(STS, 0x000C);
    assert_eq!(b.irqs(irqs::compare(0)).last(), Some(&(45 * TICK, false)));
}

#[test]
fn capture_both_edges_and_edge_counter() {
    let mut b = bench();
    values(&mut b, 0, 0, [500, 999, 0, 0, 0, 0]);
    b.w16(MCTRL, 0x0001);
    b.w16(MCTRL, 0x0100);
    b.pin(ports::pwm_x(0), Low);
    b.w16(INTEN, 0x0080);
    b.w16(0x30, 0x0019); // circuit 0 rising, circuit 1 falling, free running, armed
    for (at, level) in [(120, High), (345, Low), (1_200, High), (1_250, Low)] {
        b.run_to(at * TICK);
        b.pin(ports::pwm_x(0), level);
    }
    assert_eq!(b.r16(0x30), 2 << 13 | 2 << 10 | 0x19);
    assert_eq!(b.irqs(irqs::capture(0)), [(345 * TICK, true)]);
    assert_eq!(
        [b.r16(0x34), b.r16(0x36), b.r16(0x34), b.r16(0x36)],
        [120, 0, 200, 1]
    );
    assert_eq!(
        [b.r16(0x38), b.r16(0x3A), b.r16(0x38), b.r16(0x3A)],
        [345, 0, 250, 1]
    );
    // One shot after five edges of either direction.
    b.w16(0x32, 5);
    b.w16(0x30, 0x00C7);
    for i in 0..7u64 {
        b.run_to((1_300 + i) * TICK);
        b.pin(ports::pwm_x(0), if i % 2 == 0 { High } else { Low });
    }
    assert_eq!(b.r16(0x30), 1 << 10 | 0xC6);
    assert_eq!(b.r16(0x34), 304);
    assert_eq!(b.r16(0x32), 2 << 8 | 5);
}

/// Verifies MCU-009.
#[test]
fn value_dma_sets_ldok() {
    let mut b = bench();
    one_khz(&mut b);
    b.w16(STS, 0x1000);
    b.w16(0x1E, 0x0200);
    b.run_to(1_000 * US);
    assert_eq!(b.dma(flexpwm::DMA_VALUES), [(1_000 * US, true)]);
    b.w16(0x0E, 1000);
    b.dma_done(flexpwm::DMA_VALUES);
    assert_eq!(b.r16(MCTRL), 0x0101);
    assert_eq!(
        b.dma(flexpwm::DMA_VALUES).last(),
        Some(&(1_000 * US, false))
    );
}

#[test]
fn stopped_clock_and_reset_release_outputs() {
    let mut b = bench();
    one_khz(&mut b);
    b.run_to(100 * US);
    b.clock(0, None);
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(100 * US, LO)));
    assert!(b.queue.is_empty());
    b.run_to(300 * US);
    b.clock(0, Some(10_000_000));
    b.run_to(700 * US);
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(600 * US, LO)));
    b.reset();
    assert_eq!(b.edges(ports::pwm_a(0)).last(), Some(&(700 * US, None)));
    assert!(b.queue.is_empty());
}

#[test]
fn state_restores_in_the_middle_of_a_period() {
    let mut b = bench();
    one_khz(&mut b);
    b.w16(0x0E, 2500);
    b.w16(MCTRL, 0x0101);
    b.run_to(1_234 * US);
    let state = b.dut.save();
    let mut copy = Bench::new(FlexPwm::new());
    copy.dut.load(&state).unwrap();
    copy.now = b.now;
    copy.queue = b.queue.clone();
    b.log.clear();
    b.run_to(9_000 * US);
    copy.run_to(9_000 * US);
    assert!(!b.log.is_empty());
    assert_eq!(b.log, copy.log);
    assert_eq!(b.dut.save(), copy.dut.save());
    assert!(copy.dut.load(&state[..5]).is_err());
}
