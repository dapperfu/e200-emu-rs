//! Wakeup unit: NMI input, and the wakeup/interrupt sources of the MPC5748G.
//! Sources: MPC5744P Reference Manual, 7.14 and chapter 72; MPC5748G Reference Manual,
//! chapter 24.
//!
//! Inputs: `NMI`, and `SOURCE + n` for wakeup source n, which is mask 1 << n in the registers.
//! `IrqLine(n)` is WKPU_IRQ_n.
use super::regs::*;
use crate::{Capability, CapabilityStatus::*, Ctx, Peripheral, Port, ResetKind};
use serde::{Deserialize, Serialize};
use sim_nets::Logic;

pub const NMI: Port = Port(0);
/// First port of the wakeup sources.
pub const SOURCE: u16 = 0x100;

/// Trigger sources. Add the core number to the first three.
pub const TO_NMI: u16 = 0;
pub const TO_CRITICAL: u16 = 4;
pub const TO_MACHINE_CHECK: u16 = 8;
/// Reset request to the MC_RGM.
pub const RESET_REQUEST: u16 = 12;
/// Wakeup request to the MC_ME.
pub const WAKEUP: u16 = 13;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WkpuConfig {
    /// NCR bytes for cores.
    pub cores: u32,
    /// The last NCR byte controls the reset request.
    pub reset_request: bool,
    pub ncr_reset: u32,
    /// Wakeup/interrupt sources.
    pub sources: bool,
}

impl WkpuConfig {
    pub const MPC5744P: Self = WkpuConfig {
        cores: 1,
        reset_request: false,
        ncr_reset: 0,
        sources: false,
    };
    pub const MPC5748G: Self = WkpuConfig {
        cores: 3,
        reset_request: true,
        ncr_reset: 0x6060_6060,
        sources: true,
    };
}

const FLAG: u32 = 0x80;
const OVERRUN: u32 = 0x40;
/// Fields of an NCR byte.
const LOCK: u32 = 0x80;
const WAKE: u32 = 0x10;
const RISING: u32 = 4;
const FALLING: u32 = 2;

const NSR: usize = 0;
const NCR: usize = 1;
const WISR: usize = 2;
const IRER: usize = 3;
const WRER: usize = 4;
const WIREER: usize = 5;
const WIFEER: usize = 6;

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    nmi: bool,
    levels: u32,
    lines: Lines,
    signals: Signals,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len() && self.lines.len() == n.lines.len()
    }
}

/// Reference: Req: MCU-010, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Wkpu {
    cfg: WkpuConfig,
    map: Map,
    st: St,
}

impl Wkpu {
    pub fn new(cfg: WkpuConfig) -> Self {
        // Byte n of NSR and NCR, from the left.
        let bytes = |v: u32| (0..cfg.cores).fold(0, |m, n| m | v << (24 - 8 * n));
        let reset = u32::from(cfg.reset_request);
        let ncr = bytes(0xF6) | 0x0100_0000 | (0xF6 * reset);
        let mut regs = vec![
            Reg::w1c("NSR", 0, 0, bytes(0xC0) | (0xC0 * reset)),
            Reg::new("NCR", 8, cfg.ncr_reset, ncr),
        ];
        if cfg.sources {
            let all = u32::MAX;
            regs.extend([
                Reg::w1c("WISR", 0x14, 0, all).widths(4),
                Reg::new("IRER", 0x18, 0, all).widths(4),
                Reg::new("WRER", 0x1C, 0, all).widths(4),
                Reg::new("WIREER", 0x28, 0, all).widths(4),
                Reg::new("WIFEER", 0x2C, 0, all).widths(4),
                Reg::new("WIFER", 0x30, 0, all).widths(4),
                Reg::new("WIPER", 0x34, 0, all).widths(4),
            ]);
        }
        let map = Map::new(regs, Reserved::Denied);
        Wkpu {
            cfg,
            st: St {
                regs: map.reset_values(),
                nmi: false,
                levels: 0,
                lines: Lines::new(if cfg.sources { 4 } else { 0 }),
                signals: Signals::default(),
            },
            map,
        }
    }
    /// NCR bytes in use, with their shift.
    fn channels(&self) -> impl Iterator<Item = (u16, u32)> + use<> {
        let (cores, reset) = (self.cfg.cores as u16, self.cfg.reset_request);
        (0..4)
            .filter(move |n| *n < cores || *n == 3 && reset)
            .map(|n| (n, 24 - 8 * u32::from(n)))
    }
    fn update(&mut self, ctx: &mut Ctx) {
        let (nsr, ncr) = (self.val(NSR), self.val(NCR));
        let pending = self.val(WISR);
        let mut wake = pending & self.val(WRER) != 0;
        for (n, shift) in self.channels() {
            let active = nsr >> shift & (FLAG | OVERRUN) != 0;
            let control = ncr >> shift;
            let target = control >> 5 & 3;
            wake |= active && control & WAKE != 0;
            if n == 3 {
                let on = active && target == 0;
                self.st.signals.set(RESET_REQUEST, on, ctx);
                continue;
            }
            for (i, source) in (0..).zip([TO_NMI, TO_CRITICAL, TO_MACHINE_CHECK]) {
                self.st.signals.set(source + n, active && target == i, ctx);
            }
        }
        self.st.signals.set(WAKEUP, wake, ctx);
        let requests = pending & self.val(IRER);
        for line in 0..self.st.lines.len() {
            let on = requests >> (8 * line) & 0xFF != 0;
            self.st.lines.set(line, on, ctx);
        }
    }
}

impl Block for Wkpu {
    block_store!("WKPU");

    fn set(&mut self, h: Hit, data: u32, lanes: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let mut lanes = lanes;
        if h.reg.name == "NCR" {
            for (_, shift) in self.channels() {
                if self.val(NCR) >> shift & LOCK != 0 {
                    lanes &= !(0xFF << shift);
                }
            }
        }
        self.store(h, data, lanes);
        self.update(ctx);
        Ok(())
    }
}

impl Peripheral for Wkpu {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        self.st.regs = self.map.reset_values();
        self.update(ctx);
    }
    fn input(&mut self, port: Port, level: Logic, ctx: &mut Ctx) {
        let high = level.known().unwrap_or(false);
        if port == NMI {
            if high == self.st.nmi {
                return;
            }
            self.st.nmi = high;
            let edge = if high { RISING } else { FALLING };
            for (_, shift) in self.channels() {
                if self.val(NCR) >> shift & edge != 0 {
                    let nsr = self.val(NSR);
                    let set = if nsr >> shift & FLAG != 0 {
                        OVERRUN
                    } else {
                        FLAG
                    };
                    self.put(NSR, nsr | set << shift);
                }
            }
        } else if let Some(n) = port.0.checked_sub(SOURCE)
            && n < 32
            && self.cfg.sources
        {
            let bit = 1 << n;
            if high == (self.st.levels & bit != 0) {
                return;
            }
            self.st.levels ^= bit;
            let enable = if high { WIREER } else { WIFEER };
            self.put(WISR, self.val(WISR) | self.val(enable) & bit);
        }
        self.update(ctx);
    }
    fn capabilities(&self) -> Vec<Capability> {
        vec![
            cap("NMI, wakeup sources and requests", Modeled, "RM 72.5"),
            cap(
                "WKPU_IRQ grouping",
                Partial,
                "Eight sources for each vector; MPC5748G RM 24.1 gives only the vector count",
            ),
            cap("glitch filters", Unsupported, "Inputs pass unfiltered"),
        ]
    }
}
