//! Enhanced DMA controller (eDMA) with 32 channels, as in the MPC5744P and MPC5748G.
//!
//! Wiring for the device: `trigger(channel, level)` is the hardware request of a channel and
//! normally comes from [`super::dmamux::DmaMux`]. `Effect::Trigger { source: channel }` pulses
//! when a hardware-requested minor loop has finished.

use super::regs::{Fault, merge, set_irq, unsupported, word_registers};
use crate::{
    Capability, CapabilityStatus, ClockInput, Ctx, Effect, IrqLine, Peripheral, ResetKind, Token,
};
use e200_memory::{BusError, Width};
use serde::{Deserialize, Serialize};
use sim_kernel::{Rate, TickClock};

/// System bus clock.
pub const CLOCK_BUS: ClockInput = ClockInput(0);
/// Completion interrupts: this line plus the channel number.
pub const IRQ_CHANNEL: IrqLine = IrqLine(0);
/// Combined error interrupt.
pub const IRQ_ERROR: IrqLine = IrqLine(32);

const T_STEP: Token = Token(0);
const CHANNELS: usize = 32;

const CX: u32 = 1 << 17;
const ECX: u32 = 1 << 16;
const EMLM: u32 = 1 << 7;
const CLM: u32 = 1 << 6;
const HALT: u32 = 1 << 5;
const HOE: u32 = 1 << 4;
const ERGA: u32 = 1 << 3;
const ERCA: u32 = 1 << 2;
const EDBG: u32 = 1 << 1;
const CR_WRITABLE: u32 = 0x500 | EMLM | CLM | HALT | HOE | ERGA | ERCA | EDBG;

const VLD: u32 = 1 << 31;
const ES_ECX: u32 = 1 << 16;
const GPE: u32 = 1 << 15;
const CPE: u32 = 1 << 14;
const SAE: u32 = 1 << 7;
const SOE: u32 = 1 << 6;
const DAE: u32 = 1 << 5;
const DOE: u32 = 1 << 4;
const NCE: u32 = 1 << 3;
const SGE: u32 = 1 << 2;
const SBE: u32 = 1 << 1;
const DBE: u32 = 1;

const ECP: u8 = 0x80;
const DPA: u8 = 0x40;

// TCD words
const SADDR: usize = 0;
const ATTR_SOFF: usize = 1;
const NBYTES: usize = 2;
const SLAST: usize = 3;
const DADDR: usize = 4;
const CITER_DOFF: usize = 5;
const DLAST_SGA: usize = 6;
const BITER_CSR: usize = 7;

// TCD word 7
const DONE: u32 = 1 << 7;
const ACTIVE: u32 = 1 << 6;
const MAJORELINK: u32 = 1 << 5;
const ESG: u32 = 1 << 4;
const DREQ: u32 = 1 << 3;
const INTHALF: u32 = 1 << 2;
const INTMAJOR: u32 = 1 << 1;
const START: u32 = 1;

// Cycle counts of RM 22.4.4.2 and 22.4.4.3.
const ARBITRATION: u64 = 2;
const REQUEST_REGISTER: u64 = 1;
const ENTRY: u64 = 4;
const EXIT: u64 = 3;
const LINK_DELAY: u64 = 2;

type Tcd = [u32; 8];

/// Transfer size in bytes, `None` for a reserved code.
fn size(code: u32) -> Option<u8> {
    match code & 7 {
        c @ 0..=3 => Some(1 << c),
        5 => Some(32),
        _ => None,
    }
}

/// Signed 16-bit field in the low half of a TCD word.
fn offset(word: u32) -> u32 {
    word as u16 as i16 as u32
}

/// Next address with the modulo feature: only the low `modulo` bits may change.
fn step(addr: u32, offset: u32, modulo: u32) -> u32 {
    let next = addr.wrapping_add(offset);
    match modulo & 31 {
        0 => next,
        m => merge(addr, next, (1 << m) - 1),
    }
}

/// Iteration count of a CITER or BITER half word.
fn count(iter: u32) -> u32 {
    iter & if iter & 0x8000 != 0 { 0x1FF } else { 0x7FFF }
}

/// The channel being executed: the internal register file of the engine.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Run {
    ch: u8,
    /// The channel had a hardware request when it was selected.
    hardware: bool,
    saddr: u32,
    daddr: u32,
    left: u64,
    ssize: u8,
    dsize: u8,
    data: [u8; 32],
    /// Bytes read and written in the current read/write sequence.
    filled: u8,
    drained: u8,
    first: bool,
    /// ES bits of an error met during execution.
    fault: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    Idle,
    /// Selection at the due time. The channel skips arbitration in continuous link mode.
    Arbitrate(Option<u8>),
    Entry,
    /// The next bus access at the due time.
    Access,
    Exit,
    /// Fetch of a descriptor, with the number of 64-bit beats done.
    Gather(u8),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct State {
    clock: Option<TickClock>,
    cr: u32,
    es: u32,
    erq: u32,
    eei: u32,
    int: u32,
    err: u32,
    priority: Vec<u8>,
    tcd: Vec<Tcd>,
    requests: u32,
    frozen: bool,
    phase: Phase,
    /// Tick of the next step, or the ticks that remain while the clock is off.
    due: Option<u64>,
    /// Outstanding bus access and the first tick at which it may end.
    bus: Option<(u32, u64)>,
    next_id: u32,
    run: Option<Run>,
    preempted: Option<Run>,
    gathered: Tcd,
    last_group: u8,
    last_channel: [u8; 2],
    irqs: u64,
}

impl State {
    fn new() -> Self {
        State {
            clock: None,
            cr: 0x400,
            es: 0,
            erq: 0,
            eei: 0,
            int: 0,
            err: 0,
            priority: (0..CHANNELS as u8).map(|c| c & 15).collect(),
            tcd: vec![[0; 8]; CHANNELS],
            requests: 0,
            frozen: false,
            phase: Phase::Idle,
            due: None,
            bus: None,
            next_id: 0,
            run: None,
            preempted: None,
            gathered: [0; 8],
            last_group: 0,
            last_channel: [0; 2],
            irqs: 0,
        }
    }
}

/// Purpose: moves data between memory and peripherals without the core.
/// Rationale: the example firmware feeds serial ports and converters by DMA.
/// Assumptions: a bus access takes one cycle plus the wait states that the device adds through
/// the time of `bus_complete`; resuming a preempted channel costs no extra cycle; data of a
/// failed read is zero.
/// Constraints: master ID replication and ECC of the descriptor memory are not modeled.
/// Reference: Req: MCU-029, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Debug)]
pub struct Edma {
    st: State,
}

impl Default for Edma {
    fn default() -> Self {
        Self::new()
    }
}

impl Edma {
    pub fn new() -> Self {
        Edma { st: State::new() }
    }

    fn valid(&self, s: &State) -> bool {
        let run_ok = |r: &Option<Run>| {
            r.as_ref().is_none_or(|r| {
                let sizes = [r.ssize, r.dsize];
                usize::from(r.ch) < CHANNELS
                    && sizes.iter().all(|s| [1, 2, 4, 8, 32].contains(s))
                    && r.filled <= 32
                    && r.drained <= 32
            })
        };
        s.priority.len() == CHANNELS
            && s.tcd.len() == CHANNELS
            && s.last_group < 2
            && s.last_channel.iter().all(|&c| c < 16)
            && run_ok(&s.run)
            && run_ok(&s.preempted)
    }

    fn tcd(&self, ch: u8) -> &Tcd {
        &self.st.tcd[usize::from(ch) % CHANNELS]
    }
    fn tcd_mut(&mut self, ch: u8) -> &mut Tcd {
        &mut self.st.tcd[usize::from(ch) % CHANNELS]
    }

    fn starts(&self) -> u32 {
        let bits = self.st.tcd.iter().enumerate();
        bits.fold(0, |m, (c, t)| m | (t[BITER_CSR] & START) << c)
    }
    fn hardware(&self) -> u32 {
        self.st.requests & self.st.erq
    }
    fn halted(&self) -> bool {
        self.st.cr & HALT != 0 || (self.st.frozen && self.st.cr & EDBG != 0)
    }

    /// First clock edge at or after now.
    fn tick(&self, ctx: &Ctx) -> u64 {
        let Some(clock) = &self.st.clock else {
            return 0;
        };
        let n = clock.ticks_at(ctx.now());
        match clock.edge(n) {
            Ok(t) if t < ctx.now() => n.saturating_add(1),
            _ => n,
        }
    }

    fn enter(&mut self, phase: Phase, cycles: u64, ctx: &mut Ctx) {
        self.st.phase = phase;
        let base = self.tick(ctx);
        self.set_due(base.saturating_add(cycles), ctx);
    }

    fn set_due(&mut self, tick: u64, ctx: &mut Ctx) {
        self.st.due = Some(tick);
        if let Some(Ok(at)) = self.st.clock.as_ref().map(|c| c.edge(tick)) {
            ctx.schedule(at.max(ctx.now()), T_STEP);
        }
    }

    /// Starts arbitration when the engine is idle and a channel wants service.
    fn kick(&mut self, ctx: &mut Ctx) {
        if self.st.phase != Phase::Idle || self.halted() {
            return;
        }
        if self.starts() != 0 {
            self.enter(Phase::Arbitrate(None), ARBITRATION, ctx);
        } else if self.hardware() != 0 {
            let cycles = REQUEST_REGISTER + ARBITRATION;
            self.enter(Phase::Arbitrate(None), cycles, ctx);
        }
    }

    fn update_irqs(&mut self, ctx: &mut Ctx) {
        for c in 0..CHANNELS as u16 {
            let level = self.st.int >> c & 1 != 0;
            set_irq(&mut self.st.irqs, IRQ_CHANNEL.0 + c, level, ctx);
        }
        let error = self.st.err & self.st.eei != 0;
        set_irq(&mut self.st.irqs, IRQ_ERROR.0, error, ctx);
    }

    /// Records an error. Priority errors do not report a channel number.
    fn record(&mut self, ch: u8, bits: u32) {
        let shown = if bits & (GPE | CPE) != 0 { 0 } else { ch };
        self.st.es = bits | u32::from(shown & 31) << 8;
        self.st.err |= 1 << (ch & 31);
        if self.st.cr & HOE != 0 {
            self.st.cr |= HALT;
        }
    }

    fn group_priority(&self, group: u8) -> u32 {
        self.st.cr >> (8 + 2 * (group & 1)) & 1
    }
    fn channel_priority(&self, ch: u8) -> u8 {
        self.st.priority[usize::from(ch) % CHANNELS]
    }

    /// Picks the next channel and any priority configuration error.
    fn select(&self, wanted: u32) -> Option<(u8, u32)> {
        let of = |g: u8| wanted >> (16 * g) & 0xFFFF;
        let mut errors = 0;
        let mut groups = [1u8, 0];
        if self.st.cr & ERGA != 0 {
            if self.st.last_group == 1 {
                groups = [0, 1];
            }
        } else if self.group_priority(0) == self.group_priority(1) {
            errors |= GPE;
            groups = [0, 1];
        } else if self.group_priority(0) == 1 {
            groups = [0, 1];
        }
        let group = groups.into_iter().find(|&g| of(g) != 0)?;
        let mut channels = (0..16u8).filter(|c| of(group) >> c & 1 != 0);
        let within = if self.st.cr & ERCA != 0 {
            let last = self.st.last_channel[usize::from(group)];
            channels.max_by_key(|c| c.wrapping_sub(last) & 15)?
        } else {
            let mut seen = 0u16;
            for c in 0..16 {
                let bit = 1 << (self.channel_priority(16 * group + c) & 15);
                if seen & bit != 0 {
                    errors |= CPE;
                }
                seen |= bit;
            }
            let rank = |c: u8| self.channel_priority(16 * group + c) & 15;
            let first = channels.next()?;
            channels.fold(first, |best, c| if rank(c) > rank(best) { c } else { best })
        };
        Some((16 * group + within, errors))
    }

    fn arbitrate(&mut self, direct: Option<u8>, ctx: &mut Ctx) {
        self.st.phase = Phase::Idle;
        if self.halted() {
            if let Some(ch) = direct {
                self.tcd_mut(ch)[BITER_CSR] |= START;
            }
            return;
        }
        let wanted = self.starts() | self.hardware();
        let choice = match direct {
            Some(ch) => Some((ch, 0)),
            None => self.select(wanted),
        };
        let Some((ch, errors)) = choice else {
            return;
        };
        if errors != 0 {
            self.record(ch, errors);
            if self.halted() {
                return;
            }
        }
        self.start(ch, ctx);
    }

    fn start(&mut self, ch: u8, ctx: &mut Ctx) {
        let hardware = self.hardware() >> (ch & 31) & 1 != 0;
        self.st.last_group = ch >> 4 & 1;
        self.st.last_channel[usize::from(ch >> 4 & 1)] = ch & 15;
        let csr = &mut self.tcd_mut(ch)[BITER_CSR];
        *csr = *csr & !(START | DONE) | ACTIVE;
        let word = self.tcd(ch)[NBYTES];
        let left = if self.st.cr & EMLM == 0 {
            match word {
                0 => 1 << 32,
                n => u64::from(n),
            }
        } else if word >> 30 == 0 {
            u64::from(word)
        } else {
            u64::from(word & 0x3FF)
        };
        let t = self.tcd(ch);
        self.st.run = Some(Run {
            ch,
            hardware,
            saddr: t[SADDR],
            daddr: t[DADDR],
            left,
            ssize: size(t[ATTR_SOFF] >> 24).unwrap_or(1),
            dsize: size(t[ATTR_SOFF] >> 16).unwrap_or(1),
            data: [0; 32],
            filled: 0,
            drained: 0,
            first: true,
            fault: 0,
        });
        self.enter(Phase::Entry, ENTRY, ctx);
    }

    /// Errors that are found when a channel activates.
    fn check(&self, run: &Run) -> u32 {
        let t = self.tcd(run.ch);
        let (s, d) = (u32::from(run.ssize), u32::from(run.dsize));
        let mut e = 0;
        let mut flag = |bad: bool, bit: u32| {
            if bad {
                e |= bit;
            }
        };
        flag(size(t[ATTR_SOFF] >> 24).is_none(), SAE);
        flag(size(t[ATTR_SOFF] >> 16).is_none(), DAE);
        flag(!t[SADDR].is_multiple_of(s), SAE);
        flag(!t[DADDR].is_multiple_of(d), DAE);
        flag(!offset(t[ATTR_SOFF]).is_multiple_of(s), SOE);
        flag(!offset(t[CITER_DOFF]).is_multiple_of(d), DOE);
        flag(run.left == 0, NCE);
        flag(!run.left.is_multiple_of(u64::from(s.max(d))), NCE);
        flag(count(t[CITER_DOFF] >> 16) == 0, NCE);
        e
    }

    fn step(&mut self, ctx: &mut Ctx) {
        self.st.due = None;
        match self.st.phase {
            Phase::Idle => {}
            Phase::Arbitrate(direct) => self.arbitrate(direct, ctx),
            Phase::Entry => {
                let errors = self.st.run.as_ref().map_or(0, |r| self.check(r));
                match &mut self.st.run {
                    Some(run) if errors != 0 => {
                        run.fault = errors;
                        self.fail(ctx);
                    }
                    _ => self.access(ctx),
                }
            }
            Phase::Access => self.access(ctx),
            Phase::Exit => self.retire(ctx),
            Phase::Gather(beat) => self.gather(beat, ctx),
        }
        self.kick(ctx);
        self.update_irqs(ctx);
    }

    fn issue(&mut self, ctx: &mut Ctx) -> u32 {
        let id = self.st.next_id;
        self.st.next_id = id.wrapping_add(1);
        self.st.bus = Some((id, self.tick(ctx).saturating_add(1)));
        id
    }

    fn width(bytes: u8) -> Width {
        match bytes {
            1 => Width::Byte,
            2 => Width::Half,
            4 => Width::Word,
            _ => Width::Double,
        }
    }

    fn access(&mut self, ctx: &mut Ctx) {
        self.st.phase = Phase::Access;
        let id = self.issue(ctx);
        let Some(run) = &self.st.run else {
            return;
        };
        let sequence = run.ssize.max(run.dsize);
        if run.filled < sequence {
            ctx.push(Effect::BusRead {
                id,
                addr: run
                    .saddr
                    .wrapping_add(u32::from(run.filled % run.ssize.max(1))),
                width: Self::width(run.ssize),
            });
        } else {
            let width = Self::width(run.dsize);
            let from = usize::from(run.drained).min(31);
            let to = (from + width.bytes() as usize).min(32);
            let bytes = &run.data[from..to];
            ctx.push(Effect::BusWrite {
                id,
                addr: run
                    .daddr
                    .wrapping_add(u32::from(run.drained % run.dsize.max(1))),
                width,
                data: bytes.iter().fold(0, |v, b| v << 8 | u64::from(*b)),
            });
        }
    }

    /// Takes the result of an access and decides what follows.
    fn accessed(&mut self, result: Result<u64, BusError>, earliest: u64, ctx: &mut Ctx) {
        let Some(mut run) = self.st.run.take() else {
            return;
        };
        let t = self.tcd(run.ch);
        let (attr, soff, doff) = (t[ATTR_SOFF], t[ATTR_SOFF], t[CITER_DOFF]);
        let bwc = t[BITER_CSR] >> 14 & 3;
        let sequence = run.ssize.max(run.dsize);
        let reading = run.filled < sequence;
        let faulted_before = run.fault != 0;
        if reading {
            let n = Self::width(run.ssize).bytes() as usize;
            let from = usize::from(run.filled).min(32 - n);
            let value = result.as_ref().map_or(0, |v| *v).to_be_bytes();
            run.data[from..from + n].copy_from_slice(&value[8 - n..]);
            run.filled = run.filled.saturating_add(n as u8);
            if run.filled.is_multiple_of(run.ssize.max(1)) {
                run.saddr = step(run.saddr, offset(soff), attr >> 27);
            }
            run.fault |= if result.is_err() { SBE } else { 0 };
        } else {
            let n = Self::width(run.dsize).bytes() as u8;
            run.drained = run.drained.saturating_add(n);
            if run.drained.is_multiple_of(run.dsize.max(1)) {
                run.daddr = step(run.daddr, offset(doff), attr >> 19);
            }
            run.fault |= if result.is_err() { DBE } else { 0 };
        }
        let mut finished = false;
        let boundary = run.drained >= sequence;
        if boundary {
            run.left = run.left.saturating_sub(u64::from(sequence));
            run.filled = 0;
            run.drained = 0;
            finished = run.left == 0;
        }
        let stall = match bwc {
            2 => 4,
            3 => 8,
            _ => 0,
        };
        let ignored = run.ssize == run.dsize && (run.first || finished);
        let stall = if ignored { 0 } else { stall };
        run.first = false;
        let (fault, ch) = (run.fault, run.ch);
        self.st.run = Some(run);

        let next = self.tick(ctx).max(earliest);
        // The access after a failed one is already under way when the error arrives.
        let ends = finished || faulted_before;
        if boundary && !ends && fault == 0 {
            if self.st.cr & (CX | ECX) != 0 {
                if self.st.cr & ECX != 0
                    && let Some(run) = &mut self.st.run
                {
                    run.fault = ES_ECX;
                }
                self.st.cr &= !(CX | ECX);
                self.st.phase = Phase::Exit;
                self.set_due(next.saturating_add(EXIT), ctx);
                return;
            }
            if let Some(other) = self.preemptor(ch) {
                self.st.preempted = self.st.run.take();
                self.start(other, ctx);
                self.set_due(next.saturating_add(ENTRY), ctx);
                return;
            }
        }
        if ends {
            // A cancel during the last sequence is discarded.
            self.st.cr &= !(CX | ECX);
            self.st.phase = Phase::Exit;
            self.set_due(next.saturating_add(EXIT), ctx);
        } else {
            self.st.phase = Phase::Access;
            self.set_due(next.saturating_add(stall), ctx);
        }
    }

    /// A channel that may suspend `ch` now.
    fn preemptor(&self, ch: u8) -> Option<u8> {
        let allowed = self.st.cr & (ERGA | ERCA) == 0
            && self.st.preempted.is_none()
            && !self.halted()
            && self.channel_priority(ch) & ECP != 0;
        if !allowed {
            return None;
        }
        let rank = |c: u8| (self.group_priority(c >> 4), self.channel_priority(c) & 15);
        let able = (0..CHANNELS as u8)
            .filter(|&c| self.channel_priority(c) & DPA == 0 && rank(c) > rank(ch))
            .fold(0, |m, c| m | 1u32 << c);
        let (other, errors) = self.select((self.starts() | self.hardware()) & able)?;
        (errors == 0).then_some(other)
    }

    /// Stops the channel at a configuration error.
    fn fail(&mut self, ctx: &mut Ctx) {
        if let Some(run) = self.st.run.take() {
            self.tcd_mut(run.ch)[BITER_CSR] &= !ACTIVE;
            self.record(run.ch, run.fault);
        }
        self.next(false, ctx);
    }

    /// Resumes the preempted channel or arbitrates again.
    fn next(&mut self, linked: bool, ctx: &mut Ctx) {
        self.st.run = self.st.preempted.take();
        if self.st.run.is_some() {
            self.enter(Phase::Access, 0, ctx);
        } else {
            // Arbitration is a separate step so that a served request can drop first.
            let delay = if linked { LINK_DELAY } else { 0 };
            self.enter(Phase::Arbitrate(None), delay, ctx);
        }
    }

    /// Writes the descriptor back and handles the end of the minor and major loop.
    fn retire(&mut self, ctx: &mut Ctx) {
        let Some(run) = self.st.run.take() else {
            self.st.phase = Phase::Idle;
            return;
        };
        let ch = run.ch;
        if run.hardware {
            for level in [true, false] {
                ctx.push(Effect::Trigger {
                    source: u16::from(ch),
                    level,
                });
            }
        }
        let emlm = self.st.cr & EMLM != 0;
        let continuous = self.st.cr & CLM != 0;
        let t = self.tcd_mut(ch);
        t[SADDR] = run.saddr;
        t[DADDR] = run.daddr;
        t[BITER_CSR] &= !ACTIVE;
        let mut fault = run.fault;
        if fault & (SBE | DBE) != 0 {
            self.record(ch, fault);
            return self.next(false, ctx);
        }
        let (citer, biter, csr) = (t[CITER_DOFF] >> 16, t[BITER_CSR] >> 16, t[BITER_CSR]);
        let remaining = count(citer).saturating_sub(1);
        let mut set_int = csr & INTHALF != 0 && remaining == count(biter) >> 1;
        let mut link = None;
        let mut gather = false;
        if remaining == 0 {
            t[SADDR] = run.saddr.wrapping_add(t[SLAST]);
            if csr & ESG == 0 {
                t[DADDR] = run.daddr.wrapping_add(t[DLAST_SGA]);
            }
            t[CITER_DOFF] = merge(t[CITER_DOFF], biter << 16, 0xFFFF_0000);
            t[BITER_CSR] |= DONE;
            set_int |= csr & INTMAJOR != 0;
            if csr & MAJORELINK != 0 {
                link = Some((csr >> 8 & 31) as u8);
            }
            if csr & ESG != 0 {
                gather = t[DLAST_SGA].is_multiple_of(32);
                fault |= if gather { 0 } else { SGE };
            }
        } else {
            if emlm {
                let mloff = ((t[NBYTES] << 2) as i32 >> 12) as u32;
                if t[NBYTES] >> 31 != 0 {
                    t[SADDR] = run.saddr.wrapping_add(mloff);
                }
                if t[NBYTES] >> 30 & 1 != 0 {
                    t[DADDR] = run.daddr.wrapping_add(mloff);
                }
            }
            t[CITER_DOFF] = t[CITER_DOFF].wrapping_sub(1 << 16);
            if citer & 0x8000 != 0 {
                link = Some((citer >> 9 & 31) as u8);
            }
            if (citer ^ biter) & 0x8000 != 0 {
                fault |= NCE;
                link = None;
            }
        }
        if remaining == 0 && csr & DREQ != 0 {
            self.st.erq &= !(1 << (ch & 31));
        }
        self.st.int |= u32::from(set_int) << (ch & 31);
        if fault != 0 {
            self.record(ch, fault);
        }
        if gather {
            if let Some(l) = link {
                self.tcd_mut(l)[BITER_CSR] |= START;
            }
            self.tcd_mut(ch)[BITER_CSR] |= ACTIVE;
            self.st.run = Some(run);
            return self.gather(0, ctx);
        }
        let direct = continuous && remaining != 0 && link == Some(ch);
        if direct && self.st.preempted.is_none() {
            return self.enter(Phase::Arbitrate(Some(ch)), 0, ctx);
        }
        if let Some(l) = link {
            self.tcd_mut(l)[BITER_CSR] |= START;
        }
        self.next(link.is_some(), ctx);
    }

    fn gather(&mut self, beat: u8, ctx: &mut Ctx) {
        self.st.phase = Phase::Gather(beat);
        let Some(ch) = self.st.run.as_ref().map(|r| r.ch) else {
            return;
        };
        let id = self.issue(ctx);
        ctx.push(Effect::BusRead {
            id,
            addr: self.tcd(ch)[DLAST_SGA].wrapping_add(8 * u32::from(beat)),
            width: Width::Double,
        });
    }

    fn gathered(&mut self, beat: u8, result: Result<u64, BusError>, end: u64, ctx: &mut Ctx) {
        let Some(ch) = self.st.run.as_ref().map(|r| r.ch) else {
            return;
        };
        match result {
            Ok(v) => {
                let i = usize::from(beat & 3) * 2;
                self.st.gathered[i] = (v >> 32) as u32;
                self.st.gathered[i + 1] = v as u32;
                if beat < 3 {
                    self.st.phase = Phase::Gather(beat + 1);
                    return self.set_due(self.tick(ctx).max(end), ctx);
                }
                let mut t = self.st.gathered;
                // A start that arrived meanwhile stays pending.
                t[BITER_CSR] = t[BITER_CSR] & !ACTIVE | self.tcd(ch)[BITER_CSR] & START;
                *self.tcd_mut(ch) = t;
            }
            Err(_) => {
                self.tcd_mut(ch)[BITER_CSR] &= !ACTIVE;
                self.record(ch, SBE);
            }
        }
        self.next(true, ctx);
    }

    /// One of the byte-wide command registers from SERQ (0) to CDNE (7).
    fn command(&mut self, register: u32, value: u32) {
        if value & 0x80 != 0 {
            return;
        }
        let all = value & 0x40 != 0;
        let bits = if all { u32::MAX } else { 1 << (value & 31) };
        let st = &mut self.st;
        match register {
            0 => st.erq |= bits,
            1 => st.erq &= !bits,
            2 => st.eei |= bits,
            3 => st.eei &= !bits,
            4 => st.int &= !bits,
            5 => st.err &= !bits,
            _ => {
                let channels = st.tcd.iter_mut().enumerate();
                for (_, t) in channels.filter(|(c, _)| bits >> c & 1 != 0) {
                    if register == 6 {
                        t[BITER_CSR] |= START;
                    } else {
                        t[BITER_CSR] &= !DONE;
                    }
                }
            }
        }
    }

    fn write_tcd(&mut self, index: usize, value: u32, mask: u32) {
        let t = &mut self.st.tcd[index / 8 % CHANNELS];
        let word = &mut t[index % 8];
        let old = *word;
        *word = merge(old, value, mask);
        if index % 8 == BITER_CSR {
            *word = *word & !(ACTIVE | DONE) | old & ACTIVE | *word & old & DONE;
            *word &= !(1 << 13);
            if old & DONE != 0 {
                *word &= !(mask & (MAJORELINK | ESG));
            }
        }
    }

    fn rd(&mut self, word: u32, mask: u32, _ctx: &mut Ctx) -> Result<u32, Fault> {
        if (0x140..0x160).contains(&word) && mask != 0 {
            return unsupported("eDMA DCHMID master ID capture");
        }
        self.pk(word).ok_or(Fault::Denied)
    }

    fn pk(&self, word: u32) -> Option<u32> {
        let st = &self.st;
        Some(match word {
            0x00 => st.cr,
            0x04 => st.es | if st.err != 0 { VLD } else { 0 },
            0x0C => st.erq,
            0x14 => st.eei,
            0x18 | 0x1C => 0,
            0x24 => st.int,
            0x2C => st.err,
            0x34 => self.hardware(),
            0x100..0x120 => (0..4).fold(0, |v, i| {
                let ch = (word - 0x100 + i) as u8;
                let group = self.group_priority(ch >> 4) as u8;
                v << 8 | u32::from(self.channel_priority(ch) | group << 4)
            }),
            0x1000..0x1400 => {
                let index = (word - 0x1000) as usize / 4;
                let live = [&st.run, &st.preempted]
                    .into_iter()
                    .flatten()
                    .find(|r| usize::from(r.ch) == index / 8);
                let stored = st.tcd[index / 8][index % 8];
                match (index % 8, live) {
                    (SADDR, Some(r)) => r.saddr,
                    (DADDR, Some(r)) => r.daddr,
                    (NBYTES, Some(r)) => {
                        let field = match (st.cr & EMLM != 0, stored >> 30) {
                            (false, _) => u32::MAX,
                            (true, 0) => 0x3FFF_FFFF,
                            _ => 0x3FF,
                        };
                        merge(stored, r.left as u32, field)
                    }
                    _ => stored,
                }
            }
            _ => return None,
        })
    }

    fn wr(&mut self, word: u32, value: u32, mask: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let st = &mut self.st;
        match word {
            0x00 => {
                st.cr = merge(st.cr, value, mask & CR_WRITABLE);
                // A cancel without a transfer in progress has nothing to do.
                if st.run.is_some() {
                    st.cr |= value & (CX | ECX);
                }
            }
            0x04 | 0x34 => {}
            0x0C => st.erq = merge(st.erq, value, mask),
            0x14 => st.eei = merge(st.eei, value, mask),
            0x18 | 0x1C => {
                for lane in 0..4 {
                    let shift = 24 - 8 * lane;
                    if mask >> shift & 0xFF != 0 {
                        self.command(word - 0x18 + lane, value >> shift & 0xFF);
                    }
                }
            }
            0x24 => st.int &= !value,
            0x2C => st.err &= !value,
            0x100..0x120 => {
                for lane in 0..4 {
                    let shift = 24 - 8 * lane;
                    if mask >> shift & 0xFF != 0 {
                        let ch = (word - 0x100 + lane) as usize;
                        st.priority[ch] = (value >> shift) as u8 & (ECP | DPA | 15);
                    }
                }
            }
            0x140..0x160 => {
                if value & 0x8080_8080 != 0 {
                    return unsupported("eDMA DCHMID[EMI] master ID replication");
                }
            }
            0x1000..0x1400 => self.write_tcd((word - 0x1000) as usize / 4, value, mask),
            _ => return Err(Fault::Denied),
        }
        self.kick(ctx);
        self.update_irqs(ctx);
        Ok(())
    }
}

impl Peripheral for Edma {
    word_registers!();

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        let old = std::mem::replace(&mut self.st, State::new());
        self.st.clock = old.clock;
        self.st.requests = old.requests;
        self.st.next_id = old.next_id;
        self.st.irqs = old.irqs;
        self.st.frozen = old.frozen;
        ctx.cancel(T_STEP);
        self.update_irqs(ctx);
    }

    fn event(&mut self, token: Token, ctx: &mut Ctx) {
        if token == T_STEP {
            self.step(ctx);
        }
    }

    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        if input != CLOCK_BUS || rate == self.st.clock.as_ref().map(TickClock::rate) {
            return;
        }
        let old = self.tick(ctx);
        self.st.clock = rate.map(|r| TickClock::new(ctx.now(), r));
        // The new clock starts at tick zero, so remaining ticks are absolute ticks again.
        if let Some((_, end)) = &mut self.st.bus {
            *end = end.saturating_sub(old);
        }
        ctx.cancel(T_STEP);
        if let Some(due) = self.st.due {
            self.set_due(due.saturating_sub(old), ctx);
        }
    }

    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        let Some(bit) = 1u32.checked_shl(u32::from(sink)) else {
            return ctx.unsupported(format!("eDMA request input {sink}"));
        };
        if level {
            self.st.requests |= bit;
        } else {
            self.st.requests &= !bit;
        }
        self.kick(ctx);
    }

    fn bus_complete(&mut self, id: u32, result: Result<u64, BusError>, ctx: &mut Ctx) {
        let Some((_, end)) = self.st.bus.filter(|b| b.0 == id) else {
            return;
        };
        self.st.bus = None;
        match self.st.phase {
            Phase::Access => self.accessed(result, end, ctx),
            Phase::Gather(beat) => self.gathered(beat, result, end, ctx),
            _ => {}
        }
        self.update_irqs(ctx);
    }

    fn freeze(&mut self, frozen: bool, ctx: &mut Ctx) {
        self.st.frozen = frozen;
        self.kick(ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        use CapabilityStatus::*;
        [
            ("eDMA transfers, linking and scatter-gather", Modeled, "MPC5744P RM 22.4"),
            ("eDMA arbitration and preemption", Modeled, "MPC5744P RM 22.4.3 and 22.5.3"),
            (
                "eDMA cycle timing",
                Partial,
                "Start-up and shut-down of MPC5744P RM 22.4.4; crossbar wait states come from the device",
            ),
            (
                "eDMA CSR[BWC] high-priority elevation",
                Partial,
                "Accepted without effect on crossbar arbitration",
            ),
            ("eDMA master ID replication", Unsupported, "DCHMID needs the master of an access"),
            ("eDMA descriptor memory ECC", Unsupported, "ES[UCE] never sets"),
        ]
        .into_iter()
        .map(|(feature, status, note)| Capability {
            feature: feature.into(),
            status,
            note: note.into(),
        })
        .collect()
    }
}
