//! Clock Monitor Unit (CMU): frequency limits, crystal monitor and frequency meter.
//!
//! Sources: MPC5744P Reference Manual Rev. 6, 13.7 and chapter 26; MPC5748G Reference Manual,
//! 9.10 and chapter 30, whose meter also accepts the SIRC and the SXOSC.
//!
//! The monitors compare the exact rates of the clock inputs, so a violation shows at once. They
//! work only while the MC_ME reports the monitored clock as on: `CRYSTAL_ON` and
//! `MONITORED_ON` are trigger sinks for those status bits.
use super::regs::*;
use crate::{Capability, CapabilityStatus::*, ClockInput, Ctx, Peripheral, ResetKind, Token};
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;

/// CLKMT0_RMN, the internal RC oscillator.
pub const CLOCK_REFERENCE: ClockInput = ClockInput(0);
/// CLKMN0_RMT, the crystal oscillator.
pub const CLOCK_CRYSTAL: ClockInput = ClockInput(1);
/// CLKMN1.
pub const CLOCK_MONITORED: ClockInput = ClockInput(2);
/// CKSEL1 = 1 and 2 on the MPC5748G.
pub const CLOCK_METER1: ClockInput = ClockInput(3);
pub const CLOCK_METER2: ClockInput = ClockInput(4);

pub const CRYSTAL_ON: u16 = 0;
pub const MONITORED_ON: u16 = 1;

/// Trigger sources: the monitor outputs to the FCCU or MC_RGM.
pub const OLR: u16 = 0;
pub const FLL: u16 = 1;
pub const FHH: u16 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CmuConfig {
    /// The instance has the crystal monitor and the frequency meter.
    pub meter: bool,
    /// CKSEL1 selects more metered clocks.
    pub meter_select: bool,
    /// What an address without a register does. On the MPC5744P it gives no exception,
    /// whatever SSCM_ERROR says. That it then reads as zero is an assumption.
    ///
    /// Reference: MPC5744PRM Rev. 6, 7.11.1.4
    pub silent_gaps: bool,
}

impl CmuConfig {
    pub const MPC5744P_CMU0: Self = CmuConfig {
        meter: true,
        meter_select: false,
        silent_gaps: true,
    };
    /// CMU1 to CMU4.
    pub const MPC5744P_CMU: Self = CmuConfig {
        meter: false,
        meter_select: false,
        silent_gaps: true,
    };
    pub const MPC5748G: Self = CmuConfig {
        meter: true,
        meter_select: true,
        silent_gaps: false,
    };
}

const CSR: usize = 0;
const HFREFR: usize = 1;
const LFREFR: usize = 2;
const ISR: usize = 3;
const FDR: usize = 4;
const MDR: usize = 5;
const SFM: u32 = 1 << 23;

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    clocks: [Edges; 5],
    rates: [Option<Rate>; 5],
    crystal_on: bool,
    monitored_on: bool,
    /// Meter end as an edge of the metered clock, and the crystal edge at the start.
    meter: Option<(u64, u64)>,
    out: Signals,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len()
    }
}

/// Reference: Req: MCU-013, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Cmu {
    map: Map,
    cfg: CmuConfig,
    st: St,
}

impl Cmu {
    pub fn new(cfg: CmuConfig) -> Self {
        let meter = if cfg.meter { SFM | 0x300 } else { 0 };
        let mut regs = vec![
            Reg::new("CSR", 0, 6, meter | 7),
            Reg::new("HFREFR", 8, 0xFFF, 0xFFF),
            Reg::new("LFREFR", 0xC, 0, 0xFFF),
            Reg::w1c("ISR", 0x10, 0, if cfg.meter { 7 } else { 6 }),
        ];
        if cfg.meter {
            regs.push(Reg::ro("FDR", 4, 0));
            regs.push(Reg::new("MDR", 0x18, 0, 0xF_FFFF));
        }
        let map = Map::new(regs, Reserved::silent(cfg.silent_gaps));
        Cmu {
            st: St {
                regs: map.reset_values(),
                clocks: [Edges::default(); 5],
                rates: [None; 5],
                crystal_on: false,
                monitored_on: false,
                meter: None,
                out: Signals::default(),
            },
            map,
            cfg,
        }
    }

    /// Compares `rate * m` with `reference * r`.
    fn compare(&self, clock: ClockInput, m: u64, r: u64) -> Option<std::cmp::Ordering> {
        let product = |rate: Option<Rate>, by: u64, other: Option<Rate>| {
            u128::from(rate.map_or(0, Rate::numerator))
                .saturating_mul(u128::from(other.map_or(1, Rate::denominator)))
                .saturating_mul(u128::from(by))
        };
        let (a, b) = (self.st.rates[usize::from(clock.0)], self.st.rates[0]);
        b.map(|_| product(a, m, b).cmp(&product(b, r, a)))
    }
    fn update(&mut self, ctx: &mut Ctx) {
        let csr = self.val(CSR);
        let monitor = csr & 1 != 0 && self.st.monitored_on;
        let limit = |slot| u64::from(self.val(slot));
        // The limits count sixteenths of a quarter of the reference clock.
        let high = self.compare(CLOCK_MONITORED, 64, limit(HFREFR));
        let low = self.compare(CLOCK_MONITORED, 64, limit(LFREFR));
        let crystal = self.compare(CLOCK_CRYSTAL, 1 << (csr >> 1 & 3), 1);
        let olr = self.cfg.meter && self.st.crystal_on && crystal.is_some_and(|o| o.is_lt());
        let fll = monitor && low.is_some_and(|o| o.is_lt());
        let fhh = monitor && high.is_some_and(|o| o.is_gt());
        for (source, bit, on) in [(OLR, 1, olr), (FLL, 2, fll), (FHH, 4, fhh)] {
            if on {
                self.put(ISR, self.val(ISR) | bit);
            }
            self.st.out.set(source, on, ctx);
        }
    }

    fn metered(&self) -> &Edges {
        let input = match (self.cfg.meter_select, self.val(CSR) >> 8 & 3) {
            (true, 1) => CLOCK_METER1,
            (true, 2) => CLOCK_METER2,
            _ => CLOCK_REFERENCE,
        };
        &self.st.clocks[usize::from(input.0)]
    }
    fn start_meter(&mut self, ctx: &mut Ctx) {
        let end = self.metered().count(ctx.now()) + u64::from(self.val(MDR));
        let start = self.st.clocks[usize::from(CLOCK_CRYSTAL.0)].count(ctx.now());
        self.st.meter = Some((end, start));
        match self.metered().time(end) {
            Some(at) => ctx.schedule(at, Token(0)),
            None => ctx.cancel(Token(0)),
        }
    }
}

impl Block for Cmu {
    block_store!("CMU");

    fn set(&mut self, h: Hit, data: u32, lanes: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let (old, new) = self.store(h, data, lanes);
        if h.reg.name == "CSR" {
            if !self.cfg.meter_select && matches!(new >> 8 & 3, 1 | 2) {
                self.put(CSR, old);
                return unsupported("CSR[CKSEL1] has a reserved value");
            }
            // Software can only set SFM.
            self.put(CSR, new | old & SFM);
            if new & !old & SFM != 0 {
                self.start_meter(ctx);
            }
        }
        self.update(ctx);
        Ok(())
    }
}

impl Peripheral for Cmu {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        self.st.regs = self.map.reset_values();
        self.st.meter = None;
        ctx.cancel(Token(0));
        self.update(ctx);
    }
    fn event(&mut self, _token: Token, ctx: &mut Ctx) {
        if let Some((_, start)) = self.st.meter.take() {
            let end = self.st.clocks[usize::from(CLOCK_CRYSTAL.0)].count(ctx.now());
            self.put(FDR, end.saturating_sub(start) as u32 & 0xF_FFFF);
            self.put(CSR, self.val(CSR) & !SFM);
        }
    }
    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        let i = usize::from(input.0);
        if i < self.st.clocks.len() {
            self.st.clocks[i].set(ctx.now(), rate);
            self.st.rates[i] = rate;
            if self.st.meter.is_some() && input != CLOCK_MONITORED {
                self.start_meter(ctx);
            }
            self.update(ctx);
        }
    }
    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        match sink {
            CRYSTAL_ON => self.st.crystal_on = level,
            MONITORED_ON => self.st.monitored_on = level,
            _ => return,
        }
        self.update(ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![
            cap(
                "frequency limits and crystal monitor",
                Modeled,
                "RM 26.5.2 and 26.5.3",
            ),
            cap(
                "detection time",
                Partial,
                "A violation shows at once; the manual gives no comparison interval",
            ),
            cap(
                "FHH below a quarter of the reference",
                Unsupported,
                "Only MPC5748G RM figure 9-21 shows it; chapter 30 does not describe it",
            ),
            cap(
                "frequency meter",
                Partial,
                "A clock change restarts a running measurement",
            ),
        ]
    }
}
