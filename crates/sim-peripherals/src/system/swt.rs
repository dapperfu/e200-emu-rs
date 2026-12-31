//! Software Watchdog Timer (SWT).
//!
//! Sources: MPC5744P Reference Manual Rev. 6, 7.9.2 and chapter 43; MPC5748G Reference Manual,
//! chapter 52. The devices differ in reset values, in the service modes that execute code
//! (MPC5748G, not modeled) and in what a reset request does.
//!
//! `IrqLine(0)` is the initial time-out. Triggers: `TRIGGER_RESET` pulses with each reset
//! request (NCF[14] on the MPC5744P); `TRIGGER_TIMEOUT` follows IR[TIF] (NCF[72]).
//! `trigger(SINK_STOP_MODE, level)` tells the model that the device is in stop mode.
use super::regs::*;
use crate::{
    Capability, CapabilityStatus::*, ClockInput, Ctx, Effect, Peripheral, ResetKind, Token,
};
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwtConfig {
    pub cr_reset: u32,
    pub to_reset: u32,
    /// CR[SMD] values 2 and 3 service the watchdog by executing an address.
    pub address_service: bool,
    /// Reset that a request causes directly. `None` when the request only goes to the FCCU.
    pub reset: Option<ResetKind>,
}

impl SwtConfig {
    pub const MPC5744P: Self = SwtConfig {
        cr_reset: 0xFF00_011B,
        to_reset: 0x0003_FDE0,
        address_service: false,
        reset: None,
    };
    /// SWT_0. The DCF record that can clear WEN is an instance matter: use `with_enable`.
    pub const MPC5748G_0: Self = SwtConfig {
        cr_reset: 0xFF00_011B,
        to_reset: 0x0A00,
        address_service: true,
        reset: Some(ResetKind::Destructive),
    };
    /// SWT_1 and SWT_2.
    pub const MPC5748G_1: Self = SwtConfig {
        cr_reset: 0xFF00_010A,
        ..Self::MPC5748G_0
    };
    pub const fn with_enable(mut self, enabled: bool) -> Self {
        self.cr_reset = self.cr_reset & !WEN | enabled as u32;
        self
    }
}

pub const TRIGGER_RESET: u16 = 0;
pub const TRIGGER_TIMEOUT: u16 = 1;
pub const SINK_STOP_MODE: u16 = 0;

const WEN: u32 = 1;
const FRZ: u32 = 1 << 1;
const STP: u32 = 1 << 2;
const SLK: u32 = 1 << 4;
const HLK: u32 = 1 << 5;
const ITR: u32 = 1 << 6;
const WND: u32 = 1 << 7;
const RIA: u32 = 1 << 8;

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    /// Down counter at clock edge `since`, or now when it is stopped.
    count: u32,
    since: Option<u64>,
    clock: Edges,
    frozen: bool,
    stopped: bool,
    /// First code of the service or the unlock sequence was seen.
    service: bool,
    unlock: bool,
    /// One time-out passed without a service.
    late: bool,
    out: Lines,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len() && self.out.len() == n.out.len()
    }
}

/// Reference: Req: MCU-015, TIME-015, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Swt {
    cfg: SwtConfig,
    map: Map,
    st: St,
}

const CR: usize = 0;
const IR: usize = 1;
const TO: usize = 2;
const WN: usize = 3;
const SK: usize = 6;

impl Swt {
    pub fn new(cfg: SwtConfig) -> Self {
        let trap = if cfg.address_service { 0x400 } else { 0 };
        let map = Map::new(
            vec![
                Reg::new("CR", 0, cfg.cr_reset, 0xFF00_07F7).traps(trap),
                Reg::w1c("IR", 4, 0, 1),
                Reg::new("TO", 8, cfg.to_reset, u32::MAX),
                Reg::new("WN", 0xC, 0, u32::MAX),
                Reg::ro("SR", 0x10, 0),
                Reg::ro("CO", 0x14, 0),
                Reg::new("SK", 0x18, 0, 0xFFFF),
            ],
            Reserved::Denied,
        )
        .word_only();
        Swt {
            cfg,
            st: St {
                regs: map.reset_values(),
                count: 0,
                since: None,
                clock: Edges::default(),
                frozen: false,
                stopped: false,
                service: false,
                unlock: false,
                late: false,
                out: Lines::new(1),
            },
            map,
        }
    }

    fn period(&self) -> u32 {
        self.val(TO).max(0x100)
    }
    fn count(&self, ctx: &Ctx) -> u32 {
        let gone = self
            .st
            .since
            .map_or(0, |s| self.st.clock.count(ctx.now()).saturating_sub(s));
        self.st
            .count
            .saturating_sub(u32::try_from(gone).unwrap_or(u32::MAX))
    }
    /// Continues from `count`, if the counter runs in the present state.
    fn run(&mut self, count: u32, ctx: &mut Ctx) {
        let cr = self.val(CR);
        let on = cr & WEN != 0
            && !(self.st.frozen && cr & FRZ != 0)
            && !(self.st.stopped && cr & STP != 0)
            && self.st.clock.running();
        self.st.count = count;
        self.st.since = on.then(|| self.st.clock.count(ctx.now()));
        let at = self
            .st
            .since
            .and_then(|s| s.checked_add(count.into()))
            .and_then(|edge| self.st.clock.time(edge));
        match at {
            Some(at) => ctx.schedule(at, Token(0)),
            None => ctx.cancel(Token(0)),
        }
    }
    fn set_flag(&mut self, on: bool, ctx: &mut Ctx) {
        if (self.val(IR) != 0) != on {
            self.put(IR, on.into());
            self.st.out.set(0, on, ctx);
            ctx.push(Effect::Trigger {
                source: TRIGGER_TIMEOUT,
                level: on,
            });
        }
    }
    fn request_reset(&mut self, reason: &str, ctx: &mut Ctx) {
        for level in [true, false] {
            ctx.push(Effect::Trigger {
                source: TRIGGER_RESET,
                level,
            });
        }
        if let Some(kind) = self.cfg.reset {
            ctx.push(Effect::RequestReset {
                kind,
                reason: format!("SWT {reason}"),
            });
        }
    }

    fn service_code(&mut self, code: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        match code {
            0xC520 => {
                self.st.unlock = true;
                return Ok(());
            }
            0xD928 if self.st.unlock => {
                self.st.unlock = false;
                self.put(CR, self.val(CR) & !SLK);
                return Ok(());
            }
            _ => {}
        }
        let cr = self.val(CR);
        let next_key = (17 * (self.val(SK) & 0xFFFF) + 3) & 0xFFFF;
        let keyed = cr >> 9 & 3 == 1;
        let (first, second) = match cr >> 9 & 3 {
            0 => (0xA602, 0xB480),
            1 => (next_key, next_key),
            _ => return Ok(()),
        };
        if cr & (WEN | WND) == WEN | WND && self.count(ctx) >= self.val(WN) {
            return Err(Fault::Denied);
        }
        if code == if self.st.service { second } else { first } {
            if keyed {
                self.put(SK, code);
            }
            if self.st.service && cr & WEN != 0 {
                self.st.late = false;
                self.run(self.period(), ctx);
            }
            self.st.service = !self.st.service;
        } else if !keyed && (code == first || code == second) {
            // A fixed code out of order restarts the sequence. The manual does not say whether it
            // also counts as an incorrect value.
            self.st.service = code == first;
        } else if cr & WEN != 0 {
            return Err(Fault::Denied);
        }
        Ok(())
    }
}

impl Block for Swt {
    block_store!("SWT");

    /// CR[RIA] turns a bus error into a reset request while the watchdog runs.
    fn absorb_denied(&mut self, ctx: &mut Ctx) -> bool {
        let reset = self.val(CR) & (RIA | WEN) == RIA | WEN;
        if reset {
            self.request_reset("invalid access", ctx);
        }
        reset
    }
    fn view(&self, h: Hit) -> Option<u32> {
        Some(match h.reg.name {
            "CO" if self.val(CR) & WEN == 0 => self.st.count,
            _ => self.val(h.slot),
        })
    }
    fn get(&mut self, h: Hit, _ctx: &mut Ctx) -> Result<u32, Fault> {
        Ok(self.view(h).unwrap_or(0))
    }

    fn set(&mut self, h: Hit, data: u32, lanes: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let locked = self.val(CR) & (HLK | SLK) != 0;
        match h.reg.name {
            "IR" => {
                if data & 1 != 0 {
                    self.set_flag(false, ctx);
                }
            }
            "SR" => return self.service_code(data & 0xFFFF, ctx),
            // A locked register is read-only, and writing one is an invalid access (43.3).
            "CO" => return Err(Fault::Denied),
            _ if locked => return Err(Fault::Denied),
            "CR" => {
                let count = self.count(ctx);
                let (old, new) = self.store(h, data, lanes);
                let start = new & !old & WEN != 0;
                if start {
                    self.st.late = false;
                }
                self.run(if start { self.period() } else { count }, ctx);
            }
            _ => {
                self.store(h, data, lanes);
            }
        }
        Ok(())
    }
}

impl Peripheral for Swt {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        self.set_flag(false, ctx);
        self.st.regs = self.map.reset_values();
        self.st.service = false;
        self.st.unlock = false;
        self.st.late = false;
        let enabled = self.val(CR) & WEN != 0;
        self.run(if enabled { self.period() } else { 0 }, ctx);
    }
    fn event(&mut self, _token: Token, ctx: &mut Ctx) {
        if self.st.since.is_none() {
            return;
        }
        if self.val(CR) & ITR != 0 && !self.st.late {
            self.st.late = true;
            self.set_flag(true, ctx);
        } else {
            self.request_reset("time-out", ctx);
        }
        self.run(self.period(), ctx);
    }
    fn clock_changed(&mut self, _input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        let count = self.count(ctx);
        self.st.clock.set(ctx.now(), rate);
        self.run(count, ctx);
    }
    fn freeze(&mut self, frozen: bool, ctx: &mut Ctx) {
        let count = self.count(ctx);
        self.st.frozen = frozen;
        self.run(count, ctx);
    }
    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        if sink == SINK_STOP_MODE {
            let count = self.count(ctx);
            self.st.stopped = level;
            self.run(count, ctx);
        }
    }
    fn capabilities(&self) -> Vec<Capability> {
        let mut c = vec![
            cap(
                "time-out, window, fixed and keyed service, locks",
                Modeled,
                "RM 43.4",
            ),
            cap(
                "clock synchronizers",
                Partial,
                "Changes act at once; RM 43.4.1 gives up to 3 system and 7 counter clocks",
            ),
            cap(
                "CR[MAPn]",
                Unsupported,
                "Register accesses carry no bus master number",
            ),
        ];
        if self.cfg.address_service {
            c.push(cap("CR[SMD] = 2, 3", Unsupported, "MPC5748G RM 52.1.2"));
        }
        c
    }
}
