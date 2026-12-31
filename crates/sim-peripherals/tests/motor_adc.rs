//! ADC tests. The bus clock is 80 MHz, so one cycle is 12500 ps. Times follow the formulas of
//! MPC5744PRM 36.5.12 and MPC5748GRM 32.6.12.
mod motor_harness;
use e200_memory::Width;
use motor_harness::Bench;
use sim_peripherals::motor::adc::{self, ctu_link};
use sim_peripherals::motor::{Adc, AdcConfig};
use sim_peripherals::{Effect, Peripheral};

const CYC: u64 = 12_500;
const HZ: u64 = 80_000_000;
/// 1000 uV per LSB at 12 bits.
const VREF: i64 = 4096 * 1000;
const MCR: u32 = 0;
const MSR: u32 = 4;
const ISR: u32 = 0x10;
const CEOCFR: u32 = 0x14;
const IMR: u32 = 0x20;
const CIMR: u32 = 0x24;
const NCMR: u32 = 0xA4;
const JCMR: u32 = 0xB4;
const CALBIST: u32 = 0x3A0;
const OWREN: u32 = 1 << 31;
const SCAN: u32 = 1 << 29;
const NSTART: u32 = 1 << 24;
const JSTART: u32 = 1 << 20;
const FAST: u32 = 1 << 8;
const CTUEN: u32 = 1 << 17;
const VALID: u32 = 1 << 19;
const OVERW: u32 = 1 << 18;

fn cdr(ch: u32) -> u32 {
    0x100 + 4 * ch
}
fn bench(config: AdcConfig) -> Bench<Adc> {
    let mut b = Bench::clocked(Adc::new(config), HZ);
    for ch in 0..96 {
        b.analog(adc::channel(ch), Some(i64::from(ch) * 1000));
    }
    b
}
/// Powered up with AD_clk equal to the bus clock.
fn p() -> Bench<Adc> {
    let mut b = bench(AdcConfig::mpc5744p(true, VREF, VREF));
    b.w32(MCR, FAST);
    b
}
fn g1() -> Bench<Adc> {
    let mut b = bench(AdcConfig::mpc5748g_adc1(VREF, VREF));
    b.w32(MCR, FAST);
    b
}
fn command(b: &mut Bench<Adc>, ch: u8) {
    let mut ctx = sim_peripherals::Ctx::new(b.now);
    b.dut.frame(ctu_link::COMMAND, &[ch], &mut ctx);
    for e in ctx.into_effects() {
        match e {
            Effect::Schedule { at, token } => {
                b.queue.insert(token, at);
            }
            Effect::Cancel { token } => {
                b.queue.remove(&token);
            }
            e => b.log.push((b.now.as_ps(), e)),
        }
    }
}
fn results(b: &Bench<Adc>) -> Vec<(u64, u8, u16)> {
    b.log
        .iter()
        .filter_map(|(t, e)| match e {
            Effect::Frame { channel, bytes } if *channel == ctu_link::RESULT => {
                ctu_link::parse_result(bytes).map(|(ch, code)| (*t / CYC, ch, code))
            }
            _ => None,
        })
        .collect()
}

/// Verifies MCU-008.
#[test]
fn reset_values() {
    let mut b = bench(AdcConfig::mpc5744p(true, VREF, VREF));
    for (off, v) in [
        (MCR, 0x101),
        (MSR, 1),
        (0x60, 0x0FFF_0000),
        (0x2AC, 0x0FFF_0000),
        (0x94, 0x14),
        (0x98, 0x14),
        (CALBIST, 0xC037_06F0),
        (0x340, 0x1818_2507),
        (0x388, 0x03E8_0ED0),
        (cdr(15), 0),
    ] {
        assert_eq!(b.r32(off), v, "{off:#x}");
    }
    for off in [0x9C, 0xC4, cdr(16), 0x2C0, 0x39C, 0x18] {
        assert!(b.try_read(off, Width::Word).is_err(), "{off:#x}");
    }
    let mut b = bench(AdcConfig::mpc5748g_adc0(VREF, VREF));
    assert_eq!(b.r32(0x60), 0x03FF_0000);
    assert_eq!(b.r32(CALBIST), 0x4137_06F6);
    assert_eq!(b.r32(0x9C), 0x14);
    assert!(b.try_read(cdr(16), Width::Word).is_err());
    let mut b = bench(AdcConfig::mpc5748g_adc1(VREF, VREF));
    assert_eq!(b.r32(CALBIST), 0xC737_06F6);
    assert!(b.try_read(0x6C, Width::Word).is_err());
    assert!(b.try_read(cdr(48), Width::Word).is_err());
}

/// Verifies MCU-021.
#[test]
fn one_shot_chain_takes_80_then_78_cycles() {
    let mut b = p();
    b.w32(NCMR, 0b101);
    b.w32(IMR, 0x3);
    b.w32(CIMR, 0b100);
    b.w32(MCR, FAST | NSTART);
    assert_eq!(b.r32(MCR), FAST, "NSTART clears when the chain starts");
    assert_eq!(b.r32(MSR), 1 << 24 | 4);
    b.run_to(22 * CYC);
    assert_eq!(b.r32(MSR), 1 << 24 | 6);
    b.run_to(80 * CYC - 1);
    assert_eq!(b.r32(ISR), 0);
    b.run_to(80 * CYC);
    assert_eq!(b.r32(ISR), 2);
    assert_eq!(b.r32(CEOCFR), 1);
    assert_eq!(b.r32(MSR), 1 << 24 | 2 << 9 | 4);
    b.run_to(158 * CYC);
    assert_eq!(b.r32(ISR), 3);
    assert_eq!(b.r32(MSR), 0);
    assert_eq!(b.irqs(adc::IRQ_CONVERSION), [(158 * CYC, true)]);
    b.w32(ISR, 1);
    assert_eq!(b.irqs(adc::IRQ_CONVERSION).len(), 1, "EOC still pending");
    b.w32(CEOCFR, 0b100);
    assert_eq!(
        b.irqs(adc::IRQ_CONVERSION).last(),
        Some(&(158 * CYC, false))
    );
    assert_eq!(b.events, 4, "one event for each phase");
}

/// Verifies MCU-021.
#[test]
fn normal_operating_mode_is_four_cycles_shorter() {
    let mut b = p();
    b.w32(CALBIST, 0x2037_06F0);
    b.w32(0x94, 22);
    b.w32(NCMR, 1);
    b.w32(MCR, FAST | NSTART);
    b.run_to(78 * CYC - 1);
    assert_eq!(b.r32(ISR), 0);
    b.run_to(78 * CYC);
    assert_eq!(b.r32(ISR), 3);
}

/// Verifies MCU-021.
#[test]
fn half_clock_and_minimum_sampling() {
    let mut b = bench(AdcConfig::mpc5744p(true, VREF, VREF));
    b.w32(MCR, 1); // ADCLKSEL = 0 while powered down
    b.w32(0x94, 3); // counts as 8
    b.w32(NCMR, 1);
    b.w32(MCR, 0);
    b.w32(MCR, FAST | NSTART); // ADCLKSEL is locked now
    let end = 2 * (2 + 8 + 56 + 2);
    b.run_to(end * CYC - 1);
    assert_eq!(b.r32(ISR), 0);
    b.run_to(end * CYC);
    assert_eq!(b.r32(ISR), 3);
}

/// Verifies MCU-021, MCU-022.
#[test]
fn codes_step_at_each_lsb() {
    for (uv, code) in [
        (0, 0),
        (999, 0),
        (1000, 1),
        (1999, 1),
        (2_048_000, 0x800),
        (2_049_000, 0x801),
        (4_095_000, 0xFFF),
        (4_096_000, 0xFFF),
        (9_000_000, 0xFFF),
        (-5, 0),
    ] {
        let mut b = p();
        b.analog(adc::channel(3), Some(uv));
        b.w32(NCMR, 8);
        b.w32(MCR, FAST | NSTART);
        b.run_to(80 * CYC);
        assert_eq!(b.r32(cdr(3)), VALID | code, "{uv} uV");
        assert_eq!(b.r32(cdr(3)), code, "reading clears VALID");
    }
}

/// Verifies MCU-021.
#[test]
fn ten_bit_and_left_alignment() {
    let mut b = bench(AdcConfig::mpc5748g_adc0(VREF, VREF));
    b.w32(MCR, FAST);
    b.analog(adc::channel(70), Some(2_052_000)); // 513 LSB of 4000 uV
    b.w32(NCMR + 8, 1 << 6);
    b.w32(MCR, FAST | NSTART);
    b.run_to(80 * CYC);
    assert_eq!(b.r32(cdr(70)), VALID | 513);
    b.w32(MCR, FAST | 1 << 30 | NSTART);
    b.run_to(200 * CYC);
    assert_eq!(b.r32(cdr(70)), VALID | 513 << 6);
}

/// Verifies MCU-021, MCU-022.
#[test]
fn input_is_taken_when_sampling_ends() {
    let mut b = p();
    b.w32(NCMR, 1);
    b.w32(MCR, FAST | NSTART);
    b.run_to(22 * CYC - 1);
    b.analog(adc::channel(0), Some(7000));
    b.run_to(22 * CYC);
    b.analog(adc::channel(0), Some(9000));
    b.run_to(80 * CYC);
    assert_eq!(b.r32(cdr(0)) & 0xFFFF, 7);
}

/// Verifies MCU-022, MCU-033.
#[test]
fn undriven_input_is_reported() {
    let mut b = p();
    b.analog(adc::channel(0), None);
    b.w32(NCMR, 1);
    b.w32(MCR, FAST | NSTART);
    b.run_to(80 * CYC);
    assert!(b.unsupported());

    // Presampling gives an open channel one eighth of the supply, 512 codes.
    let mut b = p();
    b.analog(adc::channel(0), None);
    b.w32(0x80, 0b010);
    b.w32(0x84, 1);
    b.w32(NCMR, 1);
    b.w32(MCR, FAST | NSTART);
    b.run_to((80 + 22) * CYC - 1);
    assert_eq!(b.r32(ISR), 0);
    b.run_to((80 + 22) * CYC);
    assert_eq!(b.r32(cdr(0)), VALID | 512);
    assert!(!b.unsupported());

    // PRECONV skips sampling and scales the supply back up.
    b.w32(0x80, 0b011);
    b.w32(ISR, 3);
    let start = b.now.as_ps() + CYC;
    b.run_to(start);
    b.w32(MCR, FAST | NSTART);
    b.run_to(start + 80 * CYC);
    assert_eq!(b.r32(cdr(0)), VALID | 0xFFF);
}

/// Verifies MCU-021.
#[test]
fn scan_overwrites_only_with_owren() {
    let mut b = p();
    b.w32(NCMR, 2);
    b.w32(MCR, FAST | SCAN | NSTART);
    b.run_to(100 * CYC);
    b.analog(adc::channel(1), Some(50_000));
    b.run_to(158 * CYC);
    assert_eq!(b.r32(cdr(1)), VALID | OVERW | 1, "older data kept");
    b.w32(MCR, OWREN | FAST | SCAN | NSTART);
    b.run_to(236 * CYC);
    assert_eq!(b.r32(cdr(1)), VALID | 50);
    b.run_to(392 * CYC);
    assert_eq!(b.r32(cdr(1)), VALID | OVERW | 50);
    // Clearing NSTART lets the running chain finish.
    b.w32(MCR, OWREN | FAST | SCAN);
    b.run_to(470 * CYC);
    assert_eq!(b.r32(MSR), 0);
    b.w32(ISR, 0x1F);
    b.run_to(1000 * CYC);
    assert_eq!(b.r32(ISR), 0);
}

/// Verifies MCU-021.
#[test]
fn injected_chain_suspends_the_normal_channel() {
    let mut b = p();
    b.w32(NCMR, 0b11);
    b.w32(JCMR, 0b1000);
    b.w32(MCR, FAST | NSTART);
    b.run_to(100 * CYC); // channel 1 is converting
    b.w32(MCR, FAST | JSTART);
    assert_eq!(b.r32(MSR), 1 << 24 | 1 << 20 | 3 << 9 | 4);
    b.run_to(180 * CYC);
    assert_eq!(b.r32(ISR), 0b1110);
    assert_eq!(b.r32(cdr(3)), VALID | 1 << 16 | 3);
    assert_eq!(b.r32(cdr(1)), 0, "channel 1 starts again");
    b.run_to(260 * CYC);
    assert_eq!(b.r32(ISR), 0b1111);
    assert_eq!(b.r32(cdr(1)), VALID | 1);
}

/// Verifies MCU-021.
#[test]
fn external_triggers_use_the_selected_edge() {
    let mut b = p();
    b.w32(NCMR, 1);
    b.w32(JCMR, 2);
    b.w32(MCR, FAST | 1 << 22 | 1 << 21); // JTRGEN, rising
    b.trigger(adc::TRIGGER_NORMAL, true); // TRGEN is off
    b.trigger(adc::TRIGGER_INJECTED, true);
    assert_eq!(b.r32(MSR), 1 << 20 | 1 << 9 | 4);
    b.run_to(80 * CYC);
    assert_eq!(b.r32(ISR), 0b1100);
    b.trigger(adc::TRIGGER_INJECTED, false);
    assert_eq!(b.r32(MSR), 0);
    // A scan started by a trigger stops when MODE is cleared.
    b.w32(MCR, FAST | SCAN | 1 << 27);
    b.trigger(adc::TRIGGER_NORMAL, false);
    b.run_to(400 * CYC);
    assert_eq!(b.r32(MSR) >> 24 & 1, 1);
    b.w32(MCR, FAST | 1 << 27);
    b.run_to(600 * CYC);
    assert_eq!(b.r32(MSR), 0);
}

/// Verifies MCU-021.
#[test]
fn abort_skips_a_channel_and_abort_chain_ends_the_chain() {
    let mut b = p();
    b.w32(NCMR, 0b11);
    b.w32(MCR, FAST | NSTART);
    b.run_to(10 * CYC);
    b.w32(MCR, FAST | 1 << 6);
    b.run_to(90 * CYC);
    assert_eq!(b.r32(CEOCFR), 0b10);
    assert_eq!(b.r32(ISR), 3);
    b.w32(ISR, 3);
    b.w32(CEOCFR, 3);
    b.w32(MCR, FAST | NSTART);
    b.run_to(100 * CYC);
    b.w32(MCR, FAST | 1 << 7);
    assert_eq!(b.r32(ISR), 1);
    assert_eq!(b.r32(MSR), 0);
    b.w32(MCR, FAST | 1 << 7); // no effect while idle
    assert_eq!(b.r32(MCR), FAST);
}

#[test]
fn watchdog_limits_are_exclusive() {
    for (code, wtisr) in [(99, 1 << 4), (100, 0), (200, 0), (201, 1 << 5)] {
        let mut b = p();
        b.analog(adc::channel(9), Some(code * 1000));
        b.w32(0x68, 200 << 16 | 100); // THRHLR2
        b.w32(0x2B4, 2 << 4); // channel 9
        b.w32(0x2E0, 1 << 9);
        b.w32(0x34, 3 << 4);
        b.w32(NCMR, 1 << 9);
        b.w32(MCR, FAST | NSTART);
        b.run_to(80 * CYC);
        assert_eq!(b.r32(0x30), wtisr);
        assert_eq!(b.r32(0x2F0), u32::from(wtisr != 0) << 9);
        assert_eq!(b.irqs(adc::IRQ_WATCHDOG).len(), usize::from(wtisr != 0));
        b.w32(0x30, wtisr);
        assert_eq!(b.r32(0x30), 0);
    }
}

/// Verifies MCU-010.
#[test]
fn dma_request_clears_by_acknowledge_or_read() {
    let mut b = p();
    b.w32(0x44, 1);
    b.w32(0x40, 1);
    b.w32(NCMR, 1);
    b.w32(MCR, FAST | NSTART);
    b.run_to(80 * CYC);
    b.r32(cdr(0));
    assert_eq!(b.dma(adc::DMA), [(80 * CYC, true)]);
    b.dma_done(adc::DMA);
    assert_eq!(b.dma(adc::DMA).last(), Some(&(80 * CYC, false)));
    b.w32(0x40, 3);
    b.run_to(100 * CYC);
    b.w32(MCR, FAST | NSTART);
    b.run_to(180 * CYC);
    b.dma_done(adc::DMA);
    assert_eq!(b.dma(adc::DMA).last(), Some(&(180 * CYC, true)));
    b.r32(cdr(0));
    assert_eq!(b.dma(adc::DMA).last(), Some(&(180 * CYC, false)));
}

/// The start-up order of the ADC examples: TEST_EN is set in power-down.
#[test]
fn calibration_as_the_example_firmware_runs_it() {
    let mut b = bench(AdcConfig::mpc5744p(true, VREF, VREF));
    b.w32(MCR, 1);
    b.w32(CALBIST, 0xC037_06F1);
    assert_eq!(b.r32(CALBIST) >> 15 & 1, 1);
    b.w32(MCR, 0);
    assert_eq!(b.r32(MSR), 3);
    b.run_to(11_900_000_000); // 11.9 ms
    assert_eq!(b.r32(CALBIST) >> 15 & 1, 1);
    b.run_to(12_100_000_000);
    assert_eq!(b.r32(CALBIST), 0xC037_06F0);
    assert_eq!(b.r32(MSR), 1 << 31);
}

#[test]
fn a_conversion_aborts_calibration() {
    let mut b = p();
    b.w32(NCMR, 1);
    b.w32(CALBIST, 0xC037_06F1);
    b.run_to(1_000_000);
    b.w32(MCR, FAST | NSTART);
    assert_eq!(b.r32(CALBIST), 0xC037_06F8);
    assert_eq!(b.r32(MSR) >> 31, 0);
    b.w32(CALBIST, 0xC037_06F8);
    assert_eq!(b.r32(CALBIST), 0xC037_06F0);
}

#[test]
fn power_down_waits_for_the_conversion_and_power_up_for_pdedr() {
    let mut b = p();
    b.w32(0xC8, 10);
    b.w32(NCMR, 3);
    b.w32(MCR, FAST | NSTART);
    b.run_to(5 * CYC);
    b.w32(MCR, FAST | 1);
    assert_eq!(b.r32(MSR) & 7, 4);
    b.run_to(80 * CYC);
    assert_eq!(b.r32(MSR), 1);
    assert_eq!(b.r32(ISR), 2);
    b.w32(MCR, FAST | 1 | NSTART);
    assert_eq!(b.r32(MCR), FAST | 1, "NSTART needs a powered converter");
    b.w32(MCR, FAST);
    b.w32(MCR, FAST | NSTART);
    b.run_to((80 + 90) * CYC - 1);
    assert_eq!(b.r32(CEOCFR), 1);
    b.w32(CEOCFR, 1);
    b.run_to((80 + 90) * CYC);
    assert_eq!(b.r32(CEOCFR), 1);
}

/// Verifies MCU-021.
#[test]
fn ctu_control_mode() {
    let mut b = p();
    b.w32(MCR, FAST | CTUEN);
    b.w32(NCMR, 1);
    b.w32(MCR, FAST | CTUEN | NSTART);
    assert_eq!(b.r32(MCR), FAST | CTUEN, "software starts are discarded");
    command(&mut b, 5);
    command(&mut b, 6); // before the converter is ready: discarded
    b.run_to(80 * CYC);
    command(&mut b, 7);
    b.run_to(159 * CYC - 1);
    assert_eq!(results(&b), [(80, 5, 5)]);
    b.run_to(159 * CYC);
    assert_eq!(results(&b), [(80, 5, 5), (159, 7, 7)]);
    assert_eq!(b.r32(cdr(7)), VALID | 2 << 16 | 7);
    assert_eq!(b.r32(ISR), 1 << 4);
    assert_eq!(b.r32(MSR), 1 << 16, "CTUSTART stays set");
    b.w32(MCR, FAST | CTUEN | 1);
    assert_eq!(b.r32(MCR) & 1, 0, "no power-down in control mode");
    b.w32(MCR, FAST);
    assert_eq!(b.r32(MSR), 0);
    command(&mut b, 5);
    b.run_to(400 * CYC);
    assert_eq!(results(&b).len(), 2, "the interface is off");
}

/// Verifies MCU-021.
#[test]
fn bctu_trigger_mode_shares_the_converter() {
    let mut b = g1();
    let mode = FAST | CTUEN | 1 << 16;
    b.w32(NCMR, 1);
    b.w32(JCMR, 2);
    b.w32(MCR, mode | NSTART);
    b.run_to(10 * CYC);
    b.w32(MCR, mode | JSTART);
    b.run_to(20 * CYC);
    command(&mut b, 9);
    assert_eq!(b.r32(MSR), 1 << 24 | 1 << 23 | 1 << 16 | 9 << 9 | 4);
    b.run_to(100 * CYC);
    assert_eq!(results(&b), [(100, 9, 9)]);
    assert_eq!(b.r32(MSR), 1 << 24 | 1 << 23 | 4);
    b.run_to(180 * CYC);
    assert_eq!(b.r32(ISR), 1 << 4 | 3);
}

/// Verifies MCU-021.
#[test]
fn external_channel_waits_for_the_decode_delay() {
    let mut b = g1();
    b.w32(0xC4, 30);
    b.w32(NCMR + 8, 1);
    b.w32(MCR, FAST | NSTART);
    assert_eq!(b.r32(MSR) & 7, 2);
    b.run_to(30 * CYC);
    assert_eq!(b.r32(MSR) & 7, 4);
    b.run_to(110 * CYC);
    assert_eq!(b.r32(ISR), 3);
}

/// Verifies MCU-033.
#[test]
fn unmodeled_functions_are_refused() {
    let mut b = p();
    assert!(b.try_write(MCR, Width::Word, FAST | 2).is_err());
    assert!(b.try_write(0x344, Width::Word, 0x85).is_err());
    assert!(b.try_write(0x3A8, Width::Word, 1).is_err());
    assert!(b.try_write(CALBIST, Width::Word, 0x4037_06F0).is_err());
    assert_eq!(b.r32(MCR), FAST);
}

/// Verifies MCU-008.
#[test]
fn byte_access_leaves_other_flags_alone() {
    let mut b = p();
    b.w32(NCMR, 1);
    b.w32(MCR, FAST | NSTART);
    b.run_to(80 * CYC);
    b.try_write(CEOCFR, Width::Byte, 0xFF).unwrap();
    assert_eq!(b.r32(CEOCFR), 1);
    assert_eq!(b.try_read(cdr(0) + 1, Width::Byte).unwrap(), 0x08);
    b.try_write(0x97, Width::Byte, 0x30).unwrap();
    assert_eq!(b.r32(0x94), 0x30);
}

#[test]
fn restored_state_continues_identically() {
    let mut a = p();
    a.w32(NCMR, 0b1011);
    a.w32(IMR, 1);
    a.w32(MCR, OWREN | FAST | SCAN | NSTART);
    a.run_to(130 * CYC);
    let saved = a.dut.save();
    let mut b = Bench::new(Adc::new(AdcConfig::mpc5744p(true, VREF, VREF)));
    b.dut.load(&saved).unwrap();
    b.now = a.now;
    b.queue = a.queue.clone();
    a.log.clear();
    for x in [&mut a, &mut b] {
        x.run_to(700 * CYC);
        assert_eq!(x.r32(cdr(3)), VALID | OVERW | 3);
    }
    assert_eq!(a.log, b.log);
    assert_eq!(a.dut.save(), b.dut.save());
    assert!(b.dut.load(&saved[..5]).is_err());
}
