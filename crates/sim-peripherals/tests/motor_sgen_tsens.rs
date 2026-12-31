//! SGEN and TSENS tests with values from MPC5744PRM chapters 37 and 38.
mod motor_harness;
use e200_memory::Width;
use motor_harness::Bench;
use sim_peripherals::Peripheral;
use sim_peripherals::motor::sgen::{self, Sgen, Wave};
use sim_peripherals::motor::tsens::{Thresholds, Tsens};

/// SGEN_CLK of 20 MHz.
const CYC: u64 = 50_000;
const CTRL: u32 = 0;
const STAT: u32 = 4;
const LDOS: u32 = 1 << 31;
const SEMASK: u32 = 1 << 23;
const TRIG_EN: u32 = 1 << 18;
const SERR: u32 = 1 << 23;
const FERR: u32 = 1 << 19;
const PHERR: u32 = 1 << 18;

fn bench() -> Bench<Sgen> {
    Bench::clocked(Sgen::new(), 20_000_000)
}
fn wave(b: &Bench<Sgen>) -> Option<Wave> {
    b.dut.wave(b.now)
}
fn pulse(b: &mut Bench<Sgen>, input: u16) {
    b.trigger(input, true);
    b.trigger(input, false);
}

/// Verifies MCU-008.
#[test]
fn reset_values() {
    let mut b = bench();
    assert_eq!(b.r32(CTRL), 0x0001_0000);
    assert_eq!(b.r32(STAT), 0);
    assert!(b.try_read(8, Width::Word).is_err());
    assert_eq!(wave(&b), None);
}

/// The SGEN_FlexPWM example: IOAMPL 15, IOFREQ 128, so 20 MHz / 2^20 x 128 = 2.44140625 kHz.
/// Verifies MCU-033.
#[test]
fn frequency_and_amplitude() {
    let mut b = bench();
    b.w32(CTRL, 15 << 26 | 128);
    b.w32(CTRL, LDOS | 15 << 26 | 128);
    b.run_to(CYC);
    assert_eq!(wave(&b), None, "loaded two clocks later");
    assert!(!b.unsupported());
    b.run_to(2 * CYC);
    let start = Wave {
        amplitude_mv: 2000,
        step: 128,
        phase: 0,
    };
    assert_eq!(wave(&b), Some(start));
    assert!(b.unsupported(), "the pin voltage is not modeled");
    // A period is 8192 clocks.
    b.run_to((2 + 2048) * CYC);
    assert_eq!(wave(&b).unwrap().phase, sgen::PERIOD / 4);
    b.run_to((2 + 8192) * CYC);
    assert_eq!(wave(&b).unwrap().phase, 0);
    assert!(b.events <= 1);
}

#[test]
fn phase_window_is_one_percent() {
    let mut b = bench();
    b.w32(CTRL, SEMASK | TRIG_EN | 128);
    b.w32(CTRL, LDOS | SEMASK | TRIG_EN | 128);
    b.run_to(100 * CYC);
    assert_eq!(wave(&b), None, "waits for the first trigger");
    pulse(&mut b, 1);
    assert_eq!(wave(&b), None, "TRIG_SEL is 0");
    pulse(&mut b, 0);
    assert_eq!(wave(&b).unwrap().phase, 0);
    // One percent of 8192 clocks is 81.92.
    b.run_to((100 + 8192 + 81) * CYC);
    pulse(&mut b, 0);
    assert_eq!(b.r32(STAT), 0);
    assert_eq!(wave(&b).unwrap().phase, 0, "aligned");
    let second = 100 + 8192 + 81;
    b.run_to((second + 8192 - 82) * CYC);
    pulse(&mut b, 0);
    assert_eq!(b.r32(STAT), SERR | PHERR);
    assert_eq!(b.irqs(sgen::IRQ_ERROR).len(), 1);
    assert_ne!(wave(&b).unwrap().phase, 0, "not aligned");
    b.w32(STAT, SERR);
    assert_eq!(b.r32(STAT), 0);
    assert_eq!(b.irqs(sgen::IRQ_ERROR).len(), 2);
}

#[test]
fn forced_error() {
    let mut b = bench();
    b.w32(CTRL, 0x0001_0000 | SEMASK);
    b.w32(STAT, FERR);
    assert_eq!(b.r32(STAT), FERR);
    b.run_to(10 * CYC);
    assert_eq!(b.irqs(sgen::IRQ_ERROR), [(4 * CYC, true)]);
    b.w32(STAT, SERR);
    assert_eq!(b.r32(STAT), 0);
}

#[test]
fn state_restores() {
    let mut b = bench();
    b.w32(CTRL, 77);
    b.w32(CTRL, LDOS | 77);
    b.run_to(1000 * CYC);
    let mut c = Bench::new(Sgen::new());
    c.dut.load(&b.dut.save()).unwrap();
    for x in [&mut b, &mut c] {
        x.run_to(5000 * CYC);
        assert_eq!(wave(x).unwrap().phase, 4998 * 77);
    }
    assert!(c.dut.load(&[]).is_err());
}

/// Constants and codes printed in the header of the TSENS example: codes 1502 and 2002 are
/// 34.57 degrees Celsius. Here one code is 1000 uV.
#[test]
fn tsens_inverts_the_formula_of_the_manual() {
    let sensor = Tsens {
        k: [429, -5785, -12800, 45],
        bandgap_uv: 1_502_000,
    };
    let uv = sensor.output_uv(273_150 + 34_569).unwrap();
    assert!((uv - 2_002_000).abs() < 10, "{uv}");
    // The firmware's calculation returns the temperature that was set.
    for celsius in [-40, 0, 25, 150] {
        let ts = sensor.output_uv(273_150 + celsius * 1000).unwrap() as f64;
        let bg = 1_502_000.0;
        let top = 429.0 * bg / 2.0 - 5785.0 * ts * 8.0;
        let under = (-12800.0 * bg * 4.0 + 45.0 * ts) / 1024.0;
        let back = top / under / 4.0 - 273.15;
        assert!((back - celsius as f64).abs() < 0.001, "{back}");
    }
    let blank = Tsens {
        k: [0; 4],
        bandgap_uv: 1_200_000,
    };
    assert_eq!(blank.output_uv(300_000), None);
}

#[test]
fn tsens_thresholds() {
    let t = Tsens::thresholds;
    assert_eq!(t(25_000), Thresholds::default());
    assert!(t(-40_001).low && !t(-40_000).low);
    assert!(t(150_001).high1 && !t(150_000).high1 && !t(165_000).high2);
    assert!(t(165_001).high2);
}
