//! Memories, peripherals and their connections: everything in a device except the cores.
//!
//! A peripheral answers a call with effects. The system carries them out one after the other,
//! and the effects of a receiver come before the rest of the sender's. When a public function
//! returns, all effects of that instant are done. What leaves the device waits in the outbox.
use crate::control::LockstepMode;
use crate::definition::{Device, MemoryKind};
use crate::factory::{self, Surroundings};
use crate::flash_port::{self, Buffers};
use crate::layout::{Dest, Layout, Node, Slot, me_core, port_signal, slot};
use crate::lockstep;
use crate::repeat::{Outside, Seen};
use crate::unit::{Block, FlashStore, Unit};
use crate::words::Words;
use e200_memory::{
    Access, Attrs, Bus, BusError, BusErrorKind, BusResponse, MasterId, Memory, Width,
};
use serde::{Deserialize, Serialize};
use sim_kernel::{EventKey, Phase, Rate, SchedError, Scheduler, SimTime, TickClock};
use sim_nets::{Drive, Logic};
use sim_peripherals::system::{
    InterlockResult, SmpuAccess, SmpuAccessKind, fccu, mc_me, oscillators,
};
use sim_peripherals::system::{PadConfig, PadUpdate};
use sim_peripherals::{
    Capability, CapabilityStatus, Ctx, DmaLine, Effect, Peripheral, Port, ResetKind, Token,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// A run that polls more often without a pause is searched from the start again.
const MOST_POLLS: usize = 1 << 16;
/// Effects at one instant before the system assumes an endless loop.
const LOOP_LIMIT: u32 = 1_000_000;

/// A change that leaves the device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outgoing {
    /// Drive of a signal behind the output multiplexers.
    Signal {
        signal: u32,
        drive: Drive,
    },
    /// The clock behind a signal changed. Its edges are left to the receiver.
    Clock {
        signal: u32,
        rate: Option<Rate>,
    },
    Pad {
        mscr: u16,
        config: PadSetting,
    },
    Input {
        imcr: u16,
        select: u8,
        invert: bool,
    },
    SafeMode(bool),
    /// The device was reset by one of its own sources.
    Reset {
        kind: ResetKind,
        cause: String,
    },
    /// A message to the CAN bus of a controller.
    Can {
        slot: usize,
        bytes: Vec<u8>,
    },
}

mod crossbar;
mod errors;

/// The fields of an MSCR with an electrical meaning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PadSetting {
    pub source: u8,
    pub invert: bool,
    pub output_enable: bool,
    pub open_drain: bool,
    pub input_enable: bool,
    pub hysteresis: bool,
    pub analog: bool,
    pub pull: Option<bool>,
    pub drive: u8,
}

impl From<PadConfig> for PadSetting {
    fn from(c: PadConfig) -> Self {
        PadSetting {
            source: c.source,
            invert: c.invert,
            output_enable: c.output_enable,
            open_drain: c.open_drain,
            input_enable: c.input_enable,
            hysteresis: c.hysteresis,
            analog: c.analog,
            pull: c.pull,
            drive: c.drive,
        }
    }
}

/// A signal from the system to a core.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoreOp {
    Nmi(u8),
    MachineCheck(u8),
    Reset(u8),
}

/// State outside the peripheral models. A snapshot contains it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct State {
    pub events: Scheduler<(usize, Token)>,
    keys: BTreeMap<(usize, Token), EventKey>,
    rates: Vec<Option<Rate>>,
    gated: Vec<bool>,
    irqs: BTreeSet<(usize, u16)>,
    triggers: BTreeSet<(usize, u16)>,
    ports: BTreeSet<(usize, u16)>,
    dma: BTreeSet<(usize, u16)>,
    rams: Vec<Memory>,
    /// Doubleword address that each master has reserved.
    reservations: BTreeMap<u8, u32>,
    pub external: Vec<bool>,
    pub critical: Vec<bool>,
    /// Machine check outputs of the cores.
    checks: Vec<bool>,
    pub core_on: Vec<bool>,
    pub core_rate: Vec<Option<Rate>>,
    mode: u32,
    woken: bool,
    /// An unmodeled register was read as zero.
    pub guessed: bool,
    /// Reads and writes of each register.
    pub coverage: BTreeMap<(usize, u32), (u64, u64)>,
    pub reset: Option<(ResetKind, String)>,
    buffers: Buffers,
}

/// Device time of the access in progress. It costs a division, so it is worked out only for a
/// peripheral.
#[derive(Clone, Copy)]
enum Now {
    At(SimTime),
    Tick(TickClock, u64),
}

/// One peripheral access, for a trace.
#[derive(Clone, Debug)]
pub struct Touch {
    pub slot: usize,
    pub offset: u32,
    pub width: Width,
    pub write: Option<u32>,
    pub read: Option<u32>,
}

pub struct System {
    pub device: Arc<Device>,
    pub layout: Arc<Layout>,
    pub units: Vec<Unit>,
    pub st: State,
    now: Now,
    stack: Vec<(Slot, Effect)>,
    pub outbox: Vec<Outgoing>,
    pub core_ops: Vec<CoreOp>,
    /// An access changed something that a core or the outside must see before going on.
    pub touched: bool,
    /// The machine check syndrome of a core may have changed.
    pub suspicious: bool,
    /// Counts everything that a core did or saw outside its own registers, except reads of memory,
    /// writes that left it as it was, and steady reads of registers.
    changes: u64,
    /// Those of them that were writes of a core to RAM that no counting loop uses.
    unrelated: u64,
    /// The steady reads of registers by each core, by slot and offset.
    polls: Vec<Vec<(Slot, u32)>>,
    /// Core and address of each word that a counting loop has for itself.
    private: Vec<(u8, u32)>,
    /// Slots that a core may be polling.
    watched: Vec<bool>,
    /// Master and mode of the last access to each slot.
    accessor: Vec<(u8, bool)>,
    /// The master that read flash last, while a read can change the buffers.
    reader: u8,
    /// The first behavior without a model. It stops the simulation.
    pub problem: Option<String>,
    /// An event of a device found no place in the queue. `problem` says which.
    pub full: bool,
    pub allow: Vec<(u32, u32)>,
    pub traced: Option<Vec<Touch>>,
    traps: Vec<(Slot, u32, &'static str)>,
    /// First address, last address and distance to the array of each flash window.
    flash_map: Vec<(u32, u32, u32)>,
    flash: Slot,
    siul2: Option<Slot>,
    me: Slot,
    intc: Slot,
    smpu: Option<Slot>,
    fccu: Option<Slot>,
    pflash: Option<Slot>,
    /// Accesses to memory have wait states.
    pub timed: bool,
    flash_timing: flash_port::Settings,
    /// Wait states of a read by a Z4 core, for each RAM.
    ram_waits: Vec<u32>,
    /// The flash controller has one port.
    one_port: bool,
    /// Numbers of the Z4 cores.
    fast_cores: Vec<u8>,
    /// Controller of each RAM.
    ram_controllers: Vec<Option<Slot>>,
    /// Slots of the crossbar integrity checkers.
    checkers: [Option<Slot>; 2],
    /// A checker injects errors, so each access must be shown to it.
    injecting: bool,
    /// What the cores read from flash.
    words: Words,
    lockstep: LockstepMode,
}

impl System {
    pub fn new(
        device: Arc<Device>,
        env: &Surroundings,
        queue_limit: usize,
        flash_contents: Option<FlashStore>,
        boot: u32,
    ) -> Self {
        let p = &device.silicon.peripheral;
        let mut units: Vec<Unit> = p.iter().map(|x| factory::build(&device, x, env)).collect();
        let layout = Arc::new(Layout::new(&device, &units));
        let find = |model: &str| p.iter().position(|x| x.model == model);
        let traps = (p.iter().enumerate())
            .flat_map(|(s, x)| {
                let all = factory::traps(&device, x, env).into_iter();
                all.map(move |(offset, why)| (s, offset, why))
            })
            .collect();
        let flash_map = (device.silicon.memory.iter())
            .filter(|m| {
                use MemoryKind::*;
                matches!(m.kind, Flash | DataFlash | Utest)
            })
            .map(|m| {
                let target = m
                    .mirror_of
                    .as_ref()
                    .and_then(|name| device.silicon.memory.iter().find(|x| x.name == *name));
                let back = target.map_or(0, |t| m.base - t.base);
                (m.base, m.base + (m.size - 1), back)
            })
            .collect();
        let ram_controllers = factory::ram_definitions(&device)
            .map(|m| slot(&device, &m.wait_states.as_ref()?.module))
            .collect::<Vec<_>>();
        let z4 = |c: &&crate::definition::Core| c.programmable && c.profile.starts_with("e200z4");
        let fast_cores = device
            .silicon
            .core
            .iter()
            .filter(z4)
            .map(|c| c.id)
            .collect();
        // The definition check guarantees these blocks. Slot 0 keeps the function total.
        let flash = find("c55fmc").unwrap_or(0);
        let me = find("mc_me").unwrap_or(0);
        let intc = find("intc").unwrap_or(0);
        if let (Some(store), Some(Block::Flash(f))) = (flash_contents, units[flash].block_mut()) {
            *f.array_mut() = store;
        }
        let boot_core = device.silicon.core.iter().find(|c| c.boot);
        if let (Some(c), Some(Block::McMe(m))) = (boot_core, units[me].block_mut()) {
            m.set_core_address(me_core(&device, c.id), boot);
        }
        let cores = device
            .silicon
            .core
            .iter()
            .filter(|c| c.programmable)
            .count();
        let st = State {
            events: Scheduler::new(queue_limit, 1_000_000),
            keys: BTreeMap::new(),
            rates: vec![None; layout.nodes.len()],
            gated: p.iter().map(|_| false).collect(),
            irqs: BTreeSet::new(),
            triggers: BTreeSet::new(),
            ports: BTreeSet::new(),
            dma: BTreeSet::new(),
            rams: factory::rams(&device),
            reservations: BTreeMap::new(),
            external: vec![false; cores],
            critical: vec![false; cores],
            checks: vec![false; cores],
            core_on: vec![false; cores],
            core_rate: vec![None; cores],
            mode: 0,
            woken: false,
            guessed: false,
            coverage: BTreeMap::new(),
            reset: None,
            buffers: Buffers::default(),
        };
        let mut s = System {
            siul2: find("siul2"),
            smpu: find("smpu"),
            fccu: find("fccu"),
            pflash: find("pflash"),
            layout,
            units,
            st,
            now: Now::At(SimTime::ZERO),
            stack: vec![],
            outbox: vec![],
            core_ops: vec![],
            touched: false,
            suspicious: false,
            changes: 0,
            unrelated: 0,
            polls: vec![vec![]; cores],
            private: vec![],
            watched: vec![false; p.len()],
            accessor: vec![(0, true); p.len()],
            reader: 0,
            problem: None,
            full: false,
            allow: vec![],
            traced: None,
            traps,
            flash_map,
            flash,
            me,
            intc,
            timed: false,
            flash_timing: flash_port::Settings::default(),
            ram_waits: vec![0; ram_controllers.len()],
            ram_controllers,
            fast_cores,
            one_port: crate::layout::is_p(&device),
            checkers: ["XBIC_0", "XBIC_1"].map(|name| slot(&device, name)),
            injecting: false,
            words: Words::new(),
            lockstep: env.lockstep.mode,
            device,
        };
        let layout = s.layout.clone();
        for slots in layout.gates.values() {
            for slot in slots {
                s.st.gated[*slot] = true;
            }
        }
        s
    }

    pub fn set_now(&mut self, now: SimTime) {
        self.now = Now::At(now);
    }
    pub fn set_tick(&mut self, clock: TickClock, tick: u64) {
        self.now = Now::Tick(clock, tick);
    }
    pub fn now(&mut self) -> SimTime {
        match self.now {
            Now::At(t) => t,
            Now::Tick(clock, tick) => {
                let t = clock.edge(tick).unwrap_or(SimTime::MAX);
                self.now = Now::At(t);
                t
            }
        }
    }

    /// Purpose: Reset the memories and all blocks, the clock sources first and the mode control
    /// last, because it starts the clocks and the core.
    /// Reference: Req: MCU-007, TIME-012, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn reset(&mut self, now: SimTime, kind: ResetKind, boot: u32, crystals: &[(String, u32)]) {
        self.set_now(now);
        for m in &mut self.st.rams {
            m.reset(match kind {
                ResetKind::PowerOn => e200_memory::ResetKind::PowerOn,
                ResetKind::Destructive => e200_memory::ResetKind::Destructive,
                ResetKind::Functional => e200_memory::ResetKind::Functional,
            });
        }
        self.st.reservations.clear();
        if kind == ResetKind::PowerOn {
            for (name, hz) in crystals {
                if let Some(s) = slot(&self.device, name) {
                    let rate = Rate::hz((*hz).into());
                    self.call(s, |m, c| {
                        m.clock_changed(oscillators::CLOCK_CRYSTAL, rate, c)
                    });
                    self.settle();
                }
            }
        }
        let rank = |model: &str| match model {
            "ircosc" => 0,
            "xosc" => 1,
            "plldig" => 2,
            "mc_cgm" => 3,
            "mc_me" => 5,
            _ => 4,
        };
        let device = self.device.clone();
        let mut order: Vec<Slot> = (0..self.units.len()).collect();
        order.sort_by_key(|s| rank(&device.silicon.peripheral[*s].model));
        for s in order {
            if s == self.me {
                let boot_core = device.silicon.core.iter().find(|c| c.boot);
                self.call(s, |m, c| m.reset(kind, c));
                if let (Some(c), Some(Block::McMe(m))) = (boot_core, self.units[s].block_mut()) {
                    m.set_core_address(me_core(&device, c.id), boot);
                }
            } else if self.is_reset_by(s, kind) {
                self.call(s, |m, c| m.reset(kind, c));
            }
            self.settle();
        }
        self.st.buffers = Buffers::default();
        self.refresh_waits();
        self.refresh_injection();
        self.touched = true;
    }

    /// Assumption: a functional reset counts as a long one, because the request does not say.
    fn is_reset_by(&self, slot: Slot, kind: ResetKind) -> bool {
        use crate::definition::ResetCause::*;
        let cause = match kind {
            ResetKind::PowerOn => PowerOn,
            ResetKind::Destructive => Destructive,
            ResetKind::Functional => FunctionalLong,
        };
        let silicon = &self.device.silicon;
        let p = &silicon.peripheral[slot];
        let domain = p.reset.as_ref();
        let domain = domain.and_then(|n| silicon.reset_domain.iter().find(|d| d.name == *n));
        // The reset generation module keeps its own record of the cause.
        p.model == "mc_rgm" || domain.is_none_or(|d| d.cleared_by.contains(&cause))
    }

    fn call<R>(
        &mut self,
        slot: Slot,
        f: impl FnOnce(&mut dyn Peripheral, &mut Ctx) -> R,
    ) -> Option<R> {
        // An event can change what a core polls, and end an operation of the flash.
        if self.watched[slot] || slot == self.flash {
            self.watched[slot] = false;
            self.changes += 1;
        }
        self.enter(slot, f)
    }

    /// As [`Self::call`], for a register access, which [`Self::poll`] judges afterwards.
    fn enter<R>(
        &mut self,
        slot: Slot,
        f: impl FnOnce(&mut dyn Peripheral, &mut Ctx) -> R,
    ) -> Option<R> {
        if slot == self.flash || Some(slot) == self.smpu {
            self.words.renew();
        }
        let mut ctx = Ctx::new(self.now());
        let r = f(self.units[slot].model_mut()?, &mut ctx);
        let effects = ctx.into_effects();
        self.stack
            .extend(effects.into_iter().rev().map(|e| (slot, e)));
        if Some(slot) == self.siul2 {
            self.pad_updates(slot);
        } else if slot == self.me {
            self.mode_change();
        }
        Some(r)
    }

    fn pad_updates(&mut self, slot: Slot) {
        if let Some(Block::Siul2(s)) = self.units[slot].block_mut() {
            let updates = s.take_pad_updates();
            self.outbox.extend(updates.into_iter().map(|u| match u {
                PadUpdate::Pad { pad, config } => Outgoing::Pad {
                    mscr: pad,
                    config: config.into(),
                },
                PadUpdate::Input { imcr, mux } => Outgoing::Input {
                    imcr,
                    select: mux.source,
                    invert: mux.invert,
                },
            }));
        }
    }

    fn mode_change(&mut self) {
        let Some(Block::McMe(m)) = self.units[self.me].block() else {
            return;
        };
        let (new, old) = (m.mode(), self.st.mode);
        if new == old {
            return;
        }
        self.st.mode = new;
        const SAFE: u32 = 2;
        if (new == SAFE) != (old == SAFE) {
            self.outbox.push(Outgoing::SafeMode(new == SAFE));
        }
        if let Some(f) = self.fccu {
            let sink = fccu::CHIP_MODE + new as u16;
            self.call(f, |m, c| m.trigger(sink, true, c));
        }
    }

    /// Carries out effects until none is left.
    fn settle(&mut self) {
        let mut count = 0;
        while let Some((slot, effect)) = self.stack.pop() {
            count += 1;
            if count > LOOP_LIMIT {
                self.stack.clear();
                let name = &self.device.silicon.peripheral[slot].name;
                self.fail(format!(
                    "endless exchange of signals at one instant near {name}"
                ));
                return;
            }
            self.apply(slot, effect);
        }
        if count > 0 || !self.outbox.is_empty() {
            self.touched = true;
        }
        let Some(Block::Intc(i)) = self.units[self.intc].block() else {
            return;
        };
        let mut any = false;
        for (c, line) in self.st.external.iter_mut().enumerate() {
            let level = i.irq(c);
            if level != *line {
                self.touched = true;
                self.changes += 1;
            }
            *line = level;
            any |= level;
        }
        if any != self.st.woken {
            self.st.woken = any;
            self.call(self.me, |m, c| m.trigger(mc_me::WAKEUP, any, c));
            self.settle();
        }
    }

    pub fn suspect(&mut self) {
        self.suspicious = true;
        self.touched = true;
    }

    pub fn fail(&mut self, message: String) {
        self.problem.get_or_insert(message);
        self.touched = true;
    }

    fn apply(&mut self, slot: Slot, effect: Effect) {
        let layout = self.layout.clone();
        match effect {
            Effect::Schedule { at, token } => {
                if let Some(key) = self.st.keys.remove(&(slot, token)) {
                    self.st.events.cancel(key);
                }
                match self.st.events.schedule(at, Phase::Device, (slot, token)) {
                    Ok(key) => {
                        self.st.keys.insert((slot, token), key);
                    }
                    Err(e) => {
                        self.full |= matches!(e, SchedError::QueueFull { .. });
                        let name = &self.device.silicon.peripheral[slot].name;
                        self.fail(format!("event of {name} cannot be scheduled: {e}"));
                    }
                }
            }
            Effect::Cancel { token } => {
                if let Some(key) = self.st.keys.remove(&(slot, token)) {
                    self.st.events.cancel(key);
                }
            }
            Effect::Output { port, drive } => {
                let signal = port_signal(slot, port);
                if Some(slot) == self.siul2 || layout.signals.contains(&signal) {
                    self.outbox.push(Outgoing::Signal { signal, drive });
                }
                if let Some(dests) = layout.port_sinks.get(&(slot, port.0)) {
                    let level = matches!(
                        drive,
                        Drive::Active {
                            level: sim_nets::Level::High,
                            ..
                        }
                    );
                    set(&mut self.st.ports, (slot, port.0), level);
                    for d in dests {
                        self.deliver(*d, level);
                    }
                }
            }
            Effect::Irq { line, asserted } => {
                set(&mut self.st.irqs, (slot, line.0), asserted);
                for v in layout.irqs.get(&(slot, line.0)).into_iter().flatten() {
                    let lines = &layout.vectors[v];
                    let level = lines.iter().any(|l| self.st.irqs.contains(l));
                    self.source(*v, level);
                }
            }
            Effect::DmaRequest { line, asserted } => {
                set(&mut self.st.dma, (slot, line.0), asserted);
                for (mux, sink) in layout.dma.get(&(slot, line.0)).into_iter().flatten() {
                    self.call(*mux, |m, c| m.trigger(*sink, asserted, c));
                }
            }
            Effect::BusRead { id, addr, width } => {
                let attrs = Attrs::supervisor(self.master(slot));
                let r = self.access(addr, width, Access::Read, 0, attrs);
                self.call(slot, |m, c| m.bus_complete(id, r.map(|x| x.data), c));
            }
            Effect::BusWrite {
                id,
                addr,
                width,
                data,
            } => {
                let attrs = Attrs::supervisor(self.master(slot));
                let r = self.access(addr, width, Access::Write, data, attrs);
                self.call(slot, |m, c| m.bus_complete(id, r.map(|_| 0), c));
            }
            Effect::Trigger { source, level } => self.trigger(slot, source, level),
            Effect::RequestReset { kind, reason } => {
                let weight = |k| match k {
                    ResetKind::Functional => 0,
                    ResetKind::Destructive => 1,
                    ResetKind::PowerOn => 2,
                };
                let old = self.st.reset.as_ref().map(|r| weight(r.0));
                if old.is_none_or(|o| weight(kind) > o) {
                    self.st.reset = Some((kind, reason));
                }
            }
            Effect::ClockOutput { output, rate } => {
                for n in layout.clock_out.get(&(slot, output)).into_iter().flatten() {
                    self.clock(*n, rate);
                }
            }
            Effect::Frame { channel, bytes } => {
                if self.device.silicon.peripheral[slot].model == "flexcan" {
                    self.outbox.push(Outgoing::Can { slot, bytes });
                } else if let Some((to, port)) = layout.frames.get(&(slot, channel)) {
                    self.call(*to, |m, c| m.frame(*port, &bytes, c));
                }
                // Without a receiver the message ends at the edge of the device, as an Ethernet
                // frame does on a board without a PHY.
            }
            Effect::Unsupported { what } => {
                let p = &self.device.silicon.peripheral[slot];
                if p.start().is_some_and(|a| self.allowed(a)) {
                    self.st.guessed = true;
                } else {
                    self.fail(format!("{}: {what}", p.name));
                }
            }
        }
    }

    fn source(&mut self, vector: u16, level: bool) {
        let mut ctx = Ctx::new(self.now());
        if let Some(Block::Intc(i)) = self.units[self.intc].block_mut() {
            i.set_source(vector, level, &mut ctx);
        }
        let slot = self.intc;
        let effects = ctx.into_effects();
        self.stack
            .extend(effects.into_iter().rev().map(|e| (slot, e)));
    }

    fn trigger(&mut self, slot: Slot, source: u16, level: bool) {
        let layout = self.layout.clone();
        set(&mut self.st.triggers, (slot, source), level);
        if let Some(signal) = layout.trigger_key(slot, source) {
            let drive = Drive::strong(level);
            self.outbox.push(Outgoing::Signal { signal, drive });
        }
        if slot == self.me
            && let Some(slots) = source
                .checked_sub(mc_me::PERIPHERAL_CLOCK)
                .and_then(|n| layout.gates.get(&n))
        {
            for s in slots {
                self.gate(*s, !level);
            }
        }
        if let Some((to, line)) = layout.dma_done.get(&(slot, source))
            && level
        {
            self.call(*to, |m, c| m.dma_done(DmaLine(*line), c));
        }
        // Later sinks first, because each delivery puts its effects on the stack.
        for d in layout
            .triggers
            .get(&(slot, source))
            .into_iter()
            .flatten()
            .rev()
        {
            self.deliver(*d, level);
        }
    }

    /// Gives a sink the OR of its sources.
    fn deliver(&mut self, to: Dest, level: bool) {
        let layout = self.layout.clone();
        let sources = layout.sources.get(&to).map_or(&[][..], |v| v);
        let level = level
            || sources.len() > 1
                && sources.iter().any(|(s, n)| {
                    let key = (*s, *n);
                    let trigger = layout.triggers.get(&key).is_some_and(|d| d.contains(&to));
                    if trigger {
                        self.st.triggers.contains(&key)
                    } else {
                        self.st.ports.contains(&key)
                    }
                });
        match to {
            Dest::Sink(slot, sink) => {
                self.call(slot, |m, c| m.trigger(sink, level, c));
            }
            Dest::CoreClock(c) => {
                self.changes += 1;
                self.st.core_on[usize::from(c)] = level;
                self.touched = true;
            }
            Dest::CoreReset(c) if level => self.core_ops.push(CoreOp::Reset(c)),
            Dest::Nmi(c) if level => self.core_ops.push(CoreOp::Nmi(c)),
            Dest::MachineCheck(c) if level => self.core_ops.push(CoreOp::MachineCheck(c)),
            Dest::Critical(c) => {
                self.changes += 1;
                self.st.critical[usize::from(c)] = level;
                self.touched = true;
            }
            _ => {}
        }
    }

    /// Purpose: Pass a changed clock to its users.
    /// Reference: Req: MCU-013, TIME-013, TIME-014, plans/20261230_215228_e200-sim-parallel-build.md
    fn clock(&mut self, node: Node, rate: Option<Rate>) {
        if self.st.rates[node] == rate {
            return;
        }
        self.st.rates[node] = rate;
        let layout = self.layout.clone();
        if let Some(signal) = layout.pad_clocks.get(&node) {
            let signal = *signal;
            self.outbox.push(Outgoing::Clock { signal, rate });
        }
        for c in layout.core_clock.get(&node).into_iter().flatten() {
            self.st.core_rate[usize::from(*c)] = rate;
            self.touched = true;
        }
        // A monitor must never see a clock that is on but has no rate, or it reports a failure.
        if rate.is_none() {
            self.clock_present(node, false);
        }
        for (slot, input) in layout.clock_in.get(&node).into_iter().flatten() {
            if !self.st.gated[*slot] {
                self.call(*slot, |m, c| m.clock_changed(*input, rate, c));
            }
        }
        if rate.is_some() {
            self.clock_present(node, true);
        }
        for (_, by, to) in layout.derived.iter().filter(|d| d.0 == node) {
            self.clock(*to, rate.and_then(|r| r.divided_by((*by).into())));
        }
    }

    fn clock_present(&mut self, node: Node, on: bool) {
        let layout = self.layout.clone();
        for (slot, sink) in layout.clock_present.get(&node).into_iter().flatten() {
            self.call(*slot, |m, c| m.trigger(*sink, on, c));
        }
    }

    fn gate(&mut self, slot: Slot, off: bool) {
        if self.st.gated[slot] == off {
            return;
        }
        self.st.gated[slot] = off;
        self.changes += 1;
        let layout = self.layout.clone();
        for (node, users) in &layout.clock_in {
            for (_, input) in users.iter().filter(|u| u.0 == slot) {
                let rate = self.st.rates[*node].filter(|_| !off);
                self.call(slot, |m, c| m.clock_changed(*input, rate, c));
            }
        }
    }

    /// Logical bus master number.
    ///
    /// Reference: MPC5744PRM Rev. 6, Table 7-8; MPC5748GRM Rev. 7.1, Table 21-1
    fn master(&self, slot: Slot) -> MasterId {
        let p = crate::layout::is_p(&self.device);
        let block = &self.device.silicon.peripheral[slot];
        MasterId(match (block.model.as_str(), p) {
            ("edma", true) => 2,
            ("edma", false) => 4,
            _ if block.name == "ENET_1" => 14,
            _ => 5,
        })
    }

    pub fn next_event(&self) -> Option<SimTime> {
        self.st.events.peek().map(|(k, _)| k.time)
    }
    /// Handles the next event, which is due at `now`.
    pub fn run_event(&mut self, now: SimTime) {
        self.set_now(now);
        match self.st.events.pop_due(now) {
            Ok(Some((_, (slot, token)))) => {
                self.st.keys.remove(&(slot, token));
                self.call(slot, |m, c| m.event(token, c));
                self.settle();
            }
            Ok(None) => {}
            Err(e) => self.fail(e.to_string()),
        }
    }

    /// GPIO input data of a pad, and the inputs wired to the pad without a multiplexer.
    pub fn pad_level(&mut self, now: SimTime, mscr: u16, level: Logic) {
        self.set_now(now);
        if let Some(s) = self.siul2 {
            self.call(s, |m, c| m.input(Port(mscr), level, c));
        }
        let layout = self.layout.clone();
        for (slot, port) in layout.direct.get(&mscr).into_iter().flatten() {
            self.call(*slot, |m, c| m.input(*port, level, c));
        }
        self.settle();
    }
    pub fn input(&mut self, now: SimTime, imcr: u16, level: Logic) {
        self.set_now(now);
        if let Some((slot, port)) = self.layout.inputs.get(&imcr).copied() {
            self.call(slot, |m, c| m.input(port, level, c));
            self.settle();
        }
    }
    pub fn analog(&mut self, now: SimTime, mscr: u16, microvolts: Option<i64>) {
        self.set_now(now);
        let layout = self.layout.clone();
        for (slot, port) in layout.analog.get(&mscr).into_iter().flatten() {
            self.call(*slot, |m, c| m.analog_input(*port, microvolts, c));
        }
        self.settle();
    }
    /// Level of RESET_B.
    ///
    /// Assumption: the reset takes the length of the model's sequence, also when the pin stays
    /// low for longer.
    pub fn reset_pin(&mut self, now: SimTime, low: bool) {
        self.set_now(now);
        if let Some(s) = slot(&self.device, "MC_RGM") {
            use sim_peripherals::system::mc_rgm::mpc5744p::EXTERNAL;
            self.call(s, |m, c| m.trigger(EXTERNAL, low, c));
            self.settle();
        }
    }
    pub fn can(&mut self, now: SimTime, slot: usize, bytes: &[u8]) {
        self.set_now(now);
        self.call(slot, |m, c| m.frame(0, bytes, c));
        self.settle();
    }

    /// Vector offset of the interrupt that `core` accepts, in hardware vector mode.
    ///
    /// Reference: MPC5744PRM Rev. 6, 21.4; MPC5748GRM Rev. 7.1, chapter 19
    /// Reference: Req: CPU-024, MCU-012, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn acknowledge(&mut self, core: usize) -> Option<u32> {
        let mut ctx = Ctx::new(self.now());
        let vector = match self.units[self.intc].block_mut() {
            Some(Block::Intc(i)) => i.acknowledge(core, &mut ctx),
            _ => None,
        };
        let slot = self.intc;
        let effects = ctx.into_effects();
        self.stack
            .extend(effects.into_iter().rev().map(|e| (slot, e)));
        self.settle();
        vector.map(|v| 4 * u32::from(v))
    }

    /// Purpose: Do what the boot code in the BAF does after it found a header: service the
    /// watchdog, disable the BAF, give MC_ME the enabled cores and their start addresses, and
    /// change from DRUN to DRUN, which resets the cores into the program.
    /// Rationale: The BAF contents are not published, so its effects on registers are applied
    /// through the bus instead of running it.
    /// Assumptions: The boot code takes no time. Its RAM from 0x400BFD00 stays without contents.
    /// Reference: MPC5748GRM Rev. 7.1, 57.1.3, 57.1.5 and 57.1.7
    /// Reference: Req: FW-004, MCU-007, MCU-013, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn boot_code(&mut self, starts: &[(u8, u32)]) {
        const DRUN: u64 = 1 << 3;
        let device = self.device.clone();
        let base = |name| {
            slot(&device, name)
                .and_then(|s| device.silicon.peripheral[s].base)
                .unwrap_or(0)
        };
        let (flash, watchdog, me) = (base("PFLASH"), base("SWT_0"), base("MC_ME"));
        let mut writes = vec![
            (flash + 8, Width::Word, 0x0001_0000),
            (watchdog + 0x10, Width::Word, 0xA602),
            (watchdog + 0x10, Width::Word, 0xB480),
        ];
        for c in device.silicon.core.iter().filter(|c| c.programmable) {
            let n = me_core(&device, c.id);
            let start = starts.iter().find(|s| s.0 == c.id).map(|s| s.1);
            let run = if start.is_some() { DRUN } else { 0 };
            writes.push((me + 0x1C4 + 2 * n, Width::Half, run));
            if let Some(start) = start {
                writes.push((me + 0x1E0 + 4 * n, Width::Word, u64::from(start | 1)));
            }
        }
        writes.extend([0x3000_5AF0, 0x3000_A50F].map(|key| (me + 4, Width::Word, key)));
        for (addr, width, data) in writes {
            if let Err(e) = self.write(addr, width, data, Attrs::supervisor(MasterId(0))) {
                self.fail(format!("the emulated boot code failed: {e}"));
            }
        }
    }

    pub fn core_address(&self, core: u8) -> u32 {
        match self.units[self.me].block() {
            Some(Block::McMe(m)) => m.core_address(me_core(&self.device, core)).unwrap_or(0),
            _ => 0,
        }
    }

    pub fn flash(&self) -> Option<&FlashStore> {
        match self.units[self.flash].block() {
            Some(Block::Flash(f)) => Some(f.array()),
            _ => None,
        }
    }
    pub fn flash_mut(&mut self) -> Option<&mut FlashStore> {
        self.words.renew();
        match self.units[self.flash].block_mut() {
            Some(Block::Flash(f)) => Some(f.array_mut()),
            _ => None,
        }
    }
    /// Array address behind a flash window.
    fn flash_address(&self, addr: u32) -> Option<u32> {
        let window = self.flash_map.iter().find(|w| w.0 <= addr && addr <= w.1)?;
        Some(addr - window.2)
    }

    /// Writes memory as a programmer or debugger does.
    pub fn poke(&mut self, addr: u32, bytes: &[u8]) -> Result<(), String> {
        let Ok(len) = u32::try_from(bytes.len()) else {
            return Err("too many bytes".into());
        };
        if len == 0 {
            return Ok(());
        }
        if let Some(m) = self.st.rams.iter_mut().find(|m| m.contains(addr, len)) {
            return m.load(addr, bytes).map_err(|e| format!("{e:?}"));
        }
        let target = self.flash_address(addr);
        let region = target.and_then(|a| Some((a, self.flash_mut()?.region(a, len)?)));
        match region {
            Some((a, m)) => m.load(a, bytes).map_err(|e| format!("{e:?}")),
            None => Err(format!(
                "no memory holds {len} bytes at 0x{addr:08X} on {}",
                self.device.name()
            )),
        }
    }

    fn allowed(&self, addr: u32) -> bool {
        self.allow.iter().any(|(a, b)| (*a..=*b).contains(&addr))
    }

    /// Rebuilds what follows from the state after a restore.
    pub fn renew(&mut self) {
        self.words.renew();
        self.refresh_waits();
        self.refresh_injection();
    }

    fn refresh_waits(&mut self) {
        let of = |offset| {
            let model = self.units[self.pflash?].model()?;
            model.peek(offset, Width::Word)
        };
        // PFCR1, PFCR2 and PFCR4, then PFCR3. The MPC5744P has one port.
        let control = [0, 4, 0x18].map(|offset| of(offset).unwrap_or(0));
        self.flash_timing = flash_port::Settings::new(control, of(8).unwrap_or(0));
        if self.timed {
            self.flash_timing.apply(&mut self.st.buffers);
        }
        // PRCR1[FT_DIS], bit 31.
        for (waits, controller) in self.ram_waits.iter_mut().zip(&self.ram_controllers) {
            let v = controller.and_then(|s| self.units[s].model()?.peek(0, Width::Word));
            *waits = v.unwrap_or(0) & 1;
        }
    }

    fn access(
        &mut self,
        addr: u32,
        width: Width,
        access: Access,
        data: u64,
        attrs: Attrs,
    ) -> Result<BusResponse, BusError> {
        let error = |kind| BusError {
            addr,
            access,
            width,
            kind,
        };
        // Purpose: Let the protection unit judge what crosses the crossbar.
        // Rationale: It sits at the slave ports. A core has its own way to its data memory.
        // Reference: MPC5744PRM Rev. 6, 7.4.4 and 20.3.2
        // Reference: Req: MEM-006, plans/20261230_215228_e200-sim-parallel-build.md
        if let Some(s) = self.smpu
            && matches!(self.units[s].block(), Some(Block::Smpu(p)) if p.enabled())
            && !self.is_own_memory(addr, attrs.master)
            && let Some(Block::Smpu(p)) = self.units[s].block_mut()
        {
            let kind = match access {
                Access::Fetch => SmpuAccessKind::Fetch,
                Access::Read => SmpuAccessKind::Read,
                Access::Write => SmpuAccessKind::Write,
            };
            let decision = p.check(SmpuAccess {
                addr,
                master: attrs.master.0,
                supervisor: attrs.supervisor,
                kind,
                pid: None,
            });
            if !decision.allowed {
                self.changes += 1;
                return Err(error(BusErrorKind::Denied));
            }
        }
        if self.injecting {
            self.check_crossbar(addr, attrs.master);
        }
        let len = width.bytes();
        if let Some(n) = self.st.rams.iter().position(|m| m.contains(addr, len)) {
            let own = self.meets(addr, len, attrs.master);
            if own == Some(false) {
                self.changes += 1;
            }
            let m = &mut self.st.rams[n];
            // A write of the whole doubleword does not read it, and repairs it.
            let whole = access == Access::Write && len == 8 && addr.is_multiple_of(8);
            let upset = !whole && m.is_upset(addr, width);
            let mut found = if upset {
                errors::errors(m, addr, width)
            } else {
                [None; 2]
            };
            let r = if access == Access::Write {
                let mine = |m: &u8, a: &mut u32| *m == attrs.master.0 || *a != addr & !7;
                let held = self.st.reservations.len();
                self.st.reservations.retain(mine);
                let r = m.replace(addr, width, data);
                if self.st.reservations.len() != held {
                    self.changes += 1;
                } else if r != Ok(false) && own != Some(true) {
                    self.changes += 1;
                    self.unrelated += u64::from(own.is_none());
                }
                r.map(|_| 0)
            } else {
                m.read(addr, width)
            };
            if r.is_err() && !upset {
                found = errors::errors(m, addr, width);
            }
            if upset || r.is_err() {
                self.ram_errors(found, access, attrs.master);
            }
            let wait_states = self.ram_wait(n, addr, access, attrs.master);
            return r
                .map_err(error)
                .map(|data| BusResponse { data, wait_states });
        }
        if let Some(target) = self.flash_address(addr) {
            return self
                .flash_access(addr, target, width, access, data, attrs.master)
                .map_err(error);
        }
        match self.layout.at(addr) {
            Some(slot) => {
                let r = self.register(slot, addr, width, access, data, attrs);
                let r = r.map_err(|e| BusError { addr, width, ..e });
                r.map(|data| BusResponse {
                    data,
                    wait_states: 0,
                })
            }
            None => {
                self.changes += 1;
                let rom = self.device.memory_at(addr);
                if let Some(m) = rom {
                    let what = format!("the contents of {} are not in the manual", m.name);
                    self.fail(format!("{access:?} at 0x{addr:08X}: {what}"));
                    return Err(error(BusErrorKind::Unsupported { what }));
                }
                Err(error(BusErrorKind::Unmapped))
            }
        }
    }

    /// Purpose: Read memory without the general path, which every instruction would pay for.
    /// Constraints: `None` leaves the access to `access`, which gives the same result for all
    /// that is answered here: RAM and flash while the protection unit is off.
    /// Reference: Req: MCU-010, plans/20261230_215228_e200-sim-parallel-build.md
    #[inline]
    fn read_memory(
        &mut self,
        addr: u32,
        width: Width,
        access: Access,
        master: MasterId,
    ) -> Option<BusResponse> {
        if let Some(s) = self.smpu
            && let Some(Block::Smpu(p)) = self.units[s].block()
            && p.enabled()
        {
            return None;
        }
        if let Some(target) = self.flash_address(addr) {
            let Some(Block::Flash(f)) = self.units[self.flash].block() else {
                return None;
            };
            if !f.idle() {
                return None;
            }
            if let Some(data) = f.array().read_clean(target & !7, Width::Double) {
                self.words.set(addr, data);
            }
            let data = f.array().read_clean(target, width)?;
            let wait_states = self.flash_wait(target, access, master);
            return Some(BusResponse { data, wait_states });
        }
        let len = width.bytes();
        let n = self.st.rams.iter().position(|m| m.contains(addr, len))?;
        let ram = &self.st.rams[n];
        if ram.is_upset(addr, width) {
            return None;
        }
        let data = ram.read(addr, width).ok()?;
        if self.meets(addr, len, master) == Some(false) {
            self.changes += 1;
        }
        let wait_states = self.ram_wait(n, addr, access, master);
        Some(BusResponse { data, wait_states })
    }

    /// Purpose: Give the wait states of a RAM access: one for a read while PRCR1[FT_DIS] is 1.
    /// Constraints: Only the Z4 cores have the clock of the RAM controller. The manuals do not
    /// say how a wait state appears to a master with a slower clock, and a store buffer hides
    /// that of a small write from a Z4 core. docs/timing.html lists what is left out.
    /// Reference: MPC5744PRM Rev. 6, 30.3.1.2; MPC5748GRM Rev. 7.1, 72.4.1.2 and Table 9-5
    /// Reference: Req: MEM-016, MODE-008, plans/20261230_215228_e200-sim-parallel-build.md
    #[inline]
    fn ram_wait(&mut self, ram: usize, addr: u32, access: Access, master: MasterId) -> u32 {
        if !self.timed || access == Access::Write {
            return 0;
        }
        if access == Access::Fetch && !self.st.buffers.needs_bus(master.0, addr) {
            return 0;
        }
        match self.fast_cores.contains(&master.0) {
            true => self.ram_waits[ram],
            false => 0,
        }
    }

    fn flash_access(
        &mut self,
        bus_addr: u32,
        addr: u32,
        width: Width,
        access: Access,
        data: u64,
        master: MasterId,
    ) -> Result<BusResponse, BusErrorKind> {
        let slot = self.flash;
        let Some(Block::Flash(f)) = self.units[slot].block_mut() else {
            return Err(BusErrorKind::Unmapped);
        };
        if access == Access::Write {
            self.words.renew();
            self.changes += 1;
            return match f.interlock_write(addr, width, data) {
                InterlockResult::Accepted => {
                    self.st.buffers.clear(self.flash_port(access, master));
                    Ok(BusResponse::default())
                }
                InterlockResult::Ignored => Ok(BusResponse::default()),
                InterlockResult::Error => Err(BusErrorKind::Denied),
            };
        }
        if !f.read_allowed(addr) {
            self.changes += 1;
            return Err(BusErrorKind::Denied);
        }
        let data = if f.array().is_upset(addr, width) {
            self.changes += 1;
            self.flash_errors(bus_addr, addr, width, access, master)?
        } else {
            f.array().read(addr, width)?
        };
        let wait_states = self.flash_wait(addr, access, master);
        Ok(BusResponse { data, wait_states })
    }

    /// Port of the flash controller that serves a master.
    /// Reference: MPC5744PRM Rev. 6, 31.2 (one port); MPC5748GRM Rev. 7.1, Table 16-1
    fn flash_port(&self, access: Access, master: MasterId) -> usize {
        match (self.one_port, master.0, access) {
            (true, _, _) | (_, 0, Access::Fetch) => 0,
            (_, 1, Access::Read | Access::Write) => 0,
            (_, 0, _) | (_, 1, _) => 1,
            _ => 2,
        }
    }

    /// Wait states of a read from flash that succeeds.
    /// Constraints: During a program or erase operation no line is fetched ahead.
    #[inline]
    fn flash_wait(&mut self, addr: u32, access: Access, master: MasterId) -> u32 {
        let fetch = access == Access::Fetch;
        if !self.timed || fetch && !self.st.buffers.needs_bus(master.0, addr) {
            return 0;
        }
        // Two masters that share buffers do not have loops of their own.
        if self.reader != master.0 && self.flash_timing.fills() {
            self.reader = master.0;
            self.changes += 1;
        }
        let read = flash_port::Read {
            port: self.flash_port(access, master),
            master: master.0,
            fetch,
            addr,
        };
        let block = self.units[self.flash].block();
        let exists = |line: u32| {
            let Some(Block::Flash(f)) = block else {
                return false;
            };
            f.idle() && (0..4).all(|n| f.array().read(line + 8 * n, Width::Double).is_ok())
        };
        self.flash_timing.read(&mut self.st.buffers, read, exists)
    }

    /// Purpose: Run one register access, or stop with a diagnostic when no model covers it.
    /// Constraints: A register in an allowed range reads as zero instead, and the run no longer
    /// qualifies as evidence.
    /// Reference: Req: SAFE-003, MCU-032, plans/20261230_215228_e200-sim-parallel-build.md
    fn register(
        &mut self,
        slot: Slot,
        addr: u32,
        width: Width,
        access: Access,
        data: u64,
        attrs: Attrs,
    ) -> Result<u64, BusError> {
        if width == Width::Double {
            let (hi, lo) = ((data >> 32), data & 0xFFFF_FFFF);
            let hi = self.register(slot, addr, Width::Word, access, hi, attrs)?;
            let lo = self.register(slot, addr + 4, Width::Word, access, lo, attrs)?;
            return Ok(hi << 32 | lo);
        }
        let device = self.device.clone();
        let p = &device.silicon.peripheral[slot];
        let offset = addr - p.base.unwrap_or(0);
        let write = access == Access::Write;
        let missing = match &self.units[slot] {
            Unit::Missing(why) => Some(why.clone()),
            _ if self.st.gated[slot] => Some(
                "the peripheral clock is off, and the manual does not define the access".into(),
            ),
            _ => {
                let traps = self.traps.iter();
                let hit = traps
                    .filter(|t| !write && t.0 == slot)
                    .find(|t| offset < t.1 + 4 && t.1 < offset + width.bytes());
                hit.map(|t| t.2.to_owned())
            }
        };
        let before = self.sample(slot, offset, write);
        let result = match missing {
            Some(what) => Err(BusErrorKind::Unsupported { what }),
            None => {
                self.units[slot].set_access(attrs.master.0, attrs.supervisor);
                let r = if write {
                    self.enter(slot, |m, c| {
                        m.write(offset, width, data as u32, c).map(|()| 0)
                    })
                } else {
                    self.enter(slot, |m, c| m.read(offset, width, c))
                };
                if write
                    && (Some(slot) == self.pflash || self.ram_controllers.contains(&Some(slot)))
                {
                    self.refresh_waits();
                }
                if write && self.checkers.contains(&Some(slot)) {
                    self.refresh_injection();
                }
                r.unwrap_or(Ok(0)).map_err(|e| e.kind)
            }
        };
        let count = self.st.coverage.entry((slot, offset)).or_default();
        if write {
            count.1 += 1;
        } else {
            count.0 += 1;
        }
        let steady = self.poll(slot, offset, width, !write && result.is_ok(), attrs);
        debug_assert!(
            !steady || before.is_none_or(|b| b == self.saved(slot)),
            "a steady read of {}+0x{offset:X} changed the model",
            p.name
        );
        let result = match result {
            Err(BusErrorKind::Unsupported { .. }) if self.allowed(addr) => {
                self.st.guessed = true;
                Ok(0)
            }
            Err(BusErrorKind::Unsupported { what }) => {
                let direction = if write { "write" } else { "read" };
                let bits = 8 * width.bytes();
                let what = format!("{}+0x{offset:X}, {bits}-bit {direction}: {what}", p.name);
                self.fail(what.clone());
                Err(BusErrorKind::Unsupported { what })
            }
            r => r,
        };
        if let Some(t) = &mut self.traced {
            t.push(Touch {
                slot,
                offset,
                width,
                write: write.then_some(data as u32),
                read: result.as_ref().ok().filter(|_| !write).copied(),
            });
        }
        result.map(u64::from).map_err(|kind| BusError {
            addr,
            access,
            width,
            kind,
        })
    }

    pub fn capabilities(&self) -> Vec<Capability> {
        let mut out = vec![];
        for (p, u) in self.device.silicon.peripheral.iter().zip(&self.units) {
            match u {
                Unit::Missing(why) => out.push(Capability {
                    feature: p.name.clone(),
                    status: CapabilityStatus::Unsupported,
                    note: why.clone(),
                }),
                _ => {
                    let list = u.model().map(|m| m.capabilities()).unwrap_or_default();
                    out.extend(list.into_iter().map(|c| Capability {
                        feature: format!("{}: {}", p.name, c.feature),
                        ..c
                    }));
                }
            }
        }
        for (slot, offset, why) in &self.traps {
            let name = &self.device.silicon.peripheral[*slot].name;
            out.push(Capability {
                feature: format!("{name}: reads of the register at 0x{offset:X}"),
                status: CapabilityStatus::Unsupported,
                note: (*why).to_owned(),
            });
        }
        let records = factory::records(&self.device).iter();
        out.extend(records.map(|(name, what)| Capability {
            feature: format!("DCF record {name}: {what}"),
            status: CapabilityStatus::Unsupported,
            note: "the device starts as without this record".into(),
        }));
        // The faults have their own list.
        let other = |what: &&String| !what.contains(" to FCCU.NCF");
        out.extend(
            self.layout
                .unconnected
                .iter()
                .filter(other)
                .map(|what| Capability {
                    feature: what.clone(),
                    status: CapabilityStatus::Unsupported,
                    note: "no model drives or receives this connection".into(),
                }),
        );
        out.extend(self.silent_faults());
        out
    }

    /// Purpose: Name every fault input of the FCCU that never reports.
    /// Rationale: Firmware that relies on such a fault sees none, which looks like a healthy
    /// device.
    /// Reference: Req: MCU-032, ACC-012, plans/20261230_215228_e200-sim-parallel-build.md
    fn silent_faults(&self) -> Vec<Capability> {
        let silicon = &self.device.silicon;
        let reports = |(slot, source, to): (Slot, u16, &Dest)| match to {
            Dest::Sink(s, n) if Some(*s) == self.fccu => {
                // No peripheral model reports errors of its memory to the MEMU.
                let from_memu = silicon.peripheral[slot].model == "memu";
                (!from_memu || !(3..6).contains(&source)).then_some(*n)
            }
            _ => None,
        };
        let live = self.layout.triggers.iter();
        let live = live.flat_map(|((slot, n), to)| to.iter().map(|t| (*slot, *n, t)));
        let mut live: BTreeSet<u16> = live.filter_map(reports).collect();
        live.extend(self.layout.checks.values().filter_map(|to| match to {
            Dest::Sink(_, n) => Some(*n),
            _ => None,
        }));
        let error_input = |to: &&(Slot, Port)| Some(to.0) == self.fccu && to.1 == fccu::ERROR_INPUT;
        if self.layout.inputs.values().any(|to| error_input(&to)) {
            live.insert(fccu::ERROR_INPUT_FAULT);
        }
        live.extend(match self.lockstep {
            LockstepMode::Off => &[][..],
            LockstepMode::On => &[lockstep::INTERFACE, lockstep::DATA_MEMORY],
            LockstepMode::Disabled => &[lockstep::DISABLED],
        });
        let mut faults: Vec<(u16, &String)> = silicon
            .fault
            .iter()
            .filter_map(|(name, text)| Some((name.strip_prefix("NCF")?.parse().ok()?, text)))
            .collect();
        faults.sort();
        let silent = faults.into_iter().filter(|(n, _)| !live.contains(n));
        silent
            .map(|(n, text)| Capability {
                feature: format!("FCCU fault NCF{n}: {text}"),
                status: CapabilityStatus::Unsupported,
                note: "never reported. Firmware that relies on this fault sees none".into(),
            })
            .collect()
    }

    /// Notes that a core does something that is not repeatable.
    /// Notes a register access. One that is not a steady read counts as a change.
    ///
    /// Constraints: The recorded touches of an active register trace must not be left out, so
    /// nothing is steady then.
    /// Reference: Req: TIME-004, plans/20261231_111250_simulation-speed.md
    fn poll(&mut self, slot: Slot, offset: u32, width: Width, read: bool, by: Attrs) -> bool {
        let by = (by.master.0, by.supervisor);
        let same = std::mem::replace(&mut self.accessor[slot], by) == by;
        let steady = read
            && same
            && self.traced.is_none()
            && (self.units[slot].model()).is_some_and(|m| m.steady(offset, width));
        let list = self.polls.get_mut(usize::from(by.0));
        if let Some(polls) = list.filter(|p| steady && p.len() < MOST_POLLS) {
            polls.push((slot, offset));
            self.watched[slot] = true;
        } else {
            self.changes += 1;
        }
        steady
    }
    /// Counts the register reads of one round `times` more times.
    pub fn repeat_polls(&mut self, polls: &[(Slot, u32)], times: u64) {
        for at in polls {
            self.st.coverage.entry(*at).or_default().0 += times;
        }
    }
    /// Purpose: Tell whether a word is RAM that nothing but the cores looks at.
    /// Reference: Req: TIME-004, plans/20261231_111250_simulation-speed.md
    pub fn is_plain(&self, addr: u32) -> bool {
        let smpu = self.smpu.and_then(|s| self.units[s].block());
        let protected = matches!(smpu, Some(Block::Smpu(p)) if p.enabled());
        let ram = self.st.rams.iter().find(|m| m.contains(addr, 4));
        !protected
            && !self.injecting
            && self.traced.is_none()
            && self.st.reservations.is_empty()
            && ram.is_some_and(|m| !m.is_upset(addr & !7, Width::Double))
    }
    pub fn is_flash(&self, addr: u32) -> bool {
        self.flash_address(addr).is_some()
    }
    /// Slot and offset of a register whose word can be polled.
    pub fn steady_register(&self, addr: u32) -> Option<(Slot, u32)> {
        let slot = self.layout.at(addr)?;
        let offset = addr - self.device.silicon.peripheral[slot].base?;
        let model = self.units[slot].model()?;
        let trapped = |t: &(Slot, u32, &str)| t.0 == slot && t.1 & !3 == offset;
        let good = self.traced.is_none()
            && !self.st.gated[slot]
            && !self.traps.iter().any(trapped)
            && model.steady(offset, Width::Word);
        good.then_some((slot, offset))
    }
    /// Gives words to a counting loop of one core, and watches the registers that it polls. False
    /// when another loop uses one of the words.
    pub fn reserve(&mut self, core: usize, words: &[u32], polls: &[(Slot, u32)]) -> bool {
        self.private.retain(|p| usize::from(p.0) != core);
        if self.private.iter().any(|p| words.contains(&p.1)) {
            return false;
        }
        polls.iter().for_each(|p| self.watched[p.0] = true);
        self.private.extend(words.iter().map(|a| (core as u8, *a)));
        true
    }
    /// The value that a word has after the skipped rounds of its loop.
    pub fn count_to(&mut self, addr: u32, value: u32) {
        if let Some(m) = self.st.rams.iter_mut().find(|m| m.contains(addr, 4)) {
            // `is_plain` rules out an error.
            let _ = m.replace(addr, Width::Word, value.into());
        }
    }
    /// Whether an access meets a word that belongs to a counting loop: its own, or another's.
    fn meets(&self, addr: u32, len: u32, master: MasterId) -> Option<bool> {
        let hit = |p: &&(u8, u32)| p.1 < addr.saturating_add(len) && addr < p.1 + 4;
        // An access can meet a word of its own and one of another loop.
        let mut hits = self.private.iter().filter(hit).map(|p| p.0 == master.0);
        let first = hits.next()?;
        Some(first && hits.all(|own| own))
    }
    /// Whether the buffers of the flash controller depend on who reads when.
    pub fn order_matters(&self) -> bool {
        self.timed && self.flash_timing.fills()
    }
    pub fn changes(&self) -> u64 {
        self.changes
    }
    pub fn seen(&self) -> Seen {
        Seen {
            changes: self.changes,
            concerns: self.changes - self.unrelated,
        }
    }
    fn saved(&self, slot: Slot) -> Option<Vec<u8>> {
        self.units[slot].model().map(|m| m.save())
    }
    /// The state of a model before some of the reads, for a check in debug builds.
    fn sample(&self, slot: Slot, offset: u32, write: bool) -> Option<Option<Vec<u8>>> {
        let count = self.st.coverage.get(&(slot, offset)).map_or(0, |c| c.0);
        let check = cfg!(debug_assertions) && !write && (count + 1).is_power_of_two();
        check.then(|| self.saved(slot))
    }
    pub fn interfere(&mut self) {
        self.changes += 1;
    }

    /// What a core can see around it, for the search for idle loops.
    pub fn outside(&mut self, core: usize, tick: u64) -> Outside<'_> {
        Outside {
            seen: self.seen(),
            buffers: &self.st.buffers,
            tick,
            polls: &mut self.polls[core],
            private: &mut self.private,
        }
    }

    /// Reads without side effects.
    pub fn look(&self, addr: u32, width: Width) -> Option<u64> {
        let len = width.bytes();
        if let Some(m) = self.st.rams.iter().find(|m| m.contains(addr, len)) {
            return m.peek(addr, width);
        }
        if let Some(a) = self.flash_address(addr) {
            return self.flash()?.peek(a, width);
        }
        let slot = self.layout.at(addr)?;
        let offset = addr - self.device.silicon.peripheral[slot].base?;
        let model = self.units[slot].model()?;
        if width == Width::Double {
            let hi = model.peek(offset, Width::Word)?;
            let lo = model.peek(offset + 4, Width::Word)?;
            return Some(u64::from(hi) << 32 | u64::from(lo));
        }
        model.peek(offset, width).map(u64::from)
    }
}

fn set(all: &mut BTreeSet<(usize, u16)>, key: (usize, u16), on: bool) {
    if on {
        all.insert(key);
    } else {
        all.remove(&key);
    }
}

impl System {
    /// A read that is not a word of flash seen before, or that has wait states.
    #[inline(never)]
    fn read_slowly(
        &mut self,
        addr: u32,
        width: Width,
        access: Access,
        attrs: Attrs,
    ) -> Result<BusResponse, BusError> {
        if !attrs.reservation && !self.injecting && self.stack.is_empty() && self.outbox.is_empty()
        {
            if let Some(data) = self.words.get(addr, width) {
                debug_assert_eq!(self.look(addr, width), Some(data), "flash at 0x{addr:08X}");
                let target = self.flash_address(addr);
                let wait_states =
                    target.map_or(0, |target| self.flash_wait(target, access, attrs.master));
                return Ok(BusResponse { data, wait_states });
            }
            if let Some(r) = self.read_memory(addr, width, access, attrs.master) {
                return Ok(r);
            }
        }
        let r = self.access(addr, width, access, 0, attrs);
        if r.is_err() {
            self.suspect();
        }
        if !self.stack.is_empty() || !self.outbox.is_empty() {
            self.settle();
        }
        if attrs.reservation && r.is_ok() {
            self.changes += 1;
            self.st.reservations.insert(attrs.master.0, addr & !7);
        }
        r
    }
}

impl Bus for System {
    #[inline]
    fn read(
        &mut self,
        addr: u32,
        width: Width,
        access: Access,
        attrs: Attrs,
    ) -> Result<BusResponse, BusError> {
        if !attrs.reservation
            && !self.injecting
            && !self.timed
            && self.stack.is_empty()
            && self.outbox.is_empty()
            && let Some(data) = self.words.get(addr, width)
        {
            debug_assert_eq!(self.look(addr, width), Some(data), "flash at 0x{addr:08X}");
            return Ok(BusResponse {
                data,
                wait_states: 0,
            });
        }
        self.read_slowly(addr, width, access, attrs)
    }
    fn write(
        &mut self,
        addr: u32,
        width: Width,
        data: u64,
        attrs: Attrs,
    ) -> Result<BusResponse, BusError> {
        let r = self.access(addr, width, Access::Write, data, attrs);
        if r.is_err() {
            self.suspect();
        }
        if !self.stack.is_empty() || !self.outbox.is_empty() {
            self.settle();
        }
        r
    }
    /// The store is done when no other master wrote the reserved doubleword.
    fn write_conditional(
        &mut self,
        addr: u32,
        width: Width,
        data: u64,
        attrs: Attrs,
    ) -> Result<bool, BusError> {
        self.changes += 1;
        if self.st.reservations.remove(&attrs.master.0) != Some(addr & !7) {
            return Ok(false);
        }
        self.write(addr, width, data, attrs).map(|_| true)
    }
    fn peek(&self, addr: u32, width: Width) -> Option<u64> {
        self.look(addr, width)
    }
}
