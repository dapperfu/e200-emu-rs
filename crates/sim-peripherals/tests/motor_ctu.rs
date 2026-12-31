//! CTU tests. The clock is 80 MHz, so one cycle is 12500 ps. Values come from MPC5744PRM
//! chapter 41 and are worked out by hand.
mod motor_harness;
use e200_memory::{BusErrorKind, Width};
use motor_harness::Bench;
use sim_peripherals::motor::adc::ctu_link;
use sim_peripherals::motor::ctu::{self, Ctu, inputs, irqs};
use sim_peripherals::{IrqLine, Peripheral};

const CYC: u64 = 12_500;
const TGSISR: u32 = 0x00;
const TGSCR: u32 = 0x04;
const TGSCCR: u32 = 0x16;
const TGSCRR: u32 = 0x18;
const CLCR1: u32 = 0x1C;
const THCR1: u32 = 0x24;
const FDCR: u32 = 0x6C;
const FCR: u32 = 0x70;
const FTH: u32 = 0x74;
const FST: u32 = 0x7C;
const EFR: u32 = 0xC0;
const IFR: u32 = 0xC2;
const IR: u32 = 0xC4;
const COTR: u32 = 0xC6;
const CR: u32 = 0xC8;
const LISTCSR: u32 = 0xD4;
// CR bits.
const GRE: u32 = 1 << 1;
const MRS_SG: u32 = 1 << 2;
const RELOAD: u32 = GRE | MRS_SG | 1;
// THCR byte: enable, external, eTimer1, ADC.
const E: u32 = 0x40;
const EXT: u32 = 0x20;
const ET1: u32 = 0x02;
const ADC: u32 = 0x01;
const LC: u32 = 1 << 14;
const PORT_B: u32 = 1 << 5;

fn tcr(n: u32) -> u32 {
    6 + 2 * n
}
fn clr(n: u32) -> u32 {
    0x2C + 2 * n
}
/// A CTU with the flags of the idle counter cleared.
fn bench() -> Bench<Ctu> {
    let mut b = Bench::clocked(Ctu::ctu0(), 80_000_000);
    clear(&mut b);
    b
}
fn clear(b: &mut Bench<Ctu>) {
    b.w16(EFR, 0xFFFF);
    b.w16(IFR, 0xFFFF);
}
fn at(b: &mut Bench<Ctu>, cycle: u64) {
    b.run_to(cycle * CYC);
}
fn pulse(b: &mut Bench<Ctu>, input: u16) {
    b.trigger(input, true);
    b.trigger(input, false);
}
fn answer(b: &mut Bench<Ctu>, port: u16, code: u16) {
    b.frame(ctu::adc_port(port), &ctu_link::result(0, code));
}
fn rises(b: &Bench<Ctu>, source: u16) -> Vec<u64> {
    let t = b.triggers(source).into_iter();
    t.filter(|e| e.1).map(|e| e.0 / CYC).collect()
}
fn commands(b: &Bench<Ctu>, port: u16) -> Vec<(u64, u8)> {
    let f = b.frames(ctu::adc_port(port)).into_iter();
    f.map(|(t, d)| (t / CYC, d[0])).collect()
}

/// Verifies MCU-008.
#[test]
fn reset_values() {
    let mut b = Bench::new(Ctu::ctu0());
    for off in (0..0x60)
        .step_by(2)
        .chain([EFR, IFR, IR, COTR, CR, 0xCA, 0xD0])
    {
        assert_eq!(b.r16(off), 0, "{off:#x}");
    }
    assert_eq!(b.r16(FDCR), 0x0F00);
    assert_eq!(b.r32(FST), 0x2222);
    assert_eq!(b.r16(0xCC), 0xFFFF);
    assert_eq!(b.r16(0xCE), 0xFFFF);
    assert_eq!(b.r32(LISTCSR), 0);
    // ERRCMP and T0_I to T7_I read 1 once the clock runs.
    b.clock(0, Some(80_000_000));
    assert_eq!(b.r16(EFR), 1 << 10);
    assert_eq!(b.r16(IFR), 0x1FE);
    // Reserved space gives no transfer error (41.7.2).
    assert_eq!(b.r16(0xF0), 0);
}

#[test]
fn triggered_mode_delays() {
    let mut b = bench();
    b.w32(TGSISR, 1); // rising edge of PWM_REL
    b.w16(TGSCR, 1 << 6); // prescaler 2
    b.w16(TGSCRR, 0xFFF6); // -10
    b.w16(TGSCCR, 100);
    b.w16(tcr(0), 0xFFF6); // delay 0
    b.w16(tcr(1), 0); // delay 10 counts, 20 cycles
    b.w16(tcr(2), 100); // together with the stop, 220 cycles
    b.w16(tcr(3), 101); // never reached
    b.w32(THCR1, (E | ET1) * 0x0101_0101);
    at(&mut b, 5);
    b.w16(CR, RELOAD & !MRS_SG);
    pulse(&mut b, inputs::PWM_REL);
    let before = b.events;
    at(&mut b, 10_000);
    assert_eq!(rises(&b, ctu::etimer_trigger(1)), [5, 25, 225]);
    assert!(b.events - before <= 4, "one event for each compare point");
    // MRS and every trigger but T3; T4 to T7 compare with 0 like T1.
    assert_eq!(b.r16(IFR), 0b1_1110_1111);
    assert_ne!(b.r16(EFR) & 1 << 10, 0, "ERRCMP at the stop");
    // T3 did not occur before the next MRS.
    assert_eq!(b.r16(EFR) & 1 << 3, 0);
    pulse(&mut b, inputs::PWM_REL);
    assert_ne!(b.r16(EFR) & 1 << 3, 0, "MRS_O");
}

#[test]
fn falling_edges_and_equal_reload_and_stop() {
    let mut b = bench();
    b.w32(TGSISR, 2 << (2 * 13)); // falling edge of ETIMER1_IN
    b.w16(TGSCRR, 7);
    b.w16(TGSCCR, 7);
    b.w16(tcr(0), 6); // 65535 counts after 7
    b.w32(THCR1, E | ET1);
    b.w16(CR, RELOAD & !MRS_SG);
    b.trigger(inputs::ETIMER1, true);
    at(&mut b, 3);
    b.trigger(inputs::ETIMER1, false);
    at(&mut b, 70_000);
    assert_eq!(rises(&b, ctu::etimer_trigger(1)), [3 + 65_535]);
}

/// Verifies MCU-009.
#[test]
fn reload_needs_gre() {
    let mut b = bench();
    b.w32(TGSISR, 1);
    b.w16(CR, 1);
    b.w16(TGSCCR, 1000);
    b.w16(tcr(0), 50);
    b.w32(THCR1, E | ET1);
    assert_eq!(b.r16(CR), 1 << 3, "FGRE");
    pulse(&mut b, inputs::PWM_REL);
    assert_eq!(b.r16(EFR), 1, "MRS_RE");
    at(&mut b, 200);
    assert!(rises(&b, 1).is_empty(), "still the old registers");
    b.w16(CR, GRE);
    b.w16(CR, 1 << 4 | GRE);
    assert_eq!(b.r16(CR), 1 << 3, "CGRE wins");
    b.w16(CR, GRE);
    pulse(&mut b, inputs::PWM_REL);
    assert_eq!(b.r16(CR), 0);
    // A new delay written now waits for the next reload.
    b.w16(tcr(0), 20);
    b.w16(CR, GRE);
    at(&mut b, 300);
    assert_eq!(rises(&b, 1), [250]);
    pulse(&mut b, inputs::PWM_REL);
    at(&mut b, 400);
    assert_eq!(rises(&b, 1), [250, 320]);
}

#[test]
fn sequential_mode_walks_the_triggers() {
    let mut b = bench();
    // MRS from the rising PWM_REL (event 0), ES from it and from PWMX0.
    b.w32(TGSISR, 1 | 1 << (2 * 9));
    b.w16(TGSCR, 1);
    b.w16(TGSCCR, 500);
    for n in 0..4 {
        b.w16(tcr(n), 10 * (n + 1));
    }
    b.w32(THCR1, (E | ET1) * 0x0101_0101);
    b.w16(CR, RELOAD & !MRS_SG);
    // Leaves triggered mode at this reload.
    pulse(&mut b, inputs::PWM_REL);
    for (t, input) in [(100, inputs::PWM_REL), (200, 9), (300, 9), (315, 9)] {
        at(&mut b, t);
        pulse(&mut b, input);
    }
    at(&mut b, 1000);
    // T2 of the event at 300 was still 15 cycles away at 315.
    assert_eq!(rises(&b, 1), [110, 220, 355]);
    assert_ne!(b.r16(EFR) & 1 << 4, 0, "TGS_OSM");
    assert_eq!(b.r16(EFR) & 1 << 1, 0);
    for _ in 0..5 {
        pulse(&mut b, 9);
    }
    assert_ne!(b.r16(EFR) & 1 << 1, 0, "SM_TO at the ninth event");
}

#[test]
fn software_triggers_and_same_time_overrun() {
    let mut b = bench();
    b.w32(THCR1, E | ET1 | (E | ET1) << 8 | (E | EXT) << 16);
    b.w16(CR, RELOAD);
    at(&mut b, 100_000);
    clear(&mut b);
    b.log.clear();
    b.w16(CR, 0b011 << 8);
    assert_eq!(rises(&b, 1).len(), 1);
    assert_eq!(b.r16(EFR), 1 << 6, "T1_OE");
    assert_eq!(b.r16(IFR), 0b110);
    b.w16(CR, 0b100 << 8);
    at(&mut b, 100_010);
    let port = b.edges(ctu::EXT_TRG);
    assert_eq!(
        port,
        [(100_000 * CYC, Some(true)), (100_001 * CYC, Some(false))]
    );
    // CTU_ODIS keeps the flag but not the output.
    b.w16(CR, 0b100 << 8 | 1 << 6);
    assert_eq!(b.edges(ctu::EXT_TRG).len(), 2);
}

#[test]
fn external_trigger_toggle_and_guard_time() {
    let mut b = bench();
    b.w16(TGSCR, 1 << 8);
    b.w16(TGSCCR, 1);
    b.w32(THCR1, E << 8 | EXT << 8);
    b.w16(tcr(1), 5);
    b.w16(CR, RELOAD);
    b.w16(COTR, 40);
    clear(&mut b);
    for t in [100, 139, 140] {
        at(&mut b, t);
        b.w16(CR, 1 << 9);
    }
    let edges = b.edges(ctu::EXT_TRG);
    assert_eq!(edges, [(100 * CYC, Some(true)), (140 * CYC, Some(false))]);
    assert_ne!(b.r16(EFR) & 1 << 11, 0, "ET_OE");
}

/// List at index 22: channel 1 on A, 2 on B, then wraps to 3 on both, and LC at index 1.
fn list_bench() -> Bench<Ctu> {
    let mut b = bench();
    b.w16(clr(22), LC | 1); // LC of the first command has no effect
    b.w16(clr(23), 1 << 10 | PORT_B | 2);
    b.w16(clr(0), 1 << 15 | 1 << 13 | 2 << 10 | 4 << 5 | 3);
    b.w16(clr(1), LC);
    b.w32(CLCR1, 22);
    b.w32(THCR1, E | ADC);
    b.w16(CR, RELOAD);
    clear(&mut b);
    b
}

/// Verifies MCU-021.
#[test]
fn command_list_runs_until_lc() {
    let mut b = list_bench();
    assert_eq!(commands(&b, 0), [(0, 1)]);
    at(&mut b, 80);
    answer(&mut b, 0, 0x111);
    assert_eq!(commands(&b, 1), [(80, 2)]);
    assert!(b.irqs(irqs::ADC).is_empty());
    at(&mut b, 160);
    answer(&mut b, 1, 0x222);
    assert_eq!(b.irqs(irqs::ADC), [(160 * CYC, true)]);
    b.w16(IFR, 1 << 9);
    assert_eq!(b.irqs(irqs::ADC).len(), 2);
    at(&mut b, 240);
    answer(&mut b, 0, 0x333);
    answer(&mut b, 1, 0x444);
    assert_eq!(commands(&b, 0), [(0, 1), (160, 3)]);
    assert_eq!(commands(&b, 1), [(80, 2), (160, 4)]);
    // ADC bit set for port A; FL holds the code in bits 14 to 3.
    assert_eq!(b.r32(0x80), 1 << 20 | 1 << 16 | 0x111);
    assert_eq!(b.r32(0xA4), 2 << 16 | 0x222 << 3);
    assert_eq!(b.r32(0x88), 1 << 20 | 3 << 16 | 0x333);
    assert_eq!(b.r16(0x8A), 0x444);
    assert_eq!(b.r32(FST), 0x2222);
}

/// Verifies MCU-021.
#[test]
fn second_list_in_streaming_mode_is_an_overrun() {
    let mut b = list_bench();
    b.w16(CR, 1 << 8);
    assert_eq!(b.r16(EFR), 1 << 5, "ADC_OE");
    assert_eq!(commands(&b, 0).len(), 1);
    // CTU_ADC_R forgets the list; the late result is not stored.
    b.w16(CR, 1 << 7);
    answer(&mut b, 0, 1);
    assert_eq!(b.r32(FST), 0x2222);
    b.w16(CR, 1 << 8);
    assert_eq!(commands(&b, 0).len(), 2);
}

/// Verifies MCU-021.
#[test]
fn parallel_lists() {
    let mut b = bench();
    b.w32(LISTCSR, 1);
    b.w16(clr(0), 12);
    b.w16(clr(1), LC);
    b.w16(clr(5), PORT_B | 12);
    b.w16(clr(6), LC);
    b.w16(clr(9), 7);
    b.w32(CLCR1, 5 << 8 | 9 << 16);
    b.w32(THCR1, (E | ADC) * 0x01_0101);
    for n in 0..3 {
        b.w16(tcr(n), 100);
    }
    b.w16(CR, RELOAD);
    clear(&mut b);
    b.w16(CR, 1 << 8);
    // Command 9 is for the busy port A.
    b.w16(CR, 1 << 10);
    assert_eq!(b.r16(EFR), 1 << 13, "LIST_BE");
    assert_eq!(b.r32(LISTCSR), 1 << 31 | 9 << 24 | 1);
    b.w16(EFR, 1 << 13);
    assert_eq!(b.r32(LISTCSR), 9 << 24 | 1);
    // Channel 12 is one pin of both ADCs.
    b.w16(CR, 1 << 9);
    assert_eq!(b.r16(EFR), 1 << 2, "ICE");
    assert_eq!(
        (commands(&b, 0), commands(&b, 1)),
        (vec![(0, 12)], vec![(0, 12)])
    );
    b.w16(CR, 1 << 8);
    assert_eq!(b.r16(EFR), 1 << 5 | 1 << 2, "third list: ADC_OE");
}

/// Verifies MCU-010.
#[test]
fn fifo_threshold_full_and_overrun() {
    let mut b = bench();
    b.w16(clr(0), 2 << 10 | 5); // endless list into FIFO 2, 4 entries deep
    for n in 1..24 {
        b.w16(clr(n), 2 << 10 | 5);
    }
    b.w32(FTH, 2 << 16);
    b.w32(FCR, 1 << 10); // OF_EN2
    b.w16(FDCR, 1 << 2);
    assert_eq!(b.r16(FDCR), 0x0F04);
    b.w32(THCR1, E | ADC);
    b.w16(CR, RELOAD);
    let expect = [0x2022, 0x2022, 0x2422, 0x2522, 0x2D22];
    for (n, fst) in expect.into_iter().enumerate() {
        at(&mut b, 100 * (n as u64 + 1));
        answer(&mut b, 0, n as u16);
        assert_eq!(b.r32(FST), fst, "after {} results", n + 1);
    }
    assert_eq!(b.irqs(irqs::fifo(2)), [(300 * CYC, true)]);
    assert_eq!(b.dma(ctu::dma_fifo(2)), [(300 * CYC, true)]);
    // The dropped result is the last one.
    for n in 0..4 {
        assert_eq!(b.r32(0x88) & 0xFFF, n);
    }
    assert_eq!(b.dma(ctu::dma_fifo(2)).len(), 1, "held until DMA done");
    b.dma_done(ctu::dma_fifo(2));
    assert_eq!(b.dma(ctu::dma_fifo(2)).len(), 2);
    b.w32(FST, 1 << 11);
    assert_eq!(b.r32(FST), 0x2222);
}

/// Verifies MCU-009.
#[test]
fn reload_by_dma() {
    let mut b = bench();
    b.w16(IR, 1 << 3 | 1 << 2 | 1 << 1);
    b.w16(CR, MRS_SG);
    assert!(b.dma(ctu::DMA_MRS).is_empty(), "GRE was clear");
    assert_eq!(b.irqs(irqs::MRS), [(0, true)]);
    b.w16(CR, GRE | MRS_SG);
    assert_eq!(b.dma(ctu::DMA_MRS), [(0, true)]);
    b.dma_done(ctu::DMA_MRS);
    assert_eq!(b.r16(CR), GRE);
    assert_eq!(b.dma(ctu::DMA_MRS).len(), 2);
}

#[test]
fn filter_length() {
    let mut b = bench();
    b.w32(TGSISR, 3 << 30);
    b.w16(0xCA, 8);
    b.w16(CR, 1 << 5 | 1);
    b.w16(IR, 1 << 1);
    b.trigger(inputs::EXT, true);
    at(&mut b, 7);
    b.trigger(inputs::EXT, false);
    at(&mut b, 100);
    assert!(b.irqs(irqs::MRS).is_empty(), "7 clocks are too short");
    b.trigger(inputs::EXT, true);
    at(&mut b, 200);
    assert_eq!(b.irqs(irqs::MRS), [(108 * CYC, true)]);
}

#[test]
fn conversion_time_check() {
    let mut b = bench();
    b.w16(clr(0), 5);
    b.w32(THCR1, E | ADC);
    b.w16(IR, 1 << 4 | 1);
    b.w16(0xCC, 0b10_1101);
    b.w16(0xD0, 0b111);
    b.w16(CR, RELOAD);
    clear(&mut b);
    // 0b101xxx passes: 40 to 47 cycles.
    at(&mut b, 47);
    answer(&mut b, 0, 0);
    assert_eq!(b.r16(IFR) & 1 << 10, 0);
    at(&mut b, 95);
    answer(&mut b, 0, 0);
    assert_ne!(b.r16(IFR) & 1 << 10, 0, "48 cycles");
    assert_eq!(b.irqs(irqs::ERROR).last(), Some(&(95 * CYC, true)));
}

/// Verifies MCU-010.
#[test]
fn trigger_interrupt_lines() {
    let mut b = bench();
    b.w16(IR, 1 << 15);
    b.w16(CR, 1 << 15);
    assert_eq!(b.irqs(irqs::trigger(7)), [(0, true)]);
    assert_eq!(irqs::trigger(7), IrqLine(8));
    b.w16(IFR, 1 << 8);
    assert_eq!(b.irqs(irqs::trigger(7)).len(), 2);
}

/// Verifies MCU-033.
#[test]
fn absent_features_are_refused() {
    let mut b = bench();
    for (off, v) in [(clr(3), 1 << 9), (clr(3), 4 << 10), (CLCR1, 24)] {
        let e = b.try_write(off, Width::Half, v).unwrap_err();
        assert!(
            matches!(e.kind, BusErrorKind::Unsupported { .. }),
            "{off:#x}"
        );
        assert_eq!(b.r16(off), 0);
    }
}

#[test]
fn state_restores_inside_a_control_cycle() {
    let mut b = bench();
    b.w16(TGSCCR, 1000);
    b.w16(tcr(0), 300);
    b.w32(THCR1, E | ET1);
    b.w16(CR, RELOAD);
    at(&mut b, 150);
    let mut c = Bench::new(Ctu::ctu0());
    c.dut.load(&b.dut.save()).unwrap();
    (c.now, c.queue) = (b.now, b.queue.clone());
    for x in [&mut b, &mut c] {
        at(x, 2000);
        assert_eq!(rises(x, 1).last(), Some(&300));
    }
    assert_eq!(b.dut.save(), c.dut.save());
    assert!(c.dut.load(&[9; 5]).is_err());
}
