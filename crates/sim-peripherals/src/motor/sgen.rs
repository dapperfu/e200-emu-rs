//! Sine wave generator, MPC5744P Reference Manual chapter 38.
//!
//! The registers, the error flag and the phase check are modeled. The pin voltage is not: the
//! manual gives neither the DC level nor the DAC steps. The model reports that once when the
//! wave starts and offers frequency, amplitude and phase through `Sgen::wave`.
//!
//! Conventions, where the manual leaves room:
//! - FERR sets SERR after 4 SGEN clocks, the longest time that 38.3.2 allows.
//! - A trigger input counts on its rising edge, whatever its length.
use super::util::{Lines, Timebase, WAKE, denied, load, save};
use crate::{
    Capability, CapabilityStatus, ClockInput, Ctx, Effect, IrqLine, Peripheral, ResetKind,
    StateError, Token,
};
use e200_memory::{Access, BusError, Width};
use serde::{Deserialize, Serialize};
use sim_kernel::{Rate, SimTime};

pub const IRQ_ERROR: IrqLine = IrqLine(0);
/// SGEN_CLK. `trigger` sinks 0 and 1 are the two trigger inputs.
pub const CLOCK: ClockInput = ClockInput(0);

/// Phase steps of one period (Equation 16).
pub const PERIOD: u32 = 1 << 20;
/// Amplitude in millivolts for each IOAMPL value (Table 38-1).
const AMPLITUDE_MV: [u16; 16] = [
    423, 487, 550, 613, 675, 737, 797, 857, 987, 1136, 1284, 1430, 1575, 1719, 1861, 2000,
];

// CTRL bits.
const LDOS: u32 = 1 << 31;
const SEMASK: u32 = 1 << 23;
const TRIG_SEL: u32 = 1 << 19;
const TRIG_EN: u32 = 1 << 18;
const PDS: u32 = 1 << 16;
const CTRL_MASK: u32 = LDOS | 0xF << 26 | SEMASK | TRIG_SEL | TRIG_EN | PDS | 0xFFFF;
// STAT bits.
const SERR: u32 = 1 << 23;
const FERR: u32 = 1 << 19;
const PHERR: u32 = 1 << 18;

/// The running sine wave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wave {
    pub amplitude_mv: u16,
    /// Phase steps for each SGEN clock, out of `PERIOD`.
    pub step: u16,
    /// Present phase, out of `PERIOD`.
    pub phase: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct State {
    time: Timebase,
    ctrl: u32,
    stat: u32,
    /// Loaded IOFREQ, and the value that follows at a later tick.
    step: u16,
    loading: Option<(u64, u16)>,
    /// Phase at tick `since`.
    phase: u32,
    since: u64,
    /// The first trigger has started the wave.
    triggered: bool,
    forced: Option<u64>,
    levels: [bool; 2],
    reported: bool,
    irq: Lines,
}

/// Purpose: The SGEN of the MPC5744P.
/// Assumptions: See the module documentation.
/// Reference: Req: MCU-008, MCU-009, MCU-032, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug)]
pub struct Sgen {
    s: State,
}

impl Default for Sgen {
    fn default() -> Self {
        Self::new()
    }
}

impl Sgen {
    pub fn new() -> Self {
        Sgen {
            s: State {
                ctrl: PDS,
                ..State::default()
            },
        }
    }

    /// The wave at `now`, `None` while the output has no sine.
    pub fn wave(&self, now: SimTime) -> Option<Wave> {
        self.wave_at(self.s.time.tick(now))
    }
    fn wave_at(&self, t: u64) -> Option<Wave> {
        let s = &self.s;
        let waits = s.ctrl & TRIG_EN != 0 && !s.triggered;
        let on = s.ctrl & PDS == 0 && s.step != 0 && !waits && s.time.running();
        on.then(|| Wave {
            amplitude_mv: AMPLITUDE_MV[(s.ctrl >> 26 & 0xF) as usize],
            step: s.step,
            phase: self.phase(t),
        })
    }
    fn phase(&self, t: u64) -> u32 {
        let moved = t
            .wrapping_sub(self.s.since)
            .wrapping_mul(self.s.step.into());
        (moved as u32).wrapping_add(self.s.phase) % PERIOD
    }

    fn advance(&mut self, ctx: &Ctx) -> u64 {
        let now = self.s.time.tick(ctx.now());
        if let Some((at, step)) = self.s.loading.filter(|l| l.0 <= now) {
            self.s.phase = self.phase(at);
            (self.s.since, self.s.step, self.s.loading) = (at, step, None);
        }
        if self.s.forced.is_some_and(|at| at <= now) {
            self.s.forced = None;
            self.s.stat |= SERR;
        }
        now
    }

    fn finish(&mut self, t: u64, ctx: &mut Ctx) {
        let request = self.s.stat & SERR != 0 && self.s.ctrl & SEMASK != 0;
        self.s
            .irq
            .update(request.into(), |n, level| ctx.irq(IrqLine(n), level));
        let started = self.wave_at(t).is_some();
        if started && !self.s.reported {
            ctx.push(Effect::Unsupported {
                what: "SGEN output voltage; the wave is available as data only".into(),
            });
        }
        self.s.reported = started;
        let load = self.s.loading.map(|l| l.0);
        let next = super::util::earliest(load, self.s.forced);
        self.s.time.arm(next, ctx);
    }

    fn lane(offset: u32, width: Width) -> Option<(u32, u32, u32)> {
        let len = width.bytes();
        (len <= 4 && offset.is_multiple_of(len) && offset < 8).then(|| {
            let shift = 8 * (4 - len - (offset & 3));
            (offset & !3, shift, (u32::MAX >> (32 - 8 * len)) << shift)
        })
    }
    fn word(&self, offset: u32) -> u32 {
        if offset == 0 {
            self.s.ctrl
        } else {
            self.s.stat
        }
    }
}

impl Peripheral for Sgen {
    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        let old = std::mem::take(self).s;
        (self.s.time, self.s.levels, self.s.irq) = (old.time, old.levels, old.irq);
        self.s.time.wake_consumed();
        ctx.cancel(WAKE);
        let t = self.s.time.tick(ctx.now());
        self.finish(t, ctx);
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
        let t = self.advance(ctx);
        let (word, shift, mask) =
            Self::lane(offset, width).ok_or_else(|| denied(offset, Access::Write, width))?;
        let written = data << shift & mask;
        let s = &mut self.s;
        if word == 0 {
            let old = s.ctrl;
            s.ctrl = (old & !mask | written) & CTRL_MASK;
            if s.ctrl & !old & LDOS != 0 {
                // The new frequency starts two clocks later (38.5.1).
                s.loading = Some((t + 2, s.ctrl as u16));
            }
            if old & !s.ctrl & PDS != 0 {
                (s.phase, s.since) = (0, t);
            }
            if s.ctrl & TRIG_EN == 0 || s.ctrl & PDS != 0 {
                s.triggered = false;
            }
        } else {
            let old = s.stat;
            let kept = old & !mask | written;
            s.stat = old & SERR & !written | kept & FERR | old & kept & PHERR;
            if s.stat & !old & FERR != 0 {
                s.forced = Some(t + 4);
            }
        }
        self.finish(t, ctx);
        Ok(())
    }

    fn peek(&self, offset: u32, width: Width) -> Option<u32> {
        let (word, shift, mask) = Self::lane(offset, width)?;
        Some((self.word(word) & mask) >> shift)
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
        let Some(old) = self.s.levels.get_mut(usize::from(sink)) else {
            return;
        };
        let rising = !std::mem::replace(old, level) && level;
        let selected = u16::from(self.s.ctrl & TRIG_SEL != 0) == sink;
        if rising && selected && self.s.ctrl & (TRIG_EN | PDS) == TRIG_EN {
            let phase = self.phase(t);
            // One percent of a period, leading or lagging (38.5.2).
            let aligned = phase.min(PERIOD - phase) <= PERIOD / 100;
            if aligned || !self.s.triggered {
                (self.s.phase, self.s.since) = (0, t);
                self.s.triggered = true;
            } else if self.s.stat & PHERR == 0 {
                self.s.stat |= PHERR | SERR;
            }
        }
        self.finish(t, ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        let cap = |feature: &str, status, note: &str| Capability {
            feature: format!("SGEN {feature}"),
            status,
            note: note.into(),
        };
        use CapabilityStatus::{Modeled, Unsupported};
        vec![
            cap(
                "registers, phase check, error",
                Modeled,
                "MPC5744PRM 38.3, 38.5",
            ),
            cap(
                "output voltage",
                Unsupported,
                "DC level and DAC steps are not in the manual",
            ),
            cap(
                "demodulator error",
                Unsupported,
                "no condition is given in 38.3.2",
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
