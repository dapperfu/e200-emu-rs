//! Cross-triggering unit, MPC5744P Reference Manual chapter 41.
//!
//! Conventions, where the manual leaves room:
//! - The prescaler restarts with each load of the TGS counter, and the load, the compares and
//!   the commands add no synchronization clocks of their own.
//! - The TGS counter only starts after a master reload (triggered mode) or an event signal
//!   (sequential mode). The compare flags that the manual reports as 1 once the clock is on are
//!   set then.
//! - CTU_ODIS stops every scheduler output, new ADC command lists included. A list that is
//!   already running continues.
//! - A list whose command hits a busy ADC in parallel mode ends there.
//! - LISTCSR addresses count from 0, like the CLCR indexes.
//! - A read of an empty FIFO returns 0. The manual calls such data not valid.
use super::adc::ctu_link;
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

const COMMANDS: u8 = 24;
const FIFO_DEPTH: [usize; 4] = [16, 16, 4, 4];

/// `trigger` sinks, in the order of the TGSISR fields.
pub mod inputs {
    pub const PWM_REL: u16 = 0;
    /// `PWM_ODD` 0 to 3, then `PWM_EVEN` 0 to 3.
    pub const fn pwm_trigger(n: u16) -> u16 {
        1 + n
    }
    pub const fn pwm_x(n: u16) -> u16 {
        9 + n
    }
    pub const ETIMER1: u16 = 13;
    pub const ETIMER2: u16 = 14;
    /// Also the input pin `EXT_IN`.
    pub const EXT: u16 = 15;
}
pub const EXT_IN: Port = Port(0);
pub const EXT_TRG: Port = Port(1);
/// `Effect::Trigger` source of the eTimer`n` pulse, `n` from 1 to 4.
pub const fn etimer_trigger(n: u16) -> u16 {
    n
}
/// `Effect::Trigger` source that follows the pin `EXT_TRG`.
pub const EXT_TRIGGER: u16 = 5;
/// Frame channel of ADC port A (0) or B (1): commands out, results in, see `ctu_link`.
pub const fn adc_port(port: u16) -> u16 {
    port
}
/// Interrupt lines.
pub mod irqs {
    use crate::IrqLine;
    pub const MRS: IrqLine = IrqLine(0);
    pub const fn trigger(n: u16) -> IrqLine {
        IrqLine(1 + n)
    }
    pub const fn fifo(n: u16) -> IrqLine {
        IrqLine(9 + n)
    }
    pub const ADC: IrqLine = IrqLine(13);
    pub const ERROR: IrqLine = IrqLine(14);
}
pub const DMA_MRS: DmaLine = DmaLine(0);
pub const fn dma_fifo(n: u16) -> DmaLine {
    DmaLine(1 + n)
}
pub const CLOCK: ClockInput = ClockInput(0);

// Offsets.
const TGSCR: u32 = 0x04;
const T0CR: u32 = 0x06;
const TGSCCR: u32 = 0x16;
const TGSCRR: u32 = 0x18;
const CLCR: u32 = 0x1C;
const THCR: u32 = 0x24;
const CLR: u32 = 0x2C;
const BUFFERED_END: u32 = 0x5C;
const FIFO_FIRST: u32 = 0x80;
// EFR bits.
const LIST_BE: u16 = 1 << 13;
const ET_OE: u16 = 1 << 11;
const ERRCMP: u16 = 1 << 10;
const T1_OE: u16 = 1 << 6;
const ADC_OE: u16 = 1 << 5;
const TGS_OSM: u16 = 1 << 4;
const MRS_O: u16 = 1 << 3;
const ICE: u16 = 1 << 2;
const SM_TO: u16 = 1 << 1;
const MRS_RE: u16 = 1;
const EFR_MASK: u16 = 0x2FFF;
// IFR bits.
const SERR_A: u16 = 1 << 10;
const ADC_I: u16 = 1 << 9;
const MRS_I: u16 = 1;
// IR bits.
const DMA_DE: u16 = 1 << 3;
const MRS_DMAE: u16 = 1 << 2;
const MRS_IE: u16 = 1 << 1;
const IEE: u16 = 1;
// CR bits.
const ADC_R: u16 = 1 << 7;
const ODIS: u16 = 1 << 6;
const DFE: u16 = 1 << 5;
const CGRE: u16 = 1 << 4;
const FGRE: u16 = 1 << 3;
const MRS_SG: u16 = 1 << 2;
const GRE: u16 = 1 << 1;
const TGSISR_RE: u16 = 1;
// CLR bits.
const CIR: u16 = 1 << 15;
const LC: u16 = 1 << 14;
const CMS: u16 = 1 << 13;
const ST0: u16 = 1 << 9;
const SU: u16 = 1 << 5;
/// Scheduler outputs in a THCR byte.
const SU_ENABLE: u32 = 1 << 6;
const SU_EXT: usize = 5;

/// Bits that hold data at a double-buffered halfword.
fn buffered_mask(offset: u32, value: u16) -> u16 {
    match offset {
        TGSCR => 0x01FF,
        0x1A => 0,
        CLCR..0x24 => 0x1F1F,
        THCR..0x2C => 0x7F7F,
        CLR..BUFFERED_END if value & CMS != 0 => 0xFDEF,
        CLR..BUFFERED_END => 0xFE2F,
        _ => 0xFFFF,
    }
}

/// The registers from TGSISR to CLR_24, by halfword.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Regs(Vec<u16>);

impl Regs {
    fn new() -> Self {
        Regs(vec![0; BUFFERED_END as usize / 2])
    }
    fn half(&self, offset: u32) -> u16 {
        self.0.get(offset as usize / 2).copied().unwrap_or(0)
    }
    fn word(&self, offset: u32) -> u32 {
        u32::from(self.half(offset)) << 16 | u32::from(self.half(offset + 2))
    }
    /// Byte of trigger `n` in a pair of words that start at `offset`.
    fn trigger_byte(&self, offset: u32, n: u32) -> u32 {
        self.word(offset + n / 4 * 4) >> (n % 4 * 8) & 0xFF
    }
    /// Scheduler outputs that trigger `n` starts, 0 when it is off.
    fn outputs(&self, n: u32) -> u32 {
        let b = self.trigger_byte(THCR, n);
        if b & SU_ENABLE != 0 { b & 0x3F } else { 0 }
    }
    fn command(&self, index: u8) -> u16 {
        self.half(CLR + 2 * u32::from(index))
    }
    fn sequential(&self) -> bool {
        self.half(TGSCR) & 1 != 0
    }
}

/// A command that an ADC is converting.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Pending {
    channel: u8,
    fifo: u8,
    since: u64,
    list: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct State {
    time: Timebase,
    buffer: Regs,
    active: Regs,
    fdcr: u16,
    fcr: u16,
    fth: u32,
    overrun: u8,
    efr: u16,
    ifr: u16,
    ir: u16,
    cotr: u16,
    cr: u16,
    dfr: u16,
    exp: [u16; 2],
    cntrng: u16,
    /// LISTCSR.
    list: u32,
    /// Compare matches of the idle counter were flagged.
    clocked: bool,
    /// Tick at which each trigger of this counter run matches.
    due: [Option<u64>; 8],
    stop: Option<u64>,
    /// A control cycle has begun; triggers that have occurred in it.
    cycle: bool,
    fired: u8,
    /// Event signals in this sequential cycle.
    events: u8,
    levels: u32,
    ext_raw: bool,
    ext_change: Option<u64>,
    ext_out: bool,
    ext_low: Option<u64>,
    ext_ready: u64,
    /// Command index of each running list.
    lists: [Option<u8>; 2],
    pending: [Option<Pending>; 2],
    /// A command with CIR set was issued since ADC_I was cleared.
    adc_irq: bool,
    /// Entries in the layout of FRn.
    fifo: [Vec<u32>; 4],
    /// Latched DMA requests: MRS in bit 0, FIFOs above it.
    requests: u32,
    irq: Lines,
    dma: Lines,
}

impl State {
    fn new() -> Self {
        State {
            time: Timebase::default(),
            buffer: Regs::new(),
            active: Regs::new(),
            fdcr: 0x0F00,
            fcr: 0,
            fth: 0,
            overrun: 0,
            efr: 0,
            ifr: 0,
            ir: 0,
            cotr: 0,
            cr: 0,
            dfr: 0,
            exp: [0xFFFF; 2],
            cntrng: 0,
            list: 0,
            clocked: false,
            due: [None; 8],
            stop: None,
            cycle: false,
            fired: 0,
            events: 0,
            levels: 0,
            ext_raw: false,
            ext_change: None,
            ext_out: false,
            ext_low: None,
            ext_ready: 0,
            lists: [None; 2],
            pending: [None; 2],
            adc_irq: false,
            fifo: Default::default(),
            requests: 0,
            irq: Lines::default(),
            dma: Lines::default(),
        }
    }
}

/// Purpose: A CTU of the MPC5744P.
/// Assumptions: See the module documentation. Self-test commands are refused.
/// Reference: Req: MCU-008, MCU-009, MCU-018, MCU-032, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug)]
pub struct Ctu {
    shared: u16,
    s: State,
}

impl Ctu {
    /// `shared`: channels that are one pin on both ADCs, one bit each.
    pub fn new(shared: u16) -> Self {
        Ctu {
            shared,
            s: State::new(),
        }
    }
    /// CTU_0 with ADC_0 and ADC_1; Table 35-1 shares channels 11 to 14.
    pub fn ctu0() -> Self {
        Self::new(0x7800)
    }
    /// CTU_1 with ADC_2 and ADC_3; Table 35-1 shares channels 0 to 2.
    pub fn ctu1() -> Self {
        Self::new(0x0007)
    }

    fn next_tick(&self) -> Option<u64> {
        let s = &self.s;
        s.due
            .into_iter()
            .chain([s.stop, s.ext_change, s.ext_low])
            .fold(None, earliest)
    }

    fn advance(&mut self, ctx: &mut Ctx) -> u64 {
        let now = self.s.time.tick(ctx.now());
        while let Some(t) = self.next_tick().filter(|&t| t <= now) {
            self.step(t, ctx);
        }
        now
    }

    fn step(&mut self, t: u64, ctx: &mut Ctx) {
        let is_due = |at: Option<u64>| at.is_some_and(|at| at <= t);
        if is_due(self.s.ext_low) {
            self.s.ext_low = None;
            self.drive_ext(false, ctx);
        }
        let mut matched = 0;
        for (n, due) in self.s.due.iter_mut().enumerate() {
            if is_due(*due) {
                *due = None;
                matched |= 1 << n;
            }
        }
        if matched != 0 {
            self.fire(matched, t, ctx);
        }
        if is_due(self.s.stop) {
            self.s.stop = None;
            self.s.efr |= ERRCMP;
        }
        if is_due(self.s.ext_change) {
            self.s.ext_change = None;
            self.edge(inputs::EXT, self.s.ext_raw, t);
        }
    }

    /// An input of the TGS changed after its filter.
    fn edge(&mut self, n: u16, level: bool, t: u64) {
        let n = usize::from(n);
        if bit(self.s.levels, n) == level {
            return;
        }
        self.s.levels = with_bit(self.s.levels, n, level);
        let event = 2 * n + usize::from(!level);
        let selected = bit(self.s.active.word(0), event);
        if self.s.active.sequential() {
            let master = usize::from(self.s.active.half(TGSCR) >> 1 & 0x1F);
            if master == event {
                self.master_reload(t);
            }
            // The reload may have changed the mode.
            if selected && self.s.active.sequential() {
                self.event_signal(t);
            }
        } else if selected {
            self.master_reload(t);
        }
    }

    fn master_reload(&mut self, t: u64) {
        let wanted = (0..8)
            .filter(|&n| self.s.active.outputs(n) != 0)
            .fold(0, |m, n| m | 1u8 << n);
        if self.s.cycle && wanted & !self.s.fired != 0 {
            self.s.efr |= MRS_O;
        }
        self.s.ifr |= MRS_I;
        if self.s.cr & GRE != 0 {
            let input_selection = [self.s.active.half(0), self.s.active.half(2)];
            self.s.active = self.s.buffer.clone();
            self.s.active.0[..2].copy_from_slice(&input_selection);
            self.s.cr &= !(GRE | FGRE);
            if self.s.ir & MRS_DMAE != 0 {
                self.s.requests |= 1;
            }
        } else if self.s.cr & FGRE != 0 {
            self.s.efr |= MRS_RE;
        }
        self.s.cycle = true;
        self.s.fired = 0;
        self.s.events = 0;
        self.s.due = [None; 8];
        self.s.stop = None;
        if !self.s.active.sequential() {
            self.start_counter(0xFF, t);
        }
    }

    /// ES in sequential mode: selects the next trigger and reloads the counter.
    fn event_signal(&mut self, t: u64) {
        if !self.s.cycle {
            return;
        }
        let waiting =
            (0..8u32).any(|n| self.s.due[n as usize].is_some() && self.s.active.outputs(n) != 0);
        if waiting {
            self.s.efr |= TGS_OSM;
        }
        self.s.due = [None; 8];
        self.s.stop = None;
        if self.s.events >= 8 {
            self.s.efr |= SM_TO;
            return;
        }
        self.start_counter(1 << self.s.events, t);
        self.s.events += 1;
    }

    fn start_counter(&mut self, triggers: u8, t: u64) {
        let r = &self.s.active;
        let period = u64::from(r.half(TGSCR) >> 6 & 3) + 1;
        let from = r.half(TGSCRR);
        // The stop compare is off in the first count, so equal values run a full turn.
        let stop = u64::from(r.half(TGSCCR).wrapping_sub(from).wrapping_sub(1)) + 1;
        for n in (0..8u32).filter(|&n| bit(triggers.into(), n as usize)) {
            let delay = u64::from(r.half(T0CR + 2 * n).wrapping_sub(from));
            self.s.due[n as usize] = (delay <= stop).then_some(t + delay * period);
        }
        self.s.stop = Some(t + stop * period);
    }

    /// Triggers that occur in the same clock.
    fn fire(&mut self, triggers: u8, t: u64, ctx: &mut Ctx) {
        self.s.fired |= triggers;
        self.s.ifr |= u16::from(triggers) << 1;
        if self.s.cr & ODIS != 0 {
            return;
        }
        for output in 0..=SU_EXT {
            let mut linked = (0..8u32).filter(|&n| {
                bit(triggers.into(), n as usize) && bit(self.s.active.outputs(n), output)
            });
            let (first, second) = (linked.next(), linked.next());
            let Some(n) = first else { continue };
            let overrun = match output {
                0 => ADC_OE,
                SU_EXT => ET_OE,
                k => T1_OE << (k - 1),
            };
            if second.is_some() {
                self.s.efr |= overrun;
            }
            match output {
                0 => self.start_list(self.s.active.trigger_byte(CLCR, n) as u8, t, ctx),
                SU_EXT => self.external_trigger(t, ctx),
                k => {
                    for level in [true, false] {
                        ctx.push(Effect::Trigger {
                            source: etimer_trigger(k as u16),
                            level,
                        });
                    }
                }
            }
        }
    }

    fn external_trigger(&mut self, t: u64, ctx: &mut Ctx) {
        if t < self.s.ext_ready {
            self.s.efr |= ET_OE;
            return;
        }
        self.s.ext_ready = t + u64::from(self.s.cotr).max(1);
        let toggle = self.s.active.half(TGSCR) & 1 << 8 != 0;
        if toggle {
            self.drive_ext(!self.s.ext_out, ctx);
        } else {
            self.drive_ext(true, ctx);
            self.s.ext_low = Some(t + 1);
        }
    }
    fn drive_ext(&mut self, level: bool, ctx: &mut Ctx) {
        if self.s.ext_out != level {
            self.s.ext_out = level;
            ctx.output(EXT_TRG, Drive::strong(level));
            ctx.push(Effect::Trigger {
                source: EXT_TRIGGER,
                level,
            });
        }
    }

    fn start_list(&mut self, index: u8, t: u64, ctx: &mut Ctx) {
        let parallel = self.s.list & 1 != 0;
        let slot = match self.s.lists {
            [None, None] => 0,
            [Some(_), None] if parallel => 1,
            [None, Some(_)] if parallel => 0,
            _ => {
                self.s.efr |= ADC_OE;
                return;
            }
        };
        self.s.lists[slot] = Some(index);
        self.issue(slot, index, t, ctx);
    }

    fn issue(&mut self, slot: usize, index: u8, t: u64, ctx: &mut Ctx) {
        let c = self.s.active.command(index);
        let (a, b) = ((c & 0xF) as u8, (c >> 5 & 0xF) as u8);
        let channels = match c & (CMS | SU) {
            0 => [Some(a), None],
            SU => [None, Some(a)],
            _ => [Some(a), Some(b)],
        };
        let conflict = (0..2).any(|p| channels[p].is_some() && self.s.pending[p].is_some());
        if conflict {
            self.s.efr |= LIST_BE;
            self.s.list &= 1;
            for (k, shift) in [(0, 16), (1, 24)] {
                self.s.list |= u32::from(self.s.lists[k].unwrap_or(0)) << shift;
            }
            self.s.list |= 1 << (23 + 8 * slot);
            self.s.lists[slot] = None;
            return;
        }
        self.s.ifr |= ADC_I;
        self.s.adc_irq |= c & CIR != 0;
        for (p, channel) in channels.into_iter().enumerate() {
            let Some(channel) = channel else { continue };
            self.s.pending[p] = Some(Pending {
                channel,
                fifo: (c >> 10 & 3) as u8,
                since: t,
                list: slot as u8,
            });
            ctx.push(Effect::Frame {
                channel: adc_port(p as u16),
                bytes: vec![channel],
            });
        }
        if let [Some(x), Some(y)] = self.s.pending
            && x.channel == y.channel
            && bit(self.shared.into(), x.channel.into())
        {
            self.s.efr |= ICE;
        }
    }

    fn result(&mut self, port: usize, code: u16, t: u64, ctx: &mut Ctx) {
        let Some(p) = self.s.pending[port].take() else {
            return;
        };
        let fifo = usize::from(p.fifo);
        if self.s.fifo[fifo].len() < FIFO_DEPTH[fifo] {
            let entry =
                u32::from(port == 0) << 20 | u32::from(p.channel) << 16 | u32::from(code & 0xFFF);
            self.s.fifo[fifo].push(entry);
        } else {
            self.s.overrun |= 1 << fifo;
        }
        let ignore = u64::from(self.s.cntrng);
        let expected = u64::from(self.s.exp[port]);
        if bit(self.s.ir.into(), 4 + port) && (t - p.since) & !ignore != expected & !ignore {
            self.s.ifr |= SERR_A << port;
        }
        let same_list = |q: Option<Pending>| q.is_some_and(|q| q.list == p.list);
        if self.s.pending.into_iter().any(same_list) {
            return;
        }
        let slot = usize::from(p.list & 1);
        let Some(index) = self.s.lists[slot] else {
            return;
        };
        let next = (index + 1) % COMMANDS;
        if self.s.active.command(next) & LC != 0 {
            self.s.lists[slot] = None;
        } else {
            self.s.lists[slot] = Some(next);
            self.issue(slot, next, t, ctx);
        }
    }

    /// FST nibble of one FIFO: overrun, overflow, empty, full.
    fn fifo_flags(&self, n: usize) -> u16 {
        let len = self.s.fifo[n].len();
        u16::from(bit(self.s.overrun.into(), n)) << 3
            | u16::from(self.over_threshold(n)) << 2
            | u16::from(len == 0) << 1
            | u16::from(len >= FIFO_DEPTH[n])
    }
    fn over_threshold(&self, n: usize) -> bool {
        self.s.fifo[n].len() > (self.s.fth >> (8 * n) & 0xFF) as usize
    }

    fn finish(&mut self, ctx: &mut Ctx) {
        if self.s.time.running() && !self.s.clocked {
            self.s.clocked = true;
            self.s.efr |= ERRCMP;
            self.s.ifr |= 0xFF << 1;
        }
        let s = &self.s;
        let mut irq = u32::from(s.ifr & MRS_I != 0 && s.ir & MRS_IE != 0);
        irq |= u32::from(s.ifr >> 1 & s.ir >> 8 & 0xFF) << 1;
        irq |= u32::from(s.adc_irq) << 13;
        let error = s.efr != 0 || s.ifr & (3 * SERR_A) != 0;
        irq |= u32::from(error && s.ir & IEE != 0) << 14;
        let mut requests = s.requests & 1;
        for n in 0..4 {
            if self.fifo_flags(n) & s.fcr >> (4 * n) != 0 {
                irq |= 1 << (9 + n);
            }
            let held = bit(s.requests, n + 1) || self.over_threshold(n);
            if bit(s.fdcr.into(), n) && held {
                requests |= 2 << n;
            }
        }
        self.s.requests = requests;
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

    fn peek16(&self, offset: u32) -> u16 {
        let s = &self.s;
        match offset {
            0..BUFFERED_END => s.buffer.half(offset),
            0x6C => s.fdcr,
            0x72 => s.fcr,
            0x74 => (s.fth >> 16) as u16,
            0x76 => s.fth as u16,
            0x7E => (0..4).fold(0, |v, n| v | self.fifo_flags(n) << (4 * n)),
            0xC0 => s.efr,
            0xC2 => s.ifr,
            0xC4 => s.ir,
            0xC6 => s.cotr,
            0xC8 => s.cr,
            0xCA => s.dfr,
            0xCC | 0xCE => s.exp[usize::from(offset == 0xCE)],
            0xD0 => s.cntrng,
            0xD4 => (s.list >> 16) as u16,
            0xD6 => s.list as u16,
            // Reserved addresses do not give a bus error (41.7.2).
            _ => {
                let n = (offset & 0xC) as usize / 4;
                let entry = s.fifo[n].first().copied().unwrap_or(0);
                match offset {
                    FIFO_FIRST..0x90 if offset & 2 == 0 => (entry >> 16) as u16,
                    0xA0..0xB0 if offset & 2 == 0 => (entry >> 16) as u16,
                    FIFO_FIRST..0x90 => entry as u16,
                    0xA0..0xB0 => (entry as u16) << 3,
                    _ => 0,
                }
            }
        }
    }

    /// Writes the bits of `mask` in one halfword.
    fn write16(&mut self, offset: u32, v: u16, mask: u16, t: u64, ctx: &mut Ctx) {
        let s = &mut self.s;
        let set = |old: u16, field: u16| (old & !mask | v & mask) & field;
        match offset {
            0..BUFFERED_END => {
                let new = set(s.buffer.half(offset), 0xFFFF);
                if let Some(r) = s.buffer.0.get_mut(offset as usize / 2) {
                    *r = new & buffered_mask(offset, new);
                }
                if offset >= TGSCR {
                    s.cr |= FGRE;
                }
            }
            0x6C => {
                let keep = s.fdcr & 0xFFF0 & !(v & mask);
                s.fdcr = keep | set(s.fdcr, 0xF);
            }
            0x72 => s.fcr = set(s.fcr, 0xFFFF),
            0x74 => s.fth = s.fth & 0xFFFF | u32::from(set((s.fth >> 16) as u16, 0xFFFF)) << 16,
            0x76 => s.fth = s.fth & 0xFFFF_0000 | u32::from(set(s.fth as u16, 0xFFFF)),
            0x7E => {
                for n in 0..4 {
                    if bit((v & mask).into(), 4 * n + 3) {
                        s.overrun &= !(1 << n);
                    }
                }
            }
            0xC0 => {
                s.efr &= !(v & mask & EFR_MASK);
                if s.efr & LIST_BE == 0 {
                    s.list &= !(1 << 31 | 1 << 23);
                }
            }
            0xC2 => {
                s.ifr &= !(v & mask);
                s.adc_irq &= s.ifr & ADC_I != 0;
            }
            0xC4 => s.ir = set(s.ir, 0xFF3F),
            0xC6 => s.cotr = set(s.cotr, 0xFF),
            0xC8 => self.control(v & mask, mask, t, ctx),
            0xCA => s.dfr = set(s.dfr, 0xFF),
            0xCC | 0xCE => {
                let e = &mut s.exp[usize::from(offset == 0xCE)];
                *e = set(*e, 0xFFFF);
            }
            0xD0 => s.cntrng = set(s.cntrng, 0xFF),
            0xD6 => s.list = s.list & !1 | u32::from(set(s.list as u16, 1)),
            _ => {}
        }
    }

    fn control(&mut self, v: u16, mask: u16, t: u64, ctx: &mut Ctx) {
        let s = &mut self.s;
        s.cr = s.cr & !(mask & (ODIS | DFE)) | v & (ODIS | DFE | GRE);
        if v & CGRE != 0 {
            s.cr &= !GRE;
        }
        if v & ADC_R != 0 {
            s.lists = [None; 2];
            s.pending = [None; 2];
        }
        if v & MRS_SG != 0 {
            self.master_reload(t);
        }
        if v & TGSISR_RE != 0 {
            for i in 0..2 {
                self.s.active.0[i] = self.s.buffer.0[i];
            }
        }
        if v >> 8 != 0 {
            self.fire((v >> 8) as u8, t, ctx);
        }
    }

    /// Refuses values that select what does not exist or is not modeled.
    fn check(&self, offset: u32, value: u16) -> Result<(), &'static str> {
        match offset {
            CLCR..THCR if value & 0x1F >= 24 || value >> 8 & 0x1F >= 24 => {
                Err("CTU command index above 23")
            }
            CLR..BUFFERED_END if value & ST0 != 0 => Err("CTU self-test command"),
            CLR..BUFFERED_END if value >> 10 & 7 > 3 => Err("CTU FIFO above 3"),
            _ => Ok(()),
        }
    }

    fn ext_input(&mut self, level: bool, t: u64) {
        if level == self.s.ext_raw {
            return;
        }
        self.s.ext_raw = level;
        let filter = if self.s.cr & DFE != 0 {
            self.s.dfr & 0xFF
        } else {
            0
        };
        let settled = bit(self.s.levels, inputs::EXT.into()) == level;
        self.s.ext_change = (!settled).then_some(t + u64::from(filter));
    }

    /// The two halfwords of an access with their data and masks.
    fn lanes(offset: u32, width: Width, data: u32) -> Option<[(u32, u16, u16); 2]> {
        let len = width.bytes();
        (len <= 4 && offset.is_multiple_of(len)).then(|| {
            let shift = 8 * (4 - len - (offset & 3));
            let mask = (u32::MAX >> (32 - 8 * len)) << shift;
            let (v, at) = (data << shift, offset & !3);
            [
                (at, (v >> 16) as u16, (mask >> 16) as u16),
                (at + 2, v as u16, mask as u16),
            ]
        })
    }
}

impl Peripheral for Ctu {
    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        let old = std::mem::replace(&mut self.s, State::new());
        self.s.time = old.time;
        self.s.levels = old.levels;
        self.s.ext_raw = old.ext_raw;
        self.s.irq = old.irq;
        self.s.dma = old.dma;
        self.s.ext_out = old.ext_out;
        self.drive_ext(false, ctx);
        self.s.time.wake_consumed();
        ctx.cancel(WAKE);
        self.finish(ctx);
    }

    fn read(&mut self, offset: u32, width: Width, ctx: &mut Ctx) -> Result<u32, BusError> {
        self.advance(ctx);
        let value = self.peek(offset, width);
        if value.is_some() && matches!(offset, FIFO_FIRST..0x90 | 0xA0..0xB0) {
            let fifo = &mut self.s.fifo[(offset & 0xC) as usize / 4];
            if !fifo.is_empty() {
                fifo.remove(0);
            }
        }
        self.finish(ctx);
        value.ok_or_else(|| denied(offset, Access::Read, width))
    }

    fn write(
        &mut self,
        offset: u32,
        width: Width,
        data: u32,
        ctx: &mut Ctx,
    ) -> Result<(), BusError> {
        let lanes =
            Self::lanes(offset, width, data).ok_or_else(|| denied(offset, Access::Write, width))?;
        let written = lanes.into_iter().filter(|(_, _, mask)| *mask != 0);
        for (at, v, mask) in written.clone() {
            self.check(at, self.peek16(at) & !mask | v & mask)
                .map_err(|what| unsupported(offset, Access::Write, width, what))?;
        }
        let t = self.advance(ctx);
        for (at, v, mask) in written {
            self.write16(at, v, mask, t, ctx);
        }
        self.advance(ctx);
        self.finish(ctx);
        Ok(())
    }

    fn peek(&self, offset: u32, width: Width) -> Option<u32> {
        let [(at, _, hi), (_, _, lo)] = Self::lanes(offset, width, 0)?;
        let mask = u32::from(hi) << 16 | u32::from(lo);
        let word = u32::from(self.peek16(at)) << 16 | u32::from(self.peek16(at + 2));
        Some((word & mask) >> mask.trailing_zeros())
    }

    fn event(&mut self, token: Token, ctx: &mut Ctx) {
        if token == WAKE {
            self.s.time.wake_consumed();
            self.advance(ctx);
            self.finish(ctx);
        }
    }

    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        if input == CLOCK {
            self.advance(ctx);
            self.s.time.set_rate(ctx.now(), rate);
            self.finish(ctx);
        }
    }

    fn input(&mut self, port: Port, level: Logic, ctx: &mut Ctx) {
        if port == EXT_IN
            && let Some(level) = level.known()
        {
            self.trigger(inputs::EXT, level, ctx);
        }
    }

    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        let t = self.advance(ctx);
        match sink {
            inputs::EXT => self.ext_input(level, t),
            0..inputs::EXT => self.edge(sink, level, t),
            _ => {}
        }
        self.advance(ctx);
        self.finish(ctx);
    }

    fn dma_done(&mut self, line: DmaLine, ctx: &mut Ctx) {
        self.advance(ctx);
        if line.0 < 5 {
            self.s.requests &= !(1 << line.0);
        }
        if line == DMA_MRS && self.s.ir & DMA_DE != 0 {
            self.s.cr |= GRE;
        }
        self.finish(ctx);
    }

    fn frame(&mut self, channel: u16, bytes: &[u8], ctx: &mut Ctx) {
        let t = self.advance(ctx);
        if let (0..=1, Some((_, code))) = (channel, ctu_link::parse_result(bytes)) {
            self.result(channel.into(), code, t, ctx);
        }
        self.finish(ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        let cap = |feature: &str, status, note: &str| Capability {
            feature: format!("CTU {feature}"),
            status,
            note: note.into(),
        };
        use CapabilityStatus::{Modeled, Partial, Unsupported};
        vec![
            cap("trigger generator and reload", Modeled, "MPC5744PRM 41.6"),
            cap(
                "command lists and FIFOs",
                Modeled,
                "MPC5744PRM 41.6.6 to 41.6.9",
            ),
            cap(
                "trigger latency",
                Partial,
                "synchronization clocks are not stated in the manual and not added",
            ),
            cap(
                "self-test commands",
                Unsupported,
                "refused with a bus error",
            ),
        ]
    }

    fn save(&self) -> Vec<u8> {
        save(&self.s)
    }
    fn load(&mut self, state: &[u8]) -> Result<(), StateError> {
        let s: State = load(state)?;
        let len = BUFFERED_END as usize / 2;
        if s.buffer.0.len() != len || s.active.0.len() != len {
            return Err(StateError("wrong number of CTU registers".into()));
        }
        self.s = s;
        Ok(())
    }
}
