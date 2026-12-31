//! BCTU tests. Times are in 80 MHz clocks (12.5 ns); values come from MPC5748GRM chapter 34.
mod motor_harness;
use e200_memory::{BusErrorKind, Width};
use motor_harness::Bench;
use sim_peripherals::Peripheral;
use sim_peripherals::motor::adc::ctu_link;
use sim_peripherals::motor::bctu::{self, Bctu, IRQ_DATA, IRQ_LIST};

const CYC: u64 = 12_500;
const MCR: u32 = 0x00;
const MSR: u32 = 0x08;
const WRPROT: u32 = 0x228;
const SFTRGR1: u32 = 0x22C;
const ADC0DR: u32 = 0x23C;
const ADC1DR: u32 = 0x240;
const LISTCHR: u32 = 0x250;
const GTRGEN: u32 = 1 << 26;
const TRIGEN: u32 = 1 << 15;
const TRS: u32 = 1 << 13;
const SEL1: u32 = 1 << 9;
const SEL0: u32 = 1 << 8;

fn trgcfg(n: u32) -> u32 {
    0x18 + 4 * n
}
fn bench() -> Bench<Bctu> {
    let mut b = Bench::clocked(Bctu::new(), 80_000_000);
    b.w32(MCR, GTRGEN);
    b
}
fn at(b: &mut Bench<Bctu>, cycle: u64) {
    b.run_to(cycle * CYC);
}
fn answer(b: &mut Bench<Bctu>, adc: u16, ch: u8, code: u16) {
    b.frame(bctu::adc(adc), &ctu_link::result(ch, code));
}
/// `(cycle, channel)` of every command sent to an ADC.
fn commands(b: &Bench<Bctu>, adc: u16) -> Vec<(u64, u8)> {
    let frames = b.frames(bctu::adc(adc)).into_iter();
    frames.map(|(t, d)| (t / CYC, d[0])).collect()
}

/// Verifies MCU-008.
#[test]
fn reset_values_and_holes() {
    let mut b = Bench::clocked(Bctu::new(), 80_000_000);
    for off in [
        MCR, MSR, 0x18, 0x194, WRPROT, 0x22C, 0x234, ADC0DR, ADC1DR, 0x250, 0x28C,
    ] {
        assert_eq!(b.r32(off), 0, "{off:#x}");
    }
    assert_eq!(b.r32(0x24C), 0x20);
    for off in [0x04, 0x198, 0x244, 0x290] {
        assert!(b.try_read(off, Width::Word).is_err(), "{off:#x}");
    }
}

/// The configuration of the bctu_pit_adc example: PIT_3 on input 23 starts ADC_1 channel 9.
/// Verifies MCU-021.
#[test]
fn hardware_trigger_converts_after_four_clocks() {
    let mut b = bench();
    b.w32(trgcfg(23), TRIGEN | SEL1 | 9);
    at(&mut b, 100);
    b.trigger(23, true);
    at(&mut b, 110);
    assert_eq!(commands(&b, 1), [(104, 9)]);
    assert!(commands(&b, 0).is_empty());
    assert_eq!(
        b.triggers(bctu::clear(23)),
        [(104 * CYC, true), (104 * CYC, false)]
    );
    assert_eq!(b.r32(MSR), 1 << 15);
    assert_eq!(b.r32(trgcfg(23)) >> 14 & 1, 1, "conversion in progress");

    at(&mut b, 200);
    answer(&mut b, 1, 9, 0xABC);
    assert_eq!(b.r32(ADC1DR), 0x1709_0ABC);
    assert_eq!(b.r32(MSR), 1 << 15 | 1 << 1);
    assert_eq!(b.r32(trgcfg(23)) >> 14 & 1, 0);
    b.w32(MSR, 1 << 17 | 1 << 31);
    assert_eq!(b.r32(MSR), 0);
    at(&mut b, 1000);
    assert_eq!(commands(&b, 1).len(), 1);
}

/// Verifies MCU-021.
#[test]
fn disabled_triggers_are_ignored() {
    let mut b = bench();
    b.w32(trgcfg(3), SEL0 | 1);
    b.trigger(3, true);
    b.trigger(3, false);
    // Neither is a single conversion on two ADCs valid (34.7.3 note).
    b.w32(trgcfg(4), TRIGEN | SEL0 | SEL1 | 1);
    b.trigger(4, true);
    b.w32(MCR, 0);
    b.w32(trgcfg(5), TRIGEN | SEL0 | 1);
    b.trigger(5, true);
    at(&mut b, 100);
    b.w32(MCR, GTRGEN);
    at(&mut b, 200);
    assert!(commands(&b, 0).is_empty() && commands(&b, 1).is_empty());
}

/// Verifies MCU-021.
#[test]
fn lowest_trigger_number_wins_and_the_next_follows_in_three_clocks() {
    let mut b = bench();
    b.w32(trgcfg(40), TRIGEN | SEL0 | 40);
    b.w32(trgcfg(7), TRIGEN | SEL0 | 7);
    b.trigger(40, true);
    b.trigger(7, true);
    at(&mut b, 50);
    assert_eq!(commands(&b, 0), [(4, 7)]);
    // Figure 34-4: TRG 7 again before the end of its conversion keeps 40 waiting.
    b.trigger(7, true);
    answer(&mut b, 0, 7, 1);
    at(&mut b, 100);
    assert_eq!(commands(&b, 0), [(4, 7), (53, 7)]);
    answer(&mut b, 0, 7, 2);
    at(&mut b, 150);
    assert_eq!(commands(&b, 0), [(4, 7), (53, 7), (103, 40)]);
}

/// Verifies MCU-021.
#[test]
fn two_adcs_convert_in_parallel() {
    let mut b = bench();
    b.w32(trgcfg(0), TRIGEN | SEL0 | 1);
    b.w32(trgcfg(1), TRIGEN | SEL1 | 2);
    b.trigger(0, true);
    b.trigger(1, true);
    at(&mut b, 10);
    assert_eq!(commands(&b, 0), [(4, 1)]);
    assert_eq!(commands(&b, 1), [(4, 2)]);
}

/// Verifies MCU-008.
#[test]
fn software_trigger_needs_the_protection_code() {
    let mut b = bench();
    b.w32(trgcfg(2), SEL0 | 5);
    assert!(b.try_write(SFTRGR1, Width::Word, 1 << 2).is_err());
    b.w32(WRPROT, 0b1001);
    b.w32(SFTRGR1, 1 << 2);
    assert_eq!(b.r32(WRPROT), 0, "one write only");
    assert_eq!(b.r32(SFTRGR1), 1 << 2);
    at(&mut b, 10);
    assert_eq!(commands(&b, 0), [(4, 5)]);
    assert_eq!(b.r32(SFTRGR1), 0, "cleared at the start");
    b.w32(WRPROT, 0b1010);
    b.w32(SFTRGR1, 1 << 2);
    assert_eq!(b.r32(WRPROT), 0b1010);
}

/// Verifies MCU-021.
#[test]
fn software_trigger_waits_for_the_global_enable() {
    let mut b = bench();
    b.w32(MCR, 0);
    b.w32(trgcfg(2), SEL0 | 5);
    b.w32(WRPROT, 0b1010);
    b.w32(SFTRGR1, 1 << 2);
    at(&mut b, 100);
    assert!(commands(&b, 0).is_empty());
    b.w32(MCR, GTRGEN);
    at(&mut b, 200);
    assert_eq!(commands(&b, 0), [(104, 5)]);
}

/// Verifies MCU-021.
#[test]
fn list_runs_to_the_last_element_and_wraps() {
    let mut b = bench();
    b.w32(MCR, GTRGEN | 1 << 5 | 1);
    // Elements 30, 31, 0: channels 10, 11, 12, the last one marked.
    b.w32(LISTCHR + 4 * 15, 10 << 16 | 11);
    b.w32(LISTCHR, 0x8000_0000 | 12 << 16);
    b.w32(trgcfg(0), TRIGEN | TRS | SEL0 | 30);
    b.trigger(0, true);
    at(&mut b, 100);
    assert!(
        b.triggers(bctu::clear(0)).is_empty(),
        "cleared at the last start"
    );
    answer(&mut b, 0, 10, 1);
    assert_eq!(b.r32(ADC0DR), 0x000A_8001);
    b.w32(MSR, 1 << 16);
    at(&mut b, 200);
    answer(&mut b, 0, 11, 2);
    at(&mut b, 300);
    assert_eq!(commands(&b, 0), [(4, 10), (103, 11), (203, 12)]);
    assert_eq!(b.triggers(bctu::clear(0))[0], (203 * CYC, true));
    assert!(b.irqs(IRQ_LIST).is_empty());
    answer(&mut b, 0, 12, 3);
    assert_eq!(b.r32(ADC0DR), 0x000C_C003);
    assert_eq!(b.irqs(IRQ_LIST), [(300 * CYC, true)]);
    // NDATA0 was still set by element 31: overrun.
    assert_eq!(b.r32(MSR), 1 << 15 | 1 << 8 | 1 << 4 | 1);
    at(&mut b, 1000);
    assert_eq!(commands(&b, 0).len(), 3);
}

/// Verifies MCU-021.
#[test]
fn parallel_list_takes_elements_in_pairs() {
    let mut b = bench();
    // Figure 34-8 shortened: elements 2 to 5, the last one marked.
    b.w32(LISTCHR + 4, 2 << 16 | 3);
    b.w32(LISTCHR + 8, 4 << 16 | 0x8000 | 5);
    b.w32(trgcfg(9), TRIGEN | TRS | SEL0 | SEL1 | 2);
    b.w32(trgcfg(1), TRIGEN | SEL1 | 20);
    b.trigger(1, true);
    b.trigger(9, true);
    at(&mut b, 50);
    assert_eq!(commands(&b, 1), [(4, 20)]);
    assert!(commands(&b, 0).is_empty(), "waits until both ADCs are free");
    answer(&mut b, 1, 20, 0);
    at(&mut b, 100);
    assert_eq!(commands(&b, 0), [(53, 2)]);
    assert_eq!(commands(&b, 1), [(4, 20), (53, 3)]);
    answer(&mut b, 0, 2, 0);
    at(&mut b, 120);
    answer(&mut b, 1, 3, 0);
    at(&mut b, 200);
    assert_eq!(commands(&b, 0), [(53, 2), (123, 4)]);
    assert_eq!(commands(&b, 1), [(4, 20), (53, 3), (123, 5)]);
}

/// Verifies MCU-010.
#[test]
fn dma_replaces_the_data_interrupt_but_not_the_overrun() {
    let mut b = bench();
    b.w32(MCR, GTRGEN | 1 << 17 | 2);
    b.w32(trgcfg(0), TRIGEN | SEL1 | 1 << 31 | 3);
    b.trigger(0, true);
    at(&mut b, 10);
    answer(&mut b, 1, 3, 1);
    assert_eq!(b.dma(bctu::dma(1)), [(10 * CYC, true)]);
    assert!(b.irqs(IRQ_DATA).is_empty());
    b.dma_done(bctu::dma(1));
    assert_eq!(b.dma(bctu::dma(1)).len(), 2);
    assert_eq!(b.r32(MSR) & 0xFF, 0);
    // LOOP repeats without another trigger.
    at(&mut b, 20);
    assert_eq!(commands(&b, 1), [(4, 3), (13, 3)]);
    answer(&mut b, 1, 3, 2);
    at(&mut b, 30);
    answer(&mut b, 1, 3, 3);
    assert_eq!(b.irqs(IRQ_DATA), [(30 * CYC, true)]);
}

#[test]
fn freeze_blocks_only_hardware_triggers() {
    let mut b = bench();
    b.w32(MCR, GTRGEN | 1 << 29);
    b.w32(WRPROT, 0b1010);
    b.w32(trgcfg(0), TRIGEN | SEL0 | 1);
    b.freeze(true);
    b.trigger(0, true);
    at(&mut b, 10);
    assert!(commands(&b, 0).is_empty());
    b.w32(SFTRGR1, 1);
    at(&mut b, 20);
    assert_eq!(commands(&b, 0), [(14, 1)]);
}

/// Verifies MCU-033.
#[test]
fn absent_adc_is_reported() {
    let e = bench()
        .try_write(trgcfg(0), Width::Word, 1 << 10)
        .unwrap_err();
    assert!(matches!(e.kind, BusErrorKind::Unsupported { .. }));
}

#[test]
fn state_restores_inside_a_list() {
    let mut b = bench();
    b.w32(LISTCHR, 1 << 16 | 0x8000 | 2);
    b.w32(trgcfg(0), TRIGEN | TRS | SEL0);
    b.trigger(0, true);
    at(&mut b, 2);
    let mut c = Bench::new(Bctu::new());
    c.dut.load(&b.dut.save()).unwrap();
    (c.now, c.queue) = (b.now, b.queue.clone());
    for x in [&mut b, &mut c] {
        at(x, 50);
        answer(x, 0, 1, 0);
        at(x, 100);
        assert_eq!(commands(x, 0), [(4, 1), (53, 2)]);
    }
    assert!(c.dut.load(&[1, 2, 3]).is_err());
}
