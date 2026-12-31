//! System Timer Module (STM): one up counter and compare channels.
//!
//! Sources: MPC5744P Reference Manual Rev. 6, 7.9.1 and chapter 42; MPC5748G Reference Manual,
//! chapter 54, which adds the clock selection bit CSL. `IrqLine` is the channel number.
use super::regs::*;
use crate::{Capability, CapabilityStatus::*, ClockInput, Ctx, Peripheral, ResetKind, Token};
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StmConfig {
    /// CR[CSL] selects `CLOCK_FXOSC`.
    pub clock_select: bool,
}

impl StmConfig {
    pub const MPC5744P: Self = StmConfig {
        clock_select: false,
    };
    pub const MPC5748G: Self = StmConfig { clock_select: true };
}

pub const CLOCK_SYSTEM: ClockInput = ClockInput(0);
pub const CLOCK_FXOSC: ClockInput = ClockInput(1);

const CHANNELS: usize = 4;
const TEN: u32 = 1;
const FRZ: u32 = 2;
const CSL: u32 = 0x10;

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    /// CNT at clock edge `since`, or now when the counter is stopped.
    count: u32,
    since: Option<u64>,
    clocks: [Edges; 2],
    frozen: bool,
    out: Lines,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len() && self.out.len() == n.out.len()
    }
}

/// Reference: Req: MCU-016, TIME-015, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Stm {
    map: Map,
    ccr: usize,
    cir: usize,
    cmp: usize,
    st: St,
}

impl Stm {
    pub fn new(cfg: StmConfig) -> Self {
        let csl = if cfg.clock_select { CSL } else { 0 };
        let n = CHANNELS as u32;
        let map = Map::new(
            vec![
                Reg::new("CR", 0, 0, 0xFF00 | csl | FRZ | TEN),
                Reg::new("CNT", 4, 0, u32::MAX),
                Reg::new("CCR", 0x10, 0, 1).array(n, 16),
                Reg::w1c("CIR", 0x14, 0, 1).array(n, 16),
                Reg::new("CMP", 0x18, 0, u32::MAX).array(n, 16),
            ],
            Reserved::Denied,
        )
        .word_only();
        Stm {
            ccr: map.slot("CCR"),
            cir: map.slot("CIR"),
            cmp: map.slot("CMP"),
            st: St {
                regs: map.reset_values(),
                count: 0,
                since: None,
                clocks: [Edges::default(); 2],
                frozen: false,
                out: Lines::new(CHANNELS),
            },
            map,
        }
    }

    fn clock(&self) -> &Edges {
        &self.st.clocks[usize::from(self.val(0) & CSL != 0)]
    }
    fn divider(&self) -> u64 {
        u64::from(self.val(0) >> 8 & 0xFF) + 1
    }
    fn count(&self, ctx: &Ctx) -> u32 {
        let ticks = self.st.since.map_or(0, |s| {
            self.clock().count(ctx.now()).saturating_sub(s) / self.divider()
        });
        self.st.count.wrapping_add(ticks as u32)
    }
    fn hold(&mut self, ctx: &Ctx) {
        self.st.count = self.count(ctx);
        self.st.since = None;
    }
    fn resume(&mut self, ctx: &mut Ctx) {
        let cr = self.val(0);
        let on = cr & TEN != 0 && !(self.st.frozen && cr & FRZ != 0) && self.clock().running();
        self.st.since = on.then(|| self.clock().count(ctx.now()));
        (0..CHANNELS).for_each(|i| self.arm(i, true, ctx));
    }

    /// Schedules the next match of a channel. A match that is already flagged needs no event.
    /// `now` includes a match with the present count.
    fn arm(&mut self, i: usize, now: bool, ctx: &mut Ctx) {
        let enabled = self.val(self.ccr + i) != 0;
        let mut at = None;
        if let Some(since) = self.st.since
            && enabled
            && self.val(self.cir + i) == 0
        {
            let wait = self.val(self.cmp + i).wrapping_sub(self.count(ctx));
            if wait == 0 && now {
                self.put(self.cir + i, 1);
            } else {
                let wait = if wait == 0 { 1 << 32 } else { u64::from(wait) };
                let div = self.divider();
                let passed = self.clock().count(ctx.now()).saturating_sub(since) / div;
                at = (passed + wait)
                    .checked_mul(div)
                    .and_then(|t| t.checked_add(since))
                    .and_then(|edge| self.clock().time(edge));
            }
        }
        match at {
            Some(at) => ctx.schedule(at, Token(i as u32)),
            None => ctx.cancel(Token(i as u32)),
        }
        let flag = self.val(self.cir + i) != 0;
        self.st.out.set(i, flag, ctx);
    }
}

impl Block for Stm {
    block_store!("STM");

    fn steady(&self, h: Hit) -> bool {
        h.reg.name != "CNT"
    }
    fn get(&mut self, h: Hit, ctx: &mut Ctx) -> Result<u32, Fault> {
        Ok(match h.reg.name {
            "CNT" => self.count(ctx),
            _ => self.val(h.slot),
        })
    }
    fn view(&self, h: Hit) -> Option<u32> {
        match h.reg.name {
            "CNT" => self.st.since.is_none().then_some(self.st.count),
            _ => Some(self.val(h.slot)),
        }
    }
    fn set(&mut self, h: Hit, data: u32, lanes: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        match h.reg.name {
            "CR" => {
                self.hold(ctx);
                self.store(h, data, lanes);
                self.resume(ctx);
            }
            "CNT" => {
                self.hold(ctx);
                self.st.count = merge(&h.reg, self.st.count, data, lanes);
                self.resume(ctx);
            }
            name => {
                self.store(h, data, lanes);
                self.arm(h.i as usize, name != "CIR", ctx);
            }
        }
        Ok(())
    }
}

impl Peripheral for Stm {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        self.st.regs = self.map.reset_values();
        self.st.count = 0;
        self.resume(ctx);
    }
    fn event(&mut self, token: Token, ctx: &mut Ctx) {
        let i = token.0 as usize;
        if i < CHANNELS {
            self.arm(i, true, ctx);
        }
    }
    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        if let Some(i) = Some(usize::from(input.0)).filter(|i| *i < 2) {
            self.hold(ctx);
            self.st.clocks[i].set(ctx.now(), rate);
            self.resume(ctx);
        }
    }
    fn freeze(&mut self, frozen: bool, ctx: &mut Ctx) {
        self.hold(ctx);
        self.st.frozen = frozen;
        self.resume(ctx);
    }
    fn capabilities(&self) -> Vec<Capability> {
        vec![cap(
            "counter, prescaler and compare channels",
            Modeled,
            "RM 42.4",
        )]
    }
}
