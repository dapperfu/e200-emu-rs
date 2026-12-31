//! PLL digital interface (PLLDIG).
//!
//! Sources: MPC5744P Reference Manual Rev. 6, 13.5.1 and chapter 25; MPC5748G Reference Manual,
//! 9.9.1 and chapter 25. The MPC5744P has two PLLs with one register block. The MPC5748G has one
//! PLL with other divider codes and a fraction with a programmable denominator.
//!
//! PLL `n` takes its reference at `ClockInput(n)` and the power request of the MC_ME at trigger
//! sink `n`. It reports lock at trigger source `LOCKED + n` and a loss of lock at
//! `LOSS_OF_LOCK + n`, for the FCCU; `RESET_REQUEST` pulses for PLLCR[LOLRE]. Clock output `2n`
//! is PHI (PHI_0) and `2n + 1` is PHI1. Interrupt line `n` belongs to PLL `n`.
use super::regs::*;
use crate::{
    Capability, CapabilityStatus::*, ClockInput, Ctx, Effect, Peripheral, ResetKind, Token,
};
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;

pub const LOCKED: u16 = 0;
pub const LOSS_OF_LOCK: u16 = 0x10;
pub const RESET_REQUEST: u16 = 0x20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Pll0,
    Pll1,
    Single,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PllConfig {
    dual: bool,
    /// Reference clock cycles from power-on to lock.
    pub lock_cycles: u64,
}

impl PllConfig {
    /// The lock flag stays low for at least 64 reference cycles (25.7.2). The analog lock time
    /// is a data sheet value and longer.
    pub const MPC5744P: Self = PllConfig {
        dual: true,
        lock_cycles: 64,
    };
    pub const MPC5748G: Self = PllConfig {
        dual: false,
        lock_cycles: 64,
    };
    fn kinds(&self) -> &'static [Kind] {
        if self.dual {
            &[Kind::Pll0, Kind::Pll1]
        } else {
            &[Kind::Single]
        }
    }
}

const CLKCFG: u32 = 0x300;
const EXPDIE: u32 = 0x80;
const LOLIE: u32 = 8;
const LOLRE: u32 = 4;
const ENPHI: u32 = 0x300;
const EXTPDF: u32 = 0x80;
const LOLF: u32 = 8;
const LOCK: u32 = 4;
const FDEN: u32 = 1 << 30;
const DOWN_SPREAD: u32 = 3 << 29;
const SSCGBYP: u32 = 1 << 30;

#[derive(Clone, Default, Serialize, Deserialize)]
struct Pll {
    reference: Edges,
    rate: Option<Rate>,
    enabled: bool,
    was_on: bool,
    /// Output rates from the divider settings at power-on.
    target: [Option<Rate>; 2],
    /// Reference edge where the lock flag rises.
    lock_at: Option<u64>,
    locked: bool,
    outputs: [Option<Rate>; 2],
}

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    plls: Vec<Pll>,
    signals: Signals,
    out: Lines,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len()
            && self.plls.len() == n.plls.len()
            && self.out.len() == n.out.len()
    }
}

/// Reference: Req: MCU-013, TIME-014, plans/20261230_215228_e200-sim-parallel-build.md
pub struct PllDig {
    cfg: PllConfig,
    map: Map,
    st: St,
}

impl PllDig {
    pub fn new(cfg: PllConfig) -> Self {
        let regs = if cfg.dual {
            vec![
                Reg::new("CR", 0x00, 0, 0xFF),
                Reg::w1c("SR", 0x04, 0, LOLF),
                Reg::new("DV", 0x08, 0, 0x783F_707F),
                Reg::new("CR", 0x20, 0, 0x4FF),
                Reg::w1c("SR", 0x24, 0, LOLF),
                Reg::new("DV", 0x28, 0, 0x003F_007F),
                Reg::new("FM", 0x2C, 0, 0x7FFF_7FFF),
                Reg::new("FD", 0x30, 0, 0x4003_0FFF),
            ]
        } else {
            vec![
                Reg::new("CAL3", 0x18, 0x62, 0x1FFF_C000),
                Reg::new("CR", 0x20, 0x400, 0x7FF),
                Reg::w1c("SR", 0x24, 0, EXTPDF | LOLF),
                Reg::new("DV", 0x28, 0x0C06_0018, 0x7E3F_70FF),
                Reg::new("FM", 0x2C, 0x4000_0000, 0x63FF_07FF),
                Reg::new("FD", 0x30, 0, 0x703F_7FFF),
                Reg::new("CAL1", 0x38, 0, 1 << 31),
            ]
        };
        let map = Map::new(regs, Reserved::Denied);
        let n = cfg.kinds().len();
        PllDig {
            cfg,
            st: St {
                regs: map.reset_values(),
                plls: vec![Pll::default(); n],
                signals: Signals::default(),
                out: Lines::new(n),
            },
            map,
        }
    }

    fn base(&self, i: usize) -> u32 {
        if self.cfg.dual { 0x20 * i as u32 } else { 0x20 }
    }
    fn at(&self, off: u32) -> u32 {
        self.map.find(off).map_or(0, |(h, _)| self.val(h.slot))
    }
    fn status(&mut self, i: usize, set: u32) {
        if let Some((h, _)) = self.map.find(self.base(i) + 4) {
            self.put(h.slot, self.val(h.slot) | set);
        }
    }

    /// PHI and PHI1 from the register settings (25.7.2, MPC5748G 25.6.2). `Err` names a setting
    /// that keeps the PLL from working.
    fn rates(&self, i: usize, reference: Rate) -> Result<[Option<Rate>; 2], &'static str> {
        let dv = self.at(self.base(i) + 8);
        let phi = u64::from(dv >> 16 & 0x3F);
        let field = |shift: u32, mask: u32| u64::from(dv >> shift & mask);
        let out = |num: u64, den: u64| reference.scale(num, den);
        match self.cfg.kinds()[i] {
            Kind::Pll0 => {
                let (mfd, pre, phi1) = (field(0, 0x7F), field(12, 7), field(27, 0xF));
                if mfd < 8 || pre == 0 {
                    return Err("PLL0DV[MFD] or PLL0DV[PREDIV] is out of range");
                }
                Ok([
                    (phi != 0).then(|| out(mfd, pre * phi)).flatten(),
                    (phi1 >= 4).then(|| out(mfd, pre * phi1)).flatten(),
                ])
            }
            Kind::Pll1 => {
                let mfd = field(0, 0x7F);
                if !(16..=34).contains(&mfd) {
                    return Err("PLL1DV[MFD] is out of range");
                }
                let fd = self.at(0x30);
                let (num, den) = if fd & FDEN != 0 {
                    (mfd * 8192 + 2 * u64::from(fd & 0xFFF) + 1, 8192)
                } else {
                    (mfd, 1)
                };
                Ok([(phi != 0).then(|| out(num, den * 2 * phi)).flatten(), None])
            }
            Kind::Single => {
                let (mfd, pre) = (field(0, 0xFF), field(12, 7).max(1));
                if !(10..=150).contains(&mfd) || pre == 7 {
                    return Err("PLLDV[MFD] or PLLDV[PREDIV] is out of range");
                }
                let fd = self.at(0x30);
                let mfden = u64::from(self.at(0x18) >> 14 & 0x7FFF) + 1;
                let (num, den) = if fd & FDEN != 0 {
                    (mfd * mfden + u64::from(fd & 0x7FFF), mfden)
                } else {
                    (mfd, 1)
                };
                let post = |code: u64| (code < 8).then(|| 2u64 << code.min(4));
                let phase = |code| post(code).and_then(|d| out(num, den * pre * d));
                Ok([phase(phi), phase(field(25, 0x3F))])
            }
        }
    }

    fn start(&mut self, i: usize, ctx: &mut Ctx) {
        let p = &self.st.plls[i];
        let Some(rate) = p.rate.filter(|_| p.enabled) else {
            return;
        };
        let from = p.reference.count(ctx.now());
        match self.rates(i, rate) {
            Ok(target) => {
                self.st.plls[i].target = target;
                self.st.plls[i].lock_at = from.checked_add(self.cfg.lock_cycles);
            }
            Err(what) => ctx.unsupported(format!("PLLDIG: {what}")),
        }
        let fm = self.at(0x2C);
        let modulated = match self.cfg.kinds()[i] {
            Kind::Pll0 => false,
            Kind::Pll1 => fm & DOWN_SPREAD == DOWN_SPREAD,
            Kind::Single => fm & SSCGBYP == 0 && self.at(0x30) & FDEN != 0,
        };
        if modulated {
            ctx.unsupported("PLLDIG: frequency modulation that changes the mean frequency");
        }
    }

    fn lose_lock(&mut self, i: usize, ctx: &mut Ctx) {
        let was_locked = std::mem::take(&mut self.st.plls[i].locked);
        self.st.plls[i].lock_at = None;
        if was_locked && self.st.plls[i].enabled {
            self.status(i, LOLF);
            pulse(LOSS_OF_LOCK + i as u16, ctx);
            if !self.cfg.dual && self.at(self.base(i)) & LOLRE != 0 {
                pulse(RESET_REQUEST, ctx);
            }
        }
    }

    fn update(&mut self, i: usize, ctx: &mut Ctx) {
        let p = &mut self.st.plls[i];
        let token = Token(i as u32);
        ctx.cancel(token);
        if let Some(at) = p.lock_at {
            if p.reference.count(ctx.now()) >= at {
                p.locked = true;
                p.lock_at = None;
            } else if let Some(t) = p.reference.time(at) {
                ctx.schedule(t, token);
            }
        }
        // The output keeps running while only the lock flag is held low (25.7.2).
        let new = match (p.enabled && p.rate.is_some(), p.locked) {
            (false, _) => [None; 2],
            (true, true) => p.target,
            (true, false) => p.outputs,
        };
        let changed = p.outputs != new;
        p.outputs = new;
        let locked = p.locked;
        if changed {
            for (k, rate) in new.into_iter().enumerate() {
                ctx.push(Effect::ClockOutput {
                    output: (2 * i + k) as u16,
                    rate,
                });
            }
        }
        self.st.signals.set(LOCKED + i as u16, locked, ctx);
        let (cr, sr) = (self.at(self.base(i)), self.at(self.base(i) + 4));
        let level = cr & LOLIE != 0 && sr & LOLF != 0
            || !self.cfg.dual && cr & EXPDIE != 0 && sr & EXTPDF != 0;
        self.st.out.set(i, level, ctx);
    }
}

impl Block for PllDig {
    block_store!("PLLDIG");

    fn view(&self, h: Hit) -> Option<u32> {
        let i = if self.cfg.dual {
            (h.reg.off / 0x20) as usize
        } else {
            0
        };
        let on = |bits| if self.st.plls[i].enabled { bits } else { 0 };
        let v = self.val(h.slot);
        Some(match h.reg.name {
            "CR" if self.cfg.dual => v | on(CLKCFG),
            "SR" => {
                let lock = if self.st.plls[i].locked { LOCK } else { 0 };
                v | lock | if self.cfg.dual { 0 } else { on(ENPHI) }
            }
            _ => v,
        })
    }
    fn steady(&self, _: Hit) -> bool {
        true
    }
    fn get(&mut self, h: Hit, _ctx: &mut Ctx) -> Result<u32, Fault> {
        Ok(self.view(h).unwrap_or(0))
    }

    fn set(&mut self, h: Hit, data: u32, lanes: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let i = if self.cfg.dual {
            (h.reg.off / 0x20) as usize
        } else {
            0
        };
        let (old, new) = self.store(h, data, lanes);
        if h.reg.name == "DV" && old != new && self.st.plls[i].enabled {
            // The new dividers wait for the next power-on, but the lock flag drops.
            self.lose_lock(i, ctx);
            let p = &mut self.st.plls[i];
            p.lock_at = p
                .rate
                .and_then(|_| p.reference.count(ctx.now()).checked_add(64));
        }
        self.update(i, ctx);
        Ok(())
    }
}

impl Peripheral for PllDig {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        self.st.regs = self.map.reset_values();
        for i in 0..self.st.plls.len() {
            self.st.plls[i].was_on = false;
            self.update(i, ctx);
        }
    }
    fn event(&mut self, token: Token, ctx: &mut Ctx) {
        let i = token.0 as usize;
        if i < self.st.plls.len() {
            self.update(i, ctx);
        }
    }
    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        let i = usize::from(input.0);
        if i < self.st.plls.len() {
            self.lose_lock(i, ctx);
            self.st.plls[i].reference.set(ctx.now(), rate);
            self.st.plls[i].rate = rate;
            self.start(i, ctx);
            self.update(i, ctx);
        }
    }
    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        let i = usize::from(sink);
        if i < self.st.plls.len() && level != self.st.plls[i].enabled {
            self.st.plls[i].enabled = level;
            if level {
                if !self.cfg.dual && self.st.plls[i].was_on {
                    self.status(i, EXTPDF);
                }
                self.st.plls[i].was_on = true;
                self.start(i, ctx);
            } else {
                self.lose_lock(i, ctx);
            }
            self.update(i, ctx);
        }
    }
    fn capabilities(&self) -> Vec<Capability> {
        vec![
            cap("output frequencies and lock status", Modeled, "RM 25.7.2"),
            cap(
                "lock time",
                Partial,
                "Configured in reference cycles; the default is the digital minimum of 64",
            ),
            cap(
                "frequency modulation",
                Partial,
                "Center spread runs at the mean frequency; down spread is reported",
            ),
            cap(
                "loss-of-clock interrupt (LOCIE)",
                Unsupported,
                "The manual documents no LOCF flag",
            ),
        ]
    }
}
