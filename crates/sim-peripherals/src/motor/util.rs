//! Helpers shared by the motor-control and analog models.
use crate::{Ctx, StateError, Token};
use e200_memory::{Access, BusError, BusErrorKind, Width};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sim_kernel::{Rate, SimTime, TickClock};

/// The only event token of each model here. A model keeps one pending wake-up: its next
/// compare point, conversion phase or filter deadline.
pub(super) const WAKE: Token = Token(0);

fn error(offset: u32, access: Access, width: Width, kind: BusErrorKind) -> BusError {
    BusError {
        addr: offset,
        access,
        width,
        kind,
    }
}
pub(super) fn denied(offset: u32, access: Access, width: Width) -> BusError {
    error(offset, access, width, BusErrorKind::Denied)
}
pub(super) fn unsupported(
    offset: u32,
    access: Access,
    width: Width,
    what: impl Into<String>,
) -> BusError {
    error(
        offset,
        access,
        width,
        BusErrorKind::Unsupported { what: what.into() },
    )
}

/// Bit `n` of `v`; false for any `n` past the word.
pub(super) fn bit(v: u32, n: usize) -> bool {
    v.checked_shr(n as u32).unwrap_or(0) & 1 != 0
}
/// `v` with bit `n` set to `on`.
pub(super) fn with_bit(v: u32, n: usize, on: bool) -> u32 {
    let mask = 1u32.checked_shl(n as u32).unwrap_or(0);
    if on { v | mask } else { v & !mask }
}

pub(super) fn save<T: Serialize>(state: &T) -> Vec<u8> {
    // These states hold only fixed-shape data, which postcard always encodes.
    postcard::to_stdvec(state).unwrap_or_default()
}
pub(super) fn load<T: DeserializeOwned>(state: &[u8]) -> Result<T, StateError> {
    postcard::from_bytes(state).map_err(|e| StateError(e.to_string()))
}

/// Ticks of one clock input, continuous across frequency changes and stops, plus the
/// model's single scheduled wake-up.
///
/// Purpose: Compute counters from elapsed time and schedule only compare points.
/// Assumptions: A frequency change drops the fraction of the tick in progress.
/// Reference: Req: TIME-003, TIME-015, TIME-016, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Timebase {
    rate: Option<Rate>,
    epoch: SimTime,
    base: u64,
    wake: Option<SimTime>,
}

impl Timebase {
    pub fn running(&self) -> bool {
        self.rate.is_some()
    }
    pub fn set_rate(&mut self, now: SimTime, rate: Option<Rate>) {
        if rate != self.rate {
            self.base = self.tick(now);
            self.epoch = now;
            self.rate = rate;
        }
    }
    /// Ticks elapsed at `now`.
    pub fn tick(&self, now: SimTime) -> u64 {
        let since = self
            .rate
            .map_or(0, |r| TickClock::new(self.epoch, r).ticks_at(now));
        self.base.saturating_add(since)
    }
    /// Time of a tick, `None` while the clock is stopped or past the time range.
    pub fn time_of(&self, tick: u64) -> Option<SimTime> {
        TickClock::new(self.epoch, self.rate?)
            .edge(tick.saturating_sub(self.base))
            .ok()
    }
    /// The scheduled wake-up fired or was dropped by a reset.
    pub fn wake_consumed(&mut self) {
        self.wake = None;
    }
    /// Moves the wake-up to tick `next`, touching the scheduler only when it changes.
    pub fn arm(&mut self, next: Option<u64>, ctx: &mut Ctx) {
        let at = next.and_then(|t| self.time_of(t)).map(|t| t.max(ctx.now()));
        if at != self.wake {
            match at {
                Some(at) => ctx.schedule(at, WAKE),
                None => ctx.cancel(WAKE),
            }
            self.wake = at;
        }
    }
}

/// The earlier of two optional ticks.
pub(super) fn earliest(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// A line whose last level is known, so only changes become effects.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Lines(u32);

impl Lines {
    /// Calls `emit(line, level)` for every bit that differs from the last call.
    pub fn update(&mut self, levels: u32, mut emit: impl FnMut(u16, bool)) {
        let mut diff = self.0 ^ levels;
        while diff != 0 {
            let n = diff.trailing_zeros();
            emit(n as u16, levels >> n & 1 != 0);
            diff &= diff - 1;
        }
        self.0 = levels;
    }
}
