//! Enhanced modular I/O subsystem (eMIOS), MPC5748G Reference Manual chapter 35.
//!
//! Time is counted in module clocks. Each internal counter is a line from its last turning
//! point, so only compare points, turning points, filter deadlines and delayed outputs are
//! events.
//!
//! Conventions, where the manual leaves room:
//! - A match changes FLAG and the output flip-flop one module clock later (35.6.1.1.8, .9).
//! - A pin edge is recognized 3 module clocks after it plus the filter periods of IF
//!   (Table 35-12 note 1).
//! - The global time base enable input of a module is driven by its own MCR[GTBE].
//! - Channel prescalers restart with the global prescaler, or on the global tick before the
//!   write that enables or changes them.
//! - The FLAG of a channel is also its trigger output to the BCTU.
//! - In OPWMT, address A is register A1 as in 35.6.1.1.12, not A2 as in Table 35-9.
use super::util::{Lines, Timebase, WAKE, bit, denied, earliest, load, save, unsupported};
use crate::{
    Capability, CapabilityStatus, ClockInput, Ctx, DmaLine, Effect, IrqLine, Peripheral, Port,
    ResetKind, StateError, Token,
};
use e200_memory::{Access, BusError, Width};
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;
use sim_nets::{Drive, Logic};

const CHANNELS: usize = 32;
const INPUT_LATENCY: u64 = 3;

/// Pin of channel `n`.
pub const fn pin(n: u16) -> Port {
    Port(n)
}
/// FLAG interrupt of channel `n`; the device joins channels in pairs.
pub const fn irq(n: u16) -> IrqLine {
    IrqLine(n)
}
/// FLAG DMA request of channel `n`; Table 35-4 lists the ones that the device connects.
pub const fn dma(n: u16) -> DmaLine {
    DmaLine(n)
}
/// `Effect::Trigger` source that follows FLAG of channel `n`. The same number is a `trigger`
/// sink that clears the flag, for the clear signal of the BCTU.
pub const fn flag(n: u16) -> u16 {
    n
}
pub const CLOCK: ClockInput = ClockInput(0);

// MCR bits.
const MDIS: u32 = 1 << 30;
const FRZ: u32 = 1 << 29;
const GTBE: u32 = 1 << 28;
const ETB: u32 = 1 << 27;
const GPREN: u32 = 1 << 26;
const MCR_MASK: u32 = MDIS | FRZ | GTBE | GPREN | 0xFF00;
// C bits.
const FREN: u32 = 1 << 31;
const ODIS: u32 = 1 << 30;
const UCPRE: u32 = 3 << 26;
const UCPREN: u32 = 1 << 25;
const DMA: u32 = 1 << 24;
const FCK: u32 = 1 << 18;
const FEN: u32 = 1 << 17;
const FORCMA: u32 = 1 << 13;
const FORCMB: u32 = 1 << 12;
const EDSEL: u32 = 1 << 8;
const EDPOL: u32 = 1 << 7;
const C_MASK: u32 = 0xFF7E_07FF;
// C2 bits.
const UCPRECLK: u32 = 1 << 14;

/// Channel types of Table 35-2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Type {
    X,
    Y,
    G,
    H,
}

/// Operating mode, Table 35-14.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    GpioIn,
    GpioOut,
    Saic,
    Saoc,
    Ipwm,
    Ipm,
    Daoc,
    Mc,
    Mcb,
    Opwfmb,
    Opwmcb,
    Opwmb,
    Opwmt,
}

impl Mode {
    fn decode(code: u32) -> Option<Self> {
        Some(match code & 0x7F {
            0x00 => Mode::GpioIn,
            0x01 => Mode::GpioOut,
            0x02 => Mode::Saic,
            0x03 => Mode::Saoc,
            0x04 => Mode::Ipwm,
            0x05 => Mode::Ipm,
            0x06 | 0x07 => Mode::Daoc,
            0x10..=0x17 => Mode::Mc,
            0x26 => Mode::Opwmt,
            0x50 | 0x51 | 0x54..=0x57 => Mode::Mcb,
            0x58 | 0x5A => Mode::Opwfmb,
            0x5C..=0x5F => Mode::Opwmcb,
            0x60 | 0x62 => Mode::Opwmb,
            _ => return None,
        })
    }
    fn exists(self, ty: Type) -> bool {
        match self {
            Mode::Mc => ty == Type::X,
            Mode::Mcb | Mode::Opwfmb => matches!(ty, Type::X | Type::G),
            Mode::Ipwm | Mode::Ipm | Mode::Daoc => matches!(ty, Type::G | Type::H),
            Mode::Opwmcb => ty == Type::G,
            _ => true,
        }
    }
    fn gpio(self) -> bool {
        matches!(self, Mode::GpioIn | Mode::GpioOut)
    }
    /// Modes whose output flip-flop follows matches.
    fn compares(self) -> bool {
        use Mode::{Daoc, Opwfmb, Opwmb, Opwmcb, Opwmt, Saoc};
        matches!(self, Saoc | Daoc | Opwfmb | Opwmcb | Opwmb | Opwmt)
    }
    /// A2 and B2 move to A1 and B1 at once.
    fn immediate(self) -> bool {
        matches!(self, Mode::Saoc | Mode::Daoc | Mode::Mc)
    }
    /// Output level at mode entry and while the output is disabled, relative to EDPOL.
    fn safe_is_edpol(self) -> bool {
        matches!(self, Mode::Opwfmb | Mode::Opwmb)
    }
}

/// How the internal counter of a channel moves.
#[derive(Clone, Copy, Debug)]
enum Count {
    Off,
    Free,
    Up { low: u16, top: u16, at_start: bool },
    UpDown { low: u16, top: u16 },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Delayed {
    at: u64,
    out: Option<bool>,
    flag: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Channel {
    a1: u16,
    a2: u16,
    b1: u16,
    b2: u16,
    c: u32,
    c2: u32,
    flag: bool,
    ovr: bool,
    ovfl: bool,
    /// Counter value from tick `at` and prescaler pulse `base` on, and the value before it.
    count: u16,
    before: u16,
    at: u64,
    base: u64,
    down: bool,
    /// Last tick at which the counter started a new cycle.
    boundary: Option<u64>,
    /// Tick from which prescaler pulses count.
    origin: u64,
    raw: bool,
    input: bool,
    /// Tick of a pin change that is still in the filter.
    change: Option<u64>,
    out: bool,
    delayed: Option<Delayed>,
    /// A2 or B2 still has to move to A1 or B1.
    fresh: [bool; 2],
    /// DAOC comparators that wait for a match; comparator B in OPWMCB.
    armed: [bool; 2],
    /// First A match of the OPWMCB cycle seen, or B match of the OPWMB cycle, or first capture.
    seen: bool,
    /// IPWM and IPM: B1 is held between reads of A and B.
    locked: bool,
}

impl Channel {
    fn mode(&self) -> Mode {
        Mode::decode(self.c).unwrap_or(Mode::GpioIn)
    }
    fn edpol(&self) -> bool {
        self.c & EDPOL != 0
    }
    /// Mode bit that adds a FLAG on the other match.
    fn both_flags(&self) -> bool {
        self.c & 2 != 0
    }
    fn external_clock(&self) -> bool {
        matches!(self.mode(), Mode::Mc | Mode::Mcb) && self.c & 1 != 0
    }
    fn safe(&self) -> bool {
        self.edpol() == self.mode().safe_is_edpol()
    }
    fn wants_edge(&self, rising: bool) -> bool {
        self.c & EDSEL != 0 || rising == self.edpol()
    }
    fn schedule(&mut self, t: u64, out: Option<bool>, flag: bool) {
        let old = self.delayed.filter(|d| d.at == t + 1);
        self.delayed = Some(Delayed {
            at: t + 1,
            out: out.or(old.and_then(|d| d.out)),
            flag: flag || old.is_some_and(|d| d.flag),
        });
    }
    fn enter_mode(&mut self) {
        self.fresh = [false; 2];
        self.armed = [false; 2];
        self.seen = false;
        self.locked = false;
        self.down = false;
        self.delayed = None;
        self.boundary = None;
        if self.mode().gpio() {
            self.count = 0;
        }
        if self.mode().compares() {
            self.out = self.safe();
        }
    }
    fn capture(&mut self, now: u16, rising: bool, t: u64) {
        match self.mode() {
            Mode::GpioIn if self.c & EDSEL == 0 && self.wants_edge(rising) => {
                self.schedule(t, None, true);
            }
            Mode::Saic if self.wants_edge(rising) => {
                self.a2 = now;
                self.schedule(t, None, true);
            }
            Mode::Ipwm if rising == self.edpol() => {
                self.b2 = now;
                self.seen = true;
            }
            Mode::Ipwm if self.seen => {
                self.a2 = now;
                self.a1 = self.b2;
                if !self.locked {
                    self.b1 = self.b2;
                }
                self.schedule(t, None, true);
            }
            Mode::Ipm if rising == self.edpol() => {
                self.a2 = now;
                if !self.locked {
                    self.b1 = self.b2;
                }
                if self.seen {
                    self.a1 = self.b2;
                    self.schedule(t, None, true);
                }
                self.b2 = now;
                self.seen = true;
            }
            _ => {}
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct State {
    time: Timebase,
    mcr: u32,
    oudis: u32,
    ucdis: u32,
    /// Tick from which global prescaler pulses count.
    origin: u64,
    /// Everything up to this tick has happened.
    done: u64,
    frozen: bool,
    ch: [Channel; CHANNELS],
    driven: u32,
    pins: Lines,
    irq: Lines,
    dma: Lines,
    flags: Lines,
}

/// Purpose: An eMIOS module of the MPC5748G.
/// Assumptions: See the module documentation. Values that the manual calls unpredictable are
/// refused.
/// Reference: Req: MCU-008, MCU-009, MCU-017, MCU-032, TIME-015, TIME-016, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug)]
pub struct Emios {
    /// Types of channels 1 to 7 and of channels 9 to 15.
    types: [Type; 2],
    s: State,
}

impl Emios {
    fn with_types(types: [Type; 2]) -> Self {
        Emios {
            types,
            s: State::default(),
        }
    }
    /// Channel types of eMIOS_0, Table 35-3.
    pub fn emios0() -> Self {
        Self::with_types([Type::G, Type::H])
    }
    pub fn emios1() -> Self {
        Self::with_types([Type::H, Type::H])
    }
    pub fn emios2() -> Self {
        Self::with_types([Type::Y, Type::Y])
    }

    fn channel_type(&self, n: usize) -> Type {
        match n {
            0 | 8 | 16 | 22 | 23 | 24 => Type::X,
            1..=7 => self.types[0],
            9..=15 => self.types[1],
            _ => Type::Y,
        }
    }
    fn has_counter(&self, n: usize) -> bool {
        matches!(self.channel_type(n), Type::X | Type::G)
    }

    fn running(&self, n: usize) -> bool {
        let s = &self.s;
        let frozen = s.frozen && s.mcr & FRZ != 0 && s.ch[n].c & FREN != 0;
        s.mcr & MDIS == 0 && !bit(s.ucdis, n) && !frozen
    }

    fn count(&self, n: usize) -> Count {
        if !self.has_counter(n) {
            return Count::Off;
        }
        let ch = &self.s.ch[n];
        let up_down = ch.c & 4 != 0;
        match ch.mode() {
            Mode::GpioIn | Mode::GpioOut => Count::Off,
            Mode::Mc | Mode::Mcb if up_down => {
                let low = u16::from(ch.mode() == Mode::Mcb);
                let top = ch.a1.max(low + 1);
                Count::UpDown { low, top }
            }
            Mode::Mc => Count::Up {
                low: 0,
                top: ch.a1,
                at_start: ch.c & 2 == 0,
            },
            Mode::Mcb | Mode::Opwfmb => Count::Up {
                low: 1,
                top: if ch.mode() == Mode::Mcb { ch.a1 } else { ch.b1 },
                at_start: false,
            },
            _ => Count::Free,
        }
    }

    /// Period of the global and of the channel prescaler, `None` when stopped.
    fn prescale(&self, n: usize) -> Option<(u64, u64)> {
        let (s, ch) = (&self.s, &self.s.ch[n]);
        let own = u64::from(ch.c2 >> 16 & 0xF) + 1;
        let global = u64::from(s.mcr >> 8 & 0xFF) + 1;
        if ch.c & UCPREN == 0 {
            None
        } else if ch.c2 & UCPRECLK != 0 {
            Some((1, own))
        } else {
            (s.mcr & GPREN != 0).then_some((global, own))
        }
    }
    /// Module clocks for each internal count, `None` while the counter stands.
    fn count_period(&self, n: usize) -> Option<u64> {
        let counts = self.running(n)
            && self.s.mcr & GTBE != 0
            && !self.s.ch[n].external_clock()
            && !matches!(self.count(n), Count::Off);
        let (global, own) = self.prescale(n).filter(|_| counts)?;
        Some(global * own)
    }
    fn pulses(&self, n: usize, t: u64) -> u64 {
        let period = self.count_period(n).unwrap_or(1);
        t.saturating_sub(self.s.ch[n].origin) / period
    }

    fn value(&self, n: usize, t: u64) -> u16 {
        let ch = &self.s.ch[n];
        if self.count_period(n).is_none() {
            return ch.count;
        }
        let moved = self.pulses(n, t).saturating_sub(ch.base) as u16;
        if ch.down {
            ch.count.wrapping_sub(moved)
        } else {
            ch.count.wrapping_add(moved)
        }
    }
    /// Counter value just before tick `t` and at it, and whether a cycle started at `t`.
    fn sample(&self, n: usize, t: u64) -> (u16, u16, bool) {
        let ch = &self.s.ch[n];
        if ch.at == t {
            (ch.before, ch.count, ch.boundary == Some(t))
        } else {
            (self.value(n, t.saturating_sub(1)), self.value(n, t), false)
        }
    }

    /// Tick at which the present straight part of the count ends.
    fn turn(&self, n: usize) -> Option<u64> {
        let period = self.count_period(n)?;
        let ch = &self.s.ch[n];
        let to_wrap = 0x1_0000 - u64::from(ch.count);
        let up = |top: u16| u64::from(top) - u64::from(ch.count);
        let (counts, extra) = match self.count(n) {
            Count::Off => return None,
            Count::Free => (to_wrap, 0),
            // The top value lasts one module clock (Figure 35-45).
            Count::Up { top, at_start, .. } if at_start && ch.count <= top => (up(top), 1),
            Count::Up { top, .. } if ch.count <= top => (up(top) + 1, 0),
            Count::UpDown { low, .. } if ch.down => {
                (u64::from(ch.count.saturating_sub(low)).max(1), 0)
            }
            Count::UpDown { top, .. } if ch.count < top => (up(top), 0),
            Count::Up { .. } | Count::UpDown { .. } => (to_wrap, 0),
        };
        let at = ch.origin + (ch.base + counts) * period + extra;
        Some(at.max(self.s.done + 1))
    }

    /// Next tick at which counter `n` reaches `x`, or leaves it, before its next turn.
    fn crossing(&self, n: usize, x: u16, leaves: bool) -> Option<u64> {
        let period = self.count_period(n)?;
        let ch = &self.s.ch[n];
        let distance = if ch.down {
            ch.count.checked_sub(x)?
        } else {
            x.checked_sub(ch.count)?
        };
        let counts = u64::from(distance) + u64::from(leaves);
        let at = ch.origin + (ch.base + counts) * period;
        (counts > 0 && at > self.s.done).then_some(at)
    }

    /// Channel whose counter is the time base of channel `n`.
    fn bus(&self, n: usize) -> usize {
        let ch = &self.s.ch[n];
        match (ch.mode(), ch.c >> 9 & 3) {
            (Mode::Opwfmb, _) | (_, 3) => n,
            (_, 0) => 23,
            (_, 1) => n & !7,
            _ => 22,
        }
    }

    fn next_match(&self, n: usize) -> Option<u64> {
        let ch = &self.s.ch[n];
        if !self.running(n) {
            return None;
        }
        let bus = self.bus(n);
        let on = |x, leaves| self.crossing(bus, x, leaves);
        match ch.mode() {
            Mode::Saoc => on(ch.a1, false),
            Mode::Daoc => {
                let a = ch.armed[0].then(|| on(ch.a1, false)).flatten();
                earliest(a, ch.armed[1].then(|| on(ch.b1, false)).flatten())
            }
            Mode::Opwfmb | Mode::Opwmb => earliest(on(ch.a1, true), on(ch.b1, true)),
            Mode::Opwmcb => {
                let dead = ch.armed[1].then(|| self.crossing(n, ch.b1, true));
                earliest(on(ch.a1, true), dead.flatten())
            }
            Mode::Opwmt => {
                let edges = earliest(on(ch.a1, false), on(ch.b1, false));
                earliest(edges, on(ch.a2, false))
            }
            _ => None,
        }
    }

    /// Tick at which a waiting pin change passes the filter.
    fn filtered(&self, n: usize) -> Option<u64> {
        let ch = &self.s.ch[n];
        let start = ch.change? + INPUT_LATENCY;
        let periods = match ch.c >> 19 & 0xF {
            0 => 0,
            k => u64::from(k) * 2,
        };
        let at = if periods == 0 || ch.c & FCK != 0 {
            start + periods
        } else if self.s.mcr & GPREN != 0 {
            let (origin, period) = (self.s.origin, u64::from(self.s.mcr >> 8 & 0xFF) + 1);
            origin + (start.saturating_sub(origin) / period + periods) * period
        } else {
            return None;
        };
        Some(at.max(self.s.done + 1))
    }

    fn next_tick(&self) -> Option<u64> {
        if self.s.mcr & MDIS != 0 {
            return None;
        }
        (0..CHANNELS)
            .flat_map(|n| {
                let delayed = self.s.ch[n].delayed.map(|d| d.at.max(self.s.done + 1));
                [self.turn(n), self.next_match(n), self.filtered(n), delayed]
            })
            .fold(None, earliest)
    }

    fn advance(&mut self, ctx: &Ctx) -> u64 {
        let now = self.s.time.tick(ctx.now());
        while let Some(t) = self.next_tick().filter(|&t| t <= now) {
            self.step(t);
            self.s.done = t;
        }
        self.s.done = now;
        now
    }

    fn step(&mut self, t: u64) {
        for n in 0..CHANNELS {
            if let Some(d) = self.s.ch[n].delayed.filter(|d| d.at <= t) {
                self.s.ch[n].delayed = None;
                if let Some(out) = d.out {
                    self.set_out(n, out);
                }
                let ch = &mut self.s.ch[n];
                if d.flag {
                    ch.ovr |= ch.flag;
                    ch.flag = true;
                }
            }
        }
        let mut edges = 0u32;
        for n in 0..CHANNELS {
            if self.turn(n) == Some(t) {
                self.pass_turn(n, t);
            }
            if self.filtered(n) == Some(t) {
                let ch = &mut self.s.ch[n];
                ch.change = None;
                ch.input = ch.raw;
                if self.running(n) {
                    edges |= 1 << n;
                    self.clock_pin(n, t);
                }
            }
        }
        for n in 0..CHANNELS {
            if self.running(n) && self.s.ch[n].mode().compares() {
                self.compare(n, t);
            }
            if bit(edges, n) {
                let now = self.value(self.bus(n), t);
                let rising = self.s.ch[n].input;
                self.s.ch[n].capture(now, rising, t);
            }
        }
        self.disable_outputs(t);
    }

    /// Selected output disable input is on (35.1.4: the flags of channels 8 to 11).
    fn disabled(&self, n: usize) -> bool {
        let ch = &self.s.ch[n];
        let input = 8 + (ch.c >> 28 & 3) as usize;
        ch.c & ODIS != 0 && ch.mode().compares() && self.s.ch[input].flag
    }
    fn set_out(&mut self, n: usize, level: bool) {
        let disabled = self.disabled(n);
        let ch = &mut self.s.ch[n];
        ch.out = if disabled { ch.safe() } else { level };
    }
    fn disable_outputs(&mut self, t: u64) {
        for n in 0..CHANNELS {
            let ch = &self.s.ch[n];
            let safe = ch.safe();
            if ch.out != safe && ch.delayed.is_none() && self.disabled(n) {
                self.s.ch[n].schedule(t, Some(safe), false);
            }
        }
    }

    /// The count reaches the end of its straight part.
    fn pass_turn(&mut self, n: usize, t: u64) {
        let last = self.value(n, t - 1);
        let base = self.pulses(n, t);
        if let Count::Up {
            low,
            top,
            at_start: true,
        } = self.count(n)
            && last == top
        {
            // The count stays at 0 for the next prescaler pulse (Figure 35-45).
            let base = self.pulses(n, t - 1) + 1;
            let ch = &mut self.s.ch[n];
            (ch.before, ch.count, ch.at, ch.base) = (top, low, t, base);
            ch.boundary = Some(t);
            ch.ovr |= ch.flag;
            ch.flag = true;
            return;
        }
        self.s.ch[n].count = last;
        self.s.ch[n].base = base;
        self.count_once(n, t);
    }

    fn clock_pin(&mut self, n: usize, t: u64) {
        let ch = &self.s.ch[n];
        let counts = ch.external_clock() && ch.wants_edge(ch.input);
        if counts && self.s.mcr & GTBE != 0 && self.has_counter(n) {
            self.count_once(n, t);
        }
    }

    /// One count of an internal counter.
    fn count_once(&mut self, n: usize, t: u64) {
        let count = self.count(n);
        let update = !bit(self.s.oudis, n);
        let ch = &mut self.s.ch[n];
        let old = ch.count;
        let (mut new, wrap) = old.overflowing_add(1);
        let (mut before, mut boundary, mut flag) = (old, false, false);
        match count {
            Count::Off | Count::Free => {}
            Count::Up { low, top, at_start } => {
                if at_start && new == top && !wrap {
                    (before, new, boundary, flag) = (top, low, true, true);
                } else if !at_start && old == top {
                    (new, boundary, flag) = (low, true, true);
                } else if wrap {
                    (new, boundary) = (low, true);
                }
            }
            Count::UpDown { low, .. } if ch.down => {
                new = old.saturating_sub(1);
                if new <= low {
                    (new, boundary, flag) = (low, true, ch.both_flags());
                    ch.down = false;
                }
            }
            Count::UpDown { low, top } => {
                if wrap {
                    (new, boundary) = (low, true);
                } else if new == top {
                    (ch.down, flag) = (true, true);
                }
            }
        }
        ch.ovfl |= wrap && !flag;
        (ch.before, ch.count, ch.at) = (before, new, t);
        if boundary {
            ch.boundary = Some(t);
            if ch.mode() == Mode::Mcb && update {
                ch.a1 = ch.a2;
            }
        }
        if flag && matches!(ch.mode(), Mode::Mc | Mode::Mcb) {
            ch.schedule(t, None, true);
        }
    }

    /// Matches of an output mode at tick `t`.
    fn compare(&mut self, n: usize, t: u64) {
        let (before, now, boundary) = self.sample(self.bus(n), t);
        let own = self.sample(n, t);
        let own_base = self.pulses(n, t);
        let update = !bit(self.s.oudis, n);
        let ch = &mut self.s.ch[n];
        let moved = before != now;
        let reaches = |x: u16| moved && now == x;
        let leaves = |x: u16| moved && before == x;
        let (on, both) = (ch.edpol(), ch.both_flags());
        let (mut out, mut flag) = (None, false);
        match ch.mode() {
            Mode::Saoc if reaches(ch.a1) => {
                out = Some(if ch.c & EDSEL != 0 { !ch.out } else { on });
                flag = true;
            }
            Mode::Daoc => {
                if ch.armed[0] && reaches(ch.a1) {
                    ch.armed[0] = false;
                    (out, flag) = (Some(on), ch.c & 1 != 0);
                }
                if ch.armed[1] && reaches(ch.b1) {
                    ch.armed[1] = false;
                    (out, flag) = (Some(!on), true);
                }
            }
            Mode::Opwfmb | Mode::Opwmb => {
                if ch.a1 != 0 && leaves(ch.a1) && !ch.seen {
                    (out, flag) = (Some(on), both);
                }
                if ch.b1 != 0 && leaves(ch.b1) {
                    ch.seen = true;
                    (out, flag) = (Some(!on), true);
                }
                if boundary {
                    ch.seen = false;
                    if update {
                        (ch.a1, ch.b1) = (ch.a2, ch.b2);
                    }
                    if ch.a1 == 0 {
                        out = Some(on);
                        flag |= both;
                    }
                }
            }
            Mode::Opwmcb => {
                let lead = ch.c & 1 != 0;
                let mut dead_time_over = ch.armed[1] && own.0 != own.1 && own.0 == ch.b1;
                if leaves(ch.a1) {
                    // B1 = 1 counts one period from here.
                    (ch.before, ch.count, ch.base, ch.at) = (own.1, 1, own_base, t);
                    let first = !ch.seen;
                    ch.seen = true;
                    ch.armed[1] = first == lead;
                    if ch.armed[1] {
                        dead_time_over = ch.b1 == 0;
                    } else {
                        dead_time_over = false;
                        (out, flag) = (Some(on != lead), lead || both);
                    }
                }
                if dead_time_over {
                    ch.armed[1] = false;
                    (out, flag) = (Some(on == lead), !lead || both);
                }
                if boundary {
                    ch.armed[1] = false;
                    ch.seen = false;
                    if update {
                        (ch.a1, ch.b1) = (ch.a2, ch.b2);
                    }
                }
            }
            Mode::Opwmt => {
                flag = reaches(ch.a2);
                if reaches(ch.a1) {
                    if update {
                        ch.b1 = ch.b2;
                    }
                    out = Some(on);
                }
                if reaches(ch.b1) {
                    out = Some(!on);
                }
            }
            _ => {}
        }
        if out.is_some() || flag {
            ch.schedule(t, out, flag);
        }
    }

    /// Changes the setup at tick `t`; every counter keeps its value.
    fn change(&mut self, t: u64, f: impl FnOnce(&mut State)) {
        let old: Vec<_> = (0..CHANNELS)
            .map(|n| (self.sample(n, t), self.prescale(n)))
            .collect();
        let global = self.s.mcr & (GPREN | 0xFF00);
        for (ch, (sample, _)) in self.s.ch.iter_mut().zip(&old) {
            (ch.before, ch.count, _) = *sample;
            ch.at = t;
        }
        f(&mut self.s);
        if self.s.mcr & (GPREN | 0xFF00) != global {
            self.s.origin = t;
        }
        let restarted = self.s.origin == t;
        for (n, (_, prescale)) in old.into_iter().enumerate() {
            let new = self.prescale(n);
            if let Some((global, _)) = new
                && (new != prescale || restarted && self.s.ch[n].c2 & UCPRECLK == 0)
            {
                let from = if global == 1 { t } else { self.s.origin };
                self.s.ch[n].origin = t - (t - from) % global;
            }
            self.s.ch[n].base = self.pulses(n, t);
            // A counter that already stands at its top turns around.
            if let Count::UpDown { low, top } = self.count(n) {
                let ch = &mut self.s.ch[n];
                if !ch.down && ch.count == top {
                    ch.down = true;
                    ch.schedule(t, None, true);
                } else if ch.count <= low {
                    ch.down = false;
                }
            }
        }
    }

    /// Moves A2 and B2 to A1 and B1 in the modes that do so at once.
    fn transfer(&mut self, n: usize, t: u64) {
        if bit(self.s.oudis, n) || !self.s.ch[n].mode().immediate() {
            return;
        }
        let now = self.value(self.bus(n), t);
        let running = self.running(n);
        let ch = &mut self.s.ch[n];
        let [a, b] = std::mem::take(&mut ch.fresh);
        if a {
            ch.a1 = ch.a2;
        }
        if b && ch.mode() == Mode::Daoc {
            ch.b1 = ch.b2;
        }
        let on = ch.edpol();
        match ch.mode() {
            Mode::Daoc => {
                ch.armed[0] |= a;
                ch.armed[1] |= b;
                let hit_a = running && ch.armed[0] && ch.a1 == now;
                let hit_b = running && ch.armed[1] && ch.b1 == now;
                ch.armed[0] &= !hit_a;
                ch.armed[1] &= !hit_b;
                if hit_a || hit_b {
                    ch.schedule(t, Some(on != hit_b), hit_b || ch.c & 1 != 0);
                }
            }
            Mode::Saoc if a && running && ch.a1 == now => {
                let out = if ch.c & EDSEL != 0 { !ch.out } else { on };
                ch.schedule(t, Some(out), true);
            }
            _ => {}
        }
    }

    fn write_a(&mut self, n: usize, v: u16, t: u64) {
        self.change(t, |s| {
            let ch = &mut s.ch[n];
            match ch.mode() {
                Mode::GpioIn | Mode::GpioOut => (ch.a1, ch.a2) = (v, v),
                Mode::Saic | Mode::Ipwm | Mode::Ipm => {}
                Mode::Opwmt => ch.a1 = v,
                _ => (ch.a2, ch.fresh[0]) = (v, true),
            }
        });
        self.change_transfer(n, t);
    }
    fn write_b(&mut self, n: usize, v: u16, t: u64) {
        let ch = &mut self.s.ch[n];
        match ch.mode() {
            Mode::GpioIn | Mode::GpioOut => (ch.b1, ch.b2) = (v, v),
            Mode::Ipwm | Mode::Ipm => {}
            _ => (ch.b2, ch.fresh[1]) = (v, true),
        }
        self.change_transfer(n, t);
    }
    /// `transfer`, with the counter restarted from its present value for a new top.
    fn change_transfer(&mut self, n: usize, t: u64) {
        self.transfer(n, t);
        self.change(t, |_| {});
    }

    fn write_control(&mut self, n: usize, v: u32, t: u64) {
        self.change(t, |s| {
            let ch = &mut s.ch[n];
            let entered = Mode::decode(v) != Some(ch.mode());
            ch.c = v & C_MASK;
            ch.c2 = ch.c2 & !(3 << 16) | (v & UCPRE) >> 26 << 16;
            if entered {
                ch.enter_mode();
            }
            if ch.mode() == Mode::GpioOut {
                ch.out = ch.edpol();
            }
        });
        let (a, b) = (v & FORCMA != 0, v & FORCMB != 0);
        let ch = &self.s.ch[n];
        if !(a || b) || !ch.mode().compares() {
            return;
        }
        let on = ch.edpol();
        let level = match ch.mode() {
            Mode::Saoc if !a => return,
            Mode::Saoc if ch.c & EDSEL != 0 => !ch.out,
            Mode::Saoc => on,
            Mode::Opwmcb if ch.c & 1 != 0 => on != a,
            _ => on != b,
        };
        self.set_out(n, level);
        match self.s.ch[n].mode() {
            Mode::Opwfmb if b => self.change(t, |s| s.ch[n].count = 1),
            Mode::Opwmt if a && !bit(self.s.oudis, n) => self.s.ch[n].b1 = self.s.ch[n].b2,
            _ => {}
        }
    }

    /// Refuses modes that the channel does not have and values with undefined results.
    fn check(&self, n: usize, reg: u32, v: u32) -> Result<(), &'static str> {
        let ch = &self.s.ch[n];
        let (mode, a, b) = match reg {
            0x00 => (ch.mode(), v as u16, ch.b2),
            0x04 => (ch.mode(), ch.a2, v as u16),
            0x0C => {
                let mode = Mode::decode(v).filter(|m| m.exists(self.channel_type(n)));
                let mode = mode.ok_or("eMIOS mode that this channel does not have")?;
                let own_bus = v >> 9 & 3 == 3 && !mode.gpio();
                if own_bus && !self.has_counter(n) {
                    return Err("eMIOS internal counter bus of a channel without a counter");
                }
                if (v >> 19 & 0xF).count_ones() > 1 {
                    return Err("eMIOS reserved input filter value");
                }
                (mode, ch.a2, ch.b2)
            }
            _ => return Ok(()),
        };
        match mode {
            Mode::Mc if a == 0 => Err("eMIOS MC mode with A = 0"),
            Mode::Mcb if a < 2 => Err("eMIOS MCB mode with A below 2"),
            Mode::Opwfmb if b < 2 => Err("eMIOS OPWFMB mode with B below 2"),
            Mode::Opwmcb if a == 0 => Err("eMIOS OPWMCB mode with A = 0"),
            _ => Ok(()),
        }
    }

    fn finish(&mut self, t: u64, ctx: &mut Ctx) {
        self.disable_outputs(t);
        let s = &mut self.s;
        let (mut irq, mut dma, mut flags, mut levels, mut driven) = (0u32, 0u32, 0u32, 0u32, 0u32);
        for (n, ch) in s.ch.iter().enumerate() {
            flags |= u32::from(ch.flag) << n;
            let request = u32::from(ch.flag && ch.c & FEN != 0) << n;
            if ch.c & DMA != 0 {
                dma |= request;
            } else {
                irq |= request;
            }
            if ch.mode().compares() || ch.mode() == Mode::GpioOut {
                driven |= 1 << n;
                levels |= u32::from(ch.out) << n;
            }
        }
        // A pin that starts or stops driving is announced even at the same level.
        for n in 0..CHANNELS {
            if bit(driven & !s.driven, n) {
                ctx.output(pin(n as u16), Drive::strong(bit(levels, n)));
            } else if bit(s.driven & !driven, n) {
                ctx.output(pin(n as u16), Drive::Released);
            }
        }
        let steady = driven & s.driven;
        s.driven = driven;
        s.pins.update(levels, |n, level| {
            if bit(steady, n.into()) {
                ctx.output(pin(n), Drive::strong(level));
            }
        });
        s.irq.update(irq, |n, level| ctx.irq(IrqLine(n), level));
        s.dma.update(dma, |n, asserted| {
            ctx.push(Effect::DmaRequest {
                line: DmaLine(n),
                asserted,
            });
        });
        s.flags.update(flags, |n, level| {
            ctx.push(Effect::Trigger {
                source: flag(n),
                level,
            });
        });
        let next = self.next_tick();
        self.s.time.arm(next, ctx);
    }

    /// Channel and register offset of a channel address.
    fn split(offset: u32) -> Option<(usize, u32)> {
        let rel = offset.checked_sub(0x20)?;
        let n = (rel / 0x20) as usize;
        (n < CHANNELS).then_some((n, rel % 0x20))
    }

    /// Register value; `t` gives the running counters, which `peek` cannot know.
    fn read32(&self, offset: u32, t: Option<u64>) -> Option<u32> {
        let s = &self.s;
        let Some((n, reg)) = Self::split(offset) else {
            return match offset {
                0x00 => Some(s.mcr),
                0x04 => Some((0..CHANNELS).fold(0, |v, n| v | u32::from(s.ch[n].flag) << n)),
                0x08 => Some(s.oudis),
                0x0C => Some(s.ucdis),
                _ => None,
            };
        };
        let ch = &s.ch[n];
        let mode = ch.mode();
        Some(match reg {
            0x00 if matches!(mode, Mode::Saic | Mode::Ipwm | Mode::Ipm) => ch.a2.into(),
            0x00 => ch.a1.into(),
            0x04 if matches!(mode, Mode::Saic | Mode::Saoc | Mode::Mc | Mode::Mcb) => ch.b2.into(),
            0x04 => ch.b1.into(),
            0x08 if self.has_counter(n) => match t {
                Some(t) => self.value(n, t).into(),
                None if self.count_period(n).is_none() => ch.count.into(),
                None => return None,
            },
            0x0C => ch.c,
            0x10 => {
                u32::from(ch.ovr) << 31
                    | u32::from(ch.ovfl) << 15
                    | u32::from(ch.input) << 2
                    | u32::from(ch.out) << 1
                    | u32::from(ch.flag)
            }
            0x14 if mode.gpio() || mode == Mode::Opwmt => ch.a2.into(),
            0x14 => 0,
            0x18 => ch.c2,
            _ => return None,
        })
    }

    fn write32(&mut self, offset: u32, v: u32, t: u64) {
        let Some((n, reg)) = Self::split(offset) else {
            match offset {
                0x00 => self.change(t, |s| s.mcr = v & MCR_MASK),
                0x08 => {
                    self.s.oudis = v;
                    for n in 0..CHANNELS {
                        self.transfer(n, t);
                    }
                    self.change(t, |_| {});
                }
                0x0C => self.change(t, |s| s.ucdis = v),
                _ => {}
            }
            return;
        };
        match reg {
            0x00 => self.write_a(n, v as u16, t),
            0x04 => self.write_b(n, v as u16, t),
            0x08 if self.s.ch[n].mode().gpio() || !self.running(n) => {
                self.change(t, |s| s.ch[n].count = v as u16);
            }
            0x0C => self.write_control(n, v, t),
            0x10 => {
                let ch = &mut self.s.ch[n];
                ch.flag &= v & 1 == 0;
                ch.ovr &= v & (1 << 31 | 1) == 0;
                ch.ovfl &= v & 1 << 15 == 0;
            }
            0x14 => {
                let ch = &mut self.s.ch[n];
                if ch.mode().gpio() || ch.mode() == Mode::Opwmt {
                    ch.a2 = v as u16;
                }
            }
            0x18 => self.change(t, |s| {
                let ch = &mut s.ch[n];
                ch.c2 = v & (0xF << 16 | UCPRECLK);
                ch.c = ch.c & !UCPRE | (v >> 16 & 3) << 26;
            }),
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
    /// MCR[MDIS] stops the clock of all but three registers.
    fn check_enabled(&self, offset: u32, access: Access, width: Width) -> Result<(), BusError> {
        let word = offset & !3;
        if self.s.mcr & MDIS != 0 && (word == 4 || word >= 0x20) {
            let what = "eMIOS register access while MCR[MDIS] is set";
            return Err(unsupported(offset, access, width, what));
        }
        Ok(())
    }
}

impl Peripheral for Emios {
    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        let t = self.s.time.tick(ctx.now());
        let old = std::mem::take(&mut self.s);
        self.s = State {
            time: old.time,
            done: t,
            driven: old.driven,
            pins: old.pins,
            irq: old.irq,
            dma: old.dma,
            flags: old.flags,
            ..State::default()
        };
        for (new, old) in self.s.ch.iter_mut().zip(&old.ch) {
            (new.raw, new.input) = (old.raw, old.raw);
        }
        self.s.time.wake_consumed();
        ctx.cancel(WAKE);
        self.finish(t, ctx);
    }

    fn read(&mut self, offset: u32, width: Width, ctx: &mut Ctx) -> Result<u32, BusError> {
        self.check_enabled(offset, Access::Read, width)?;
        let t = self.advance(ctx);
        self.finish(t, ctx);
        let deny = || denied(offset, Access::Read, width);
        let (word, shift, mask) = Self::lane(offset, width).ok_or_else(deny)?;
        let value = self.read32(word, Some(t)).ok_or_else(deny)?;
        if let Some((n, reg @ (0x00 | 0x04))) = Self::split(word)
            && matches!(self.s.ch[n].mode(), Mode::Ipwm | Mode::Ipm)
        {
            // Reading A holds the matching B1 until B is read (35.6.1.1.4).
            let ch = &mut self.s.ch[n];
            ch.b1 = ch.a1;
            ch.locked = reg == 0;
        }
        Ok((value & mask) >> shift)
    }

    fn write(
        &mut self,
        offset: u32,
        width: Width,
        data: u32,
        ctx: &mut Ctx,
    ) -> Result<(), BusError> {
        self.check_enabled(offset, Access::Write, width)?;
        let t = self.advance(ctx);
        let deny = || denied(offset, Access::Write, width);
        let (word, shift, mask) = Self::lane(offset, width).ok_or_else(deny)?;
        let old = self.read32(word, Some(t)).ok_or_else(deny)?;
        let split = Self::split(word);
        let keep = if matches!(split, Some((_, 0x10))) {
            0
        } else {
            old
        };
        let v = keep & !mask | data << shift & mask;
        let checked = match split {
            Some((n, reg)) => self.check(n, reg, v),
            None if word == 0 && v & ETB != 0 => Err("eMIOS external time base (MCR[ETB])"),
            None => Ok(()),
        };
        checked.map_err(|what| unsupported(offset, Access::Write, width, what))?;
        self.write32(word, v, t);
        self.finish(t, ctx);
        Ok(())
    }

    fn peek(&self, offset: u32, width: Width) -> Option<u32> {
        let (word, shift, mask) = Self::lane(offset, width)?;
        Some((self.read32(word, None)? & mask) >> shift)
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
        let t = self.advance(ctx);
        if let (Some(level), Some(ch)) = (level.known(), self.s.ch.get_mut(usize::from(port.0)))
            && level != ch.raw
        {
            ch.raw = level;
            // A change back before the filter time leaves nothing to do.
            ch.change = (level != ch.input).then_some(t);
        }
        self.finish(t, ctx);
    }

    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        let t = self.advance(ctx);
        if let Some(ch) = self.s.ch.get_mut(usize::from(sink))
            && level
        {
            (ch.flag, ch.ovr) = (false, false);
        }
        self.finish(t, ctx);
    }

    fn dma_done(&mut self, line: DmaLine, ctx: &mut Ctx) {
        self.trigger(line.0, true, ctx);
    }

    fn freeze(&mut self, frozen: bool, ctx: &mut Ctx) {
        let t = self.advance(ctx);
        self.change(t, |s| s.frozen = frozen);
        self.finish(t, ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        let cap = |feature: &str, status, note: &str| Capability {
            feature: format!("eMIOS {feature}"),
            status,
            note: note.into(),
        };
        use CapabilityStatus::{Modeled, Partial, Unsupported};
        vec![
            cap("modes of Table 35-2", Modeled, "MPC5748GRM 35.6.1.1"),
            cap(
                "input latency",
                Partial,
                "3 clocks plus the filter; the phase of the synchronizer is not modeled",
            ),
            cap(
                "global time base between modules",
                Unsupported,
                "MCR[GTBE] starts only its own module",
            ),
            cap("external time base", Unsupported, "MCR[ETB] is reserved"),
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
