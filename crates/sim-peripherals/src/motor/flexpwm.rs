//! FlexPWM motor-control PWM, MPC5744P Reference Manual Rev 6 chapter 40.
//!
//! Timing conventions, where the manual leaves room:
//! - A compare acts at the clock edge that makes the counter equal the VALx register. The
//!   counter holds VAL1 for one count and then loads INIT, so a period is `VAL1 - INIT + 1`
//!   counts and a pulse is `VAL3 - VAL2` counts.
//! - A full-cycle reload acts when the counter loads INIT; a half-cycle reload acts when it
//!   reaches VAL0.
//! - The prescaler restarts whenever the counter is initialized.
//! - With the fault filter on, FFPIN and FFLAG follow a stable input after
//!   `(FILT_CNT + 4) * FILT_PER` clocks (section 40.3.33). A pulse that ends sooner is
//!   rejected. With the filter bypassed they follow at once.
//! - A fault pin that is undriven or unknown counts as a fault, the safe direction.
//! - A stopped module clock is treated as STOP mode: outputs take their fault state.
//! - LDOK is accepted without the read-as-zero step of section 40.4.3.1.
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

const SUBS: usize = 4;
const SUB_STRIDE: u32 = 0x50;

/// Port, interrupt and trigger numbering.
///
/// Inputs may arrive as pin levels through `input` or as internal signals through
/// `trigger`; both use the port number.
pub mod ports {
    use crate::Port;
    pub const fn pwm_a(sub: u16) -> Port {
        Port(sub)
    }
    pub const fn pwm_b(sub: u16) -> Port {
        Port(4 + sub)
    }
    /// Output and capture input.
    pub const fn pwm_x(sub: u16) -> Port {
        Port(8 + sub)
    }
    pub const fn fault(n: u16) -> Port {
        Port(12 + n)
    }
    pub const EXT_SYNC: Port = Port(16);
    pub const EXT_FORCE: Port = Port(17);
    pub const EXT_CLK: Port = Port(18);
    pub const EXT_SWITCH: Port = Port(19);
    pub const fn ext_a(sub: u16) -> Port {
        Port(20 + sub)
    }
    pub const fn ext_b(sub: u16) -> Port {
        Port(24 + sub)
    }
}
/// Interrupt lines, in the order of the INTC vectors of the device.
pub mod irqs {
    use crate::IrqLine;
    pub const fn reload(sub: u16) -> IrqLine {
        IrqLine(3 * sub)
    }
    pub const fn compare(sub: u16) -> IrqLine {
        IrqLine(3 * sub + 1)
    }
    pub const fn capture(sub: u16) -> IrqLine {
        IrqLine(3 * sub + 2)
    }
    pub const FAULT: IrqLine = IrqLine(12);
    pub const RELOAD_ERROR: IrqLine = IrqLine(13);
}
/// `comp_val`: the VALx registers want new data.
pub const DMA_VALUES: DmaLine = DmaLine(0);
/// `capt`: capture data can be read.
pub const DMA_CAPTURE: DmaLine = DmaLine(1);
/// `Effect::Trigger` source of OUT_TRIG`k` of submodule `sub`.
pub const fn out_trig(sub: u16, k: u16) -> u16 {
    2 * sub + k
}
/// `Effect::Trigger` source of the master reload signal, a pulse without width.
pub const MASTER_RELOAD: u16 = 8;

/// The clock that counts PWM, dead time and filter periods.
pub const CLOCK: ClockInput = ClockInput(0);

// SUBn_STS, SUBn_INTEN and SUBn_DMAEN bits.
const RUF: u16 = 1 << 14;
const REF: u16 = 1 << 13;
const RF: u16 = 1 << 12;
const CFX: [u16; 2] = [1 << 6, 1 << 7];
const CMPF: u16 = 0x3F;
const VALDE: u16 = 1 << 9;
const FAND: u16 = 1 << 8;
// SUBn_CTRL1 bits.
const HALF: u16 = 1 << 11;
const FULL: u16 = 1 << 10;
const PRSC: u16 = 7 << 4;
const PHSSHFT: u16 = 1 << 3;
const LDMOD: u16 = 1 << 2;
const DBLEN: u16 = 1;
// SUBn_CTRL2 bits.
const DBGEN: u16 = 1 << 15;
const INDEP: u16 = 1 << 13;
const FRCEN: u16 = 1 << 7;
const FORCE: u16 = 1 << 6;
const RELOAD_SEL: u16 = 1 << 2;
// SUBn_CAPTCTRLX bits.
const EDGCNT_EN: u16 = 1 << 7;
const INPSEL: u16 = 1 << 6;
const ONESHOT: u16 = 1 << 1;
const ARM: u16 = 1;
const FIFO_DEPTH: usize = 4;

/// Marks "at the next count" for a counter fed by EXT_CLK, which has no tick.
const NEXT_EDGE: u64 = u64::MAX;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Fifo {
    value: VecDeque<u16>,
    cycle: VecDeque<u16>,
    last: [u16; 2],
}

impl Fifo {
    fn push(&mut self, value: u16, cycle: u16) {
        // The manual does not say what a fifth capture does; it is dropped here.
        if self.value.len() < FIFO_DEPTH {
            self.value.push_back(value);
            if self.cycle.len() == FIFO_DEPTH {
                self.cycle.pop_front();
            }
            self.cycle.push_back(cycle);
        }
    }
    fn front(&self, cycle: bool) -> u16 {
        let q = if cycle { &self.cycle } else { &self.value };
        q.front().copied().unwrap_or(self.last[usize::from(cycle)])
    }
    fn pop(&mut self, cycle: bool) -> u16 {
        let v = self.front(cycle);
        let q = if cycle {
            &mut self.cycle
        } else {
            &mut self.value
        };
        q.pop_front();
        self.last[usize::from(cycle)] = v;
        v
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Sub {
    // Registers as software sees them.
    init: u16,
    val: [u16; 6],
    ctrl1: u16,
    ctrl2: u16,
    octrl: u16,
    sts: u16,
    inten: u16,
    dmaen: u16,
    tctrl: u16,
    dismap: u16,
    dtcnt: [u16; 2],
    captctrl: u16,
    captcmp: u16,
    // Values in effect after a reload.
    a_init: u16,
    a_val: [u16; 6],
    a_prsc: u16,
    a_ldfq: u16,
    opportunities: u16,
    // Counter: `cnt` at tick `base`; `seen` is the last tick whose compares ran.
    running: bool,
    cnt: u16,
    base: u64,
    seen: u64,
    cycle: u16,
    ext_edges: u32,
    mod_at: Option<u64>,
    /// PWM23, PWM45 and PWMX flip-flops.
    flop: [bool; 3],
    trig: u8,
    trig_end: Option<u64>,
    // Values in effect after FORCE_OUT.
    sel: [u16; 2],
    out: [bool; 2],
    ipol: bool,
    mask: [bool; 3],
    // Dead time generator.
    dt_in: bool,
    dt_end: [Option<u64>; 2],
    /// Faults holding the outputs off until a cycle boundary.
    latched: u32,
    // Capture.
    x_in: Option<bool>,
    fifo: [Fifo; 2],
    edges: u8,
    second: bool,
    capture_request: bool,
}

impl Sub {
    fn reset(x_in: Option<bool>) -> Self {
        Sub {
            ctrl1: FULL,
            dismap: 0xFFFF,
            dtcnt: [0x07FF; 2],
            x_in,
            ..Sub::default()
        }
    }
    fn clk_sel(&self) -> u16 {
        self.ctrl2 & 3
    }
    fn init_sel(&self) -> u16 {
        self.ctrl2 >> 8 & 3
    }
    fn force_sel(&self) -> u16 {
        self.ctrl2 >> 3 & 7
    }
    fn ldok_index(&self, n: usize) -> usize {
        if self.ctrl2 & RELOAD_SEL != 0 { 0 } else { n }
    }
    fn sync_to(&mut self, t: u64) {
        self.cnt = self.a_init;
        self.base = t;
        self.ext_edges = 0;
        self.mod_at = None;
        self.cycle = (self.cycle + 1) & 7;
    }
    fn set_captured(&mut self, k: usize) {
        if self.fifo[k].value.len() > usize::from(self.captctrl >> 8 & 3) {
            self.sts |= CFX[k];
        }
    }
    fn wants_capture_dma(&self) -> bool {
        let selected = [self.dmaen & 1 != 0, self.dmaen & 2 != 0];
        let ready = [self.sts & CFX[0] != 0, self.sts & CFX[1] != 0];
        match self.dmaen >> 6 & 3 {
            0 => false,
            1 if self.dmaen & FAND != 0 => {
                selected != [false; 2] && (0..2).all(|k| !selected[k] || ready[k])
            }
            1 => (0..2).any(|k| selected[k] && ready[k]),
            _ => self.capture_request,
        }
    }
}

/// What submodule 0 broadcasts while one tick is processed.
#[derive(Clone, Copy, Default)]
struct Master {
    sync: bool,
    reload: bool,
}

/// Why a submodule is processed, and the LDOK bits when the tick began.
#[derive(Clone, Copy)]
struct Cause {
    start: bool,
    counted: bool,
    ldok: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct State {
    time: Timebase,
    sub: [Sub; SUBS],
    outen: u16,
    mask: u16,
    swcout: u16,
    dtsrcsel: u16,
    ipol: u32,
    run: u32,
    ldok: u32,
    fctrl: u16,
    ffilt: u16,
    ftest: bool,
    ffull: u32,
    ffpin: u32,
    fflag: u32,
    /// Raw fault pin levels, `None` when unknown.
    pin: [Option<bool>; 4],
    filter_due: [Option<u64>; 4],
    release_at: Option<u64>,
    ext: [Option<bool>; 2 * SUBS],
    ext_level: [bool; 4],
    frozen: bool,
    drive: [Drive; 3 * SUBS],
    irq: Lines,
    dma: Lines,
    trig: Lines,
}

/// One FlexPWM instance with four submodules and four fault inputs.
///
/// Purpose: Generate PWM edges, dead time and fault shutdown in hardware time.
/// Rationale: Counters are computed from elapsed clock ticks; events exist only at compare
/// points, dead time ends and filter deadlines.
/// Reference: Req: MCU-017, MCU-018, MCU-019, MCU-020, plans/20261230_215228_e200-sim-parallel-build.md
/// Reference: e200_references/chips/MPC5744P Reference Manual [MPC5744PRM].pdf, chapter 40
#[derive(Clone, Debug)]
pub struct FlexPwm {
    s: State,
}

impl Default for FlexPwm {
    fn default() -> Self {
        Self::new()
    }
}

impl FlexPwm {
    pub fn new() -> Self {
        let mut pwm = FlexPwm {
            s: State::default(),
        };
        pwm.clear_registers();
        pwm
    }

    fn clear_registers(&mut self) {
        let old = std::mem::take(&mut self.s);
        self.s = State {
            sub: old.sub.map(|s| Sub::reset(s.x_in)),
            time: old.time,
            pin: old.pin,
            ext: old.ext,
            ext_level: old.ext_level,
            frozen: old.frozen,
            drive: old.drive,
            irq: old.irq,
            dma: old.dma,
            trig: old.trig,
            ..State::default()
        };
        for i in 0..4 {
            if self.raw_fault(i) {
                self.s.ffpin |= 1 << i;
                self.s.fflag |= 1 << i;
            }
        }
        self.hold_faults();
    }

    // Clock and counter.

    fn external(&self, n: usize) -> bool {
        let own = self.s.sub[n].clk_sel();
        own == 1 || own == 2 && self.s.sub[0].clk_sel() == 1
    }
    fn divider(&self, n: usize) -> u64 {
        let s = &self.s.sub[n];
        let master = if s.clk_sel() == 2 {
            self.s.sub[0].a_prsc
        } else {
            0
        };
        1u64 << (s.a_prsc + master)
    }
    fn count(&self, n: usize, t: u64) -> u16 {
        let s = &self.s.sub[n];
        if !s.running {
            0
        } else if self.external(n) {
            s.cnt
        } else {
            let steps = t.saturating_sub(s.base) / self.divider(n);
            s.cnt.wrapping_add(steps as u16)
        }
    }
    /// The tick at which the current count ends.
    fn count_end(&self, n: usize, t: u64) -> u64 {
        if self.external(n) {
            return NEXT_EDGE;
        }
        let (base, div) = (self.s.sub[n].base, self.divider(n));
        base.saturating_add((t.saturating_sub(base) / div + 1).saturating_mul(div))
    }
    /// Restarts the count arithmetic at `t`, before the divider changes.
    fn rebase(&mut self, t: u64) {
        for n in 0..SUBS {
            if self.s.sub[n].running {
                self.s.sub[n].cnt = self.count(n, t);
                self.s.sub[n].base = t;
            }
        }
    }
    fn next_compare(&self, n: usize) -> Option<u64> {
        let s = &self.s.sub[n];
        if !s.running || self.external(n) {
            return None;
        }
        let div = self.divider(n);
        s.a_val
            .iter()
            .map(|v| {
                let at = s.base + u64::from(v.wrapping_sub(s.cnt)) * div;
                if at > s.seen { at } else { at + (div << 16) }
            })
            .min()
    }
    fn next_tick(&self) -> Option<u64> {
        let mut next = self.s.release_at;
        for due in self.s.filter_due {
            next = earliest(next, due);
        }
        for (n, s) in self.s.sub.iter().enumerate() {
            for t in [s.mod_at, s.trig_end, s.dt_end[0], s.dt_end[1]] {
                next = earliest(next, t.filter(|t| *t != NEXT_EDGE));
            }
            next = earliest(next, self.next_compare(n));
        }
        next
    }

    /// Processes everything due up to the current time. Returns the current tick.
    fn advance(&mut self, ctx: &mut Ctx) -> u64 {
        let now = self.s.time.tick(ctx.now());
        if self.s.time.running() {
            while let Some(t) = self.next_tick().filter(|t| *t <= now) {
                self.step(t, 0, 0, ctx);
            }
        }
        now
    }
    /// Settles outputs after any change and moves the wake-up.
    fn finish(&mut self, t: u64, ctx: &mut Ctx) {
        self.drive_outputs(t, ctx);
        let next = self.next_tick();
        self.s.time.arm(next, ctx);
    }

    /// Runs one tick for all submodules. `start` marks submodules whose RUN bit just rose,
    /// `counted` those that EXT_CLK just advanced.
    fn step(&mut self, t: u64, start: u32, counted: u32, ctx: &mut Ctx) {
        for i in 0..4 {
            if self.s.filter_due[i].is_some_and(|due| due <= t) {
                self.s.filter_due[i] = None;
                self.accept_fault(i);
            }
        }
        let ldok = self.s.ldok;
        let mut consumed = 0;
        let mut master = Master::default();
        for n in 0..SUBS {
            let cause = Cause {
                start: bit(start, n),
                counted: bit(counted, n),
                ldok,
            };
            consumed |= self.step_sub(n, t, cause, &mut master);
        }
        self.s.ldok &= !consumed;
        if master.reload {
            for level in [true, false] {
                ctx.push(Effect::Trigger {
                    source: MASTER_RELOAD,
                    level,
                });
            }
        }
        if self.s.release_at.is_some_and(|at| at <= t) {
            self.s.release_at = None;
            for n in 0..SUBS {
                if !self.s.sub[n].running {
                    self.release_faults(n, true);
                }
            }
        }
        self.drive_outputs(t, ctx);
    }

    /// Returns the LDOK bits that this submodule consumed.
    fn step_sub(&mut self, n: usize, t: u64, cause: Cause, master: &mut Master) -> u32 {
        let Cause {
            start,
            counted,
            ldok,
        } = cause;
        let from_master = *master;
        let due = |at: Option<u64>| at.is_some_and(|at| at <= t);
        let s = &mut self.s.sub[n];
        if due(s.trig_end) {
            s.trig_end = None;
            s.trig = 0;
        }
        if !s.running {
            return 0;
        }
        let sync = due(s.mod_at);
        if sync {
            s.mod_at = None;
            if s.dmaen >> 6 & 3 == 2 {
                s.capture_request = true;
            }
        }
        let master_reload = s.ctrl2 & RELOAD_SEL != 0;
        let loads = bit(ldok, s.ldok_index(n));
        let mut local = start;
        if start {
            s.a_ldfq = s.ctrl1 >> 12;
            s.opportunities = 0;
        } else if sync && s.ctrl1 & FULL != 0 {
            local = Self::opportunity(s);
        }
        let reload = start
            || if master_reload {
                n != 0 && from_master.reload
            } else {
                local
            };
        let mut consumed = 0;
        if reload && self.reload(n, t, loads) {
            consumed |= 1 << self.s.sub[n].ldok_index(n);
        }

        let s = &mut self.s.sub[n];
        let init = start
            || match s.init_sel() {
                0 => sync,
                1 => n != 0 && from_master.reload,
                2 => n != 0 && from_master.sync,
                _ => false,
            };
        if init {
            s.sync_to(t);
            if start {
                s.cycle = 0;
            }
        }
        let force = match s.force_sel() {
            2 => local,
            3 => n != 0 && from_master.reload && bit(ldok, 0),
            4 => sync,
            5 => n != 0 && from_master.sync,
            _ => false,
        };
        let forced_init = force && self.force_out(n, t);

        let on_count = init
            || forced_init
            || counted
            || t > self.s.sub[n].seen
                && !self.external(n)
                && (t - self.s.sub[n].base).is_multiple_of(self.divider(n));
        let mut half = false;
        if on_count {
            half = self.compare(n, t, CMPF) & 1 != 0;
        }
        let s = &mut self.s.sub[n];
        if half && s.ctrl1 & HALF != 0 && Self::opportunity(s) {
            local = true;
            if !master_reload && !reload && self.reload(n, t, loads) {
                consumed |= 1 << n;
            }
            if self.s.sub[n].force_sel() == 2 && self.force_out(n, t) {
                self.compare(n, t, CMPF);
            }
        }
        if sync || init || half {
            self.release_faults(n, sync || init);
        }
        if n == 0 {
            *master = Master {
                sync,
                reload: local,
            };
        }
        consumed
    }

    /// Counts a reload opportunity. True when it completes the LDFQ sequence.
    fn opportunity(s: &mut Sub) -> bool {
        s.opportunities += 1;
        if s.opportunities > s.a_ldfq {
            s.opportunities = 0;
            s.a_ldfq = s.ctrl1 >> 12;
            true
        } else {
            false
        }
    }

    /// Purpose: Move the buffered INIT, VALx and PRSC values into use as one set.
    /// Reference: Req: MCU-009, MCU-017, plans/20261230_215228_e200-sim-parallel-build.md
    fn reload(&mut self, n: usize, t: u64, loads: bool) -> bool {
        let s = &mut self.s.sub[n];
        s.sts |= RF;
        if s.dmaen >> 6 & 3 == 3 {
            s.capture_request = true;
        }
        if loads {
            self.load_buffers(n, t);
        } else if s.sts & RUF != 0 {
            s.sts |= REF;
        }
        loads
    }
    fn load_buffers(&mut self, n: usize, t: u64) {
        self.rebase(t);
        let s = &mut self.s.sub[n];
        s.a_init = s.init;
        s.a_val = s.val;
        s.a_prsc = (s.ctrl1 & PRSC) >> 4;
        s.sts &= !RUF;
    }
    /// LDMOD: load as soon as LDOK is set.
    fn load_immediately(&mut self, t: u64) {
        let mut consumed = 0;
        for n in 0..SUBS {
            let s = &self.s.sub[n];
            let index = s.ldok_index(n);
            if s.ctrl1 & LDMOD == 0 || !bit(self.s.ldok, index) {
                continue;
            }
            consumed |= 1 << index;
            let old = s.a_val;
            self.load_buffers(n, t);
            if self.s.sub[n].running {
                self.s.sub[n].mod_at = None;
                let new = self.s.sub[n].a_val;
                let changed = (0..6)
                    .filter(|&i| old[i] != new[i])
                    .fold(2, |m, i| m | 1 << i);
                self.compare(n, t, changed);
            }
        }
        self.s.ldok &= !consumed;
    }

    /// Runs the comparators in `which` against the count at `t`. Returns the matches.
    fn compare(&mut self, n: usize, t: u64, which: u16) -> u16 {
        let count = self.count(n, t);
        let end = self.count_end(n, t);
        let s = &mut self.s.sub[n];
        s.seen = t;
        let hits = (0..6)
            .filter(|&i| which >> i & 1 != 0 && s.a_val[i] == count)
            .fold(0u16, |m, i| m | 1 << i);
        s.sts |= hits;
        // PWM23 is set by VAL2 and cleared by VAL3, PWM45 by VAL4 and VAL5, PWMX by VAL0 and
        // VAL1. Clearing wins when both match (section 40.4.2.4).
        for (flop, set) in [(0, 2), (1, 4), (2, 0)] {
            if hits >> (set + 1) & 1 != 0 {
                s.flop[flop] = false;
            } else if hits >> set & 1 != 0 {
                s.flop[flop] = true;
            }
        }
        if hits & 2 != 0 {
            s.mod_at = Some(end);
        }
        let fired = hits & s.tctrl;
        if fired != 0 {
            s.trig = u8::from(fired & 0b01_0101 != 0) | u8::from(fired & 0b10_1010 != 0) << 1;
            s.trig_end = Some(end);
        }
        hits
    }

    /// Purpose: Apply the double-buffered output selections of one submodule at once.
    /// Reference: Req: MCU-009, MCU-018, plans/20261230_215228_e200-sim-parallel-build.md
    ///
    /// Returns true when the event also initialized the counter.
    fn force_out(&mut self, n: usize, t: u64) -> bool {
        let (sel, out) = (self.s.dtsrcsel >> (4 * n), self.s.swcout >> (2 * n));
        let ipol = bit(self.s.ipol, n);
        let s = &mut self.s.sub[n];
        s.sel = [sel >> 2 & 3, sel & 3];
        s.out = [out & 2 != 0, out & 1 != 0];
        s.ipol = ipol;
        self.apply_mask(n);
        let s = &mut self.s.sub[n];
        if s.ctrl2 & FRCEN == 0 {
            return false;
        }
        s.flop = [
            s.ctrl2 & 1 << 12 != 0,
            s.ctrl2 & 1 << 11 != 0,
            s.ctrl2 & 1 << 10 != 0,
        ];
        if s.running {
            s.sync_to(t);
        }
        s.running
    }
    fn apply_mask(&mut self, n: usize) {
        let m = u32::from(self.s.mask);
        self.s.sub[n].mask = [bit(m, 8 + n), bit(m, 4 + n), bit(m, n)];
    }
    fn force_and_compare(&mut self, n: usize, t: u64) {
        if self.force_out(n, t) {
            self.compare(n, t, CMPF);
        }
    }

    // Faults.

    fn raw_fault(&self, i: usize) -> bool {
        let active_level = bit(u32::from(self.s.fctrl), 12 + i);
        self.s.pin[i].is_none_or(|level| level == active_level)
    }
    /// Latches the output shutdown for every active fault. This path has no filter or clock.
    ///
    /// Purpose: Shut outputs down without the CPU.
    /// Reference: Req: MCU-020, MCU-019, plans/20261230_215228_e200-sim-parallel-build.md
    fn hold_faults(&mut self) {
        let active = (0..4)
            .filter(|&i| self.raw_fault(i))
            .fold(self.s.ffpin, |m, i| m | 1 << i);
        for s in &mut self.s.sub {
            s.latched |= active;
        }
    }
    fn accept_fault(&mut self, i: usize) {
        let active = self.raw_fault(i) || self.s.ftest;
        if active && !bit(self.s.ffpin, i) {
            self.s.fflag |= 1 << i;
        }
        self.s.ffpin = with_bit(self.s.ffpin, i, active);
        self.hold_faults();
    }
    /// A fault pin, its polarity, the test bit or the filter setup changed.
    fn fault_changed(&mut self, i: usize, t: u64, restart: bool) {
        self.hold_faults();
        let period = u64::from(self.s.ffilt & 0xFF);
        let samples = u64::from(self.s.ffilt >> 8 & 7) + 4;
        let differs = (self.raw_fault(i) || self.s.ftest) != bit(self.s.ffpin, i);
        if period == 0 {
            self.s.filter_due[i] = None;
            self.accept_fault(i);
        } else if !differs {
            self.s.filter_due[i] = None;
        } else if restart || self.s.filter_due[i].is_none() {
            self.s.filter_due[i] = Some(t + samples * period);
        }
    }
    fn releasable(&self, i: usize) -> bool {
        let fctrl = u32::from(self.s.fctrl);
        let pin_clear = !bit(self.s.ffpin, i);
        !self.raw_fault(i)
            && if bit(fctrl, 8 + i) {
                pin_clear
            } else {
                !bit(self.s.fflag, i) && (!bit(fctrl, 4 + i) || pin_clear)
            }
    }
    fn release_faults(&mut self, n: usize, full: bool) {
        for i in 0..4 {
            if (full || !bit(self.s.ffull, i)) && self.releasable(i) {
                self.s.sub[n].latched &= !(1 << i);
            }
        }
    }

    // Outputs.

    fn selected(&self, n: usize) -> [bool; 2] {
        let source = if n == 0 && self.s.sub[0].ctrl1 & PHSSHFT != 0 && self.s.ext_level[3] {
            1
        } else {
            n
        };
        let s = &self.s.sub[n];
        let pick = |k: usize| {
            let generated = self.s.sub[source].flop[k];
            match s.sel[k] {
                0 => generated,
                1 => !generated,
                2 => s.out[k],
                _ => self.s.ext[4 * k + n].unwrap_or(false),
            }
        };
        let pair = [pick(0), pick(1)];
        if s.ctrl1 & DBLEN != 0 {
            [pair[0] ^ pair[1]; 2]
        } else {
            pair
        }
    }

    /// Runs dead time, fault, polarity and enable stages and reports what changed.
    fn drive_outputs(&mut self, t: u64, ctx: &mut Ctx) {
        let mut trig = 0;
        let mut irq = 0;
        let mut dma = 0;
        for n in 0..SUBS {
            let pair = self.selected(n);
            let held = !self.s.time.running() || self.s.frozen && self.s.sub[n].ctrl2 & DBGEN == 0;
            let s = &mut self.s.sub[n];
            let single = pair[usize::from(s.ipol)];
            let independent = s.ctrl2 & INDEP != 0;
            if independent {
                s.dt_end = [None; 2];
            } else if single != s.dt_in {
                let k = usize::from(!single);
                s.dt_end[k] = Some(t + u64::from(s.dtcnt[k]));
            }
            s.dt_in = single;
            for k in 0..2 {
                if s.dt_end[k].is_some_and(|end| end <= t) {
                    s.dt_end[k] = None;
                    let dt = u32::from(s.ctrl1);
                    // DT[0] is the low bit, like index 0 of every other field here.
                    s.ctrl1 = with_bit(dt, 8 + k, s.x_in.unwrap_or(false)) as u16;
                }
            }
            let [a, b] = if independent {
                pair
            } else {
                [
                    single && s.dt_end[0].is_none(),
                    !single && s.dt_end[1].is_none(),
                ]
            };
            for (k, on) in [a, b, s.flop[2]].into_iter().enumerate() {
                // OUTEN, MASK and OCTRL hold A in the top field; DISMAP holds it in the lowest.
                let lane = 2 - k;
                let disabled = held || s.latched & u32::from(s.dismap) >> (4 * k) & 0xF != 0;
                let state = s.octrl >> (2 * lane) & 3;
                let enabled = bit(u32::from(self.s.outen), 4 * lane + n);
                let level = if disabled {
                    state & 1 != 0
                } else {
                    on && !s.mask[k]
                };
                let drive = if !enabled || disabled && state & 2 != 0 {
                    Drive::Released
                } else {
                    Drive::strong(level != (s.octrl >> (8 + lane) & 1 != 0))
                };
                let index = 4 * k + n;
                if self.s.drive[index] != drive {
                    self.s.drive[index] = drive;
                    ctx.output(Port(index as u16), drive);
                }
            }
            trig |= u32::from(s.trig) << (2 * n);
            let on = s.sts & s.inten;
            irq |= (u32::from(on & RF != 0)
                | u32::from(on & CMPF != 0) << 1
                | u32::from(on & (CFX[0] | CFX[1]) != 0) << 2)
                << (3 * n);
            irq |= u32::from(on & REF != 0) << irqs::RELOAD_ERROR.0;
            dma |= u32::from(s.dmaen & VALDE != 0 && s.sts & RF != 0);
            dma |= u32::from(s.wants_capture_dma()) << 1;
        }
        irq |= u32::from(self.s.fflag & u32::from(self.s.fctrl) & 0xF != 0) << irqs::FAULT.0;
        self.s.trig.update(trig, |source, level| {
            ctx.push(Effect::Trigger { source, level })
        });
        self.s
            .irq
            .update(irq, |n, asserted| ctx.irq(IrqLine(n), asserted));
        self.s.dma.update(dma, |n, asserted| {
            ctx.push(Effect::DmaRequest {
                line: DmaLine(n),
                asserted,
            })
        });
        let idle = (0..SUBS).any(|n| {
            !self.s.sub[n].running
                && (0..4).any(|i| bit(self.s.sub[n].latched, i) && self.releasable(i))
        });
        self.s.release_at = if idle {
            self.s.release_at.or(Some(t + 1))
        } else {
            None
        };
    }

    // Capture.

    fn x_changed(&mut self, n: usize, level: Option<bool>, t: u64) {
        let old = std::mem::replace(&mut self.s.sub[n].x_in, level);
        let (Some(old), Some(new)) = (old, level) else {
            return;
        };
        if old == new {
            return;
        }
        let count = self.count(n, t);
        let s = &mut self.s.sub[n];
        let mut counted = false;
        if s.captctrl & (EDGCNT_EN | INPSEL) != 0 {
            s.edges = s.edges.wrapping_add(1);
            if u16::from(s.edges) == s.captcmp & 0xFF {
                s.edges = 0;
                counted = true;
            }
        }
        if s.captctrl & ARM == 0 {
            return;
        }
        let edge = [s.captctrl >> 2 & 3, s.captctrl >> 4 & 3];
        let both = edge[0] != 0 && edge[1] != 0;
        let k = usize::from(if both { s.second } else { edge[0] == 0 });
        let hit = if s.captctrl & INPSEL != 0 {
            counted && edge[k] != 0
        } else {
            edge[k] & (if new { 2 } else { 1 }) != 0
        };
        if !hit {
            return;
        }
        let cycle = s.cycle;
        s.fifo[k].push(count, cycle);
        s.set_captured(k);
        s.second = both && k == 0;
        if s.captctrl & ONESHOT != 0 && !s.second {
            s.captctrl &= !ARM;
        }
    }

    // Registers.

    fn peek16(&self, offset: u32) -> Option<u16> {
        Some(match offset {
            0x140 => self.s.outen,
            0x142 => self.s.mask,
            0x144 => self.s.swcout,
            0x146 => self.s.dtsrcsel,
            0x148 => (self.s.ipol << 12 | self.s.run << 8 | self.s.ldok) as u16,
            0x14A => 0,
            0x14C => self.s.fctrl,
            0x14E => {
                (u32::from(self.s.ftest) << 12
                    | self.s.ffpin << 8
                    | self.s.ffull << 4
                    | self.s.fflag) as u16
            }
            0x150 => self.s.ffilt,
            _ => {
                let s = self.s.sub.get((offset / SUB_STRIDE) as usize)?;
                match offset % SUB_STRIDE {
                    0x00 if !s.running => 0,
                    0x02 => s.init,
                    0x04 => s.ctrl2,
                    0x06 => s.ctrl1,
                    r @ 0x08..=0x12 => *s.val.get((r as usize - 8) / 2)?,
                    0x18 => s.octrl | u16::from(s.x_in == Some(true)) << 13,
                    0x1A => s.sts,
                    0x1C => s.inten,
                    0x1E => s.dmaen,
                    0x20 => s.tctrl,
                    0x22 => s.dismap,
                    0x24 => s.dtcnt[0],
                    0x26 => s.dtcnt[1],
                    0x30 => {
                        s.captctrl
                            | (s.fifo[1].value.len() as u16) << 13
                            | (s.fifo[0].value.len() as u16) << 10
                    }
                    0x32 => u16::from(s.edges) << 8 | s.captcmp,
                    0x34 => s.fifo[0].front(false),
                    0x36 => s.fifo[0].front(true),
                    0x38 => s.fifo[1].front(false),
                    0x3A => s.fifo[1].front(true),
                    _ => return None,
                }
            }
        })
    }
    fn read16(&mut self, offset: u32, t: u64) -> Option<u16> {
        let (n, r) = ((offset / SUB_STRIDE) as usize, offset % SUB_STRIDE);
        if n < SUBS {
            match r {
                0x00 => return Some(self.count(n, t)),
                0x34 | 0x36 | 0x38 | 0x3A => {
                    let k = (r as usize - 0x34) / 4;
                    return Some(self.s.sub[n].fifo[k].pop(r & 2 != 0));
                }
                _ => {}
            }
        }
        self.peek16(offset)
    }

    fn write16(&mut self, offset: u32, v: u16, t: u64, ctx: &mut Ctx) {
        match offset {
            0x140 => self.s.outen = v & 0x0FFF,
            0x142 => {
                self.s.mask = v & 0x0FFF;
                for n in 0..SUBS {
                    if v >> (12 + n) & 1 != 0 {
                        self.apply_mask(n);
                    }
                }
            }
            0x144 => self.s.swcout = v & 0x00FF,
            0x146 => self.s.dtsrcsel = v,
            0x148 => self.write_mctrl(u32::from(v), t, ctx),
            0x14C => {
                self.s.fctrl = v;
                (0..4).for_each(|i| self.fault_changed(i, t, false));
            }
            0x14E => {
                self.s.ftest = v & 1 << 12 != 0;
                self.s.ffull = u32::from(v >> 4 & 0xF);
                self.s.fflag &= !u32::from(v & 0xF);
                (0..4).for_each(|i| self.fault_changed(i, t, false));
            }
            0x150 => {
                self.s.ffilt = v & 0x87FF;
                (0..4).for_each(|i| self.fault_changed(i, t, true));
            }
            _ => self.write_sub(
                (offset / SUB_STRIDE) as usize,
                offset % SUB_STRIDE,
                v,
                t,
                ctx,
            ),
        }
    }

    fn write_sub(&mut self, n: usize, r: u32, v: u16, t: u64, ctx: &mut Ctx) {
        let Some(s) = self.s.sub.get_mut(n) else {
            return;
        };
        let locked = bit(self.s.ldok, s.ldok_index(n));
        match r {
            0x02 if !locked => {
                s.init = v;
                s.sts |= RUF;
            }
            0x08..=0x12 if !locked => {
                if let Some(val) = s.val.get_mut((r as usize - 8) / 2) {
                    *val = v;
                    s.sts |= RUF;
                }
            }
            0x04 => {
                self.rebase(t);
                self.s.sub[n].ctrl2 = v & 0xBFBF;
                self.update_running(t, ctx);
                if v & FORCE != 0 && self.s.sub[n].force_sel() == 0 {
                    self.force_and_compare(n, t);
                    if n == 0 {
                        for m in 1..SUBS {
                            if self.s.sub[m].force_sel() == 1 {
                                self.force_and_compare(m, t);
                            }
                        }
                    }
                }
            }
            0x06 => {
                let keep = 0x0300 | if locked { PRSC } else { 0 };
                if (s.ctrl1 ^ v) & PRSC & !keep != 0 {
                    s.sts |= RUF;
                }
                s.ctrl1 = s.ctrl1 & keep | v & 0xFC7D & !keep;
                self.load_immediately(t);
            }
            0x18 => s.octrl = v & 0x073F,
            0x1A => {
                let mut clear = v & (REF | RF | CFX[0] | CFX[1] | CMPF);
                for (mask, dma) in [(RF, VALDE), (CFX[0], 1), (CFX[1], 2)] {
                    if s.dmaen & dma != 0 {
                        clear &= !mask;
                    }
                }
                s.sts &= !clear;
            }
            0x1C => s.inten = v & 0x30FF,
            0x1E => s.dmaen = v & 0x03C3,
            0x20 => s.tctrl = v & CMPF,
            0x22 => s.dismap = v | 0xF000,
            0x24 | 0x26 => s.dtcnt[(r as usize - 0x24) / 2] = v & 0x07FF,
            0x30 => {
                if v & ARM != 0 && s.captctrl & ARM == 0 {
                    s.second = false;
                }
                s.captctrl = v & 0x03FF;
                if v & (EDGCNT_EN | INPSEL) == 0 {
                    s.edges = 0;
                }
            }
            0x32 => s.captcmp = v & 0xFF,
            _ => {}
        }
    }

    fn write_mctrl(&mut self, v: u32, t: u64, ctx: &mut Ctx) {
        self.s.ipol = v >> 12 & 0xF;
        self.s.ldok = (self.s.ldok | v & 0xF) & !(v >> 4 & 0xF);
        self.load_immediately(t);
        self.s.run = v >> 8 & 0xF;
        self.update_running(t, ctx);
    }

    /// Starts and stops counters after RUN or CLK_SEL changed.
    fn update_running(&mut self, t: u64, ctx: &mut Ctx) {
        let mut start = 0;
        for n in 0..SUBS {
            let on = match self.s.sub[n].clk_sel() {
                2 => n != 0 && bit(self.s.run, 0),
                _ => bit(self.s.run, n),
            };
            let s = &mut self.s.sub[n];
            if on && !s.running {
                start |= 1 << n;
            } else if !on {
                s.mod_at = None;
                s.trig = 0;
                s.trig_end = None;
            }
            s.running = on;
        }
        if start != 0 {
            self.step(t, start, 0, ctx);
        }
    }

    /// Rejects writes that select something this model does not have.
    fn check_write(&self, offset: u32, v: u16) -> Result<(), Option<&'static str>> {
        if self.peek16(offset).is_none() && (offset >= 0x140 || !offset.is_multiple_of(SUB_STRIDE))
        {
            return Err(None);
        }
        if offset < 0x140 {
            match offset % SUB_STRIDE {
                0x34..=0x3A => return Err(None),
                0x04 if v & 3 == 3 => return Err(Some("reserved FlexPWM CLK_SEL value 3")),
                0x04 if v >> 3 & 7 == 7 => return Err(Some("reserved FlexPWM FORCE_SEL value 7")),
                _ => {}
            }
        }
        Ok(())
    }

    fn signal(&mut self, port: Port, level: Option<bool>, ctx: &mut Ctx) {
        let t = self.advance(ctx);
        let p = usize::from(port.0);
        match p {
            8..=11 => self.x_changed(p - 8, level, t),
            12..=15 => {
                self.s.pin[p - 12] = level;
                self.fault_changed(p - 12, t, false);
            }
            16..=19 => {
                let rose = level == Some(true) && !self.s.ext_level[p - 16];
                self.s.ext_level[p - 16] = level == Some(true);
                if rose {
                    self.external_edge(p, t, ctx);
                }
            }
            20..=27 => {
                self.s.ext[p - 20] = level;
                let (k, n) = ((p - 20) / 4, (p - 20) % 4);
                if level.is_none() && self.s.sub[n].sel[k] == 3 {
                    ctx.unsupported("FlexPWM output follows an undriven EXTA or EXTB input");
                }
            }
            _ => {}
        }
        self.finish(t, ctx);
    }
    fn external_edge(&mut self, port: usize, t: u64, ctx: &mut Ctx) {
        for n in 0..SUBS {
            let s = &mut self.s.sub[n];
            match port {
                16 if s.running && s.init_sel() == 3 => {
                    s.sync_to(t);
                    self.compare(n, t, CMPF);
                    self.release_faults(n, true);
                }
                17 if s.force_sel() == 6 => self.force_and_compare(n, t),
                _ => {}
            }
        }
        if port == 18 {
            self.external_clock(t, ctx);
        }
    }
    fn external_clock(&mut self, t: u64, ctx: &mut Ctx) {
        let mut counted = 0u32;
        for n in 0..SUBS {
            let divider = self.divider(n) as u32;
            if !self.external(n) || !self.s.sub[n].running {
                continue;
            }
            let s = &mut self.s.sub[n];
            s.ext_edges += 1;
            if s.ext_edges >= divider {
                s.ext_edges = 0;
                s.cnt = s.cnt.wrapping_add(1);
                s.base = t;
                s.mod_at = s.mod_at.map(|_| t);
                s.trig_end = s.trig_end.map(|_| t);
                counted |= 1 << n;
            }
        }
        self.step(t, 0, counted, ctx);
    }
}

impl Peripheral for FlexPwm {
    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        let t = self.s.time.tick(ctx.now());
        self.clear_registers();
        self.s.time.wake_consumed();
        ctx.cancel(WAKE);
        self.finish(t, ctx);
    }

    fn read(&mut self, offset: u32, width: Width, ctx: &mut Ctx) -> Result<u32, BusError> {
        let halves = halves(offset, width);
        let known = |o| self.peek16(o).is_some() || o < 0x140 && o % SUB_STRIDE == 0;
        if halves.is_empty() || !halves.clone().step_by(2).all(known) {
            return Err(denied(offset, Access::Read, width));
        }
        let t = self.advance(ctx);
        let mut data = 0;
        for o in halves.step_by(2) {
            data = data << 16 | u32::from(self.read16(o, t).unwrap_or(0));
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
        let halves = halves(offset, width);
        if halves.is_empty() {
            return Err(denied(offset, Access::Write, width));
        }
        let value = |o: u32| (data >> (8 * (halves.end - 2 - o))) as u16;
        for o in halves.clone().step_by(2) {
            self.check_write(o, value(o)).map_err(|e| match e {
                Some(what) => unsupported(offset, Access::Write, width, what),
                None => denied(offset, Access::Write, width),
            })?;
        }
        let t = self.advance(ctx);
        for o in halves.clone().step_by(2) {
            self.write16(o, value(o), t, ctx);
        }
        self.finish(t, ctx);
        Ok(())
    }

    /// `None` for a running counter, whose value depends on the current time.
    fn peek(&self, offset: u32, width: Width) -> Option<u32> {
        let halves = halves(offset, width);
        if halves.is_empty() {
            return None;
        }
        halves
            .step_by(2)
            .try_fold(0, |v, o| Some(v << 16 | u32::from(self.peek16(o)?)))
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
        for (n, s) in self.s.sub.iter_mut().enumerate() {
            if line == DMA_VALUES && s.dmaen & VALDE != 0 && s.sts & RF != 0 {
                s.sts &= !RF;
                self.s.ldok |= 1 << n;
            } else if line == DMA_CAPTURE {
                s.capture_request = false;
                for (k, flag) in CFX.into_iter().enumerate() {
                    if s.dmaen >> k & 1 != 0 {
                        s.sts &= !flag;
                        s.set_captured(k);
                    }
                }
            }
        }
        self.load_immediately(t);
        self.finish(t, ctx);
    }

    fn freeze(&mut self, frozen: bool, ctx: &mut Ctx) {
        let t = self.advance(ctx);
        self.s.frozen = frozen;
        self.finish(t, ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        let cap = |feature: &str, status, note: &str| Capability {
            feature: format!("FlexPWM {feature}"),
            status,
            note: note.into(),
        };
        use CapabilityStatus::{Modeled, NotApplicable, Partial};
        vec![
            cap(
                "counters, compares and buffered reload",
                Modeled,
                "MPC5744PRM 40.4.2, 40.4.3",
            ),
            cap(
                "complementary pairs, dead time and force-out",
                Modeled,
                "MPC5744PRM 40.4.2.6 to 40.4.2.9",
            ),
            cap(
                "fault shutdown and recovery",
                Modeled,
                "MPC5744PRM 40.4.2.11",
            ),
            cap(
                "fault filter",
                Partial,
                "Latency from 40.3.33; the phase of the sampling clock is not modeled. GSTR has no effect because every glitch is registered",
            ),
            cap(
                "PWMX capture",
                Partial,
                "MPC5744PRM 40.4.2.10; FIFO overflow and the CVAL/CVALCYC read coupling are not documented",
            ),
            cap(
                "fractional delay",
                NotApplicable,
                "The module has no fractional registers",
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

/// Offsets of the 16-bit registers in an access. Empty for byte and misaligned accesses,
/// which section 40.3 does not allow.
fn halves(offset: u32, width: Width) -> std::ops::Range<u32> {
    let len = width.bytes();
    match width {
        Width::Half | Width::Word if offset.is_multiple_of(len) && offset < 0x154 => {
            offset..offset + len
        }
        _ => 0..0,
    }
}
