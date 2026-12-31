//! eTimer, MPC5744P Reference Manual Rev 6 chapter 39.
//!
//! Conventions, where the manual leaves room:
//! - A compare acts on the count edge that leaves the compare value (section 39.4.2.16), so a
//!   channel that counts from LOAD to COMP1 has a period of `COMP1 - LOAD + 1` counts.
//! - The prescaler restarts when a channel starts to count.
//! - An unfiltered input acts at once. A filtered one acts after
//!   `(FILT_CNT + 3) * FILT_PER + 2` clocks (section 39.3.16); a shorter pulse is rejected.
//! - A channel sees another channel's output one clock later. The cascade path has no delay.
//! - ICFn is set when the FIFO holds more than CFWM words, as STS says. CCCTRL says "equal to
//!   or greater", which does not fit the example firmware.
//! - A capture into a full FIFO is dropped.
//! - An input level that is unknown or undriven leaves the last known level in place.
//! - A stopped module clock is treated as stop mode for CTRL3[STPEN].
use super::util::{
    Lines, Timebase, WAKE, bit, denied, earliest, load, save, unsupported, with_bit,
};
use crate::{
    Capability, CapabilityStatus, ClockInput, Ctx, DmaLine, Effect, IrqLine, Peripheral, Port,
    ResetKind, StateError, Token,
};
use e200_memory::{Access, BusError, Width};
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;
use sim_nets::{Drive, Logic};
use std::collections::VecDeque;

const CHANNELS: usize = 6;
const PINS: usize = 11;

/// Channel pin `n`, input or output.
pub const fn tio(n: u16) -> Port {
    Port(n)
}
/// Auxiliary input `n`, 0 to 4. Inputs may also arrive through `trigger` with these numbers.
pub const fn aux(n: u16) -> Port {
    Port(6 + n)
}
/// `Effect::Trigger` source of the output signal of channel `n`, independent of CTRL2[OEN].
pub const fn output(n: u16) -> u16 {
    n
}
pub const fn irq_channel(n: u16) -> IrqLine {
    IrqLine(n)
}
pub const IRQ_WATCHDOG: IrqLine = IrqLine(6);
pub const IRQ_REDUNDANT: IrqLine = IrqLine(7);
/// DMA request output `n`, selected by DREQn.
pub const fn dma(n: u16) -> DmaLine {
    DmaLine(n)
}
pub const CLOCK: ClockInput = ClockInput(0);

// CTRL1 bits.
const ONCE: u16 = 1 << 7;
const LENGTH: u16 = 1 << 6;
const DIR: u16 = 1 << 5;
// CTRL2 bits.
const OEN: u16 = 1 << 15;
const RDNT: u16 = 1 << 14;
const INPUT: u16 = 1 << 13;
const VAL: u16 = 1 << 12;
const FORCE: u16 = 1 << 11;
const COFRC: u16 = 1 << 10;
const SIPS: u16 = 1 << 7;
const PIPS: u16 = 1 << 6;
const OPS: u16 = 1 << 5;
const MSTR: u16 = 1 << 4;
// CTRL3 bits.
const STPEN: u16 = 1 << 15;
const HALT: u16 = 1;
const FORCE_LOW: u16 = 2;
// STS bits. The low byte has the same layout in INTDMA.
const WDF: u16 = 1 << 9;
const RCF: u16 = 1 << 8;
const ICF: [u16; 2] = [1 << 6, 1 << 7];
const IEHF: u16 = 1 << 5;
const IELF: u16 = 1 << 4;
const TOF: u16 = 1 << 3;
const TCF2: u16 = 1 << 2;
const TCF1: u16 = 1 << 1;
const TCF: u16 = 1;
// CCCTRL bits.
const ONESHOT: u16 = 1 << 1;
const ARM: u16 = 1;
const FIFO_DEPTH: usize = 2;
/// OUTMODE of the gated clock output.
const GATED: u16 = 15;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Fifo {
    words: VecDeque<u16>,
    last: u16,
}

impl Fifo {
    fn front(&self) -> u16 {
        self.words.front().copied().unwrap_or(self.last)
    }
    fn pop(&mut self) -> u16 {
        if let Some(v) = self.words.pop_front() {
            self.last = v;
        }
        self.last
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Channel {
    comp: [u16; 2],
    cmpld: [u16; 2],
    capt: [Fifo; 2],
    load: u16,
    hold: u16,
    cntr: u16,
    ctrl1: u16,
    ctrl2: u16,
    ctrl3: u16,
    sts: u16,
    intdma: u16,
    ccctrl: u16,
    filt: u16,
    oflag: bool,
    /// Debug mode or a redundancy fault holds the output inactive.
    masked: bool,
    /// Last count direction, for OUTMODE 10.
    down: bool,
    /// Triggered-count mode is counting.
    triggered: bool,
    /// Capture circuit 2 is armed next.
    second: bool,
    /// Tick of the next prescaled count edge, while the prescaler runs.
    next_edge: Option<u64>,
    /// End of the high phase of the gated clock output.
    gate_low: Option<u64>,
    cmpld_request: [bool; 2],
}

impl Channel {
    fn mode(&self) -> u16 {
        self.ctrl1 >> 13
    }
    fn primary(&self) -> usize {
        usize::from(self.ctrl1 >> 8 & 0x1F)
    }
    fn secondary(&self) -> usize {
        usize::from(self.ctrl1 & 0x1F)
    }
    fn outmode(&self) -> u16 {
        self.ctrl2 & 15
    }
    /// Clocks between count edges of the prescaled bus clock.
    fn period(&self) -> Option<u64> {
        let div = 1u64 << self.primary().checked_sub(24)?;
        match self.mode() {
            0 | 4 | 7 => None,
            2 => Some((div / 2).max(1)),
            _ => Some(div),
        }
    }
    /// Which compare registers can match for a count direction.
    fn armed(&self, down: bool) -> [bool; 2] {
        let mode = self.ccctrl >> 8 & 3;
        [0, 1].map(|x| {
            (mode >> x & 1 != 0) == down && (self.outmode() != 4 || self.oflag == (x == 1))
        })
    }
    fn output(&self) -> bool {
        (self.oflag && !self.masked) != (self.ctrl2 & OPS != 0)
    }
    fn capture_enabled(&self, k: usize) -> u16 {
        self.ccctrl >> (4 + 2 * k) & 3
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct Pin {
    external: bool,
    raw: bool,
    level: bool,
    /// When `raw` becomes `level`.
    due: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct State {
    time: Timebase,
    ch: [Channel; CHANNELS],
    pin: [Pin; PINS],
    /// Channel outputs as other channels see them.
    seen: [bool; CHANNELS],
    seen_due: [Option<u64>; CHANNELS],
    enbl: u16,
    dreq: [u16; 4],
    wdto: u32,
    /// Watchdog count left while it is stopped, and its deadline while it runs.
    wd_left: u32,
    wd_due: Option<u64>,
    wd_previous: Option<u16>,
    /// WDF may be cleared.
    wd_released: bool,
    frozen: bool,
    driven: [Option<bool>; CHANNELS],
    triggers: Lines,
    irq: Lines,
    dma: Lines,
}

/// Purpose: One eTimer module with six channels.
/// Assumptions: See the module documentation.
/// Reference: Req: MCU-008, MCU-009, MCU-017, MCU-032, TIME-015, TIME-016,
/// plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug)]
pub struct ETimer {
    watchdog: bool,
    dma_outputs: usize,
    s: State,
}

impl ETimer {
    /// eTimer_0 has the watchdog and four DMA requests, eTimer_1 and eTimer_2 have no watchdog
    /// and two requests.
    pub fn new(watchdog: bool, dma_outputs: usize) -> Self {
        let mut t = ETimer {
            watchdog,
            dma_outputs: dma_outputs.min(4),
            s: State::default(),
        };
        t.clear_registers();
        t
    }

    fn clear_registers(&mut self) {
        let old = std::mem::take(&mut self.s);
        self.s = State {
            time: old.time,
            pin: old.pin,
            driven: old.driven,
            triggers: old.triggers,
            irq: old.irq,
            dma: old.dma,
            enbl: 0x3F,
            wd_released: true,
            ..State::default()
        };
        for ch in &mut self.s.ch {
            ch.ctrl3 = 0x0F00;
        }
    }

    fn enabled(&self, n: usize) -> bool {
        let Some(ch) = self.s.ch.get(n) else {
            return false;
        };
        bit(self.s.enbl.into(), n) && ch.mode() != 0 && !(self.s.frozen && ch.ctrl3 & HALT != 0)
    }

    /// Level of a PRISRC or SECSRC source. The bus clock has no level.
    fn source(&self, src: usize) -> bool {
        match src {
            0..=5 => self.s.pin.get(src).is_some_and(|p| p.level),
            8..=12 => self.s.pin.get(src - 2).is_some_and(|p| p.level),
            16..=21 => self.s.seen.get(src - 16).copied().unwrap_or(false),
            _ => false,
        }
    }
    fn secondary(&self, ch: &Channel) -> bool {
        self.source(ch.secondary()) != (ch.ctrl2 & SIPS != 0)
    }

    /// Direction of the next count of a channel that counts its primary source.
    fn down(&self, ch: &Channel) -> bool {
        let reverse = ch.ctrl1 & DIR != 0;
        if ch.mode() == 5 {
            reverse != self.secondary(ch)
        } else {
            reverse
        }
    }
    /// The gate of the count modes is open.
    fn open(&self, n: usize) -> bool {
        self.enabled(n)
            && self.s.ch.get(n).is_some_and(|ch| match ch.mode() {
                3 => self.secondary(ch),
                6 => ch.triggered,
                _ => true,
            })
    }

    /// Tick of the next count edge that does more than change the counter.
    fn next_action(&self, n: usize) -> Option<u64> {
        let ch = self.s.ch.get(n)?;
        let (edge, period) = (ch.next_edge?, ch.period()?);
        if !self.open(n) {
            return None;
        }
        if ch.outmode() == GATED {
            return Some(edge);
        }
        let down = self.down(ch);
        let distance = |target: u16| {
            if down {
                ch.cntr.wrapping_sub(target)
            } else {
                target.wrapping_sub(ch.cntr)
            }
        };
        let mut counts = distance(if down { 0 } else { 0xFFFF });
        for (x, armed) in ch.armed(down).into_iter().enumerate() {
            if armed {
                counts = counts.min(distance(ch.comp[x]));
            }
        }
        Some(edge.saturating_add(u64::from(counts) * period))
    }

    fn next_tick(&self) -> Option<u64> {
        let s = &self.s;
        let pins = s.pin.iter().map(|p| p.due);
        let gates = s.ch.iter().map(|c| c.gate_low);
        let counts = (0..CHANNELS).map(|n| self.next_action(n));
        pins.chain(gates)
            .chain(counts)
            .chain(s.seen_due)
            .chain([s.wd_due])
            .fold(None, earliest)
    }

    /// Applies the plain counts up to and including tick `t`.
    fn sync(&mut self, t: u64) {
        for n in 0..CHANNELS {
            let open = self.open(n);
            let down = self.s.ch.get(n).is_some_and(|ch| self.down(ch));
            let Some(ch) = self.s.ch.get_mut(n) else {
                continue;
            };
            let (Some(edge), Some(period)) = (ch.next_edge, ch.period()) else {
                continue;
            };
            if edge > t {
                continue;
            }
            let edges = (t - edge) / period + 1;
            ch.next_edge = Some(edge + edges * period);
            if open {
                ch.down = down;
                ch.cntr = if down {
                    ch.cntr.wrapping_sub(edges as u16)
                } else {
                    ch.cntr.wrapping_add(edges as u16)
                };
            }
        }
    }

    fn advance(&mut self, ctx: &Ctx) -> u64 {
        let now = self.s.time.tick(ctx.now());
        if self.s.time.running() {
            while let Some(t) = self.next_tick().filter(|&t| t <= now) {
                if t > 0 {
                    self.sync(t - 1);
                }
                self.step(t);
            }
            self.sync(now);
        }
        now
    }

    fn step(&mut self, t: u64) {
        let mut compares = Vec::new();
        for n in 0..CHANNELS {
            let due = self.s.ch.get(n).is_some_and(|c| c.next_edge == Some(t));
            if due {
                let (open, period) = (self.open(n), self.s.ch[n].period());
                let down = self.down(&self.s.ch[n]);
                self.s.ch[n].next_edge = period.map(|p| t.saturating_add(p));
                if open {
                    self.count(n, down, &mut compares);
                    if self.s.ch[n].oflag && self.s.ch[n].outmode() == GATED {
                        self.s.ch[n].gate_low = period.map(|p| t.saturating_add(p / 2));
                    }
                }
            }
            let ch = &mut self.s.ch[n];
            if ch.gate_low == Some(t) {
                ch.gate_low = None;
                ch.oflag = false;
            }
        }
        // Inputs act after the counts of the same clock.
        let mut changed = Vec::new();
        for (i, pin) in self.s.pin.iter_mut().enumerate() {
            if pin.due.take_if(|d| *d <= t).is_some() && pin.level != pin.raw {
                pin.level = pin.raw;
                changed.push(if i < CHANNELS { i } else { i + 2 });
            }
        }
        for n in 0..CHANNELS {
            if self.s.seen_due[n].take_if(|d| *d <= t).is_some() {
                let level = self.s.ch[n].output();
                if self.s.seen[n] != level {
                    self.s.seen[n] = level;
                    changed.push(16 + n);
                }
            }
        }
        for src in changed {
            self.source_changed(src, &mut compares);
        }
        self.broadcast(compares);
        if self.s.wd_due == Some(t) {
            self.s.wd_due = None;
            self.s.wd_left = 0;
            self.s.wd_released = false;
            self.s.ch[0].sts |= WDF;
        }
        self.settle(t);
    }

    /// One count edge: compare with the value being left, then move on.
    fn count(&mut self, n: usize, down: bool, compares: &mut Vec<(usize, bool)>) {
        let Some(ch) = self.s.ch.get_mut(n) else {
            return;
        };
        ch.down = down;
        let armed = ch.armed(down);
        let hit = [0, 1].map(|x| armed[x] && ch.comp[x] == ch.cntr);
        let mut next = None;
        if hit[0] || hit[1] {
            compares.push((n, down));
            ch.sts |= TCF;
            for (flag, _) in [TCF1, TCF2].into_iter().zip(hit).filter(|(_, hit)| *hit) {
                ch.sts |= flag;
            }
            next = ch.compare_loads(hit);
            if next.is_none() && ch.ctrl1 & LENGTH != 0 {
                next = Some(ch.load);
            }
            let alternate_first = ch.outmode() == 4 && hit[0];
            ch.compare_output(hit);
            if ch.mode() == 6 {
                ch.triggered = false;
            }
            if ch.ctrl1 & ONCE != 0 && !alternate_first {
                ch.ctrl1 &= 0x1FFF;
                ch.next_edge = None;
            }
        } else if ch.outmode() == GATED {
            ch.oflag = true;
        }
        let last = if down { 0 } else { 0xFFFF };
        if next.is_none() && ch.cntr == last {
            ch.sts |= TOF;
            if ch.outmode() == 7 {
                ch.oflag = false;
            }
        }
        let step = if down { 0xFFFF } else { 1 };
        self.set_counter(n, next.unwrap_or(self.s.ch[n].cntr.wrapping_add(step)));
    }

    /// Changes a counter. Channel 0 feeds the watchdog unless it toggles between two values.
    fn set_counter(&mut self, n: usize, value: u16) {
        let old = std::mem::replace(&mut self.s.ch[n].cntr, value);
        if n == 0 && old != value {
            if Some(value) != self.s.wd_previous {
                self.s.wd_left = self.s.wdto;
                self.s.wd_due = None;
            }
            self.s.wd_previous = Some(old);
        }
    }

    /// Sends compare events to cascaded and co-initialized channels.
    fn broadcast(&mut self, mut compares: Vec<(usize, bool)>) {
        let mut cascaded = [false; CHANNELS];
        let mut i = 0;
        while let Some(&(from, down)) = compares.get(i) {
            i += 1;
            for (n, done) in cascaded.iter_mut().enumerate() {
                let ch = &self.s.ch[n];
                if ch.mode() == 7 && ch.primary() == 16 + from && n != from && self.enabled(n) {
                    // A pair is the longest legal cascade; one count per clock ends any loop.
                    if !std::mem::replace(done, true) {
                        let reverse = ch.ctrl1 & DIR != 0;
                        self.count(n, down != reverse, &mut compares);
                    }
                }
            }
        }
        for (from, _) in compares {
            if self.s.ch[from].ctrl2 & MSTR == 0 {
                continue;
            }
            for n in (0..CHANNELS).filter(|&n| n != from) {
                let ch = &mut self.s.ch[n];
                if ch.ctrl2 & COFRC != 0 {
                    ch.oflag = ch.ctrl2 & VAL != 0;
                }
                let value = match ch.ctrl2 >> 8 & 3 {
                    1 => ch.load,
                    2 => ch.cmpld[usize::from(ch.down)],
                    _ => continue,
                };
                self.set_counter(n, value);
            }
        }
    }

    /// An edge on a count or command source.
    fn source_changed(&mut self, src: usize, compares: &mut Vec<(usize, bool)>) {
        let level = self.source(src);
        for n in 0..CHANNELS {
            let ch = &self.s.ch[n];
            let (primary, secondary) = (ch.primary() == src, ch.secondary() == src);
            if !primary && !secondary {
                continue;
            }
            let (mode, invert) = (ch.mode(), ch.ctrl2 & PIPS != 0);
            let rising = level != invert;
            let sec_level = self.secondary(ch);
            if mode == 4 && self.enabled(n) && primary != secondary {
                // Phase A (primary) leads phase B when counting up.
                let a = self.source(ch.primary()) != invert;
                let up = if primary {
                    a != sec_level
                } else {
                    a == sec_level
                };
                let reverse = ch.ctrl1 & DIR != 0;
                self.count(n, up == reverse, compares);
            } else if primary && src != 16 + n && self.open(n) {
                if matches!(mode, 1 | 3 | 5 | 6) && rising || mode == 2 {
                    let down = self.down(&self.s.ch[n]);
                    self.count(n, down, compares);
                } else if self.s.ch[n].outmode() == GATED {
                    self.s.ch[n].oflag = false;
                }
            }
            if secondary {
                self.command_edge(n, sec_level);
            }
        }
    }

    /// An edge of the secondary source after its polarity: flags, trigger and captures.
    fn command_edge(&mut self, n: usize, rising: bool) {
        let enabled = self.enabled(n);
        let ch = &mut self.s.ch[n];
        if enabled {
            ch.sts |= if rising { IEHF } else { IELF };
        }
        if rising {
            if enabled && ch.mode() == 6 {
                ch.triggered = !ch.triggered;
            }
            if matches!(ch.outmode(), 5 | 6) {
                ch.oflag = false;
            }
        }
        if ch.ccctrl & ARM == 0 || !bit(self.s.enbl.into(), n) {
            return;
        }
        let both = ch.capture_enabled(0) != 0 && ch.capture_enabled(1) != 0;
        let mut reload = false;
        for (k, flag) in ICF.into_iter().enumerate() {
            let edges = ch.capture_enabled(k);
            let armed = !both || ch.second == (k == 1);
            if !armed || edges & if rising { 2 } else { 1 } == 0 {
                continue;
            }
            let fifo = &mut ch.capt[k].words;
            if fifo.len() < FIFO_DEPTH {
                fifo.push_back(ch.cntr);
            }
            if fifo.len() > usize::from(ch.ccctrl >> 2 & 3) {
                ch.sts |= flag;
            }
            reload |= bit(ch.ctrl3.into(), 13 + k);
            if both {
                ch.second = k == 0;
            }
            if ch.ccctrl & ONESHOT != 0 && (!both || k == 1) {
                ch.ccctrl &= !ARM;
            }
            // One edge serves one armed circuit.
            if both {
                break;
            }
        }
        if reload {
            let value = ch.load;
            self.set_counter(n, value);
        }
    }

    /// Brings outputs, prescalers and the watchdog in line with the registers at tick `t`.
    fn settle(&mut self, t: u64) {
        for n in 0..CHANNELS {
            let (enabled, open) = (self.enabled(n), self.open(n));
            let ch = &mut self.s.ch[n];
            match ch.outmode() {
                9 => ch.oflag = open,
                10 => ch.oflag = open && !ch.down,
                GATED if !enabled => {
                    ch.oflag = false;
                    ch.gate_low = None;
                }
                _ => {}
            }
            match ch.period().filter(|_| enabled) {
                Some(p) if ch.next_edge.is_none() => ch.next_edge = Some(t.saturating_add(p)),
                Some(_) => {}
                None => ch.next_edge = None,
            }
        }
        for n in 0..CHANNELS {
            let other = self.s.ch[n ^ 1].oflag;
            let ch = &mut self.s.ch[n];
            if ch.ctrl2 & RDNT != 0 && ch.oflag != other {
                ch.sts |= RCF;
            }
            ch.masked = self.s.frozen && ch.ctrl3 & FORCE_LOW != 0 || ch.sts & RCF != 0;
        }
        for n in 0..CHANNELS {
            let out = self.s.ch[n].output();
            if out == self.s.seen[n] {
                self.s.seen_due[n] = None;
            } else if self.s.seen_due[n].is_none() {
                self.s.seen_due[n] = Some(t.saturating_add(1));
            }
        }
        for i in 0..PINS {
            let owner = self.s.ch.get(i).filter(|ch| ch.ctrl2 & OEN != 0);
            let raw = owner.map_or(self.s.pin[i].external, Channel::output);
            // Auxiliary input n shares the filter of channel n.
            let filt = self.s.ch[i % CHANNELS].filt;
            let (count, period) = (u64::from(filt >> 8 & 7), u64::from(filt & 0xFF));
            let latency = match period {
                // A driven pin comes back a clock later, like any registered signal.
                0 => u64::from(owner.is_some()),
                _ => (count + 3) * period + 2,
            };
            let pin = &mut self.s.pin[i];
            if raw != pin.raw {
                pin.raw = raw;
                pin.due = (raw != pin.level).then(|| t.saturating_add(latency));
            }
        }
        let quadrature = self.watchdog && self.s.ch[0].mode() == 4 && self.enabled(0);
        match self.s.wd_due {
            None if quadrature && self.s.wd_left != 0 => {
                self.s.wd_due = Some(t.saturating_add(self.s.wd_left.into()));
            }
            Some(due) if !quadrature => {
                self.s.wd_left = due.saturating_sub(t).try_into().unwrap_or(u32::MAX);
                self.s.wd_due = None;
            }
            _ => {}
        }
    }

    /// DMA request number `src` in the encoding of DREQn.
    fn dma_source(&self, src: usize) -> bool {
        self.s.ch.get(src / 4).is_some_and(|ch| {
            let k = src % 2;
            if src % 4 < 2 {
                bit(ch.intdma.into(), 14 + k) && ch.sts & ICF[k] != 0
            } else {
                ch.cmpld_request[k]
            }
        })
    }

    fn finish(&mut self, t: u64, ctx: &mut Ctx) {
        self.settle(t);
        // Zero-latency pins act within this call.
        self.advance(ctx);
        let mut outputs = 0;
        let mut irq = 0;
        for n in 0..CHANNELS {
            let ch = &self.s.ch[n];
            let out = ch.output();
            outputs |= u32::from(out) << n;
            irq |= u32::from(ch.sts & ch.intdma & 0xFF != 0) << n;
            irq |= u32::from(n == 0 && ch.sts & ch.intdma & WDF != 0) << 6;
            irq |= u32::from(n % 2 == 0 && ch.sts & ch.intdma & RCF != 0) << 7;
            let stopped = ch.ctrl3 & STPEN != 0 && !self.s.time.running();
            let drive = (ch.ctrl2 & OEN != 0 && !stopped).then_some(out);
            if self.s.driven[n] != drive {
                self.s.driven[n] = drive;
                ctx.output(tio(n as u16), drive.map_or(Drive::Released, Drive::strong));
            }
        }
        let mut requests = 0;
        for (i, dreq) in self.s.dreq.iter().enumerate() {
            let on = dreq & 1 << 15 != 0 && self.dma_source(usize::from(dreq & 0x1F));
            requests = with_bit(requests, i, on);
        }
        self.s.triggers.update(outputs, |source, level| {
            ctx.push(Effect::Trigger { source, level });
        });
        self.s
            .irq
            .update(irq, |n, level| ctx.irq(IrqLine(n), level));
        self.s.dma.update(requests, |n, asserted| {
            ctx.push(Effect::DmaRequest {
                line: DmaLine(n),
                asserted,
            });
        });
        let next = self.next_tick();
        self.s.time.arm(next, ctx);
    }

    fn signal(&mut self, port: Port, level: Option<bool>, ctx: &mut Ctx) {
        let t = self.advance(ctx);
        if let (Some(pin), Some(level)) = (self.s.pin.get_mut(usize::from(port.0)), level) {
            pin.external = level;
        }
        self.finish(t, ctx);
    }

    fn peek16(&self, offset: u32) -> Option<u16> {
        let s = &self.s;
        if let Some(ch) = s.ch.get((offset / 0x20) as usize) {
            return Some(match offset % 0x20 {
                0x00 => ch.comp[0],
                0x02 => ch.comp[1],
                0x04 => ch.capt[0].front(),
                0x06 => ch.capt[1].front(),
                0x08 => ch.load,
                0x0A => ch.hold,
                0x0C => ch.cntr,
                0x0E => ch.ctrl1,
                0x10 if self.secondary(ch) => ch.ctrl2 | INPUT,
                0x10 => ch.ctrl2,
                0x12 => {
                    let count = |k: usize| ch.capt[k].words.len() as u16;
                    ch.ctrl3 | count(1) << 5 | count(0) << 2
                }
                0x14 => ch.sts,
                0x16 => ch.intdma,
                0x18 => ch.cmpld[0],
                0x1A => ch.cmpld[1],
                0x1C => ch.ccctrl,
                0x1E => ch.filt,
                _ => return None,
            });
        }
        Some(match offset {
            0x100 if self.watchdog => s.wdto as u16,
            0x102 if self.watchdog => (s.wdto >> 16) as u16,
            0x10C => s.enbl,
            0x110..=0x116 => {
                let n = (offset as usize - 0x110) / 2;
                *s.dreq.get(n).filter(|_| n < self.dma_outputs)?
            }
            _ => return None,
        })
    }

    fn read16(&mut self, offset: u32) -> u16 {
        let value = self.peek16(offset).unwrap_or(0);
        let n = (offset / 0x20) as usize;
        if n < CHANNELS {
            match offset % 0x20 {
                0x04 => return self.s.ch[n].capt[0].pop(),
                0x06 => return self.s.ch[n].capt[1].pop(),
                0x0C => {
                    for ch in &mut self.s.ch {
                        ch.hold = ch.cntr;
                    }
                }
                _ => {}
            }
        }
        value
    }

    /// Refuses reserved encodings of a channel register.
    fn check_write(&self, offset: u32, v: u16) -> Result<(), &'static str> {
        if offset >= 0xC0 {
            return Ok(());
        }
        let ch = &self.s.ch[(offset / 0x20) as usize];
        let reserved = |src: u16| matches!(src, 6 | 7 | 13..=15 | 22 | 23);
        match offset % 0x20 {
            0x0E => {
                let (mode, primary, secondary) = (v >> 13, v >> 8 & 0x1F, v & 0x1F);
                if reserved(primary) || reserved(secondary) || secondary > 23 {
                    Err("eTimer CTRL1 selects a reserved source")
                } else if mode == 7 && !(16..=21).contains(&primary) {
                    Err("eTimer cascade mode without a counter output as primary source")
                } else if mode == 2 && primary == 24 {
                    Err("eTimer edge-count mode with the undivided bus clock")
                } else if mode == 4 && primary >= 24 {
                    Err("eTimer quadrature mode with the bus clock")
                } else if mode != 0 && primary == 24 && ch.outmode() == GATED {
                    Err("eTimer gated output of the undivided bus clock")
                } else {
                    Ok(())
                }
            }
            0x10 if v >> 8 & 3 == 3 => Err("eTimer CTRL2[COINIT] is reserved"),
            0x10 if matches!(v & 15, 11..=14) => Err("eTimer CTRL2[OUTMODE] is reserved"),
            0x10 if v & 15 == GATED && ch.mode() != 0 && ch.primary() == 24 => {
                Err("eTimer gated output of the undivided bus clock")
            }
            0x1C if v >> 13 == 1 || v >> 10 & 7 == 1 => {
                Err("eTimer CCCTRL compare load control is reserved")
            }
            _ => Ok(()),
        }
    }

    fn write16(&mut self, offset: u32, v: u16) {
        let n = (offset / 0x20) as usize;
        if n < CHANNELS {
            if offset % 0x20 == 0x0C {
                self.set_counter(n, v);
                return;
            }
            let released = self.s.wd_released || self.s.ch[n].mode() != 4;
            let ch = &mut self.s.ch[n];
            match offset % 0x20 {
                0x00 => ch.comp[0] = v,
                0x02 => ch.comp[1] = v,
                0x08 => ch.load = v,
                0x0E => {
                    if ch.mode() == 0 || (ch.ctrl1 ^ v) & 0xFF00 != 0 {
                        ch.next_edge = None;
                        ch.triggered = false;
                    }
                    ch.ctrl1 = v;
                    ch.down = v & DIR != 0;
                }
                0x10 => {
                    ch.ctrl2 = v & !(INPUT | FORCE);
                    if v & FORCE != 0 {
                        ch.oflag = v & VAL != 0;
                    }
                }
                0x12 => ch.ctrl3 = v & 0xFF03,
                0x14 => {
                    // A DMA-served capture flag clears only through the DMA.
                    let dma = [0, 1].map(|k| u16::from(bit(ch.intdma.into(), 14 + k)) * ICF[k]);
                    let mut clear = v & !(dma[0] | dma[1]);
                    if !released {
                        clear &= !WDF;
                    }
                    ch.sts &= !clear;
                }
                0x16 => {
                    ch.intdma = v & 0xF3FF;
                    for k in 0..2 {
                        ch.cmpld_request[k] &= bit(v.into(), 12 + k);
                    }
                }
                0x18 | 0x1A => {
                    let k = usize::from(offset % 0x20 == 0x1A);
                    ch.cmpld[k] = v;
                    ch.cmpld_request[k] = false;
                }
                0x1C => {
                    if v & ARM != 0 && ch.ccctrl & ARM == 0 {
                        ch.second = false;
                    }
                    ch.ccctrl = v;
                }
                0x1E => ch.filt = v & 0x7FF,
                _ => {}
            }
            return;
        }
        match offset {
            0x100 | 0x102 => {
                let shift = 8 * (offset - 0x100);
                self.s.wdto = self.s.wdto & !(0xFFFF << shift) | u32::from(v) << shift;
                self.s.wd_released |= v != 0;
                if offset == 0x102 {
                    self.s.wd_left = self.s.wdto;
                    self.s.wd_due = None;
                }
            }
            0x10C => self.s.enbl = v & 0x3F,
            0x110..=0x116 => {
                if let Some(d) = self.s.dreq.get_mut((offset as usize - 0x110) / 2) {
                    *d = v & 0x801F;
                }
            }
            _ => {}
        }
    }

    /// A byte lane is allowed except in the registers marked "not byte accessible".
    fn byte_accessible(offset: u32) -> bool {
        match offset {
            0..0xC0 => matches!(offset % 0x20, 0x0E..=0x17 | 0x1C..=0x1F),
            _ => offset >= 0x10C,
        }
    }
}

impl Channel {
    /// Loads COMP1, COMP2 or the counter from the preload registers. Returns the new count.
    fn compare_loads(&mut self, hit: [bool; 2]) -> Option<u16> {
        let preload = self.cmpld;
        let mut next = None;
        let mut used = [false; 2];
        for x in [1, 0] {
            let control = self.ccctrl >> (10 + 3 * x) & 7;
            if control < 2 || !hit[usize::from(control & 1)] {
                continue;
            }
            let from = match control {
                2 | 3 => 0,
                4 | 5 => 1,
                // CMPLD1 has priority because its turn comes last.
                _ => x,
            };
            used[from] = true;
            if control >= 6 {
                next = Some(preload[from]);
            } else {
                self.comp[x] = preload[from];
            }
        }
        for (k, used) in used.into_iter().enumerate() {
            self.cmpld_request[k] |= used && bit(self.intdma.into(), 12 + k);
        }
        next
    }

    fn compare_output(&mut self, [first, second]: [bool; 2]) {
        self.oflag = match self.outmode() {
            1 => false,
            2 | 7 => true,
            3 | 4 => !self.oflag,
            5 => self.oflag || first,
            6 => self.oflag || second,
            8 if second => false,
            8 if first => true,
            GATED => false,
            _ => self.oflag,
        };
    }
}

impl Peripheral for ETimer {
    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        let t = self.s.time.tick(ctx.now());
        self.clear_registers();
        self.s.time.wake_consumed();
        ctx.cancel(WAKE);
        self.finish(t, ctx);
    }

    fn read(&mut self, offset: u32, width: Width, ctx: &mut Ctx) -> Result<u32, BusError> {
        let deny = || denied(offset, Access::Read, width);
        let t = self.advance(ctx);
        let halves = halves(offset, width).ok_or_else(deny)?;
        if !halves.clone().step_by(2).all(|o| self.peek16(o).is_some()) {
            return Err(deny());
        }
        let mut data = 0;
        if width == Width::Byte {
            if !Self::byte_accessible(halves.start) {
                let what = "byte access to a 16-bit eTimer register";
                return Err(unsupported(offset, Access::Read, width, what));
            }
            data = self.peek(offset, width).unwrap_or(0);
        } else {
            for o in halves.step_by(2) {
                data = data << 16 | u32::from(self.read16(o));
            }
        }
        self.finish(t, ctx);
        Ok(data)
    }

    fn write(
        &mut self,
        offset: u32,
        width: Width,
        data: u32,
        ctx: &mut Ctx,
    ) -> Result<(), BusError> {
        let deny = || denied(offset, Access::Write, width);
        let t = self.advance(ctx);
        let halves = halves(offset, width).ok_or_else(deny)?;
        let mut writes = Vec::with_capacity(2);
        for o in halves.clone().step_by(2) {
            let old = self.peek16(o).ok_or_else(deny)?;
            let v = if width == Width::Byte {
                if !Self::byte_accessible(o) {
                    let what = "byte access to a 16-bit eTimer register";
                    return Err(unsupported(offset, Access::Write, width, what));
                }
                let shift = 8 * (1 - (offset & 1));
                let keep = if o < 0xC0 && o % 0x20 == 0x14 { 0 } else { old };
                keep & !(0xFF << shift) | (data as u16 & 0xFF) << shift
            } else {
                (data >> (8 * (halves.end - 2 - o))) as u16
            };
            if o < 0xC0 && matches!(o % 0x20, 0x04 | 0x06 | 0x0A) {
                return Err(deny());
            }
            self.check_write(o, v)
                .map_err(|what| unsupported(offset, Access::Write, width, what))?;
            writes.push((o, v));
        }
        for (o, v) in writes {
            self.write16(o, v);
        }
        self.finish(t, ctx);
        Ok(())
    }

    /// `None` for the counter of a counting channel, whose value depends on the current time.
    fn peek(&self, offset: u32, width: Width) -> Option<u32> {
        let halves = halves(offset, width)?;
        let running = |o: u32| {
            let n = (o / 0x20) as usize;
            o % 0x20 == 0x0C && self.s.ch.get(n).is_some_and(|c| c.next_edge.is_some())
        };
        let mut data = 0;
        for o in halves.step_by(2) {
            if running(o) {
                return None;
            }
            data = data << 16 | u32::from(self.peek16(o)?);
        }
        if width == Width::Byte {
            data = data >> (8 * (1 - (offset & 1))) & 0xFF;
        }
        Some(data)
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

    fn input(&mut self, port: Port, level: Logic, ctx: &mut Ctx) {
        self.signal(port, level.known(), ctx);
    }
    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        self.signal(Port(sink), Some(level), ctx);
    }

    fn dma_done(&mut self, line: DmaLine, ctx: &mut Ctx) {
        let t = self.advance(ctx);
        if let Some(dreq) = self.s.dreq.get(usize::from(line.0)) {
            let src = usize::from(dreq & 0x1F);
            if let Some(ch) = self.s.ch.get_mut(src / 4) {
                if src % 4 < 2 {
                    ch.sts &= !ICF[src % 2];
                } else {
                    ch.cmpld_request[src % 2] = false;
                }
            }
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
            feature: format!("eTimer {feature}"),
            status,
            note: note.into(),
        };
        use CapabilityStatus::{Modeled, NotApplicable, Partial};
        vec![
            cap("count and output modes", Modeled, "MPC5744PRM 39.4.2"),
            cap(
                "compare preload, cascade and master mode",
                Modeled,
                "MPC5744PRM 39.4.2.9, 39.4.2.14, 39.4.3.4",
            ),
            cap(
                "input capture",
                Partial,
                "MPC5744PRM 39.4.3.3; behavior of a full FIFO is not documented",
            ),
            cap(
                "input filter",
                Partial,
                "Latency from 39.3.16; the phase of the sampling clock is not modeled",
            ),
            cap(
                "watchdog",
                if self.watchdog {
                    Modeled
                } else {
                    NotApplicable
                },
                "MPC5744PRM 39.4.3.5",
            ),
        ]
    }

    fn save(&self) -> Vec<u8> {
        save(&self.s)
    }
    fn load(&mut self, state: &[u8]) -> Result<(), StateError> {
        self.s = load(state)?;
        Ok(())
    }
}

/// Offsets of the 16-bit registers that an access touches.
fn halves(offset: u32, width: Width) -> Option<std::ops::Range<u32>> {
    let len = width.bytes();
    if len > 4 || !offset.is_multiple_of(len) || offset >= 0x118 {
        return None;
    }
    let start = offset & !1;
    Some(start..start + len.max(2))
}
