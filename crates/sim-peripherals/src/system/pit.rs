//! Periodic Interrupt Timer (PIT) and the PIT-RTI variant.
//!
//! Sources: MPC5744P Reference Manual Rev. 6, 7.9.3 and chapter 44; MPC5748G Reference Manual,
//! chapter 51. The MPC5748G has 16 channels, an extra real-time channel with its own clock, and
//! another MCR reset value.
//!
//! `IrqLine` is the channel number; the RTI follows the last channel. `Effect::Trigger` uses the
//! same numbers and is a pulse: true, then false. Clock inputs: `CLOCK_PIT`, `CLOCK_RTI`.
use super::regs::*;
use crate::{Capability, CapabilityStatus::*, ClockInput, Ctx, Peripheral, ResetKind, Token};
use serde::{Deserialize, Serialize};
use sim_kernel::{Rate, SimTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PitConfig {
    pub channels: u32,
    pub rti: bool,
    pub mcr_reset: u32,
}

impl PitConfig {
    pub const MPC5744P: Self = PitConfig {
        channels: 4,
        rti: false,
        mcr_reset: 0,
    };
    pub const MPC5748G: Self = PitConfig {
        channels: 16,
        rti: true,
        mcr_reset: 6,
    };
}

pub const CLOCK_PIT: ClockInput = ClockInput(0);
pub const CLOCK_RTI: ClockInput = ClockInput(1);

const FRZ: u32 = 1;
const MDIS: u32 = 2;
const MDIS_RTI: u32 = 4;
const TEN: u32 = 1;
const TIE: u32 = 2;
const CHN: u32 = 4;

/// A down counter. While it runs, the value is `value` minus the clock edges since `since`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Channel {
    value: u32,
    since: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    channels: Vec<Channel>,
    clocks: [Edges; 2],
    frozen: bool,
    out: Lines,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len()
            && self.channels.len() == n.channels.len()
            && self.out.len() == n.out.len()
    }
}

/// Reference: Req: MCU-014, TIME-015, TIME-016, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Pit {
    cfg: PitConfig,
    map: Map,
    ldval: usize,
    tctrl: usize,
    tflg: usize,
    ltmrl: usize,
    st: St,
}

impl Pit {
    pub fn new(cfg: PitConfig) -> Self {
        // The RTI registers sit one stride below channel 0, so they are index 0 of the arrays.
        let first = u32::from(cfg.rti);
        let base = 0x100 - 0x10 * first;
        let n = cfg.channels + first;
        let mcr = if cfg.rti { 7 } else { 3 };
        let map = Map::new(
            vec![
                Reg::new("MCR", 0, cfg.mcr_reset, mcr),
                Reg::ro("LTMR64H", 0xE0, 0),
                Reg::ro("LTMR64L", 0xE4, 0),
                Reg::new("LDVAL", base, 0, u32::MAX).array(n, 16),
                Reg::ro("CVAL", base + 4, 0).array(n, 16),
                Reg::new("TCTRL", base + 8, 0, CHN | TIE | TEN).array(n, 16),
                Reg::w1c("TFLG", base + 12, 0, 1).array(n, 16),
            ],
            Reserved::Zero,
        );
        Pit {
            cfg,
            ldval: map.slot("LDVAL"),
            tctrl: map.slot("TCTRL"),
            tflg: map.slot("TFLG"),
            ltmrl: map.slot("LTMR64L"),
            st: St {
                regs: map.reset_values(),
                channels: vec![Channel::default(); n as usize],
                clocks: [Edges::default(); 2],
                frozen: false,
                out: Lines::new(n as usize),
            },
            map,
        }
    }

    fn is_rti(&self, i: usize) -> bool {
        self.cfg.rti && i == 0
    }
    /// Channels count from 0 in registers and lines; the RTI comes last on the lines.
    fn line(&self, i: usize) -> usize {
        match (self.cfg.rti, i) {
            (false, _) => i,
            (true, 0) => self.cfg.channels as usize,
            (true, _) => i - 1,
        }
    }
    fn clock(&self, i: usize) -> &Edges {
        &self.st.clocks[usize::from(self.is_rti(i))]
    }
    /// Channel 0 and the RTI cannot be chained.
    fn chained(&self, i: usize) -> bool {
        i > usize::from(self.cfg.rti) && self.val(self.tctrl + i) & CHN != 0
    }
    fn counting(&self, i: usize) -> bool {
        let mcr = self.val(0);
        let off = if self.is_rti(i) { MDIS_RTI } else { MDIS };
        let frozen = self.st.frozen && mcr & FRZ != 0;
        self.val(self.tctrl + i) & TEN != 0
            && mcr & off == 0
            && !frozen
            && !self.chained(i)
            && self.clock(i).running()
    }
    fn value(&self, i: usize, now: SimTime) -> u32 {
        let c = self.st.channels.get(i).copied().unwrap_or_default();
        let gone = c
            .since
            .map_or(0, |s| self.clock(i).count(now).saturating_sub(s));
        // The expiry event reloads the counter, so a larger count is only seen before it runs.
        c.value
            .saturating_sub(u32::try_from(gone).unwrap_or(u32::MAX))
    }

    /// Stores the current values and stops counting, before anything that affects it changes.
    fn hold(&mut self, now: SimTime) {
        for i in 0..self.st.channels.len() {
            let value = self.value(i, now);
            if let Some(c) = self.st.channels.get_mut(i) {
                *c = Channel { value, since: None };
            }
        }
    }
    /// Restarts counting from the stored values and schedules the expiries.
    fn resume(&mut self, ctx: &mut Ctx) {
        for i in 0..self.st.channels.len() {
            let since = self.counting(i).then(|| self.clock(i).count(ctx.now()));
            if let Some(c) = self.st.channels.get_mut(i) {
                c.since = since;
            }
            self.schedule(i, ctx);
        }
        self.update_irq(ctx);
    }
    fn schedule(&self, i: usize, ctx: &mut Ctx) {
        let token = Token(i as u32);
        let Some(c) = self.st.channels.get(i) else {
            return;
        };
        let at = c
            .since
            .and_then(|s| s.checked_add(u64::from(c.value) + 1))
            .and_then(|edge| self.clock(i).time(edge));
        match at {
            Some(at) => ctx.schedule(at, token),
            None => ctx.cancel(token),
        }
    }
    fn update_irq(&mut self, ctx: &mut Ctx) {
        for i in 0..self.st.channels.len() {
            let on = self.val(self.tflg + i) & 1 != 0 && self.val(self.tctrl + i) & TIE != 0;
            let line = self.line(i);
            self.st.out.set(line, on, ctx);
        }
    }

    /// A channel reached the end of its period: flag, trigger, reload, and one step of the next
    /// channel when that one is chained.
    fn expire(&mut self, first: usize, ctx: &mut Ctx) {
        let mut i = first;
        loop {
            self.put(self.tflg + i, 1);
            let source = self.line(i) as u16;
            pulse(source, ctx);
            let load = self.val(self.ldval + i);
            if let Some(c) = self.st.channels.get_mut(i) {
                c.since = c.since.and_then(|s| s.checked_add(u64::from(c.value) + 1));
                c.value = load;
            }
            if i == first {
                self.schedule(i, ctx);
            }
            i += 1;
            let mcr = self.val(0);
            if i >= self.st.channels.len()
                || !self.chained(i)
                || self.val(self.tctrl + i) & TEN == 0
                || mcr & MDIS != 0
            {
                break;
            }
            match self.st.channels.get_mut(i) {
                Some(c) if c.value > 0 => {
                    c.value -= 1;
                    break;
                }
                _ => {}
            }
        }
        self.update_irq(ctx);
    }
}

impl Block for Pit {
    block_store!("PIT");

    fn steady(&self, h: Hit) -> bool {
        !matches!(h.reg.name, "CVAL" | "LTMR64H")
    }
    fn get(&mut self, h: Hit, ctx: &mut Ctx) -> Result<u32, Fault> {
        let first = usize::from(self.cfg.rti);
        Ok(match h.reg.name {
            "CVAL" => self.value(h.i as usize, ctx.now()),
            "LTMR64H" => {
                self.put(self.ltmrl, self.value(first, ctx.now()));
                self.value(first + 1, ctx.now())
            }
            _ => self.val(h.slot),
        })
    }

    fn view(&self, h: Hit) -> Option<u32> {
        let running = |i: usize| self.st.channels.get(i).is_some_and(|c| c.since.is_some());
        let i = match h.reg.name {
            "CVAL" => h.i as usize,
            "LTMR64H" => usize::from(self.cfg.rti) + 1,
            _ => return Some(self.val(h.slot)),
        };
        (!running(i)).then(|| self.value(i, SimTime::ZERO))
    }

    fn set(&mut self, h: Hit, data: u32, lanes: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        match h.reg.name {
            "MCR" => {
                self.hold(ctx.now());
                self.store(h, data, lanes);
                self.resume(ctx);
            }
            "TCTRL" => {
                let i = h.i as usize;
                // The RTI has no CHN bit.
                let data = if self.is_rti(i) { data & !CHN } else { data };
                let (old, new) = self.store(h, data, lanes);
                if (old ^ new) & (TEN | CHN) != 0 {
                    // Only this channel changes; the others keep their phase and events.
                    let mut value = self.value(i, ctx.now());
                    if new & !old & TEN != 0 {
                        value = self.val(self.ldval + i);
                    }
                    let since = self.counting(i).then(|| self.clock(i).count(ctx.now()));
                    if let Some(c) = self.st.channels.get_mut(i) {
                        *c = Channel { value, since };
                    }
                    self.schedule(i, ctx);
                }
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

impl Peripheral for Pit {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        self.st.regs = self.map.reset_values();
        self.st.channels.fill(Channel::default());
        self.resume(ctx);
    }

    fn event(&mut self, token: Token, ctx: &mut Ctx) {
        let i = token.0 as usize;
        if self.st.channels.get(i).is_some_and(|c| c.since.is_some()) {
            self.expire(i, ctx);
        }
    }

    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        let which = usize::from(input.0);
        if which < 2 {
            self.hold(ctx.now());
            self.st.clocks[which].set(ctx.now(), rate);
            self.resume(ctx);
        }
    }

    fn freeze(&mut self, frozen: bool, ctx: &mut Ctx) {
        self.hold(ctx.now());
        self.st.frozen = frozen;
        self.resume(ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        let mut c = vec![cap(
            "periodic, chained and lifetime timers",
            Modeled,
            "RM 44.4",
        )];
        if self.cfg.rti {
            c.push(cap(
                "RTI clock synchronizers",
                Partial,
                "RTI register writes act at once; the manual only says several cycles",
            ));
        }
        c
    }
}
