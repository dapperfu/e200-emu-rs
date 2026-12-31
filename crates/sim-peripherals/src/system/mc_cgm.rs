//! Clock Generation Module (MC_CGM): system clock selector, auxiliary clock selectors and
//! dividers.
//!
//! Sources: MPC5744P Reference Manual Rev. 6, chapter 27; MPC5748G Reference Manual, chapter 31.
//! The devices differ in the clock tree, in the MPC5748G's preloaded system clock dividers and
//! in which registers only a power-on reset clears. The configuration describes the tree.
//!
//! The clock inputs are the `CLOCK_*` constants. The outputs are numbered by `mpc5744p` and
//! `mpc5748g`. Trigger sinks `SYSTEM_CLOCK + v` take the one-hot system clock selection of the
//! MC_ME and `SAFE_CLOCK` the safe clock request of the MC_RGM. Trigger sources
//! `SELECT_PLL0_XOSC` and `SELECT_PLL1_PLL0` tell the MC_ME the PLL references.
use super::regs::*;
use crate::{Capability, CapabilityStatus::*, ClockInput, Ctx, Effect, Peripheral, ResetKind};
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;

pub const CLOCK_IRC: ClockInput = ClockInput(0);
pub const CLOCK_XOSC: ClockInput = ClockInput(1);
pub const CLOCK_PLL0_PHI: ClockInput = ClockInput(2);
pub const CLOCK_PLL0_PHI1: ClockInput = ClockInput(3);
pub const CLOCK_PLL1_PHI: ClockInput = ClockInput(4);
pub const CLOCK_RMII: ClockInput = ClockInput(5);
pub const CLOCK_LFAST: ClockInput = ClockInput(6);
pub const CLOCK_SXOSC: ClockInput = ClockInput(7);
pub const CLOCK_SIRC: ClockInput = ClockInput(8);
pub const CLOCK_XOSC_DIVIDED: ClockInput = ClockInput(9);
pub const CLOCK_IRC_DIVIDED: ClockInput = ClockInput(10);
pub const CLOCK_SXOSC_DIVIDED: ClockInput = ClockInput(11);
pub const CLOCK_SIRC_DIVIDED: ClockInput = ClockInput(12);
pub const CLOCK_RTC: ClockInput = ClockInput(13);
/// External ENET timer clock of the MPC5748G.
pub const CLOCK_EXTERNAL: ClockInput = ClockInput(14);
const INPUTS: usize = 15;

pub const SYSTEM_CLOCK: u16 = 0;
pub const SAFE_CLOCK: u16 = 0x10;
pub const SELECT_PLL0_XOSC: u16 = 0;
pub const SELECT_PLL1_PLL0: u16 = 1;

/// Clock outputs of the MPC5744P.
pub mod mpc5744p {
    pub const SYS_CLK: u16 = 0;
    pub const PBRIDGE_CLK: u16 = 1;
    pub const MOTC_CLK: u16 = 2;
    pub const SGEN_CLK: u16 = 3;
    pub const ADC_CLK: u16 = 4;
    pub const FRAY_PLL_CLK: u16 = 5;
    pub const SENT_CLK: u16 = 6;
    pub const CAN_PLL_CLK: u16 = 7;
    pub const PLL0_REF: u16 = 8;
    pub const PLL1_REF: u16 = 9;
    pub const LFAST_REF: u16 = 10;
    pub const CLKOUT: u16 = 11;
    pub const ENET_CLK: u16 = 12;
    pub const ENET_TIME_CLK: u16 = 13;
}
/// Clock outputs of the MPC5748G.
pub mod mpc5748g {
    pub const SYS_CLK: u16 = 0;
    pub const S160: u16 = 1;
    pub const S80: u16 = 2;
    pub const S40: u16 = 3;
    pub const F40: u16 = 4;
    pub const F80: u16 = 5;
    pub const FS80: u16 = 6;
    pub const F20: u16 = 7;
    pub const ENET_TIMER: u16 = 8;
    pub const USDHC: u16 = 9;
    pub const PLL_REF: u16 = 10;
    pub const SPI0: u16 = 11;
    pub const FLEXCAN0: u16 = 12;
    pub const CLKOUT0: u16 = 13;
    pub const CLKOUT1: u16 = 14;
}
const OUTPUTS: usize = 15;

#[derive(Clone, Copy, Debug)]
pub enum Node {
    Input(ClockInput),
    /// A system clock or system clock divider output.
    Output(u16),
}
use Node::{Input, Output};

#[derive(Clone, Copy, Debug)]
pub struct Divider {
    pub offset: u32,
    /// Mask of the DIV field, whose low bit is value bit 16.
    pub field: u32,
    pub reset: u32,
    /// DE and DIV bits that software can write.
    pub writable: u32,
    pub output: u16,
}

#[derive(Clone, Debug)]
pub struct Selector {
    /// SELCTL register, if the clock has a selector: offset, field mask and reset value.
    pub control: Option<(u32, u32, u32)>,
    /// Offset of the SELSTAT register.
    pub status: Option<u32>,
    pub sources: Vec<(u32, Node)>,
    /// Output of the undivided clock.
    pub output: Option<u16>,
    pub dividers: Vec<Divider>,
    /// Trigger source that is high while SELCTL has this value.
    pub report: Option<(u16, u32)>,
}

#[derive(Clone, Debug)]
pub struct McCgmConfig {
    pub system: Vec<(u32, ClockInput)>,
    pub system_dividers: Vec<Divider>,
    pub selectors: Vec<Selector>,
    /// Numbers of the system clocks with progressive switching registers.
    pub progressive: &'static [u32],
    /// DIV_UPD_* and SC_DIV_RC registers.
    pub preload: bool,
    /// The selectors survive all resets except power-on.
    pub selectors_persist: bool,
    /// SC_SS[SWTRG] after power-on.
    pub switch_cause: u32,
}

const DE: u32 = 1 << 31;

const fn div(offset: u32, bits: u32, output: u16) -> Divider {
    let field = ((1 << bits) - 1) << 16;
    Divider {
        offset,
        field,
        reset: 0,
        writable: DE | field,
        output,
    }
}
/// A system clock divider that is always enabled.
const fn sys(offset: u32, bits: u32, value: u32, writable: bool, output: u16) -> Divider {
    let field = ((1 << bits) - 1) << 16;
    Divider {
        offset,
        field,
        reset: DE | value << 16,
        writable: if writable { field } else { 0 },
        output,
    }
}

impl McCgmConfig {
    pub fn mpc5744p() -> Self {
        use mpc5744p::*;
        let sel = |sc: u32, bits: u32, reset: u32, sources: &[(u32, Node)]| Selector {
            control: Some((sc, bits << 24, reset << 24)),
            status: Some(sc + 4),
            sources: sources.to_vec(),
            output: None,
            dividers: Vec::new(),
            report: None,
        };
        let (irc, xosc) = ((0, Input(CLOCK_IRC)), (1, Input(CLOCK_XOSC)));
        let (pll0, phi1) = ((2, Input(CLOCK_PLL0_PHI)), (3, Input(CLOCK_PLL0_PHI1)));
        let (pll1, rmii) = ((4, Input(CLOCK_PLL1_PHI)), (5, Input(CLOCK_RMII)));
        let from_pll0 = |dividers| Selector {
            control: None,
            status: None,
            sources: vec![(0, Input(CLOCK_PLL0_PHI))],
            output: None,
            dividers,
            report: None,
        };
        McCgmConfig {
            system: vec![
                (0, CLOCK_IRC),
                (1, CLOCK_XOSC),
                (2, CLOCK_PLL0_PHI),
                (4, CLOCK_PLL1_PHI),
            ],
            system_dividers: vec![Divider {
                writable: DE | 0x3F_0000,
                ..sys(0x7E8, 6, 1, true, PBRIDGE_CLK)
            }],
            selectors: vec![
                Selector {
                    dividers: vec![
                        div(0x808, 4, MOTC_CLK),
                        div(0x80C, 5, SGEN_CLK),
                        div(0x810, 5, ADC_CLK),
                    ],
                    ..sel(0x800, 7, 0, &[irc, xosc, pll0, pll1])
                },
                from_pll0(vec![div(0x828, 5, FRAY_PLL_CLK), div(0x82C, 6, SENT_CLK)]),
                from_pll0(vec![div(0x848, 4, CAN_PLL_CLK)]),
                Selector {
                    output: Some(PLL0_REF),
                    report: Some((SELECT_PLL0_XOSC, 1)),
                    ..sel(0x860, 1, 0, &[irc, xosc])
                },
                Selector {
                    output: Some(PLL1_REF),
                    report: Some((SELECT_PLL1_PLL0, 3)),
                    ..sel(0x880, 3, 1, &[xosc, phi1])
                },
                Selector {
                    dividers: vec![div(0x8A8, 5, LFAST_REF)],
                    ..sel(0x8A0, 7, 1, &[xosc, pll0, (5, Input(CLOCK_LFAST))])
                },
                Selector {
                    dividers: vec![div(0x8C8, 7, CLKOUT)],
                    ..sel(0x8C0, 7, 0, &[irc, xosc, pll0, pll1])
                },
                Selector {
                    dividers: vec![div(0x948, 4, ENET_CLK)],
                    ..sel(0x940, 7, 0, &[irc, xosc, pll0, phi1, pll1, rmii])
                },
                Selector {
                    dividers: vec![div(0x968, 4, ENET_TIME_CLK)],
                    ..sel(0x960, 7, 0, &[irc, xosc, pll0, phi1, pll1, rmii])
                },
            ],
            progressive: &[1, 2, 4],
            preload: false,
            selectors_persist: false,
            switch_cause: 0,
        }
    }

    pub fn mpc5748g() -> Self {
        use mpc5748g::*;
        let sel = |sc: u32, sources: &[Node], output: u16| Selector {
            control: Some((sc, 1 << 24, 0)),
            status: Some(sc + 4),
            sources: (0..).zip(sources.iter().copied()).collect(),
            output: Some(output),
            dividers: Vec::new(),
            report: None,
        };
        let xosc = Input(CLOCK_XOSC);
        McCgmConfig {
            system: vec![(0, CLOCK_IRC), (1, CLOCK_XOSC), (2, CLOCK_PLL0_PHI)],
            system_dividers: vec![
                sys(0x7E8, 3, 0, true, S160),
                sys(0x7EC, 3, 1, true, S80),
                sys(0x7F0, 4, 3, true, S40),
                sys(0x7F4, 2, 3, false, F40),
                sys(0x7F8, 2, 1, false, F80),
                sys(0x7FC, 3, 1, true, FS80),
                sys(0x200, 3, 7, false, F20),
            ],
            selectors: vec![
                sel(0x840, &[Output(F40), Input(CLOCK_EXTERNAL)], ENET_TIMER),
                sel(0x880, &[Output(F40), xosc], USDHC),
                sel(0x1C0, &[Input(CLOCK_IRC), xosc], PLL_REF),
                sel(0x280, &[Output(F40), xosc], SPI0),
                sel(0x2C0, &[Output(FS80), xosc], FLEXCAN0),
                Selector {
                    control: Some((0x8C0, 0xF << 24, 0)),
                    status: Some(0x8C4),
                    sources: vec![
                        (0, xosc),
                        (1, Input(CLOCK_IRC)),
                        (2, Input(CLOCK_PLL0_PHI)),
                        (3, Output(S160)),
                        (4, Input(CLOCK_RTC)),
                        (5, Input(CLOCK_PLL0_PHI1)),
                        (6, Input(CLOCK_SXOSC)),
                        (7, Input(CLOCK_SIRC)),
                        (12, Output(S40)),
                        (13, Output(F40)),
                        (14, Output(F80)),
                        (15, Output(FS80)),
                    ],
                    output: None,
                    dividers: vec![sys(0x8C8, 5, 0, true, CLKOUT0)],
                    report: None,
                },
                Selector {
                    control: Some((0x180, 0xF << 24, 0)),
                    status: None,
                    sources: vec![
                        (0, Input(CLOCK_XOSC_DIVIDED)),
                        (1, Input(CLOCK_IRC_DIVIDED)),
                        (2, Input(CLOCK_SXOSC)),
                        (3, Input(CLOCK_SIRC)),
                        (4, Input(CLOCK_RTC)),
                        (8, xosc),
                        (9, Input(CLOCK_IRC)),
                        (10, Input(CLOCK_SXOSC_DIVIDED)),
                        (11, Input(CLOCK_SIRC_DIVIDED)),
                    ],
                    output: None,
                    dividers: vec![Divider {
                        reset: DE,
                        ..div(0x188, 11, CLKOUT1)
                    }],
                    report: None,
                },
            ],
            progressive: &[1, 2],
            preload: true,
            selectors_persist: true,
            switch_cause: 4,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    inputs: Vec<Option<Rate>>,
    outputs: Vec<Option<Rate>>,
    /// Selected system clock. 15 stops it.
    system: u32,
    switch_cause: u32,
    /// Dividers of the system clock in use, which can lag behind the preloaded registers.
    active: Vec<u32>,
    signals: Signals,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len()
            && self.inputs.len() == n.inputs.len()
            && self.outputs.len() == n.outputs.len()
            && self.active.len() == n.active.len()
    }
}

/// Reference: Req: MCU-013, TIME-013, TIME-014, plans/20261230_215228_e200-sim-parallel-build.md
pub struct McCgm {
    cfg: McCgmConfig,
    map: Map,
    st: St,
}

const SYS_UPD_TYPE: u32 = 1 << 31;

impl McCgm {
    pub fn new(cfg: McCgmConfig) -> Self {
        let mut regs = vec![Reg::ro("SC_SS", 0x7E4, 0)];
        let divider = |name, d: &Divider| Reg::new(name, d.offset, d.reset, d.writable);
        regs.extend(cfg.system_dividers.iter().map(|d| divider("SC_DC", d)));
        for s in &cfg.selectors {
            if let Some((off, field, reset)) = s.control {
                regs.push(Reg::new("AC_SC", off, reset, field));
            }
            regs.extend(s.status.map(|off| Reg::ro("AC_SS", off, 0)));
            regs.extend(s.dividers.iter().map(|d| divider("AC_DC", d)));
        }
        regs.push(Reg::new("PCS_SDUR", 0x700, 0, 0xFF).size(1));
        for n in cfg.progressive {
            let at = 0x704 + 12 * (n - 1);
            regs.push(Reg::new("PCS_DIVC", at, 0x03E7_0000, 0xFFFF_00FF));
            regs.push(Reg::new("PCS_DIV", at + 4, 0x3E7, 0xF_FFFF).array(2, 4));
        }
        if cfg.preload {
            regs.push(Reg::w1c("DIV_UPD_ABRTD", 0x7CC, 1, 1));
            regs.push(Reg::new("SC_DIV_RC", 0x7D0, 1, 3));
            regs.push(Reg::new("DIV_UPD_TYPE", 0x7D4, 0, SYS_UPD_TYPE));
            regs.push(Reg::new("DIV_UPD_TRIG", 0x7D8, 0, 0));
            regs.push(Reg::ro("DIV_UPD_STAT", 0x7DC, 0));
        }
        let map = Map::new(regs, Reserved::Denied);
        McCgm {
            st: St {
                regs: map.reset_values(),
                inputs: vec![None; INPUTS],
                outputs: vec![None; OUTPUTS],
                system: 0,
                switch_cause: cfg.switch_cause,
                active: cfg.system_dividers.iter().map(|d| d.reset).collect(),
                signals: Signals::default(),
            },
            map,
            cfg,
        }
    }

    /// Present rate of a clock output.
    pub fn output(&self, output: u16) -> Option<Rate> {
        self.st.outputs.get(usize::from(output)).copied().flatten()
    }

    fn at(&self, off: u32) -> u32 {
        self.map.find(off).map_or(0, |(h, _)| self.val(h.slot))
    }
    fn selector(&self, sc: u32) -> Option<&Selector> {
        self.cfg
            .selectors
            .iter()
            .find(|s| s.control.is_some_and(|c| c.0 == sc))
    }
    fn system_rate(&self, value: u32) -> Option<Rate> {
        let (_, input) = self.cfg.system.iter().find(|s| s.0 == value)?;
        self.st.inputs[usize::from(input.0)]
    }

    fn update(&mut self, ctx: &mut Ctx) {
        let mut out = vec![None; OUTPUTS];
        let divided = |rate: Option<Rate>, d: &Divider, v: u32| {
            let by = u64::from((v & d.field) >> 16) + 1;
            rate.filter(|_| v & DE != 0).and_then(|r| r.divided_by(by))
        };
        out[0] = self.system_rate(self.st.system);
        for (d, v) in self.cfg.system_dividers.iter().zip(&self.st.active) {
            out[usize::from(d.output)] = divided(out[0], d, *v);
        }
        for s in &self.cfg.selectors {
            let value = s.control.map_or(0, |c| self.at(c.0) >> 24);
            let rate = match s.sources.iter().find(|(v, _)| *v == value) {
                Some((_, Input(i))) => self.st.inputs[usize::from(i.0)],
                Some((_, Output(o))) => out[usize::from(*o)],
                None => None,
            };
            if let Some(o) = s.output {
                out[usize::from(o)] = rate;
            }
            for d in &s.dividers {
                out[usize::from(d.output)] = divided(rate, d, self.at(d.offset));
            }
            if let Some((source, on)) = s.report {
                self.st.signals.set(source, value == on, ctx);
            }
        }
        for (i, rate) in out.into_iter().enumerate() {
            if self.st.outputs[i] != rate {
                self.st.outputs[i] = rate;
                ctx.push(Effect::ClockOutput {
                    output: i as u16,
                    rate,
                });
            }
        }
    }

    fn load_dividers(&mut self) {
        for i in 0..self.cfg.system_dividers.len() {
            self.st.active[i] = self.at(self.cfg.system_dividers[i].offset);
        }
    }
}

impl Block for McCgm {
    block_store!("MC_CGM");

    fn view(&self, h: Hit) -> Option<u32> {
        Some(match h.reg.name {
            "SC_SS" => self.st.system << 24 | self.st.switch_cause << 17,
            // A selector switches at once, so the status always equals the control.
            "AC_SS" => self.at(h.reg.off - 4),
            _ => self.val(h.slot),
        })
    }
    fn get(&mut self, h: Hit, _ctx: &mut Ctx) -> Result<u32, Fault> {
        Ok(self.view(h).unwrap_or(0))
    }

    fn set(&mut self, h: Hit, data: u32, lanes: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let word = lanes == u32::MAX;
        match h.reg.name {
            "AC_SC" => {
                let new = merge(&h.reg, self.val(h.slot), data, lanes) >> 24;
                let known = |s: &Selector| s.sources.iter().any(|(v, _)| *v == new);
                if !self.selector(h.reg.off).is_some_and(known) {
                    return unsupported(format!(
                        "clock source {new} of the selector at 0x{:X}",
                        h.reg.off
                    ));
                }
                self.store(h, data, lanes);
            }
            "PCS_SDUR" => {
                self.store(h, data, lanes);
            }
            "PCS_DIVC" => {
                let half = 0xFFFF_0000;
                let init = lanes & half == half || lanes & half == 0;
                self.store(h, data, if init { lanes } else { 0 });
            }
            // The other registers silently ignore narrow writes.
            _ if !word => {}
            "SC_DC" | "AC_DC" => {
                // DIV takes a value only together with a set DE.
                let enabled = data & DE != 0 || h.reg.w & DE == 0;
                self.store(h, data, if enabled { u32::MAX } else { DE });
                if h.reg.name == "SC_DC" && self.at(0x7D4) & SYS_UPD_TYPE == 0 {
                    self.load_dividers();
                }
            }
            "DIV_UPD_TRIG" => {
                if data != 0 {
                    self.load_dividers();
                }
                let rc = self.map.slot("SC_DIV_RC");
                self.put(rc, self.val(rc) | 1);
            }
            _ => {
                self.store(h, data, lanes);
            }
        }
        self.update(ctx);
        Ok(())
    }
}

impl Peripheral for McCgm {
    block_io!();

    fn reset(&mut self, kind: ResetKind, ctx: &mut Ctx) {
        let power_on = kind == ResetKind::PowerOn;
        for (slot, reset) in self.map.reset_values().into_iter().enumerate() {
            let name = self.map.name(slot);
            let persists = name.starts_with("PCS")
                || self.cfg.selectors_persist && matches!(name, "AC_SC" | "AC_DC");
            if power_on || !persists {
                self.put(slot, reset);
            }
        }
        self.st.system = 0;
        self.st.switch_cause = if power_on { self.cfg.switch_cause } else { 4 };
        self.load_dividers();
        self.update(ctx);
    }

    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        if !level {
            return;
        }
        if sink == SAFE_CLOCK {
            (self.st.system, self.st.switch_cause) = (0, 4);
        } else if sink < 16 && u32::from(sink) != self.st.system {
            let value = u32::from(sink);
            if value == 15 || self.system_rate(value).is_some() {
                (self.st.system, self.st.switch_cause) = (value, 1);
            } else {
                self.st.switch_cause = 2;
            }
        }
        self.update(ctx);
    }

    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        if let Some(r) = self.st.inputs.get_mut(usize::from(input.0)) {
            *r = rate;
            self.update(ctx);
        }
    }

    fn capabilities(&self) -> Vec<Capability> {
        let mut c = vec![
            cap("selectors and dividers", Modeled, "RM 27.3"),
            cap(
                "progressive clock switching",
                Partial,
                "The registers exist, but the system clock changes in one step",
            ),
            cap("time of a clock switch", Partial, "Switches take no time"),
        ];
        if self.cfg.preload {
            c.push(cap(
                "crossbar halt for divider updates",
                Partial,
                "Updates are immediate and never aborted",
            ));
        }
        c
    }
}
