//! Mode Entry Module (MC_ME): chip modes, clock source requests, peripheral clock gating and
//! core control.
//!
//! Sources: MPC5744P Reference Manual Rev. 6, chapter 59; MPC5748G Reference Manual, chapter 38.
//! The devices differ in modes, clock sources, peripherals, cores and in which mode
//! configuration fields can be written.
//!
//! The model talks to the clock and reset models through triggers. Outputs (`source`):
//! `SOURCE_ENABLE + b` requests the clock source with status bit `b` in GS; `SYSCLK_SELECT + v`
//! is high for the selected system clock `v` (15 stops it); `PERIPHERAL_CLOCK + n` is the clock
//! gate of PCTLn; `CORE_CLOCK + c` runs core `c`; `CORE_RESET + c` pulses for CADDRc[RMC];
//! `SOFT_RESET_FUNCTIONAL` and `SOFT_RESET_DESTRUCTIVE` pulse to the MC_RGM; `PAD_POWER_DOWN`
//! follows PDO. Inputs (`sink`): `SOURCE_READY + b`, `SAFE_REQUEST` from the MC_RGM, `WAKEUP` for
//! an active interrupt or wakeup event, and the PLL reference selections of the MC_CGM.
//!
//! Interrupt lines: 0 SAFE, 1 mode transition complete, 2 invalid mode, 3 invalid configuration.
use super::regs::*;
use crate::{Capability, CapabilityStatus::*, Ctx, Peripheral, ResetKind};
use serde::{Deserialize, Serialize};

pub const SOURCE_ENABLE: u16 = 0;
pub const SYSCLK_SELECT: u16 = 0x10;
pub const SOFT_RESET_FUNCTIONAL: u16 = 0x20;
pub const SOFT_RESET_DESTRUCTIVE: u16 = 0x21;
pub const PAD_POWER_DOWN: u16 = 0x22;
pub const PERIPHERAL_CLOCK: u16 = 0x100;
pub const CORE_CLOCK: u16 = 0x200;
pub const CORE_RESET: u16 = 0x210;

pub const SOURCE_READY: u16 = 0;
pub const SAFE_REQUEST: u16 = 0x10;
pub const WAKEUP: u16 = 0x11;
/// High when PLL0 takes the crystal oscillator, low for the internal RC oscillator.
pub const PLL0_REF_XOSC: u16 = 0x12;
/// High when PLL1 takes PLL0 PHI1, low for the crystal oscillator.
pub const PLL1_REF_PLL0: u16 = 0x13;

/// Bit numbers of the clock sources in GS and the mode configuration registers.
pub const IRC: u16 = 4;
pub const XOSC: u16 = 5;
/// PLL0 of the MPC5744P and the only PLL of the MPC5748G.
pub const PLL0: u16 = 6;
pub const PLL1: u16 = 7;
pub const SIRC: u16 = 7;
pub const SXOSC: u16 = 8;

const RESET: u32 = 0;
const TEST: u32 = 1;
const SAFE: u32 = 2;
const DRUN: u32 = 3;
const RUN0: u32 = 4;
const RUN3: u32 = 7;
const HALT0: u32 = 8;
const STOP0: u32 = 10;
const STANDBY0: u32 = 13;
const RESET_DEST: u32 = 15;

const PDO: u32 = 1 << 23;
const MVRON: u32 = 1 << 20;
const GS_FIXED: u32 = 1 << 26;
const S_MTRANS: u32 = 1 << 27;

const I_MTC: u32 = 1;
const I_SAFE: u32 = 1 << 1;
const I_IMODE: u32 = 1 << 2;
const I_ICONF: u32 = 1 << 3;
const I_ICONF_CC: u32 = 1 << 5;

const S_SEA: u32 = 1;
const S_NMA: u32 = 1 << 1;
const S_DMA: u32 = 1 << 2;
const S_MRI: u32 = 1 << 3;
const S_MTI: u32 = 1 << 4;
const S_MRIG: u32 = 1 << 5;

/// A mode configuration register: mode number, reset value and writable bits.
#[derive(Clone, Copy, Debug)]
pub struct ModeConfig(pub u32, pub u32, pub u32);

#[derive(Clone, Copy, Debug)]
pub struct CoreConfig {
    /// Index of the CCTL and CADDR registers and of the CS bit.
    pub index: u32,
    pub cctl_reset: u32,
    pub cctl_writable: u32,
    /// Boot address from the chip configuration.
    pub address: u32,
}

#[derive(Clone, Debug)]
pub struct McMeConfig {
    pub modes: Vec<ModeConfig>,
    pub me_reset: u32,
    pub me_writable: u32,
    pub im_writable: u32,
    /// Status bits of the clock sources.
    pub sources: u32,
    /// Source status bit for each selectable system clock value.
    pub system_clocks: Vec<(u32, u16)>,
    pub gs_reset: u32,
    /// Both PLLs of the MPC5744P take their reference from the MC_CGM.
    pub pll_references: bool,
    /// FLAON values that a mode configuration may hold.
    pub flash_modes: &'static [u32],
    pub peripherals: Vec<u8>,
    /// PSn registers with bits that are always set.
    pub ps: Vec<(u32, u32)>,
    pub cores: Vec<CoreConfig>,
}

const PCTL_MPC5744P: [u8; 31] = [
    9, 11, 12, 30, 36, 38, 77, 78, 79, 91, 98, 99, 104, 107, 124, 126, 137, 141, 144, 146, 204,
    208, 209, 214, 235, 237, 239, 245, 247, 251, 255,
];

impl McMeConfig {
    /// MPC5744P. `boot` is the reset value of CADDR0.
    pub fn mpc5744p(boot: u32) -> Self {
        let run = 0x7003_00EF;
        let mut modes = vec![
            ModeConfig(RESET, 0x0013_0010, 0),
            ModeConfig(TEST, 0x0013_0010, 0x7083_00FF),
            ModeConfig(SAFE, 0x0093_0010, PDO),
            ModeConfig(HALT0, 0x0012_0010, 0x0003_00EF),
            ModeConfig(STOP0, 0x0011_0010, 0x0083_0020),
        ];
        modes.extend((DRUN..=RUN3).map(|m| ModeConfig(m, 0x0013_0010, run)));
        McMeConfig {
            modes,
            me_reset: 0x801D,
            me_writable: 0x05E2,
            im_writable: 0x3F,
            sources: 0xF0,
            system_clocks: vec![(0, IRC), (1, XOSC), (2, PLL0), (4, PLL1)],
            gs_reset: 0x0C13_0000,
            pll_references: true,
            flash_modes: &[1, 2, 3],
            peripherals: PCTL_MPC5744P.to_vec(),
            ps: [0, 1, 2, 3, 4, 6, 7].map(|n| (n, 0)).to_vec(),
            cores: vec![CoreConfig {
                index: 0,
                cctl_reset: 0xFE,
                cctl_writable: 0,
                address: boot,
            }],
        }
    }

    /// MPC5748G. `boot` is the reset value of CADDR1. The other cores start disabled.
    pub fn mpc5748g(boot: u32) -> Self {
        let run = 0x7003_01EF;
        let mut modes = vec![
            ModeConfig(RESET, 0x0013_0090, 0),
            ModeConfig(SAFE, 0x0093_0010, 0x7080_0000),
            ModeConfig(DRUN, 0x0013_0090, run),
            ModeConfig(STOP0, 0x0011_0010, 0x0093_01BF),
            ModeConfig(STANDBY0, 0x0081_001F, 0x0000_01B0),
        ];
        modes.extend((RUN0..=RUN3).map(|m| ModeConfig(m, 0x0013_0010, run)));
        let peripherals = [
            0..=7u8,
            10..=12,
            15..=15,
            20..=22,
            24..=25,
            28..=28,
            30..=33,
            40..=43,
            50..=67,
            70..=77,
            82..=84,
            90..=91,
            93..=93,
            96..=102,
            105..=105,
        ];
        McMeConfig {
            modes,
            me_reset: 0xA5FD,
            me_writable: 0x3DE2,
            im_writable: 0x2F,
            sources: 0x1F0,
            system_clocks: vec![(0, IRC), (1, XOSC), (2, PLL0)],
            gs_reset: 0x0C13_0010,
            pll_references: false,
            flash_modes: &[1, 3],
            peripherals: peripherals.into_iter().flatten().collect(),
            ps: vec![(0, 0), (1, 0), (2, 0x0002_0000), (3, 0)],
            cores: [(1, 0x18, boot), (2, 0, 0), (3, 0, 0)]
                .map(|(index, cctl_reset, address)| CoreConfig {
                    index,
                    cctl_reset,
                    cctl_writable: 0xFC,
                    address,
                })
                .to_vec(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    mode: u32,
    previous: u32,
    /// Target of the transition in progress.
    target: Option<u32>,
    /// Mode of a MCTL write with the key that waits for the inverted key.
    keyed: Option<u32>,
    /// RUN mode to return to from HALT0 and STOP0.
    resume: u32,
    /// Configuration of the current mode, as it was when the mode was entered.
    config: u32,
    sysclk: u32,
    /// Ready clock sources.
    ready: u32,
    safe_request: bool,
    wakeup: bool,
    pll0_ref_xosc: bool,
    pll1_ref_pll0: bool,
    frozen: bool,
    out: Lines,
    signals: Signals,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len() && self.out.len() == n.out.len() && n.mode < 16
    }
}

/// Reference: Req: MCU-013, TIME-014, plans/20261230_215228_e200-sim-parallel-build.md
pub struct McMe {
    cfg: McMeConfig,
    map: Map,
    st: St,
}

const MCTL: usize = 1;
const ME: usize = 2;
const IS: usize = 3;
const IM: usize = 4;
const IMTS: usize = 5;

impl McMe {
    pub fn new(cfg: McMeConfig) -> Self {
        let modes: u32 = cfg.modes.iter().map(|m| 1 << m.0).sum();
        let low_power = modes & (1 << HALT0 | 1 << STOP0 | 1 << STANDBY0);
        let mut regs = vec![
            Reg::ro("GS", 0, cfg.gs_reset),
            Reg::new("MCTL", 4, 0x3000_A50F, 0).write_widths(4),
            Reg::new("ME", 8, cfg.me_reset, cfg.me_writable),
            Reg::w1c("IS", 0xC, 0, 0x3F),
            Reg::new("IM", 0x10, 0, cfg.im_writable),
            Reg::w1c("IMTS", 0x14, 0, 0x3F),
            Reg::ro("DMTS", 0x18, 0),
            Reg::new("RUN_PC", 0x80, 0, modes & 0xFE).array(8, 4),
            Reg::new("LP_PC", 0xA0, 0, low_power).array(8, 4),
            Reg::ro("CS", 0x1C0, 0),
        ];
        regs.extend(
            cfg.modes
                .iter()
                .map(|m| Reg::new("MC", 0x20 + 4 * m.0, m.1, m.2).write_widths(6)),
        );
        regs.extend(cfg.ps.iter().map(|p| Reg::ro("PS", 0x60 + 4 * p.0, 0)));
        regs.extend(
            cfg.peripherals
                .iter()
                .map(|n| Reg::new("PCTL", 0xC0 + u32::from(*n), 0, 0x7F).size(1)),
        );
        for c in &cfg.cores {
            regs.push(Reg::new("CCTL", 0x1C4 + 2 * c.index, c.cctl_reset, c.cctl_writable).size(2));
            regs.push(
                Reg::new("CADDR", 0x1E0 + 4 * c.index, c.address, 0xFFFF_FFFD).write_widths(4),
            );
        }
        let map = Map::new(regs, Reserved::Denied);
        McMe {
            cfg,
            st: St {
                regs: map.reset_values(),
                mode: RESET,
                previous: RESET,
                target: Some(DRUN),
                keyed: None,
                resume: RUN0,
                config: 0,
                sysclk: 0,
                ready: 0,
                safe_request: false,
                wakeup: false,
                pll0_ref_xosc: false,
                pll1_ref_pll0: false,
                frozen: false,
                out: Lines::new(4),
                signals: Signals::default(),
            },
            map,
        }
    }

    /// Current chip mode, as in GS[S_CURRENT_MODE].
    pub fn mode(&self) -> u32 {
        self.st.mode
    }
    /// Address where a core starts when it leaves reset.
    pub fn core_address(&self, core: u32) -> Option<u32> {
        self.at(0x1E0 + 4 * core).map(|v| v & !3)
    }
    /// Replaces the start address of a core, as boot code in the BAF or SSCM does.
    pub fn set_core_address(&mut self, core: u32, address: u32) {
        if let Some((h, _)) = self.map.find(0x1E0 + 4 * core) {
            self.put(h.slot, address & !3);
        }
    }

    fn at(&self, off: u32) -> Option<u32> {
        self.map.find(off).map(|(h, _)| self.val(h.slot))
    }
    fn mode_config(&self, mode: u32) -> u32 {
        self.at(0x20 + 4 * mode).unwrap_or(0)
    }

    fn flag(&mut self, bits: u32, ctx: &mut Ctx) {
        self.put(IS, self.val(IS) | bits);
        self.update_irq(ctx);
    }
    fn update_irq(&mut self, ctx: &mut Ctx) {
        let on = self.val(IS) & self.val(IM);
        for (line, bits) in [I_SAFE, I_MTC, I_IMODE, 0x38].into_iter().enumerate() {
            self.st.out.set(line, on & bits != 0, ctx);
        }
    }

    /// Checks of 59.4.6.2 for a software request, highest priority first. `keyed` tells whether
    /// the key sequence was correct; only then the transition rules apply.
    fn invalid(&self, target: u32, keyed: bool) -> Option<u32> {
        let exists = target == RESET_DEST || self.cfg.modes.iter().any(|m| m.0 == target);
        let to_reset = target == RESET || target == RESET_DEST;
        if self.st.mode == SAFE && self.st.safe_request && !to_reset && target != SAFE {
            return keyed.then_some(S_SEA);
        }
        if !exists {
            return Some(S_NMA);
        }
        if self.val(ME) >> target & 1 == 0 {
            return Some(S_DMA);
        }
        if !keyed || to_reset || target == SAFE {
            return None;
        }
        let now = self.st.mode;
        let run = |m| (RUN0..=RUN3).contains(&m);
        let legal = target == now
            || match target {
                TEST => now == DRUN,
                DRUN => run(now) || now == SAFE || now == TEST,
                HALT0 | STOP0 => run(now),
                STANDBY0 => run(now) || now == DRUN,
                _ => run(now) || now == DRUN,
            };
        if self.st.target == Some(SAFE) {
            return Some(S_MRIG);
        }
        if !legal && self.st.target != Some(target) {
            return Some(S_MRI);
        }
        if (target == HALT0 || target == STOP0) && self.st.wakeup {
            return Some(S_MRIG);
        }
        // The parent mode aborts a transition, and a repeated request is harmless.
        if self
            .st
            .target
            .is_some_and(|pending| pending != target && target != now)
        {
            return Some(S_MTI);
        }
        None
    }

    fn write_mctl(&mut self, data: u32, ctx: &mut Ctx) {
        let (target, key) = (data >> 28, data & 0xFFFF);
        let first = self.st.keyed.take();
        let keyed = key == 0xA50F && first == Some(target);
        if key == 0x5AF0 {
            self.st.keyed = Some(target);
        }
        if let Some(cause) = self.invalid(target, keyed) {
            self.put(IMTS, self.val(IMTS) | cause);
            self.flag(I_IMODE, ctx);
        } else if keyed {
            match target {
                RESET => pulse(SOFT_RESET_FUNCTIONAL, ctx),
                RESET_DEST => pulse(SOFT_RESET_DESTRUCTIVE, ctx),
                STANDBY0 => ctx.unsupported("MC_ME: STANDBY0 mode"),
                _ => self.start(target, ctx),
            }
        }
    }

    fn start(&mut self, target: u32, ctx: &mut Ctx) {
        self.put(MCTL, target << 28 | 0xA50F);
        self.st.target = Some(target);
        self.advance(ctx);
    }

    /// Moves the transition as far as the clock sources allow (59.4.3).
    fn advance(&mut self, ctx: &mut Ctx) {
        let Some(target) = self.st.target else {
            return;
        };
        let new = self.mode_config(target);
        let (old_on, on) = (self.st.config & self.cfg.sources, new & self.cfg.sources);
        self.request_sources(old_on | on, ctx);
        if on & !self.st.ready != 0 {
            return;
        }
        self.select_system_clock(new & 0xF, ctx);
        self.request_sources(on, ctx);
        // SAFE mode does not wait for the other sources to stop (59.4.3.18).
        if self.st.ready & self.cfg.sources != on && target != SAFE {
            return;
        }
        if (RUN0..=RUN3).contains(&target) {
            self.st.resume = target;
        }
        self.st.previous = self.st.mode;
        self.st.mode = target;
        self.st.target = None;
        self.st.config = new;
        self.st.signals.set(PAD_POWER_DOWN, new & PDO != 0, ctx);
        self.apply_gates(ctx);
        self.start_cores(ctx);
        if target != HALT0 && target != STOP0 {
            self.flag(I_MTC, ctx);
        } else if self.st.wakeup {
            self.start(self.st.resume, ctx);
        }
    }

    fn request_sources(&mut self, on: u32, ctx: &mut Ctx) {
        for bit in (0..16).filter(|b| self.cfg.sources >> b & 1 != 0) {
            self.st
                .signals
                .set(SOURCE_ENABLE + bit, on >> bit & 1 != 0, ctx);
        }
    }
    fn select_system_clock(&mut self, clock: u32, ctx: &mut Ctx) {
        // Break before make, so that the receiver never sees two selections.
        for on in [false, true] {
            for v in (0..16).filter(|v| (*v == clock) == on) {
                self.st.signals.set(SYSCLK_SELECT + v as u16, on, ctx);
            }
        }
        self.st.sysclk = clock;
    }

    fn low_power(&self) -> bool {
        self.st.mode >= HALT0
    }
    /// Latches the clock gates for the current mode. Later writes to the configuration
    /// registers wait for the next transition (59.4.7).
    fn apply_gates(&mut self, ctx: &mut Ctx) {
        for i in 0..self.cfg.peripherals.len() {
            let n = u32::from(self.cfg.peripherals[i]);
            let pctl = self.at(0xC0 + n).unwrap_or(0);
            let config = if self.low_power() {
                self.at(0xA0 + 4 * (pctl >> 3 & 7))
            } else {
                self.at(0x80 + 4 * (pctl & 7))
            };
            let on = config.unwrap_or(0) >> self.st.mode & 1 != 0
                && !(self.st.frozen && pctl & 0x40 != 0);
            if let Some((h, _)) = self.map.find(0x60 + 4 * (n / 32)) {
                let bit = 1 << (n % 32);
                self.put(h.slot, self.val(h.slot) & !bit | if on { bit } else { 0 });
            }
            self.st.signals.set(PERIPHERAL_CLOCK + n as u16, on, ctx);
        }
    }
    fn start_cores(&mut self, ctx: &mut Ctx) {
        for i in 0..self.cfg.cores.len() {
            let c = self.cfg.cores[i].index;
            let on = self.at(0x1C4 + 2 * c).unwrap_or(0) >> self.st.mode & 1 != 0;
            if let Some((h, _)) = self.map.find(0x1E0 + 4 * c)
                && on
                && self.val(h.slot) & 1 != 0
            {
                self.put(h.slot, self.val(h.slot) & !1);
                pulse(CORE_RESET + c as u16, ctx);
            }
            self.st.signals.set(CORE_CLOCK + c as u16, on, ctx);
            if let Some((h, _)) = self.map.find(0x1C0) {
                let bit = 1 << c;
                self.put(h.slot, self.val(h.slot) & !bit | if on { bit } else { 0 });
            }
        }
    }

    /// Protection rules of 59.4.4 for a new mode configuration.
    fn valid_config(&self, mode: u32, v: u32) -> bool {
        let on = |bit: u16| v >> bit & 1 != 0;
        let clock = v & 0xF;
        let selected = self.cfg.system_clocks.iter().find(|c| c.0 == clock);
        let clock_ok = match selected {
            Some((_, source)) => on(*source),
            None => clock == 15 && (mode == TEST || mode == STANDBY0),
        };
        let references = !self.cfg.pll_references
            || (!on(PLL0) || on(if self.st.pll0_ref_xosc { XOSC } else { IRC }))
                && (!on(PLL1) || on(if self.st.pll1_ref_pll0 { PLL0 } else { XOSC }));
        let flash = v >> 16 & 3;
        let regulator = v & MVRON != 0 || mode == STANDBY0 || !(on(PLL0) || flash == 3);
        clock_ok && references && regulator && self.cfg.flash_modes.contains(&flash)
    }

    fn status(&self) -> u32 {
        self.st.mode << 28
            | if self.st.target.is_some() {
                S_MTRANS
            } else {
                0
            }
            | GS_FIXED
            | MVRON
            | self.st.config & PDO
            | if self.st.mode == RESET {
                3 << 16
            } else {
                self.st.config & 3 << 16
            }
            | if self.st.mode == RESET {
                self.cfg.gs_reset & self.cfg.sources
            } else {
                0
            }
            | self.st.ready & self.cfg.sources
            | self.st.sysclk
    }
    fn debug_status(&self) -> u32 {
        let mut v = self.st.previous << 28;
        v |= u32::from(self.st.frozen) << 19 | u32::from(self.st.safe_request) << 16;
        if let Some(t) = self.st.target {
            let config = self.mode_config(t);
            let changing = (config ^ self.st.ready) & self.cfg.sources;
            v |= u32::from(changing >> IRC & 1 != 0) << 12;
            v |= u32::from(changing & !(1 << IRC) != 0) << 11;
            v |= u32::from(config & 0xF != self.st.sysclk) << 10;
        }
        v
    }
}

impl Block for McMe {
    block_store!("MC_ME");

    fn view(&self, h: Hit) -> Option<u32> {
        Some(match h.reg.name {
            "GS" => self.status(),
            "DMTS" => self.debug_status(),
            "PS" => {
                let n = (h.reg.off - 0x60) / 4;
                let fixed = self.cfg.ps.iter().find(|p| p.0 == n).map_or(0, |p| p.1);
                self.val(h.slot) | fixed
            }
            _ => self.val(h.slot),
        })
    }
    fn steady(&self, _: Hit) -> bool {
        true
    }
    fn get(&mut self, h: Hit, _ctx: &mut Ctx) -> Result<u32, Fault> {
        Ok(self.view(h).unwrap_or(0))
    }

    fn set(&mut self, h: Hit, data: u32, lanes: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        match h.reg.name {
            "MCTL" => self.write_mctl(data, ctx),
            "MC" => {
                let mode = (h.reg.off - 0x20) / 4;
                let new = merge(&h.reg, self.val(h.slot), data, lanes);
                if self.valid_config(mode, new) {
                    self.put(h.slot, new);
                } else {
                    self.flag(I_ICONF, ctx);
                }
            }
            "CADDR" if self.st.target.is_some() => self.flag(I_ICONF_CC, ctx),
            "IS" => {
                // The SAFE flag stays while the request is active (59.4.6.3).
                let keep = if self.st.safe_request { I_SAFE } else { 0 };
                self.store(h, data & !keep, lanes);
                self.update_irq(ctx);
            }
            _ => {
                self.store(h, data, lanes);
                self.update_irq(ctx);
            }
        }
        Ok(())
    }
}

impl Peripheral for McMe {
    block_io!();

    /// Starts the hardware transition from RESET to DRUN. It completes when the clock sources of
    /// DRUN report ready.
    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        self.st.regs = self.map.reset_values();
        self.st.mode = RESET;
        self.st.previous = RESET;
        self.st.keyed = None;
        self.st.resume = RUN0;
        self.st.config = self.mode_config(RESET);
        self.st.target = Some(DRUN);
        self.start_cores(ctx);
        self.apply_gates(ctx);
        self.st.signals.set(PAD_POWER_DOWN, false, ctx);
        self.update_irq(ctx);
        self.advance(ctx);
    }

    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        match sink {
            SAFE_REQUEST => {
                self.st.safe_request = level;
                if level && self.st.mode != RESET {
                    self.flag(I_SAFE, ctx);
                    if self.st.mode != SAFE {
                        self.start(SAFE, ctx);
                    }
                }
            }
            WAKEUP => {
                self.st.wakeup = level;
                if level && self.low_power() && self.st.target.is_none() {
                    self.start(self.st.resume, ctx);
                }
            }
            PLL0_REF_XOSC => self.st.pll0_ref_xosc = level,
            PLL1_REF_PLL0 => self.st.pll1_ref_pll0 = level,
            bit if bit < 16 => {
                self.st.ready = self.st.ready & !(1 << bit) | u32::from(level) << bit;
                self.advance(ctx);
            }
            _ => {}
        }
    }

    fn freeze(&mut self, frozen: bool, ctx: &mut Ctx) {
        self.st.frozen = frozen;
        self.apply_gates(ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        let mut c = vec![
            cap(
                "mode transitions, clock gating, core control",
                Modeled,
                "RM 59.4",
            ),
            cap(
                "transition time",
                Partial,
                "Only the clock source start-up time is modeled; the other steps take no time",
            ),
            cap(
                "IS[I_ICONF_CU]",
                Unsupported,
                "Needs the clock sources that each peripheral uses",
            ),
            cap("progressive clock switching", Unsupported, "RM 59.4.5"),
        ];
        if self.cfg.modes.iter().any(|m| m.0 == STANDBY0) {
            c.push(cap("STANDBY0 mode", Unsupported, "MPC5748G RM 38.4.2.6"));
        }
        c
    }
}
