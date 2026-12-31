//! Oscillators: XOSC, FXOSC and SXOSC as `Oscillator`; IRCOSC, FIRC and SIRC as `RcOscillator`.
//!
//! Sources: MPC5744P Reference Manual Rev. 6, 13.5 and chapters 28 and 29; MPC5748G Reference
//! Manual, 9.9 and chapters 26 to 29.
//!
//! Both take the power request of the MC_ME at trigger sink `ENABLE` and report a stable clock
//! at trigger source `READY`. Clock output 0 is the oscillator clock, output 1 the divided one
//! of the MPC5748G. `CLOCK_CRYSTAL` is the crystal or EXTAL frequency of the board.
use super::regs::*;
use crate::{
    Capability, CapabilityStatus::*, ClockInput, Ctx, Effect, Peripheral, ResetKind, Token,
};
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;

pub const CLOCK_CRYSTAL: ClockInput = ClockInput(0);
pub const ENABLE: u16 = 0;
pub const READY: u16 = 0;

const OSCBYP: u32 = 1 << 31;
const M_OSC: u32 = 1 << 15;
const I_OSC: u32 = 1 << 7;

fn divided(rate: Option<Rate>, ctl: u32) -> Option<Rate> {
    rate?.divided_by(u64::from(ctl >> 8 & 0x1F) + 1)
}

fn drive(old: &mut [Option<Rate>; 2], new: [Option<Rate>; 2], ctx: &mut Ctx) {
    for (i, rate) in new.into_iter().enumerate() {
        if old[i] != rate {
            old[i] = rate;
            ctx.push(Effect::ClockOutput {
                output: i as u16,
                rate,
            });
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OscillatorConfig {
    pub reset: u32,
    pub writable: u32,
    pub divided_output: bool,
    /// In bypass mode the clock keeps running when the MC_ME powers the oscillator down.
    pub bypass_always_on: bool,
}

impl OscillatorConfig {
    pub const MPC5744P_XOSC: Self = OscillatorConfig {
        reset: 0x0030_0000,
        writable: 0xE0FF_9F00,
        divided_output: false,
        bypass_always_on: true,
    };
    pub const MPC5748G_FXOSC: Self = OscillatorConfig {
        reset: 0x4030_0000,
        writable: 0xE0FF_9F00,
        divided_output: true,
        bypass_always_on: false,
    };
    pub const MPC5748G_SXOSC: Self = OscillatorConfig {
        reset: 0x0040_0000,
        writable: 0xC0FF_9F00,
        divided_output: true,
        bypass_always_on: true,
    };
}

#[derive(Serialize, Deserialize)]
struct OscSt {
    regs: Vec<u32>,
    crystal: Edges,
    rate: Option<Rate>,
    enabled: bool,
    /// Crystal edge where the start-up counter began.
    since: u64,
    stable: bool,
    outputs: [Option<Rate>; 2],
    signals: Signals,
    out: Lines,
}

impl State for OscSt {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len() && self.out.len() == n.out.len()
    }
}

/// Reference: Req: MCU-013, TIME-014, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Oscillator {
    cfg: OscillatorConfig,
    map: Map,
    st: OscSt,
}

impl Oscillator {
    pub fn new(cfg: OscillatorConfig) -> Self {
        let ctl = Reg::new("CTL", 0, cfg.reset, cfg.writable).clears(I_OSC);
        let map = Map::new(vec![ctl], Reserved::Denied);
        Oscillator {
            cfg,
            st: OscSt {
                regs: map.reset_values(),
                crystal: Edges::default(),
                rate: None,
                enabled: false,
                since: 0,
                stable: false,
                outputs: [None; 2],
                signals: Signals::default(),
                out: Lines::new(1),
            },
            map,
        }
    }

    fn restart(&mut self, ctx: &mut Ctx) {
        self.st.since = self.st.crystal.count(ctx.now());
        self.st.stable = false;
        self.update(ctx);
    }

    fn update(&mut self, ctx: &mut Ctx) {
        let ctl = self.val(0);
        let bypass = ctl & OSCBYP != 0;
        let powered = self.st.enabled || bypass && self.cfg.bypass_always_on;
        let running = powered && self.st.crystal.running();
        ctx.cancel(Token(0));
        if !running {
            self.st.stable = false;
        } else if bypass {
            self.st.stable = true;
        } else if !self.st.stable {
            // The counter compares with EOCV x 512 oscillator cycles.
            let end = self
                .st
                .since
                .saturating_add(u64::from(ctl >> 16 & 0xFF) * 512);
            if self.st.crystal.count(ctx.now()) >= end {
                self.st.stable = true;
                self.put(0, ctl | I_OSC);
            } else if let Some(at) = self.st.crystal.time(end) {
                ctx.schedule(at, Token(0));
            }
        }
        let rate = self.st.rate.filter(|_| self.st.stable);
        let second = divided(rate, ctl).filter(|_| self.cfg.divided_output);
        drive(&mut self.st.outputs, [rate, second], ctx);
        let ready = self.st.stable && self.st.enabled;
        self.st.signals.set(READY, ready, ctx);
        let ctl = self.val(0);
        self.st
            .out
            .set(0, ctl & M_OSC != 0 && ctl & I_OSC != 0, ctx);
    }
}

impl Block for Oscillator {
    block_store!("XOSC");

    fn set(&mut self, h: Hit, data: u32, lanes: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        // Software can only set OSCBYP.
        let keep = self.val(0) & OSCBYP;
        self.store(h, data | keep, lanes);
        self.update(ctx);
        Ok(())
    }
}

impl Peripheral for Oscillator {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        self.st.regs = self.map.reset_values();
        self.restart(ctx);
    }
    fn event(&mut self, _token: Token, ctx: &mut Ctx) {
        self.update(ctx);
    }
    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        if input == CLOCK_CRYSTAL {
            self.st.crystal.set(ctx.now(), rate);
            self.st.rate = rate;
            self.restart(ctx);
        }
    }
    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        if sink == ENABLE && level != self.st.enabled {
            self.st.enabled = level;
            if level {
                self.restart(ctx);
            } else {
                self.update(ctx);
            }
        }
    }
    fn capabilities(&self) -> Vec<Capability> {
        vec![
            cap("start-up counter, bypass and interrupt", Modeled, "RM 28.2"),
            cap(
                "crystal amplitude and mode (OSCM, ALC)",
                Partial,
                "No effect",
            ),
            cap("clock monitor enable (MON)", Partial, "No effect"),
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RcConfig {
    pub hz: u64,
    pub reset: u32,
    pub writable: u32,
    /// CTL has the stable flag and the divider of the MPC5748G.
    pub divided_output: bool,
}

impl RcConfig {
    pub const MPC5744P_IRCOSC: Self = RcConfig {
        hz: 16_000_000,
        reset: 0,
        writable: 0x011F_1F00,
        divided_output: false,
    };
    pub const MPC5748G_FIRC: Self = RcConfig {
        hz: 16_000_000,
        reset: 0x11,
        writable: 0x1F00,
        divided_output: true,
    };
    pub const MPC5748G_SIRC: Self = RcConfig {
        hz: 128_000,
        ..Self::MPC5748G_FIRC
    };
}

const STABLE: u32 = 0x10;

#[derive(Serialize, Deserialize)]
struct RcSt {
    regs: Vec<u32>,
    enabled: bool,
    outputs: [Option<Rate>; 2],
    signals: Signals,
}

impl State for RcSt {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len()
    }
}

/// Reference: Req: MCU-013, TIME-014, plans/20261230_215228_e200-sim-parallel-build.md
pub struct RcOscillator {
    cfg: RcConfig,
    map: Map,
    st: RcSt,
}

impl RcOscillator {
    pub fn new(cfg: RcConfig) -> Self {
        let map = Map::new(
            vec![Reg::new("CTL", 0, cfg.reset, cfg.writable)],
            Reserved::Denied,
        );
        RcOscillator {
            cfg,
            st: RcSt {
                regs: map.reset_values(),
                enabled: true,
                outputs: [None; 2],
                signals: Signals::default(),
            },
            map,
        }
    }
    fn update(&mut self, ctx: &mut Ctx) {
        let rate = Rate::hz(self.cfg.hz).filter(|_| self.st.enabled);
        let second = divided(rate, self.val(0)).filter(|_| self.cfg.divided_output);
        drive(&mut self.st.outputs, [rate, second], ctx);
        self.st.signals.set(READY, self.st.enabled, ctx);
        if self.cfg.divided_output {
            let flag = if self.st.enabled { STABLE } else { 0 };
            self.put(0, self.val(0) & !STABLE | flag);
        }
    }
}

impl Block for RcOscillator {
    block_store!("IRCOSC");

    fn set(&mut self, h: Hit, data: u32, lanes: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        self.store(h, data, lanes);
        self.update(ctx);
        Ok(())
    }
}

impl Peripheral for RcOscillator {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        self.st.regs = self.map.reset_values();
        self.st.enabled = true;
        self.update(ctx);
    }
    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        if sink == ENABLE {
            self.st.enabled = level;
            self.update(ctx);
        }
    }
    fn capabilities(&self) -> Vec<Capability> {
        vec![
            cap("oscillator and divider", Modeled, "RM 29.2"),
            cap(
                "start-up time",
                Partial,
                "Zero; the manual only gives a limit",
            ),
            cap("trimming", Partial, "The nominal frequency does not change"),
        ]
    }
}
