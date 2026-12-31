//! Reset Generation Module (MC_RGM): reset status, alternate events and escalation.
//!
//! Sources: MPC5744P Reference Manual Rev. 6, chapter 54; MPC5748G Reference Manual, chapter 55.
//! The devices differ in the reset sources, the register reset values and DERD.
//!
//! This model alone turns reset sources into `Effect::RequestReset`. Trigger sink
//! `DESTRUCTIVE + b` is the source with flag `1 << b` in DES, `FUNCTIONAL + b` the one in FES.
//! The device then resets all models, this one included. Trigger source `SAFE_REQUEST` goes to
//! the MC_ME. Interrupt line 0 is the alternate interrupt request.
use super::regs::*;
use crate::{Capability, CapabilityStatus::*, Ctx, Effect, Peripheral, ResetKind};
use serde::{Deserialize, Serialize};

pub const DESTRUCTIVE: u16 = 0;
pub const FUNCTIONAL: u16 = 0x20;
pub const SAFE_REQUEST: u16 = 0;

/// Reset sources of the MPC5744P, as trigger sinks.
pub mod mpc5744p {
    use super::{DESTRUCTIVE, FUNCTIONAL};
    pub const SOFT_DEST: u16 = DESTRUCTIVE + 3;
    /// The FCCU failed to react.
    pub const FCCU_FAILURE: u16 = DESTRUCTIVE + 4;
    pub const STCU_FAULT: u16 = DESTRUCTIVE + 5;
    pub const FLASH_INIT: u16 = DESTRUCTIVE + 9;
    pub const TEMPERATURE_DEST: u16 = DESTRUCTIVE + 23;
    pub const VOLTAGE_DEST: u16 = DESTRUCTIVE + 24;
    pub const EXTERNAL: u16 = FUNCTIONAL;
    pub const SELF_TEST_DONE: u16 = FUNCTIONAL + 2;
    pub const SOFT_FUNC: u16 = FUNCTIONAL + 3;
    pub const FCCU_HARD: u16 = FUNCTIONAL + 5;
    pub const FCCU_SOFT: u16 = FUNCTIONAL + 6;
    pub const JTAG: u16 = FUNCTIONAL + 10;
    pub const TEMPERATURE_FUNC: u16 = FUNCTIONAL + 23;
    pub const VOLTAGE_FUNC: u16 = FUNCTIONAL + 24;
}
/// Reset sources of the MPC5748G, as trigger sinks.
pub mod mpc5748g {
    use super::{DESTRUCTIVE, FUNCTIONAL};
    pub const HSM_DEST: u16 = DESTRUCTIVE + 2;
    pub const SOFT_DEST: u16 = DESTRUCTIVE + 3;
    pub const SSCM_SECURITY: u16 = DESTRUCTIVE + 4;
    pub const STCU_FAULT: u16 = DESTRUCTIVE + 6;
    pub const SWT0: u16 = DESTRUCTIVE + 7;
    pub const SWT1: u16 = DESTRUCTIVE + 8;
    pub const SWT2: u16 = DESTRUCTIVE + 9;
    pub const EXTERNAL: u16 = FUNCTIONAL;
    pub const HSM_FUNC: u16 = FUNCTIONAL + 2;
    pub const SOFT_FUNC: u16 = FUNCTIONAL + 3;
    pub const NMI_WKPU: u16 = FUNCTIONAL + 4;
    pub const JTAG: u16 = FUNCTIONAL + 5;
    pub const SELF_TEST_DONE: u16 = FUNCTIONAL + 6;
    pub const CMU_OLR: u16 = FUNCTIONAL + 7;
    pub const FCCU_LONG: u16 = FUNCTIONAL + 8;
    pub const FCCU_SHORT: u16 = FUNCTIONAL + 9;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct McRgmConfig {
    /// Implemented flags of DES and FES.
    pub destructive: u32,
    pub functional: u32,
    /// DES flag of the functional reset escalation.
    pub escalation: u32,
    pub derd: bool,
    /// Reset values and writable bits.
    pub ferd: (u32, u32),
    pub fear: u32,
    pub fbre: (u32, u32),
    pub fess: (u32, u32),
    pub dret_reset: u32,
    /// Reset sources by trigger sink, for diagnostics.
    pub names: &'static [(u16, &'static str)],
}

impl McRgmConfig {
    pub const MPC5744P: Self = McRgmConfig {
        destructive: 0x0180_0339,
        functional: 0x0180_046D,
        escalation: 1 << 8,
        derd: true,
        ferd: (0, 0x0180_0400),
        fear: 0x0180_0400,
        fbre: (0x0180_0468, 0x0180_0468),
        fess: (0x40, 0x0180_0409),
        dret_reset: 0,
        names: &[
            (mpc5744p::SOFT_DEST, "software, destructive"),
            (mpc5744p::FCCU_FAILURE, "the FCCU failed to react"),
            (mpc5744p::STCU_FAULT, "self-test fault"),
            (8, "escalation of functional resets"),
            (mpc5744p::FLASH_INIT, "flash initialization failed"),
            (mpc5744p::TEMPERATURE_DEST, "temperature sensor"),
            (mpc5744p::VOLTAGE_DEST, "voltage detector"),
            (mpc5744p::EXTERNAL, "reset pin"),
            (mpc5744p::SELF_TEST_DONE, "self-test done"),
            (mpc5744p::SOFT_FUNC, "software, functional"),
            (mpc5744p::FCCU_HARD, "FCCU, long reaction"),
            (mpc5744p::FCCU_SOFT, "FCCU, short reaction"),
            (mpc5744p::JTAG, "JTAG"),
            (mpc5744p::TEMPERATURE_FUNC, "temperature sensor"),
            (mpc5744p::VOLTAGE_FUNC, "voltage detector"),
        ],
    };
    pub const MPC5748G: Self = McRgmConfig {
        destructive: 0x3FD,
        functional: 0x0002_7FFD,
        escalation: 1 << 5,
        derd: false,
        ferd: (0x8002, 0x0002_7CB0),
        fear: 0x0002_7CB0,
        fbre: (0x0003_7FBC, 0x0003_1FBC),
        fess: (0x204, 0x0002_7CB9),
        dret_reset: 0xF,
        names: &[
            (mpc5748g::HSM_DEST, "HSM, destructive"),
            (mpc5748g::SOFT_DEST, "software, destructive"),
            (mpc5748g::SSCM_SECURITY, "SSCM security error"),
            (5, "escalation of functional resets"),
            (mpc5748g::STCU_FAULT, "self-test fault"),
            (mpc5748g::SWT0, "time-out of SWT_0"),
            (mpc5748g::SWT1, "time-out of SWT_1"),
            (mpc5748g::SWT2, "time-out of SWT_2"),
            (mpc5748g::EXTERNAL, "reset pin"),
            (mpc5748g::HSM_FUNC, "HSM, functional"),
            (mpc5748g::SOFT_FUNC, "software, functional"),
            (mpc5748g::NMI_WKPU, "NMI of the WKPU"),
            (mpc5748g::JTAG, "JTAG"),
            (mpc5748g::SELF_TEST_DONE, "self-test done"),
            (mpc5748g::CMU_OLR, "crystal frequency too low"),
            (mpc5748g::FCCU_LONG, "FCCU, long reaction"),
            (mpc5748g::FCCU_SHORT, "FCCU, short reaction"),
        ],
    };
}

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    /// Functional sources that are active now.
    active: u32,
    /// Bytes of FERD written since the last power-on reset. Each takes one write.
    ferd_written: u32,
    functional_count: u32,
    destructive_count: u32,
    held: bool,
    signals: Signals,
    out: Lines,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len() && self.out.len() == n.out.len()
    }
}

/// Reference: Req: MCU-007, MCU-013, plans/20261230_215228_e200-sim-parallel-build.md
pub struct McRgm {
    cfg: McRgmConfig,
    map: Map,
    st: St,
}

const DES: usize = 0;
const FES: usize = 1;
const FERD: usize = 2;
const FEAR: usize = 3;
const FRET: usize = 4;
const DRET: usize = 5;

impl McRgm {
    pub fn new(cfg: McRgmConfig) -> Self {
        let mut regs = vec![
            Reg::w1c("DES", 0, 1, cfg.destructive),
            Reg::w1c("FES", 0x300, 0, cfg.functional),
            Reg::new("FERD", 0x310, cfg.ferd.0, cfg.ferd.1),
            Reg::new("FEAR", 0x320, 0, cfg.fear),
            Reg::new("FRET", 0x604, 0xF, 0xF).size(1),
            Reg::new("DRET", 0x608, cfg.dret_reset, 0xF).size(1),
            Reg::new("FBRE", 0x330, cfg.fbre.0, cfg.fbre.1),
            Reg::new("FESS", 0x340, cfg.fess.0, cfg.fess.1),
            Reg::ro("DBRE", 0x30, 0),
        ];
        if cfg.derd {
            regs.push(Reg::ro("DERD", 0x10, 0));
        }
        let map = Map::new(regs, Reserved::Denied);
        McRgm {
            cfg,
            st: St {
                regs: map.reset_values(),
                active: 0,
                ferd_written: 0,
                functional_count: 0,
                destructive_count: 0,
                held: false,
                signals: Signals::default(),
                out: Lines::new(1),
            },
            map,
        }
    }

    /// The destructive reset escalation keeps the chip in reset until power-on (54.4.7).
    pub fn held_in_reset(&self) -> bool {
        self.st.held
    }

    fn cause(&self, group: u16, flag: u32) -> String {
        let sink = group + flag.trailing_zeros() as u16;
        let name = self.cfg.names.iter().find(|n| n.0 == sink);
        let register = if group == DESTRUCTIVE { "DES" } else { "FES" };
        let name = name.map_or("unknown source", |n| n.1);
        format!("{name} (MC_RGM {register} flag 0x{flag:X})")
    }

    fn destructive(&mut self, flag: u32, ctx: &mut Ctx) {
        self.put(DES, self.val(DES) | flag);
        self.st.destructive_count = self.st.destructive_count.saturating_add(1);
        let limit = self.val(DRET);
        self.st.held |= limit != 0 && self.st.destructive_count >= limit;
        let held = if self.st.held {
            ", held until power-on"
        } else {
            ""
        };
        ctx.push(Effect::RequestReset {
            kind: ResetKind::Destructive,
            reason: self.cause(DESTRUCTIVE, flag) + held,
        });
    }

    fn functional(&mut self, flag: u32, ctx: &mut Ctx) {
        self.put(FES, self.val(FES) | flag);
        if self.val(FERD) & flag != 0 {
            return;
        }
        self.st.functional_count = self.st.functional_count.saturating_add(1);
        let limit = self.val(FRET);
        if limit != 0 && self.st.functional_count >= limit {
            self.destructive(self.cfg.escalation, ctx);
        } else {
            ctx.push(Effect::RequestReset {
                kind: ResetKind::Functional,
                reason: self.cause(FUNCTIONAL, flag),
            });
        }
    }

    fn update(&mut self, ctx: &mut Ctx) {
        let masked = self.val(FES) & self.val(FERD);
        let safe = masked & !self.val(FEAR) != 0;
        self.st.signals.set(SAFE_REQUEST, safe, ctx);
        self.st.out.set(0, masked & self.val(FEAR) != 0, ctx);
    }
}

impl Block for McRgm {
    block_store!("MC_RGM");

    fn set(&mut self, h: Hit, data: u32, lanes: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        match h.reg.name {
            "DBRE" | "DERD" => return Err(Fault::Denied),
            "FERD" => {
                self.store(h, data, lanes & !self.st.ferd_written);
                self.st.ferd_written |= lanes;
            }
            "FES" => {
                // A flag stays while its source is active.
                self.store(h, data & !self.st.active, lanes);
            }
            name => {
                self.store(h, data, lanes);
                match name {
                    "FRET" => self.st.functional_count = 0,
                    "DRET" => self.st.destructive_count = 0,
                    _ => {}
                }
            }
        }
        self.update(ctx);
        Ok(())
    }
}

impl Peripheral for McRgm {
    block_io!();

    fn reset(&mut self, kind: ResetKind, ctx: &mut Ctx) {
        let (des, fes, dret) = (self.val(DES), self.val(FES), self.val(DRET));
        match kind {
            ResetKind::PowerOn => {
                self.st.regs = self.map.reset_values();
                self.st.ferd_written = 0;
                self.st.destructive_count = 0;
                self.st.functional_count = 0;
                self.st.held = false;
            }
            ResetKind::Destructive => {
                self.st.regs = self.map.reset_values();
                self.put(DES, des);
                self.put(FES, fes);
                self.put(DRET, dret);
                self.st.functional_count = 0;
            }
            ResetKind::Functional => {}
        }
        self.update(ctx);
    }

    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        let flag = 1 << (sink & 0x1F);
        if sink < FUNCTIONAL {
            if level && self.cfg.destructive & flag != 0 {
                self.destructive(flag, ctx);
            }
        } else if sink < 0x40 && self.cfg.functional & flag != 0 {
            let rising = level && self.st.active & flag == 0;
            self.st.active = self.st.active & !flag | if level { flag } else { 0 };
            if rising {
                self.functional(flag, ctx);
            }
        }
        self.update(ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![
            cap(
                "reset status, alternate events and escalation",
                Modeled,
                "RM 54.4",
            ),
            cap(
                "reset sequence phases",
                Partial,
                "A reset takes no time and FESS does not shorten it",
            ),
            cap("RESETB pin (FBRE, DBRE)", Partial, "The pin is not driven"),
        ]
    }
}
