//! Body cross-triggering unit, MPC5748G Reference Manual chapter 34.
//!
//! Conventions, where the manual leaves room:
//! - The ADC command leaves 4 clocks after a trigger, or 3 clocks after the previous result.
//!   Priority is decided at that moment.
//! - Hardware triggers are taken on their rising edge. The clear signal of a started trigger is
//!   a pulse on `clear(n)`, and the source counts as cleared from then on.
//! - A trigger that waits for a busy ADC also keeps lower-priority triggers off its other ADC.
//! - Both conversions of a parallel LIST step end before the next step starts.
use super::adc::ctu_link;
use super::util::{
    Lines, Timebase, WAKE, bit, denied, earliest, load, save, unsupported, with_bit,
};
use crate::{
    Capability, CapabilityStatus, ClockInput, Ctx, DmaLine, Effect, IrqLine, Peripheral, ResetKind,
    StateError, Token,
};
use e200_memory::{Access, BusError, Width};
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;

const TRIGGERS: usize = 96;
const LIST_SIZE: usize = 32;
const FIRST_LATENCY: u64 = 4;
const NEXT_LATENCY: u64 = 3;

/// `trigger` sinks 0 to 95 are the trigger inputs of Table 34-1.
///
/// `Effect::Trigger` source that clears the flag behind trigger input `n`.
pub const fn clear(n: u16) -> u16 {
    n
}
/// Last conversion of a LIST.
pub const IRQ_LIST: IrqLine = IrqLine(0);
/// New data, overrun and trigger flags.
pub const IRQ_DATA: IrqLine = IrqLine(1);
/// New data of ADC `n`.
pub const fn dma(n: u16) -> DmaLine {
    DmaLine(n)
}
/// Frame channel of ADC `n`. Commands leave as `Effect::Frame` and go to the ADC's
/// `ctu_link::COMMAND`; results of the ADC come back to `frame` with this channel.
pub const fn adc(n: u16) -> u16 {
    n
}
pub const CLOCK: ClockInput = ClockInput(0);

// MCR bits.
const MDIS: u32 = 1 << 30;
const FRZ: u32 = 1 << 29;
const GTRGEN: u32 = 1 << 26;
const TRGEN: u32 = 1 << 7;
const LIST_IEN: u32 = 1 << 5;
const MCR_MASK: u32 = MDIS | FRZ | GTRGEN | 3 << 16 | TRGEN | LIST_IEN | 3;
// MSR bits. Each clear bit is 16 above its flag.
const TRGF: u32 = 1 << 15;
const LIST_LAST: u32 = 1 << 8;
const DATAOVR: u32 = 1 << 4;
const NDATA: u32 = 1;
const MSR_MASK: u32 = TRGF | (3 * LIST_LAST) | (3 * DATAOVR) | (3 * NDATA);
// TRGCFG bits.
const LOOP: u32 = 1 << 31;
const TRIGEN: u32 = 1 << 15;
const TRG_FLAG: u32 = 1 << 14;
const TRS: u32 = 1 << 13;
const LAST: u32 = 1 << 15;

/// The conversion or LIST step that a trigger has started.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Run {
    trigger: u8,
    /// Selected ADCs, one bit each.
    adcs: u8,
    /// Next LIST element, `None` for a single conversion.
    list: Option<u8>,
    last: bool,
    /// ADCs that have not answered yet.
    waiting: u8,
    /// When the next step of a LIST is issued.
    next: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct State {
    time: Timebase,
    mcr: u32,
    msr: u32,
    trgcfg: Vec<u32>,
    listchr: [u32; LIST_SIZE / 2],
    wrprot: u32,
    dr: [u32; 2],
    level: [u32; 3],
    hardware: [u32; 3],
    software: [u32; 3],
    /// At most one run for each ADC; a parallel LIST uses the slot of ADC 0.
    runs: [Option<Run>; 2],
    /// When a free ADC takes its next trigger.
    issue: [Option<u64>; 2],
    frozen: bool,
    irq: Lines,
    dma: Lines,
}

/// Purpose: The BCTU of the MPC5748G.
/// Assumptions: See the module documentation.
/// Reference: Req: MCU-008, MCU-009, MCU-021, MCU-032, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug)]
pub struct Bctu {
    s: State,
}

impl Default for Bctu {
    fn default() -> Self {
        Self::new()
    }
}

impl Bctu {
    pub fn new() -> Self {
        let mut b = Bctu {
            s: State::default(),
        };
        b.clear_registers();
        b
    }

    fn clear_registers(&mut self) {
        let old = std::mem::take(&mut self.s);
        self.s = State {
            time: old.time,
            irq: old.irq,
            dma: old.dma,
            level: old.level,
            trgcfg: vec![0; TRIGGERS],
            ..State::default()
        };
    }

    fn busy(&self, adc: usize) -> bool {
        self.s
            .runs
            .iter()
            .flatten()
            .any(|r| bit(r.adcs.into(), adc))
    }
    fn active(&self) -> bool {
        self.s.mcr & (GTRGEN | MDIS) == GTRGEN
    }

    /// Pending triggers in priority order with the ADCs they need.
    fn pending(&self) -> impl Iterator<Item = (usize, u8)> + '_ {
        self.s.trgcfg.iter().enumerate().filter_map(|(n, &cfg)| {
            let word = self.s.hardware.get(n / 32)? | self.s.software.get(n / 32)?;
            let adcs = (cfg >> 8 & 3) as u8;
            // A single conversion on both ADCs is not valid and never starts.
            let valid = adcs != 0 && (cfg & TRS != 0 || adcs != 3);
            (bit(word, n % 32) && valid).then_some((n, adcs))
        })
    }

    fn next_tick(&self) -> Option<u64> {
        let steps = self.s.runs.iter().flatten().map(|r| r.next);
        steps.chain(self.s.issue).fold(None, earliest)
    }

    fn advance(&mut self, ctx: &mut Ctx) -> u64 {
        let now = self.s.time.tick(ctx.now());
        while let Some(t) = self.next_tick().filter(|&t| t <= now) {
            for slot in 0..2 {
                if let Some(run) = self.s.runs[slot].filter(|r| r.next == Some(t)) {
                    self.step_list(slot, run, ctx);
                }
            }
            if self.s.issue.contains(&Some(t)) {
                self.issue(t, ctx);
            }
        }
        now
    }

    /// Pending triggers whose ADCs are free and not wanted by a higher-priority trigger.
    fn startable(&self) -> Vec<(usize, u8)> {
        if !self.active() {
            return Vec::new();
        }
        let mut claimed = (0..2).fold(0, |m, a| m | u8::from(self.busy(a)) << a);
        self.pending()
            .filter(|(_, adcs)| {
                let start = adcs & claimed == 0;
                claimed |= adcs;
                start
            })
            .collect()
    }

    /// Starts the triggers that are due.
    fn issue(&mut self, t: u64, ctx: &mut Ctx) {
        let due = |at: Option<u64>| at.is_some_and(|at| at <= t);
        let ready = u8::from(due(self.s.issue[0])) | u8::from(due(self.s.issue[1])) << 1;
        let starts = self.startable();
        for a in (0..2).filter(|&a| bit(ready.into(), a)) {
            self.s.issue[a] = None;
        }
        for (n, adcs) in starts.into_iter().filter(|(_, m)| m & !ready == 0) {
            let cfg = self.s.trgcfg[n];
            let ch = (cfg & 0x7F) as u8;
            let slot = usize::from(adcs == 2);
            self.s.msr |= TRGF;
            let mut run = Run {
                trigger: n as u8,
                adcs,
                list: None,
                last: false,
                waiting: adcs,
                next: None,
            };
            if cfg & TRS != 0 {
                run.list = Some(if usize::from(ch) < LIST_SIZE { ch } else { 0 });
                self.step_list(slot, run, ctx);
            } else {
                self.clear_trigger(n, ctx);
                self.s.runs[slot] = Some(run);
                self.command(slot, ch, ctx);
            }
        }
    }

    fn command(&self, adc: usize, ch: u8, ctx: &mut Ctx) {
        ctx.push(Effect::Frame {
            channel: adc as u16,
            bytes: vec![ch],
        });
    }

    fn list_element(&self, n: u8) -> u32 {
        let word = self.s.listchr[usize::from(n) / 2 % self.s.listchr.len()];
        if n.is_multiple_of(2) {
            word >> 16
        } else {
            word & 0xFFFF
        }
    }

    /// Issues one LIST step: one channel for each selected ADC.
    fn step_list(&mut self, slot: usize, mut run: Run, ctx: &mut Ctx) {
        let mut at = run.list.unwrap_or(0);
        run.waiting = run.adcs;
        run.next = None;
        run.last = false;
        for a in (0..2).filter(|&a| bit(run.adcs.into(), a)) {
            let element = self.list_element(at);
            run.last |= element & LAST != 0;
            self.command(a, (element & 0x7F) as u8, ctx);
            at = (at + 1) % LIST_SIZE as u8;
        }
        run.list = Some(at);
        if run.last {
            self.clear_trigger(run.trigger.into(), ctx);
        }
        self.s.runs[slot] = Some(run);
    }

    /// The related conversion has started: clear the trigger here and at its source.
    fn clear_trigger(&mut self, n: usize, ctx: &mut Ctx) {
        if self.s.trgcfg[n] & LOOP != 0 {
            return;
        }
        let (word, k) = (n / 32, n % 32);
        self.s.software[word] = with_bit(self.s.software[word], k, false);
        self.clear_source(n, ctx);
    }
    fn clear_source(&mut self, n: usize, ctx: &mut Ctx) {
        let (word, k) = (n / 32, n % 32);
        self.s.hardware[word] = with_bit(self.s.hardware[word], k, false);
        self.s.level[word] = with_bit(self.s.level[word], k, false);
        for level in [true, false] {
            ctx.push(Effect::Trigger {
                source: clear(n as u16),
                level,
            });
        }
    }

    fn result(&mut self, adc: usize, ch: u8, code: u16, t: u64) {
        let mask = 1u8 << adc;
        let found = self
            .s
            .runs
            .iter()
            .position(|r| r.is_some_and(|r| r.waiting & mask != 0));
        let Some((slot, mut run)) = found.and_then(|i| Some((i, self.s.runs[i]?))) else {
            return;
        };
        let in_list = run.list.is_some();
        self.s.dr[adc] = u32::from(run.trigger) << 24
            | u32::from(ch) << 16
            | u32::from(in_list) << 15
            | u32::from(run.last) << 14
            | u32::from(code & 0xFFF);
        if self.s.msr & NDATA << adc != 0 {
            self.s.msr |= DATAOVR << adc;
        }
        self.s.msr |= NDATA << adc;
        if run.last {
            self.s.msr |= LIST_LAST << adc;
        }
        run.waiting &= !mask;
        if run.waiting != 0 {
            self.s.runs[slot] = Some(run);
        } else if in_list && !run.last {
            run.next = Some(t + NEXT_LATENCY);
            self.s.runs[slot] = Some(run);
        } else {
            self.s.runs[slot] = None;
            for a in (0..2).filter(|&a| bit(run.adcs.into(), a)) {
                self.s.issue[a] = Some(t + NEXT_LATENCY);
            }
        }
    }

    fn finish(&mut self, t: u64, ctx: &mut Ctx) {
        let mut issue = [None; 2];
        for (_, adcs) in self.startable() {
            let uses = |a: usize| bit(adcs.into(), a);
            let known = (0..2).filter(|&a| uses(a)).filter_map(|a| self.s.issue[a]);
            let at = known.max().unwrap_or(t + FIRST_LATENCY);
            for a in (0..2).filter(|&a| uses(a)) {
                issue[a] = Some(at);
            }
        }
        self.s.issue = issue;
        let (mcr, msr) = (self.s.mcr, self.s.msr);
        let dma = mcr >> 16 & 3;
        let list = mcr & LIST_IEN != 0 && msr & (3 * LIST_LAST) != 0;
        let new_data = msr & 3 & mcr & 3 & !dma;
        let overrun = msr >> 4 & 3 & mcr;
        let trigger = mcr & TRGEN != 0 && msr & TRGF != 0;
        let data = new_data != 0 || overrun != 0 || trigger;
        self.s
            .irq
            .update(u32::from(list) | u32::from(data) << 1, |n, level| {
                ctx.irq(IrqLine(n), level);
            });
        self.s.dma.update(msr & 3 & dma, |n, asserted| {
            ctx.push(Effect::DmaRequest {
                line: DmaLine(n),
                asserted,
            });
        });
        let next = self.next_tick();
        self.s.time.arm(next, ctx);
    }

    fn peek32(&self, offset: u32) -> Option<u32> {
        let s = &self.s;
        Some(match offset {
            0x00 => s.mcr,
            0x08 => s.msr,
            0x18..=0x194 => {
                let n = (offset as usize - 0x18) / 4;
                let running = |r: &Run| usize::from(r.trigger) == n;
                let flag = s.runs.iter().flatten().any(running);
                s.trgcfg.get(n)? | if flag { TRG_FLAG } else { 0 }
            }
            0x228 => s.wrprot,
            0x22C..=0x234 => *s.software.get((offset as usize - 0x22C) / 4)?,
            0x23C | 0x240 => *s.dr.get((offset as usize - 0x23C) / 4)?,
            0x24C => LIST_SIZE as u32,
            0x250..=0x28C => *s.listchr.get((offset as usize - 0x250) / 4)?,
            _ => return None,
        })
    }

    fn write32(&mut self, offset: u32, v: u32, ctx: &mut Ctx) {
        match offset {
            0x00 => self.s.mcr = v & MCR_MASK,
            0x08 => self.s.msr &= !(v >> 16 & MSR_MASK),
            0x18..=0x194 => {
                let n = (offset as usize - 0x18) / 4;
                self.s.trgcfg[n] = v & (LOOP | TRIGEN | TRS | 3 << 8 | 0x7F);
                if v & TRG_FLAG != 0 {
                    self.clear_source(n, ctx);
                }
            }
            0x228 if self.s.mcr & MDIS == 0 => self.s.wrprot = v & 0xF,
            0x22C..=0x234 => {
                if let Some(w) = self.s.software.get_mut((offset as usize - 0x22C) / 4) {
                    *w |= v;
                }
                if self.s.wrprot == 0b1001 {
                    self.s.wrprot = 0;
                }
            }
            0x250..=0x28C => {
                if let Some(w) = self.s.listchr.get_mut((offset as usize - 0x250) / 4) {
                    *w = v & 0x807F_807F;
                }
            }
            _ => {}
        }
    }

    fn lane(offset: u32, width: Width) -> Option<(u32, u32, u32)> {
        let len = width.bytes();
        (len <= 4 && offset.is_multiple_of(len)).then(|| {
            let shift = 8 * (4 - len - (offset & 3));
            (offset & !3, shift, (u32::MAX >> (32 - 8 * len)) << shift)
        })
    }
}

impl Peripheral for Bctu {
    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        let t = self.s.time.tick(ctx.now());
        self.clear_registers();
        self.s.time.wake_consumed();
        ctx.cancel(WAKE);
        self.finish(t, ctx);
    }

    fn steady(&self, _: u32, _: Width) -> bool {
        true
    }
    fn read(&mut self, offset: u32, width: Width, ctx: &mut Ctx) -> Result<u32, BusError> {
        let t = self.advance(ctx);
        self.finish(t, ctx);
        self.peek(offset, width)
            .ok_or_else(|| denied(offset, Access::Read, width))
    }

    fn write(
        &mut self,
        offset: u32,
        width: Width,
        data: u32,
        ctx: &mut Ctx,
    ) -> Result<(), BusError> {
        let deny = || denied(offset, Access::Write, width);
        let (word, shift, mask) = Self::lane(offset, width).ok_or_else(deny)?;
        let old = self.peek32(word).ok_or_else(deny)?;
        let keep = match word {
            0x08 | 0x22C..=0x234 => 0,
            0x18..=0x194 => old & !TRG_FLAG,
            _ => old,
        };
        let v = keep & !mask | data << shift & mask;
        let protected = !matches!(self.s.wrprot, 0b1010 | 0b1001);
        if (0x22C..=0x234).contains(&word) && protected {
            return Err(deny());
        }
        if (0x18..=0x194).contains(&word) && v & 0xC00 != 0 {
            let what = "BCTU trigger for an ADC that does not exist";
            return Err(unsupported(offset, Access::Write, width, what));
        }
        let t = self.advance(ctx);
        self.write32(word, v, ctx);
        self.finish(t, ctx);
        Ok(())
    }

    fn peek(&self, offset: u32, width: Width) -> Option<u32> {
        let (word, shift, mask) = Self::lane(offset, width)?;
        Some((self.peek32(word)? & mask) >> shift)
    }

    fn event(&mut self, token: Token, ctx: &mut Ctx) {
        if token == WAKE {
            self.s.time.wake_consumed();
            let t = self.advance(ctx);
            self.finish(t, ctx);
        }
    }

    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        if input == CLOCK {
            let t = self.advance(ctx);
            self.s.time.set_rate(ctx.now(), rate);
            self.finish(t, ctx);
        }
    }

    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        let t = self.advance(ctx);
        let (n, k) = (usize::from(sink), usize::from(sink % 32));
        let accepted = self.active()
            && !(self.s.frozen && self.s.mcr & FRZ != 0)
            && self.s.trgcfg.get(n).is_some_and(|cfg| cfg & TRIGEN != 0);
        if let Some(word) = self.s.level.get_mut(n / 32) {
            let rising = level && !bit(*word, k);
            *word = with_bit(*word, k, level);
            if rising && accepted {
                self.s.hardware[n / 32] |= 1 << k;
            }
        }
        self.finish(t, ctx);
    }

    fn dma_done(&mut self, line: DmaLine, ctx: &mut Ctx) {
        let t = self.advance(ctx);
        if line.0 < 2 {
            self.s.msr &= !(NDATA << line.0);
        }
        self.finish(t, ctx);
    }

    fn frame(&mut self, channel: u16, bytes: &[u8], ctx: &mut Ctx) {
        let t = self.advance(ctx);
        if let (0..=1, Some((ch, code))) = (channel, ctu_link::parse_result(bytes)) {
            self.result(channel.into(), ch, code, t);
        }
        self.finish(t, ctx);
    }

    fn freeze(&mut self, frozen: bool, ctx: &mut Ctx) {
        let t = self.advance(ctx);
        self.s.frozen = frozen;
        self.finish(t, ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        let cap = |feature: &str, status, note: &str| Capability {
            feature: format!("BCTU {feature}"),
            status,
            note: note.into(),
        };
        use CapabilityStatus::{Modeled, Partial};
        vec![
            cap("triggers, priority and results", Modeled, "MPC5748GRM 34.7"),
            cap(
                "LIST and parallel LIST",
                Modeled,
                "MPC5748GRM 34.7.3, 34.7.7",
            ),
            cap(
                "trigger latency",
                Partial,
                "4 and 3 clocks from 34.7.2; the crossing to the ADC clock is not added",
            ),
        ]
    }

    fn save(&self) -> Vec<u8> {
        save(&self.s)
    }
    fn load(&mut self, state: &[u8]) -> Result<(), StateError> {
        let s: State = load(state)?;
        let indexes_valid = s.runs.iter().flatten().all(|r| r.trigger < TRIGGERS as u8);
        if s.trgcfg.len() != TRIGGERS || !indexes_valid {
            return Err(StateError("wrong number of BCTU triggers".into()));
        }
        self.s = s;
        Ok(())
    }
}
