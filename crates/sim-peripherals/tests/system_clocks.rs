//! Mode entry, clock generation, oscillators and PLLs, alone and wired together.
#[path = "system_support.rs"]
mod support;

use e200_memory::Width;
use sim_kernel::{Rate, SimTime};
use sim_peripherals::system::{mc_cgm, mc_me, oscillators::*, plldig::*, *};
use sim_peripherals::*;
use std::collections::BTreeMap;
use support::Bench;

const ME: usize = 0;
const CGM: usize = 1;
const IRC: usize = 2;
const XOSC: usize = 3;
const PLL: usize = 4;
const SIRC: usize = 5;
const SXOSC: usize = 6;

/// The clock and mode part of a device: models with the wiring between them.
struct Tree {
    dev: Vec<Box<dyn Peripheral>>,
    dual: bool,
    now: SimTime,
    queue: BTreeMap<(usize, Token), SimTime>,
    levels: BTreeMap<(usize, u16), bool>,
    pulses: Vec<(usize, u16)>,
    rates: BTreeMap<u16, Option<Rate>>,
    irqs: BTreeMap<u16, bool>,
    events: u32,
}

impl Tree {
    fn new(dual: bool) -> Self {
        let (me, cgm, irc, xosc, pll) = if dual {
            (
                McMeConfig::mpc5744p(0x100_0000),
                McCgmConfig::mpc5744p(),
                RcConfig::MPC5744P_IRCOSC,
                OscillatorConfig::MPC5744P_XOSC,
                PllConfig::MPC5744P,
            )
        } else {
            (
                McMeConfig::mpc5748g(0x100_0000),
                McCgmConfig::mpc5748g(),
                RcConfig::MPC5748G_FIRC,
                OscillatorConfig::MPC5748G_FXOSC,
                PllConfig::MPC5748G,
            )
        };
        let mut t = Tree {
            dev: vec![
                Box::new(McMe::new(me)),
                Box::new(McCgm::new(cgm)),
                Box::new(RcOscillator::new(irc)),
                Box::new(Oscillator::new(xosc)),
                Box::new(PllDig::new(pll)),
                Box::new(RcOscillator::new(RcConfig::MPC5748G_SIRC)),
                Box::new(Oscillator::new(OscillatorConfig::MPC5748G_SXOSC)),
            ],
            dual,
            now: SimTime::ZERO,
            queue: BTreeMap::new(),
            levels: BTreeMap::new(),
            pulses: Vec::new(),
            rates: BTreeMap::new(),
            irqs: BTreeMap::new(),
            events: 0,
        };
        t.call(XOSC, |d, c| {
            d.clock_changed(CLOCK_CRYSTAL, Rate::hz(40_000_000), c)
        });
        t.call(SXOSC, |d, c| {
            d.clock_changed(CLOCK_CRYSTAL, Rate::hz(32_768), c)
        });
        for i in [IRC, XOSC, PLL, SIRC, SXOSC, CGM, ME] {
            t.call(i, |d, c| d.reset(ResetKind::PowerOn, c));
        }
        t
    }

    fn call<R>(&mut self, i: usize, f: impl FnOnce(&mut dyn Peripheral, &mut Ctx) -> R) -> R {
        let mut ctx = Ctx::new(self.now);
        let r = f(self.dev[i].as_mut(), &mut ctx);
        for e in ctx.into_effects() {
            match e {
                Effect::Schedule { at, token } => {
                    self.queue.insert((i, token), at);
                }
                Effect::Cancel { token } => {
                    self.queue.remove(&(i, token));
                }
                Effect::Trigger { source, level } => self.trigger(i, source, level),
                Effect::ClockOutput { output, rate } => self.clock(i, output, rate),
                Effect::Irq { line, asserted } if i == ME => {
                    self.irqs.insert(line.0, asserted);
                }
                Effect::Irq { .. } => {}
                other => panic!("unexpected {other:?}"),
            }
        }
        r
    }
    fn trigger(&mut self, from: usize, source: u16, level: bool) {
        if level {
            self.pulses.push((from, source));
        }
        self.levels.insert((from, source), level);
        let bit = |i| mc_me::SOURCE_READY + i;
        let sirc = if self.dual {
            None
        } else {
            Some((SIRC, ENABLE))
        };
        let to = match (from, source) {
            (ME, mc_me::IRC) => Some((IRC, ENABLE)),
            (ME, mc_me::XOSC) => Some((XOSC, ENABLE)),
            (ME, mc_me::PLL0) => Some((PLL, 0)),
            (ME, mc_me::PLL1) => sirc.or(Some((PLL, 1))),
            (ME, mc_me::SXOSC) => Some((SXOSC, ENABLE)),
            (ME, s @ 0x10..=0x1F) => Some((CGM, mc_cgm::SYSTEM_CLOCK + s - 0x10)),
            (CGM, mc_cgm::SELECT_PLL0_XOSC) => Some((ME, mc_me::PLL0_REF_XOSC)),
            (CGM, mc_cgm::SELECT_PLL1_PLL0) => Some((ME, mc_me::PLL1_REF_PLL0)),
            (IRC, READY) => Some((ME, bit(mc_me::IRC))),
            (XOSC, READY) => Some((ME, bit(mc_me::XOSC))),
            (PLL, n @ 0..=1) => Some((ME, bit(mc_me::PLL0 + n))),
            (SIRC, READY) if !self.dual => Some((ME, bit(mc_me::SIRC))),
            (SXOSC, READY) => Some((ME, bit(mc_me::SXOSC))),
            _ => None,
        };
        if let Some((i, sink)) = to {
            self.call(i, |d, c| d.trigger(sink, level, c));
        }
    }
    fn clock(&mut self, from: usize, output: u16, rate: Option<Rate>) {
        let to = match (from, output) {
            (IRC, 0) => (CGM, mc_cgm::CLOCK_IRC),
            (XOSC, 0) => (CGM, mc_cgm::CLOCK_XOSC),
            (SIRC, 0) => (CGM, mc_cgm::CLOCK_SIRC),
            (SXOSC, 0) => (CGM, mc_cgm::CLOCK_SXOSC),
            (PLL, 0) => (CGM, mc_cgm::CLOCK_PLL0_PHI),
            (PLL, 1) => (CGM, mc_cgm::CLOCK_PLL0_PHI1),
            (PLL, 2) => (CGM, mc_cgm::CLOCK_PLL1_PHI),
            (CGM, o) => {
                self.rates.insert(o, rate);
                match (self.dual, o) {
                    (true, mc_cgm::mpc5744p::PLL0_REF) => (PLL, ClockInput(0)),
                    (true, mc_cgm::mpc5744p::PLL1_REF) => (PLL, ClockInput(1)),
                    (false, mc_cgm::mpc5748g::PLL_REF) => (PLL, ClockInput(0)),
                    _ => return,
                }
            }
            _ => return,
        };
        self.call(to.0, |d, c| d.clock_changed(to.1, rate, c));
    }
    fn run_ns(&mut self, ns: u64) {
        let end = SimTime(self.now.0 + ns * 1000);
        while let Some((&(i, token), &at)) = self.queue.iter().min_by_key(|(k, at)| (**at, **k)) {
            if at > end {
                break;
            }
            self.queue.remove(&(i, token));
            self.now = at;
            self.events += 1;
            self.call(i, |d, c| d.event(token, c));
        }
        self.now = end;
    }
    fn r(&mut self, i: usize, off: u32) -> u32 {
        self.call(i, |d, c| d.read(off, Width::Word, c)).unwrap()
    }
    fn w(&mut self, i: usize, off: u32, v: u32) {
        self.call(i, |d, c| d.write(off, Width::Word, v, c))
            .unwrap()
    }
    fn w8(&mut self, i: usize, off: u32, v: u32) {
        self.call(i, |d, c| d.write(off, Width::Byte, v, c))
            .unwrap()
    }
    fn enter(&mut self, mode: u32) {
        self.w(ME, 4, mode << 28 | 0x5AF0);
        self.w(ME, 4, mode << 28 | 0xA50F);
    }
    fn hz(&self, output: u16) -> Option<Rate> {
        self.rates.get(&output).copied().flatten()
    }
    fn on(&self, source: u16) -> bool {
        self.levels.get(&(ME, source)).copied().unwrap_or(false)
    }
}

const GS: u32 = 0;
const IS: u32 = 0xC;
const IMTS: u32 = 0x14;
const S_MTRANS: u32 = 0x0800_0000;

/// The clock set-up of the Blink5 example (mode_entry.c) for the MPC5744P.
fn blink5(t: &mut Tree) {
    t.w(CGM, 0x7E8, 0x8003_0000);
    t.w(CGM, 0x860, 0x0100_0000);
    t.w(CGM, 0x880, 0x0300_0000);
    t.w(PLL, 0x28, 0x000A_000A);
    t.w(PLL, 0x08, 0x2004_1010);
    t.w(ME, 0x2C, 0x0013_0072);
    t.enter(3);
}

/// Verifies MCU-008, MCU-013.
#[test]
fn reset_sequence_reaches_drun_on_the_internal_oscillator() {
    let mut t = Tree::new(true);
    assert_eq!(t.r(ME, GS), 0x3413_0010);
    assert_eq!(t.r(ME, 4), 0x3000_A50F);
    assert_eq!(t.r(ME, 8), 0x801D);
    assert_eq!(t.r(ME, IS), 1, "transition complete");
    let values = [
        (0x20, 0x0013_0010),
        (0x24, 0x0013_0010),
        (0x28, 0x0093_0010),
        (0x2C, 0x0013_0010),
        (0x3C, 0x0013_0010),
        (0x40, 0x0012_0010),
        (0x48, 0x0011_0010),
        (0x1C0, 1),
        (0x1E0, 0x100_0000),
    ];
    for (off, v) in values {
        assert_eq!(t.r(ME, off), v, "offset {off:#X}");
    }
    assert_eq!(t.hz(mc_cgm::mpc5744p::SYS_CLK), Rate::hz(16_000_000));
    assert_eq!(t.hz(mc_cgm::mpc5744p::PBRIDGE_CLK), Rate::hz(8_000_000));
    assert!(t.on(mc_me::CORE_CLOCK));

    let mut g = Tree::new(false);
    assert_eq!(g.r(ME, GS), 0x3413_0090);
    assert_eq!(g.r(ME, 8), 0xA5FD);
    assert_eq!(g.r(ME, 0x54), 0x0081_001F);
    assert_eq!(g.r(ME, 0x1C0), 2);
    assert_eq!(g.r(CGM, 0x7E4), 0x0008_0000);
}

/// Verifies MCU-013.
#[test]
fn blink5_clock_setup_waits_for_the_crystal_and_the_pll() {
    let mut t = Tree::new(true);
    blink5(&mut t);
    assert_eq!(t.r(ME, GS) & S_MTRANS, S_MTRANS);
    // XOSC_CTL[EOCV] = 48: 48 x 512 / 40 MHz = 614.4 us. The PLL needs 64 / 40 MHz = 1.6 us.
    t.run_ns(614_399);
    assert_eq!(t.r(ME, GS) & 0x20, 0);
    t.run_ns(1);
    assert_eq!(t.r(ME, GS) & 0xFF, 0x30);
    t.run_ns(1_599);
    assert_eq!(t.r(ME, GS) & S_MTRANS, S_MTRANS);
    assert_eq!(t.hz(mc_cgm::mpc5744p::SYS_CLK), Rate::hz(16_000_000));
    t.run_ns(1);
    assert_eq!(t.r(ME, GS), 0x3413_0072);
    // 40 MHz x 16 / (1 x 4) = 160 MHz.
    assert_eq!(t.hz(mc_cgm::mpc5744p::SYS_CLK), Rate::hz(160_000_000));
    assert_eq!(t.hz(mc_cgm::mpc5744p::PBRIDGE_CLK), Rate::hz(40_000_000));
    assert_eq!(t.r(CGM, 0x7E4), 0x0202_0000);
    assert_eq!(t.r(PLL, 0), 0x300);
    assert_eq!(t.r(PLL, 4), 4);
    assert_eq!(t.events, 2, "one event for the crystal and one for the PLL");
}

/// Verifies MCU-013.
#[test]
fn cascaded_plls_and_auxiliary_clocks() {
    use mc_cgm::mpc5744p::*;
    let mut t = Tree::new(true);
    blink5(&mut t);
    t.run_ns(700_000);
    // PLL1: PHI1 = 40 x 16 / 8 = 80 MHz; 80 x 20 / (2 x 4) = 200 MHz.
    t.w(ME, 0x2C, 0x0013_0030);
    t.enter(3);
    t.w(PLL, 0x08, 0x4004_1010);
    t.w(PLL, 0x28, 0x0004_0014);
    t.w(ME, 0x2C, 0x0013_0072);
    t.enter(3);
    t.run_ns(1_600);
    t.w(ME, 0x2C, 0x0013_00F4);
    t.enter(3);
    t.run_ns(800);
    assert_eq!(t.r(ME, GS), 0x3413_00F4);
    assert_eq!(t.hz(SYS_CLK), Rate::hz(200_000_000));

    t.w(CGM, 0x800, 0x0200_0000);
    t.w(CGM, 0x808, 0x8000_0000);
    t.w(CGM, 0x810, 0x8001_0000);
    assert_eq!(t.r(CGM, 0x804), 0x0200_0000);
    assert_eq!(t.hz(MOTC_CLK), Rate::hz(160_000_000));
    assert_eq!(t.hz(ADC_CLK), Rate::hz(80_000_000));
    assert_eq!(t.hz(SGEN_CLK), None, "divider disabled");
    // DIV takes no value while DE is written as 0.
    t.w(CGM, 0x80C, 0x0007_0000);
    assert_eq!(t.r(CGM, 0x80C), 0);
    // Narrow writes to a divider have no effect and no error.
    t.w8(CGM, 0x811, 7);
    assert_eq!(t.r(CGM, 0x810), 0x8001_0000);
}

/// Verifies MCU-013.
#[test]
fn fractional_pll1() {
    let mut b = Bench::new(PllDig::new(PllConfig::MPC5744P));
    b.clock(ClockInput(1), 40_000_000);
    b.w(0x28, 0x0002_0010);
    b.w(0x30, 0x4000_0800);
    b.call(|d, c| d.trigger(1, true, c));
    b.run_ns(1_600);
    // 40 MHz x (16 + 2048/4096 + 1/8192) / (2 x 2).
    let want = Rate::new(40_000_000 * (16 * 8192 + 4097), 4 * 8192);
    let output = Effect::ClockOutput {
        output: 2,
        rate: want,
    };
    assert!(b.log.iter().any(|(_, e)| *e == output), "{:?}", b.log);
}

/// Verifies MCU-009, MCU-013.
#[test]
fn mpc5748g_example_reaches_160_mhz() {
    use mc_cgm::mpc5748g::*;
    let mut t = Tree::new(false);
    // MPC5748G RM example: PREDIV 2, MFD 32, RFDPHI 1 (divide by 4) from 40 MHz.
    t.w(CGM, 0x1C0, 0x0100_0000);
    t.w(PLL, 0x28, 0x0C01_2020);
    t.w(ME, 0x2C, 0x0013_00F2);
    t.enter(3);
    t.run_ns(620_000);
    assert_eq!(t.r(ME, GS), 0x3413_00F2);
    let mhz = |n: u64| Rate::hz(n * 1_000_000);
    assert_eq!(t.hz(S160), mhz(160));
    assert_eq!(t.hz(S80), mhz(80));
    assert_eq!(t.hz(S40), mhz(40));
    assert_eq!(t.hz(F40), mhz(40));
    assert_eq!(t.hz(F80), mhz(80));
    assert_eq!(t.hz(FS80), mhz(80));
    assert_eq!(t.hz(F20), mhz(20));

    // Preloaded dividers wait for the trigger.
    t.w(CGM, 0x7D4, 0x8000_0000);
    t.w(CGM, 0x7EC, 0x8003_0000);
    assert_eq!(t.hz(S80), mhz(80));
    t.w(CGM, 0x7D0, 0);
    t.w(CGM, 0x7D8, 1);
    assert_eq!(t.hz(S80), mhz(40));
    assert_eq!(t.r(CGM, 0x7D0), 1);
    assert_eq!(t.r(CGM, 0x7D8), 0);
}

/// Verifies MCU-013.
#[test]
fn invalid_mode_requests_set_their_cause() {
    let mut t = Tree::new(true);
    t.w(ME, IS, 0x3F);
    t.w(ME, 0x10, 0x3F);
    let cause = |t: &mut Tree, mode, want| {
        t.enter(mode);
        assert_eq!((t.r(ME, IMTS), t.r(ME, IS)), (want, 4), "mode {mode}");
        assert_eq!(t.r(ME, 4) >> 28, 3, "the target does not change");
        assert!(t.irqs[&2]);
        t.w(ME, IMTS, 0x3F);
        t.w(ME, IS, 0x3F);
        assert!(!t.irqs[&2]);
    };
    cause(&mut t, 9, 2); // no such mode
    cause(&mut t, 5, 4); // RUN1 is disabled
    cause(&mut t, 8, 4); // HALT0 is disabled
    t.w(ME, 8, 0x5FF);
    cause(&mut t, 8, 8); // HALT0 only from RUN0..3
    // A wrong key does nothing.
    t.w(ME, 4, 0x4000_5AF0);
    t.w(ME, 4, 0x4000_5AF0);
    t.w(ME, 4, 0x5000_A50F);
    assert_eq!(t.r(ME, GS) >> 28, 3);
    assert_eq!(t.r(ME, IS), 0);
    // A different mode while a transition is in progress.
    t.w(ME, 0x30, 0x0013_0030);
    t.enter(4);
    t.enter(6);
    assert_eq!(t.r(ME, IMTS), 0x10);
    t.enter(3);
    assert_eq!(t.r(ME, GS), 0x3413_0010, "the parent mode aborts");
}

/// Verifies MCU-013.
#[test]
fn invalid_configurations_are_ignored() {
    let mut t = Tree::new(true);
    t.w(ME, IS, 0x3F);
    let bad = [
        0x0013_0011, // XOSC selected but off
        0x0013_0013, // reserved system clock
        0x0010_0010, // reserved flash mode
        0x0013_00D0, // PLL1 without its XOSC reference
        0x0013_001F, // no system clock outside TEST
    ];
    for v in bad {
        t.w(ME, 0x2C, v);
        assert_eq!((t.r(ME, 0x2C), t.r(ME, IS)), (0x0013_0010, 8), "{v:#X}");
        t.w(ME, IS, 8);
    }
    t.w(ME, 0x24, 0x0013_001F);
    assert_eq!((t.r(ME, 0x24), t.r(ME, IS)), (0x0013_001F, 0));
    // The internal oscillator stays on in DRUN; the bit is read-only.
    t.w(ME, 0x2C, 0x0013_0021);
    assert_eq!(t.r(ME, 0x2C), 0x0013_0031);
    let narrow = t.call(ME, |d, c| d.write(0x2F, Width::Byte, 0, c));
    assert!(narrow.is_err());
}

/// Verifies MCU-013.
#[test]
fn peripheral_gates_follow_the_next_transition() {
    let mut t = Tree::new(true);
    let pit = mc_me::PERIPHERAL_CLOCK + 30;
    t.w(ME, 0x84, 0x10); // RUN_PC1: RUN0
    t.w(ME, 0xA4, 0x400); // LP_PC1: STOP0
    t.w8(ME, 0xC0 + 30, 0x49); // debug freeze, LP_CFG 1, RUN_CFG 1
    t.w(ME, 8, 0x5FF);
    assert!(!t.on(pit));
    t.enter(4);
    assert!(t.on(pit));
    assert_eq!(t.r(ME, 0x60), 1 << 30);
    t.call(ME, |d, c| d.freeze(true, c));
    assert!(!t.on(pit));
    t.call(ME, |d, c| d.freeze(false, c));
    t.w8(ME, 0xC0 + 30, 0x48);
    assert!(t.on(pit), "waits for a transition");
    // STOP0 runs the peripheral by LP_PC and stops the core.
    t.w(ME, IS, 1);
    t.enter(10);
    assert_eq!(t.r(ME, GS), 0xA411_0010);
    assert_eq!(t.r(ME, IS), 0, "no completion flag for STOP0");
    assert!(t.on(pit) && !t.on(mc_me::CORE_CLOCK));
    t.call(ME, |d, c| d.trigger(mc_me::WAKEUP, true, c));
    assert_eq!(t.r(ME, GS), 0x4413_0010);
    assert_eq!(t.r(ME, 4), 0x4000_A50F);
    assert!(!t.on(pit) && t.on(mc_me::CORE_CLOCK));
    // An active wakeup rejects another STOP0 request.
    t.enter(10);
    assert_eq!(t.r(ME, IMTS), 0x20);
}

/// Verifies MCU-013.
#[test]
fn safe_request_and_software_reset() {
    let mut t = Tree::new(true);
    blink5(&mut t);
    t.run_ns(700_000);
    t.w(ME, 0x10, 2);
    t.call(ME, |d, c| d.trigger(mc_me::SAFE_REQUEST, true, c));
    assert_eq!(t.r(ME, GS), 0x2493_0010);
    assert_eq!(t.hz(mc_cgm::mpc5744p::SYS_CLK), Rate::hz(16_000_000));
    assert!(t.on(mc_me::PAD_POWER_DOWN) && t.irqs[&0]);
    t.w(ME, IS, 2);
    assert_eq!(t.r(ME, IS) & 2, 2, "the request is still active");
    t.enter(3);
    assert_eq!(t.r(ME, IMTS), 1);
    t.call(ME, |d, c| d.trigger(mc_me::SAFE_REQUEST, false, c));
    t.w(ME, IS, 0x3F);
    assert!(!t.irqs[&0]);
    t.enter(0);
    assert!(t.pulses.contains(&(ME, mc_me::SOFT_RESET_FUNCTIONAL)));
    t.enter(15);
    assert!(t.pulses.contains(&(ME, mc_me::SOFT_RESET_DESTRUCTIVE)));
}

/// Verifies MCU-013.
#[test]
fn mpc5748g_starts_the_other_cores() {
    let mut t = Tree::new(false);
    let core = |n| mc_me::CORE_CLOCK + n;
    assert!(t.on(core(1)) && !t.on(core(2)));
    // hello_pll: CCTL2 = 00FC, CADDR2 = start address with RMC.
    t.call(ME, |d, c| d.write(0x1C8, Width::Half, 0xFC, c))
        .unwrap();
    t.w(ME, 0x1E8, 0x0140_0001);
    assert!(!t.on(core(2)));
    t.enter(3);
    assert!(t.on(core(2)));
    assert_eq!(t.r(ME, 0x1C0), 6);
    assert_eq!(t.r(ME, 0x1E8), 0x0140_0000, "RMC clears itself");
    assert!(t.pulses.contains(&(ME, mc_me::CORE_RESET + 2)));
    // During a transition the address is locked.
    t.w(ME, 0x2C, 0x0013_00B0);
    t.enter(3);
    t.w(ME, IS, 0x3F);
    t.w(ME, 0x1EC, 0x1234_0000);
    assert_eq!((t.r(ME, 0x1EC), t.r(ME, IS)), (0, 0x20));
}

#[test]
fn oscillator_counter_bypass_and_interrupt() {
    let mut b = Bench::new(Oscillator::new(OscillatorConfig::MPC5744P_XOSC));
    b.clock(CLOCK_CRYSTAL, 8_000_000);
    assert_eq!(b.r(0), 0x0030_0000);
    b.w(0, 0x0001_8000);
    b.call(|d, c| d.trigger(ENABLE, true, c));
    b.run_ns(63_999);
    b.reload(Oscillator::new(OscillatorConfig::MPC5744P_XOSC));
    assert!(!b.irq(0));
    b.run_ns(1); // 512 / 8 MHz = 64 us
    assert!(b.irq(0));
    b.w(0, 0x0001_8080);
    assert!(!b.irq(0));
    b.w(0, 0x8000_0000);
    b.w(0, 0);
    assert_eq!(b.r(0), 0x8000_0000, "software can only set OSCBYP");
    b.call(|d, c| d.trigger(ENABLE, false, c));
    let stopped = Effect::ClockOutput {
        output: 0,
        rate: None,
    };
    assert!(!b.log.iter().any(|(_, e)| *e == stopped));
    assert_eq!(b.events, 1);
}

#[test]
fn changing_dividers_of_a_running_pll_drops_the_lock() {
    let mut b = Bench::new(PllDig::new(PllConfig::MPC5744P));
    b.clock(ClockInput(0), 40_000_000);
    b.w(0, 8);
    b.w(8, 0x2004_1010);
    b.call(|d, c| d.trigger(0, true, c));
    b.run_ns(1_600);
    assert_eq!(b.r(4), 4);
    b.w(8, 0x2002_1010);
    assert_eq!(b.r(4), 8);
    assert!(b.irq(0));
    b.run_ns(1_000);
    b.reload(PllDig::new(PllConfig::MPC5744P));
    b.run_ns(600);
    assert_eq!(b.r(4), 0xC);
    b.w(4, 8);
    assert!(!b.irq(0));
    let rates = b
        .log
        .iter()
        .filter(|(_, e)| matches!(e, Effect::ClockOutput { output: 0, .. }));
    assert_eq!(rates.count(), 1, "the new dividers wait for a power cycle");
}

#[test]
fn state_reload_during_a_transition() {
    let mut t = Tree::new(true);
    blink5(&mut t);
    t.run_ns(300_000);
    let fresh = Tree::new(true);
    for (old, mut new) in t.dev.iter_mut().zip(fresh.dev) {
        new.load(&old.save()).unwrap();
        assert!(new.load(&[]).is_err());
        *old = new;
    }
    t.run_ns(320_000);
    assert_eq!(t.r(ME, GS), 0x3413_0072);
    assert_eq!(
        t.hz(mc_cgm::mpc5744p::SYS_CLK),
        Rate::hz(160_000_000),
        "the tree finishes after the reload"
    );
}
