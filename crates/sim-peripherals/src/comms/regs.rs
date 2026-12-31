//! Helpers shared by the communication models: 32-bit register access through byte lanes,
//! interrupt line bookkeeping and state encoding.

use crate::{Ctx, DmaLine, Effect, IrqLine, StateError, Token};
use e200_memory::{Access, BusError, BusErrorKind, Width};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sim_kernel::{Rate, TickClock};

/// Why a register access failed, before the bus context is added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Fault {
    Denied,
    Unsupported(String),
}

pub(super) fn unsupported<T>(what: impl Into<String>) -> Result<T, Fault> {
    Err(Fault::Unsupported(what.into()))
}

pub(super) fn bus_error(offset: u32, width: Width, access: Access, fault: Fault) -> BusError {
    BusError {
        addr: offset,
        access,
        width,
        kind: match fault {
            Fault::Denied => BusErrorKind::Denied,
            Fault::Unsupported(what) => BusErrorKind::Unsupported { what },
        },
    }
}

/// The part of a big-endian 32-bit register that an access touches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Lanes {
    pub word: u32,
    pub mask: u32,
    shift: u32,
}

impl Lanes {
    /// `None` for a misaligned or 64-bit access.
    pub fn new(offset: u32, width: Width) -> Option<Self> {
        let bytes = width.bytes();
        if bytes > 4 || !offset.is_multiple_of(bytes) {
            return None;
        }
        let shift = (4 - bytes - (offset & 3)) * 8;
        Some(Lanes {
            word: offset & !3,
            mask: (width.mask() as u32) << shift,
            shift,
        })
    }
    pub fn place(self, data: u32) -> u32 {
        (data << self.shift) & self.mask
    }
    pub fn extract(self, word: u32) -> u32 {
        (word & self.mask) >> self.shift
    }
}

/// Replaces the bits of `old` that `mask` selects.
pub(super) fn merge(old: u32, new: u32, mask: u32) -> u32 {
    (old & !mask) | (new & mask)
}

/// Remembers driven levels and emits an effect only when one changes.
pub(super) fn set_irq(state: &mut u64, line: u16, level: bool, ctx: &mut Ctx) {
    if change(state, line, level) {
        ctx.irq(IrqLine(line), level);
    }
}

pub(super) fn set_dma(state: &mut u64, line: u16, level: bool, ctx: &mut Ctx) {
    if change(state, line, level) {
        ctx.push(Effect::DmaRequest {
            line: DmaLine(line),
            asserted: level,
        });
    }
}

fn change(state: &mut u64, line: u16, level: bool) -> bool {
    let bit = 1u64.checked_shl(u32::from(line)).unwrap_or(0);
    let changed = (*state & bit != 0) != level;
    if changed {
        *state ^= bit;
    }
    changed
}

/// One timed step of a state machine, counted in cycles of a clock that may change or stop.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Pace {
    clock: Option<TickClock>,
    /// Tick of the step. Ticks count from the last clock change.
    due: Option<u64>,
}

impl Pace {
    /// First clock edge at or after now.
    pub fn tick(&self, ctx: &Ctx) -> u64 {
        let Some(clock) = &self.clock else {
            return 0;
        };
        let n = clock.ticks_at(ctx.now());
        match clock.edge(n) {
            Ok(t) if t < ctx.now() => n.saturating_add(1),
            _ => n,
        }
    }
    pub fn at(&mut self, tick: u64, token: Token, ctx: &mut Ctx) {
        self.due = Some(tick);
        if let Some(Ok(at)) = self.clock.as_ref().map(|c| c.edge(tick)) {
            ctx.schedule(at.max(ctx.now()), token);
        }
    }
    pub fn after(&mut self, cycles: u64, token: Token, ctx: &mut Ctx) {
        self.at(self.tick(ctx).saturating_add(cycles), token, ctx);
    }
    pub fn is_due(&self, ctx: &Ctx) -> bool {
        self.due.is_some_and(|due| due <= self.tick(ctx))
    }
    /// The step has happened.
    pub fn done(&mut self) {
        self.due = None;
    }
    pub fn stop(&mut self, token: Token, ctx: &mut Ctx) {
        self.due = None;
        ctx.cancel(token);
    }
    /// Applies a new clock and keeps the cycles that remain. Returns the ticks that the
    /// origin moved, or `None` when the clock is the same.
    pub fn change(&mut self, rate: Option<Rate>, token: Token, ctx: &mut Ctx) -> Option<u64> {
        if rate == self.clock.as_ref().map(TickClock::rate) {
            return None;
        }
        let moved = self.tick(ctx);
        self.clock = rate.map(|r| TickClock::new(ctx.now(), r));
        ctx.cancel(token);
        if let Some(due) = self.due {
            self.at(due.saturating_sub(moved), token, ctx);
        }
        Some(moved)
    }
}

pub(super) fn save<T: Serialize>(state: &T) -> Vec<u8> {
    // Encoding plain data into a vector has no failing case.
    postcard::to_stdvec(state).unwrap_or_default()
}

pub(super) fn load<T: DeserializeOwned>(
    bytes: &[u8],
    valid: impl FnOnce(&T) -> bool,
) -> Result<T, StateError> {
    match postcard::take_from_bytes::<T>(bytes) {
        Ok((state, [])) if valid(&state) => Ok(state),
        Ok((_, [])) => Err(StateError("inconsistent content".into())),
        Ok(_) => Err(StateError("trailing bytes".into())),
        Err(e) => Err(StateError(e.to_string())),
    }
}

/// Implements register access and state methods of `Peripheral` for a model that has
/// `rd(word, mask, ctx)`, `wr(word, value, mask, ctx)`, `pk(word)`, a serializable field `st`
/// and `valid(&State)`.
macro_rules! word_registers {
    () => {
        fn read(
            &mut self,
            offset: u32,
            width: e200_memory::Width,
            ctx: &mut $crate::Ctx,
        ) -> Result<u32, e200_memory::BusError> {
            use $crate::comms::regs::{Fault, Lanes, bus_error};
            Lanes::new(offset, width)
                .ok_or(Fault::Denied)
                .and_then(|l| Ok(l.extract(self.rd(l.word, l.mask, ctx)?)))
                .map_err(|f| bus_error(offset, width, e200_memory::Access::Read, f))
        }
        fn write(
            &mut self,
            offset: u32,
            width: e200_memory::Width,
            data: u32,
            ctx: &mut $crate::Ctx,
        ) -> Result<(), e200_memory::BusError> {
            use $crate::comms::regs::{Fault, Lanes, bus_error};
            Lanes::new(offset, width)
                .ok_or(Fault::Denied)
                .and_then(|l| self.wr(l.word, l.place(data), l.mask, ctx))
                .map_err(|f| bus_error(offset, width, e200_memory::Access::Write, f))
        }
        fn peek(&self, offset: u32, width: e200_memory::Width) -> Option<u32> {
            let l = $crate::comms::regs::Lanes::new(offset, width)?;
            Some(l.extract(self.pk(l.word)?))
        }
        fn save(&self) -> Vec<u8> {
            $crate::comms::regs::save(&self.st)
        }
        fn load(&mut self, state: &[u8]) -> Result<(), $crate::StateError> {
            self.st = $crate::comms::regs::load(state, |s| self.valid(s))?;
            Ok(())
        }
    };
}
pub(super) use word_registers;
