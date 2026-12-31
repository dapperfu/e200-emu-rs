//! Trigger units and converters wired together as a device does it. The clock is 80 MHz for
//! every model; conversion times are the ones checked in motor_adc.rs (80 cycles, then 79 for
//! a command that follows a result at once).
mod motor_harness;
use motor_harness::Bench;
use sim_peripherals::motor::adc::{self, ctu_link};
use sim_peripherals::motor::ctu::inputs;
use sim_peripherals::motor::{Adc, AdcConfig, Bctu, Ctu, Emios};
use sim_peripherals::{Effect, Peripheral};

const CYC: u64 = 12_500;
const HZ: u64 = 80_000_000;
const VREF: i64 = 4096 * 1000;
/// ADC MCR: AD_clk equal to the bus clock, CTU enabled.
const ADC_CTU: u32 = 1 << 8 | 1 << 17;

/// A trigger unit and an ADC, with the number of effects of each that were passed on.
struct Pair<P> {
    unit: Bench<P>,
    port: u16,
    adc: Bench<Adc>,
    passed: [usize; 2],
}

impl<P: Peripheral> Pair<P> {
    fn new(unit: Bench<P>, port: u16, adc: Bench<Adc>) -> Self {
        let passed = [0; 2];
        Pair {
            unit,
            port,
            adc,
            passed,
        }
    }
    /// Passes the frames that have appeared; true when there were any effects.
    fn pass(&mut self) -> bool {
        let command = self.unit.log.get(self.passed[0]).cloned();
        let result = self.adc.log.get(self.passed[1]).cloned();
        if let Some((_, e)) = &command {
            self.passed[0] += 1;
            if let Effect::Frame { channel, bytes } = e
                && *channel == self.port
            {
                self.adc.frame(ctu_link::COMMAND, bytes);
            }
        }
        if let Some((_, e)) = &result {
            self.passed[1] += 1;
            if let Effect::Frame { bytes, .. } = e {
                self.unit.frame(self.port, bytes);
            }
        }
        command.is_some() || result.is_some()
    }
    fn run(&mut self, end: u64) {
        loop {
            while self.pass() {}
            let queued = self.unit.queue.values().chain(self.adc.queue.values());
            let t = queued.min().map_or(end, |t| t.as_ps().min(end));
            let last = t == end && self.unit.now.as_ps() == end;
            self.unit.run_to(t);
            self.adc.run_to(t);
            if last && !self.pass() {
                break;
            }
        }
    }
}

fn converter(config: AdcConfig, mcr: u32) -> Bench<Adc> {
    let mut a = Bench::clocked(Adc::new(config), HZ);
    for ch in 0..16 {
        a.analog(adc::channel(ch), Some(i64::from(ch) * 100_000));
    }
    a.w32(0, mcr);
    a
}

/// Verifies MCU-021.
#[test]
fn ctu_list_fills_a_fifo() {
    let a = converter(AdcConfig::mpc5744p(true, VREF, VREF), ADC_CTU);
    let mut c = Bench::clocked(Ctu::ctu0(), HZ);
    c.w32(0x00, 1); // rising PWM_REL
    c.w16(0x16, 5000); // TGSCCR
    c.w16(0x06, 200); // T0CR
    c.w16(0x2C, 3);
    c.w16(0x2E, 5);
    c.w16(0x30, 1 << 14);
    c.w32(0x24, 0x41); // T0 starts a list
    c.w16(0xC8, 1 << 1 | 1);
    c.trigger(inputs::PWM_REL, true);
    let mut p = Pair::new(c, 0, a);
    p.run(359 * CYC - 1);
    assert_eq!(p.unit.r32(0x7C), 0x2224, "one result after 200 + 80 cycles");
    p.run(359 * CYC);
    let mut c = p.unit;
    assert_eq!(c.r32(0x80), 1 << 20 | 3 << 16 | 300);
    assert_eq!(c.r32(0x80), 1 << 20 | 5 << 16 | 500);
    let sent: Vec<_> = c.frames(0).iter().map(|f| f.0 / CYC).collect();
    assert_eq!(sent, [200, 280]);
}

/// An OPWMT trigger of the eMIOS converts a channel through the BCTU, which clears the flag.
/// Verifies MCU-021.
#[test]
fn emios_trigger_reaches_the_bctu_data_register() {
    let mut e = Bench::clocked(Emios::emios0(), HZ);
    let channel = |n: u32| 0x20 + 0x20 * n;
    e.w32(channel(23) + 8, 1);
    e.w32(channel(23), 1000);
    e.w32(channel(23) + 0xC, 1 << 25 | 0x50);
    e.w32(channel(18), 100);
    e.w32(channel(18) + 4, 500);
    e.w32(channel(18) + 0x14, 300);
    e.w32(channel(18) + 0xC, 1 << 7 | 0x26);
    e.w32(0, 1 << 28 | 1 << 26);
    e.run_to(300 * CYC);
    // Count 300 is reached at 299 and the flag follows one cycle later.
    assert_eq!(e.triggers(18), [(300 * CYC, true)]);

    let a = converter(AdcConfig::mpc5748g_adc1(VREF, VREF), ADC_CTU | 1 << 16);
    let mut b = Bench::clocked(Bctu::new(), HZ);
    b.w32(0, 1 << 26);
    b.w32(0x18 + 4 * 18, 1 << 15 | 1 << 9 | 7);
    b.run_to(300 * CYC);
    b.trigger(18, true);
    let mut p = Pair::new(b, 1, a);
    p.run(384 * CYC);
    let mut b = p.unit;
    assert_eq!(b.r32(0x240), 18 << 24 | 7 << 16 | 700);
    let (t, level) = b.triggers(18)[0];
    assert_eq!((t, level), (304 * CYC, true));
    e.run_to(t);
    e.trigger(18, level);
    assert_eq!(e.r32(4) >> 18 & 1, 0);
}
