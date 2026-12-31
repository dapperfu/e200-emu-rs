//! The simulator that every front end uses: devices and boards on shared nets.
//!
//! # Order at one instant
//!
//! 1. stimuli and faults, in the order in which they were given, then pad delays and filters;
//! 2. events of the devices, in the order of the configuration;
//! 3. CAN networks;
//! 4. instructions, by device and core.
//!
//! Each step settles all nets and all signals between blocks before the next one starts.
//!
//! Reference: Req: TIME-001, TIME-004, TIME-005, TIME-006, TIME-018, plans/20261230_215228_e200-sim-parallel-build.md
use crate::assembly::{Place, RESET, STOPPED, Unit, board};
use crate::definition::Active;
use crate::hits::{Hits, Probe};
use crate::network::{Member, Network};
use crate::snapshot;
use e200_core::{Core, RunState, Watchpoint};
use e200_isa::{Decoder, Op};
use e200_memory::Width;
use serde::{Deserialize, Serialize};
use sim_kernel::{Phase, SchedError, Scheduler, SimTime, TickClock};
use sim_mcu::control::*;
use sim_mcu::{Outgoing, PadSetting, Pause, Saved};
use sim_nets::{
    Change, Drive, EndpointId, Fault, FaultId, Logic, NetId, NetState, NetValue, Node, Thresholds,
    Update,
};
use sim_pads::{
    BankId, DriveReason, DriverMode, Fabric, FabricUpdate, InputSelect, PadConfig, PadEvent, PadId,
    PadKind, Pull, Selector, SignalId,
};
use sim_peripherals::comms::can::{self, CanRequest};
use sim_peripherals::{CapabilityStatus, ResetKind};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::{Debug, Display};

/// Trace events kept.
const TRACE_LIMIT: usize = 1 << 16;
/// Exchanges between devices at one instant before the bench assumes an endless loop.
const LOOP_LIMIT: u32 = 100_000;
/// [`SimControl::step`] gives a sleeping core this much virtual time to wake up: one second.
const STEP_LIMIT: u64 = 1_000_000_000_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Stimulus {
    Drive(EndpointId, Drive),
    Fault(String, Option<Fault>),
    Wake(BankId, PadId),
    /// A frame from outside, with its source name, for the network of a controller.
    Can(Member, can::CanFrame, String),
    Cells(CellFault),
    Core(String, usize, CoreFault),
}

/// What an endpoint name stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Target {
    Pin {
        device: usize,
        pad: PadId,
        pin: EndpointId,
        net: Option<NetId>,
    },
    Net(NetId),
}

/// Everything that changes in a run, apart from the devices. A snapshot contains it.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct World {
    now: SimTime,
    state: SimState,
    stop: Option<StopReason>,
    fabric: Fabric,
    events: Scheduler<Stimulus>,
    /// Endpoints of external drivers by source and net.
    sources: BTreeMap<(String, String), EndpointId>,
    faults: BTreeMap<String, FaultId>,
    nets: Vec<String>,
    channels: Vec<String>,
    targets: Vec<Target>,
    seen: Vec<(Logic, Option<i64>, bool)>,
    edges: VecDeque<Edge>,
    next_edge: u64,
    networks: Vec<Network>,
    trace: VecDeque<TraceEvent>,
    next_trace: u64,
    /// SHA-256 of the program of each device.
    loaded: Vec<Option<[u8; 32]>>,
    resets: Vec<ResetCount>,
    /// Injected faults of memory cells since the program was loaded.
    cells: Vec<CellFault>,
    /// Whether each reset pin is low.
    held: Vec<bool>,
    /// A debugger changed the guest.
    dirty: bool,
    hits: Vec<Hits>,
    clocks: Vec<PinClock>,
}

/// A clock that a device offers to its pads.
///
/// Purpose: Show a clock at a pin without paying for its edges in every run.
/// Rationale: The level is a function of the time alone. Edges are made only while `live`: a
/// pad puts the clock out and a channel, an input buffer, another endpoint or a fault can tell.
/// Otherwise the level is brought up to date when a run ends, so that observation changes
/// nothing else.
/// Assumptions: The duty cycle is one half, and the clock starts with its low half when its
/// rate changes. The manuals give neither.
/// Reference: MPC5744PRM Rev. 6, 27.3.28 to 27.3.30
/// Reference: Req: MCU-013, TIME-019, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Serialize, Deserialize)]
struct PinClock {
    device: usize,
    signal: u32,
    /// Ticks at twice the rate, one for each edge.
    clock: Option<TickClock>,
    shown: Option<u64>,
    /// Pads that put it out, and whether the input buffer of the pad is on.
    pads: Vec<(PadId, bool)>,
    live: bool,
}

/// Purpose: Run any number of devices, boards and networks on one virtual time.
/// Reference: Req: BOARD-007, BOARD-008, TIME-001, TIME-018, API-001, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Bench {
    config: SimConfig,
    units: Vec<Unit>,
    banks: Vec<BankId>,
    /// Net of each reset pin.
    resets: Vec<Option<NetId>>,
    world: World,
    select: TraceSelect,
    skip_idle: bool,
    /// By device and core.
    decoders: Vec<Vec<Decoder>>,
    /// The first fault of the simulator itself.
    broken: Option<StopReason>,
}

/// Order of the event sources at one instant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Turn {
    Own,
    Device(usize),
    Can(usize),
    Clock(usize),
}

/// The core whose instruction starts first.
struct Next {
    start: SimTime,
    device: usize,
    core: usize,
    /// It may start instructions before this time without overtaking another core.
    before: SimTime,
}

fn invalid(message: impl Display) -> ControlError {
    ControlError::Invalid {
        message: message.to_string(),
    }
}
fn odd(e: impl Debug) -> ControlError {
    invalid(format!("{e:?}"))
}

impl Bench {
    /// Purpose: Build the devices, boards and nets of a configuration.
    /// Constraints: `config` afterwards returns each board with its revision, whatever form the
    /// caller used, so that every record of a run names the revision.
    /// Reference: Req: BOARD-004, ACC-012, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn new(mut config: SimConfig) -> Control<Self> {
        for name in config.devices.iter_mut().filter_map(|d| d.board.as_mut()) {
            *name = board(name)?.full_name();
        }
        if config.strict && !config.allow_unmodeled.is_empty() {
            return Err(ControlError::Strict {
                operation: "ranges where unmodeled registers read as zero".into(),
            });
        }
        if config.devices.is_empty() {
            return Err(invalid("the configuration has no device"));
        }
        let mut b = Bench {
            world: World {
                now: SimTime::ZERO,
                state: SimState::Unconfigured,
                stop: None,
                fabric: Fabric::new(),
                events: Scheduler::new(config.limits.queued_events, 1 << 20),
                sources: BTreeMap::new(),
                faults: BTreeMap::new(),
                nets: vec![],
                channels: vec![],
                targets: vec![],
                seen: vec![],
                edges: VecDeque::new(),
                next_edge: 0,
                networks: vec![],
                trace: VecDeque::new(),
                next_trace: 0,
                loaded: vec![],
                resets: vec![],
                cells: vec![],
                held: vec![],
                dirty: false,
                hits: vec![],
                clocks: vec![],
            },
            units: vec![],
            banks: vec![],
            resets: vec![],
            select: TraceSelect::default(),
            skip_idle: true,
            decoders: vec![],
            broken: None,
            config,
        };
        for c in b.config.devices.clone() {
            b.add(&c)?;
        }
        let memory = b.units.iter().flat_map(|u| &u.mcu.device().silicon.memory);
        let total: u64 = memory.map(|m| u64::from(m.size)).sum();
        if total > b.config.limits.guest_memory {
            return Err(invalid(format!(
                "the devices have {total} bytes of memory, more than the limit"
            )));
        }
        Ok(b)
    }

    fn add(&mut self, c: &DeviceConfig) -> Control<()> {
        if self.units.iter().any(|u| u.name == c.name) || c.name == "net" {
            return Err(invalid(format!("the device name '{}' is taken", c.name)));
        }
        let index = self.units.len();
        let zero = SimTime::ZERO;
        let (unit, pads) = Unit::new(c, &self.config)?;
        let w = &mut self.world;
        let (bank, _) = w.fabric.add_bank(zero, &c.name, pads).map_err(odd)?;
        for (name, mscr, drive) in &unit.parts {
            let net = net_of(&w.fabric, bank, unit.pads[mscr]);
            let nets = w.fabric.nets_mut();
            let end = nets.add_endpoint(&format!("{}.{name}:part", c.name), net);
            let u = nets.set_drive(zero, end.map_err(odd)?, *drive);
            // The device sees its pins when a program is loaded.
            w.fabric.propagate(u.map_err(odd)?).map_err(odd)?;
        }
        let mut reset = None;
        if unit.mcu.device().dedicated(RESET).is_some() {
            let nets = w.fabric.nets_mut();
            let name = format!("{}.{RESET}", c.name);
            let net = nets.add_net(&name).map_err(odd)?;
            let pull = nets.add_endpoint(&format!("{name}:pull"), Some(net));
            // The pad itself pulls down in reset, so what releases it is outside the chip.
            nets.set_drive(zero, pull.map_err(odd)?, Drive::resistor(true))
                .map_err(odd)?;
            reset = Some(net);
        }
        for (name, slot) in &unit.can {
            let name = format!("{}.{name}", c.name);
            w.networks.push(Network::new(name, vec![(index, *slot)]));
        }
        w.loaded.push(None);
        w.held.push(false);
        w.hits.push(Hits::default());
        let cores = (0..unit.mcu.cores()).filter_map(|n| unit.mcu.core(n));
        let decoders = cores.map(|core| Decoder::new(core.profile(), true));
        let clocks: BTreeSet<u32> = unit.clocks.values().copied().collect();
        w.clocks.extend(clocks.into_iter().map(|signal| PinClock {
            device: index,
            signal,
            clock: None,
            shown: None,
            pads: vec![],
            live: false,
        }));
        self.decoders.push(decoders.collect());
        self.banks.push(bank);
        self.resets.push(reset);
        self.units.push(unit);
        Ok(())
    }

    // Names

    fn target(&self, name: &str) -> Control<Target> {
        let unknown = || ControlError::UnknownName { name: name.into() };
        if name.starts_with("net:") {
            let net = self.world.fabric.nets().net_id(name).ok_or_else(unknown)?;
            return Ok(Target::Net(net));
        }
        let (device, alias) = name.split_once('.').ok_or_else(unknown)?;
        let i = self.device(device)?;
        match self.units[i].resolve(alias)? {
            Place::Pad(mscr) => self.pin(i, mscr).ok_or_else(unknown),
            Place::Dedicated(d) => match self.resets[i] {
                Some(net) if d == RESET => Ok(Target::Net(net)),
                _ => Err(ControlError::Unsupported {
                    message: format!("the signal {device}.{d} has no model"),
                }),
            },
        }
    }
    fn pin(&self, device: usize, mscr: u16) -> Option<Target> {
        let pad = *self.units[device].pads.get(&mscr)?;
        let bank = self.banks[device];
        Some(Target::Pin {
            device,
            pad,
            pin: self.world.fabric.pin(bank, pad)?,
            net: net_of(&self.world.fabric, bank, pad),
        })
    }
    fn device(&self, name: &str) -> Control<usize> {
        let found = self.units.iter().position(|u| u.name == name);
        found.ok_or_else(|| ControlError::UnknownName { name: name.into() })
    }
    fn core(&self, c: &CoreRef) -> Control<(usize, usize)> {
        let device = self.device(&c.device)?;
        let core = usize::from(c.core);
        if core < self.units[device].mcu.cores() {
            return Ok((device, core));
        }
        Err(ControlError::UnknownName {
            name: format!("{}.core{}", c.device, c.core),
        })
    }
    fn cpu(&self, c: &CoreRef) -> Control<(usize, &Core)> {
        let (i, n) = self.core(c)?;
        let core = self.units[i].mcu.core(n);
        Ok((i, core.ok_or_else(|| invalid("no such core"))?))
    }
    fn cpu_mut(&mut self, c: &CoreRef) -> Control<&mut Core> {
        let (i, n) = self.core(c)?;
        let core = self.units[i].mcu.core_mut(n);
        core.ok_or_else(|| invalid("no such core"))
    }
    fn core_ref(&self, device: usize, core: usize) -> CoreRef {
        CoreRef {
            device: self.units[device].name.clone(),
            core: core as u8,
        }
    }
    fn wired(&self, name: &str) -> Control<NetId> {
        match self.target(name)? {
            Target::Net(n) | Target::Pin { net: Some(n), .. } => Ok(n),
            Target::Pin { .. } => Err(invalid(format!("{name} has no pin on this package"))),
        }
    }
    fn network(&self, name: &str) -> Control<usize> {
        let found = self.world.networks.iter().position(|n| n.name == name);
        found.ok_or_else(|| ControlError::UnknownName { name: name.into() })
    }

    // Signals

    fn internal(&mut self, message: impl Display) {
        self.broken.get_or_insert(StopReason::Internal {
            message: message.to_string(),
        });
    }

    /// An event of the bench found no place in the queue.
    fn lost(&mut self, e: SchedError) {
        let SchedError::QueueFull { limit } = e else {
            return self.internal(e);
        };
        let reason = StopReason::limit("queued_events", limit);
        self.broken.get_or_insert(reason);
    }

    /// Why a device cannot go on.
    fn failure(&self, i: usize, what: &str) -> StopReason {
        if self.units[i].mcu.sys.full {
            let limit = self.config.limits.queued_events;
            let value = format!("{limit} ({})", self.explain(i, what));
            return StopReason::limit("queued_events", value);
        }
        StopReason::Unsupported {
            message: self.explain(i, what),
        }
    }

    fn note(&mut self, time: SimTime, source: String, text: String) {
        let w = &mut self.world;
        if w.trace.len() >= TRACE_LIMIT {
            w.trace.pop_front();
        }
        w.trace.push_back(TraceEvent {
            seq: w.next_trace,
            time,
            source,
            text,
        });
        w.next_trace += 1;
    }

    /// Passes on everything that left the devices, until all is quiet.
    fn drain(&mut self, now: SimTime) {
        for _ in 0..LOOP_LIMIT {
            let busy = |u: &Unit| !u.mcu.sys.outbox.is_empty();
            let Some(i) = self.units.iter().position(busy) else {
                return;
            };
            for item in std::mem::take(&mut self.units[i].mcu.sys.outbox) {
                self.outgoing(now, i, item);
            }
        }
        self.internal("endless exchange of signals between devices at one instant");
    }

    fn outgoing(&mut self, now: SimTime, i: usize, item: Outgoing) {
        let (bank, unit) = (self.banks[i], &self.units[i]);
        let fabric = &mut self.world.fabric;
        let r = match item {
            Outgoing::Signal { signal, drive } => {
                fabric.set_signal(now, bank, SignalId(signal), drive)
            }
            Outgoing::Pad { mscr, config } => match unit.pads.get(&mscr) {
                Some(pad) => {
                    let pad = *pad;
                    let r = fabric.configure(now, bank, pad, pad_config(config));
                    self.spread(r);
                    return self.selected(now, i, mscr, pad, config);
                }
                None => return,
            },
            Outgoing::Clock { signal, rate } => {
                let mut clocks = self.world.clocks.iter_mut();
                if let Some(c) = clocks.find(|c| (c.device, c.signal) == (i, signal)) {
                    let double = rate.and_then(|r| r.multiplied_by(2));
                    c.clock = double.map(|r| TickClock::new(now, r));
                    c.shown = None;
                }
                fabric.set_signal(now, bank, SignalId(signal), STOPPED)
            }
            Outgoing::Input {
                imcr,
                select,
                invert,
            } => match unit.inputs.get(&imcr) {
                Some(input) => {
                    fabric.select_input(now, bank, *input, InputSelect { select, invert })
                }
                None => return,
            },
            Outgoing::Reset { kind, cause } => return self.count_reset(now, i, kind, cause),
            Outgoing::SafeMode(on) => fabric.set_safe_mode(now, bank, on),
            Outgoing::Can { slot, bytes } => {
                let mut nets = self.world.networks.iter_mut();
                let found = nets.find_map(|n| {
                    let node = n.members.iter().position(|m| *m == (i, slot))?;
                    Some((n, node))
                });
                match (found, CanRequest::decode(&bytes)) {
                    (Some((n, node)), Ok(request)) => n.request(now, node, request),
                    (_, Err(e)) => self.internal(format!("{e:?}")),
                    _ => {}
                }
                return;
            }
        };
        self.spread(r);
    }

    /// Purpose: Notice an output function without a model, and a clock at a pad.
    /// Rationale: A pad that floats because of a gap in the simulator looks like a fault of the
    /// program. A strict run stops. Any other run goes on, but does not qualify as evidence.
    /// Constraints: The function that a pad has from reset, such as the JTAG output TDO, is no
    /// choice of the program. The capability list names it.
    /// Reference: Req: SAFE-003, PAD-006, plans/20261230_215228_e200-sim-parallel-build.md
    fn selected(&mut self, now: SimTime, i: usize, mscr: u16, pad: PadId, config: PadSetting) {
        let key = (mscr, config.source);
        let on = config.output_enable;
        let mut idle = vec![];
        for c in self.world.clocks.iter_mut().filter(|c| c.device == i) {
            c.pads.retain(|p| p.0 != pad);
            if on && self.units[i].clocks.get(&key) == Some(&c.signal) {
                c.pads.push((pad, config.input_enable || config.analog));
            }
            if c.pads.is_empty() && c.shown.take().is_some() {
                idle.push(SignalId(c.signal));
            }
        }
        for signal in idle {
            let fabric = &mut self.world.fabric;
            let r = fabric.set_signal(now, self.banks[i], signal, STOPPED);
            self.spread(r);
        }
        self.watch_clocks();
        self.show_clocks(now);
        let bank = self.world.fabric.bank(self.banks[i]);
        let reset = bank.and_then(|b| b.def(pad)).map(|d| &d.reset);
        let by_reset = reset.is_some_and(|r| r.select == config.source && r.output_enable);
        let undriven = self.units[i].undriven.get(&key);
        let Some(function) = undriven.filter(|_| on && !by_reset) else {
            return;
        };
        let name = self.pad_name(i, pad);
        let sss = config.source;
        let mut text = format!("the output function {function} (SSS {sss}) has no model");
        if function.starts_with("ENET") {
            text += ". Ethernet is modeled as whole frames, without signals at the pins";
        }
        if self.config.strict {
            let hint = "Without strict mode (--no-strict) the run goes on but does not qualify";
            let message = self.explain(i, &format!("{name}: {text}. {hint}"));
            self.broken
                .get_or_insert(StopReason::Unsupported { message });
        } else {
            self.world.dirty = true;
            self.note(now, name, text);
        }
    }

    fn count_reset(&mut self, now: SimTime, i: usize, kind: ResetKind, cause: String) {
        let kind = match kind {
            ResetKind::Functional => "functional",
            ResetKind::Destructive => "destructive",
            ResetKind::PowerOn => "power-on",
        };
        let device = self.units[i].name.clone();
        self.note(now, device.clone(), format!("{kind} reset: {cause}"));
        let resets = &mut self.world.resets;
        let same = |r: &&mut ResetCount| r.device == device && r.kind == kind && r.cause == cause;
        if let Some(r) = resets.iter_mut().find(same) {
            r.count += 1;
            r.last = now;
            return;
        }
        resets.push(ResetCount {
            device,
            kind: kind.into(),
            cause,
            count: 1,
            first: now,
            last: now,
        });
    }

    /// Finds the clocks whose edges something can notice.
    fn watch_clocks(&mut self) {
        let w = &mut self.world;
        let nets = w.fabric.nets();
        let faults = nets.faults().next().is_some();
        for c in &mut w.clocks {
            let bank = self.banks[c.device];
            c.live = c.pads.iter().any(|(pad, input)| {
                let Some(pin) = w.fabric.pin(bank, *pad) else {
                    return false;
                };
                let net = nets.attached_net(pin);
                let joined = net.map_or(&[][..], |n| nets.joined_nets(n));
                let watched = w.targets.iter().any(|t| match t {
                    Target::Net(n) => joined.contains(n),
                    Target::Pin { pin: p, .. } => *p == pin,
                });
                let alone = |n| nets.observers(Node::Net(n)).iter().all(|e| *e == pin);
                *input || faults || watched || joined.len() > 1 || !net.is_none_or(alone)
            });
        }
    }

    /// Brings the clocks at the pins to their level at `now`.
    fn show_clocks(&mut self, now: SimTime) {
        for n in 0..self.world.clocks.len() {
            let c = &mut self.world.clocks[n];
            let Some(tick) = c.clock.map(|k| k.ticks_at(now)) else {
                continue;
            };
            if c.pads.is_empty() || c.shown == Some(tick) {
                continue;
            }
            c.shown = Some(tick);
            let (bank, signal) = (self.banks[c.device], SignalId(c.signal));
            let drive = Drive::strong(tick % 2 == 1);
            let r = (self.world.fabric).set_signal(now, bank, signal, drive);
            self.spread(r);
        }
    }

    /// Settles a change of the nets that did not come from a pad.
    fn propagate(&mut self, u: Update) {
        let r = self.world.fabric.propagate(u);
        self.spread(r);
    }

    /// Brings changed pin levels to the devices and records edges.
    fn spread<E: Debug>(&mut self, r: Result<FabricUpdate, E>) {
        let u = match r {
            Ok(u) => u,
            Err(e) => return self.internal(format!("{e:?}")),
        };
        let now = u.time;
        for (bank, event) in u.pads {
            self.pad_event(now, bank, event);
        }
        for r in u.reports {
            let name = self.world.fabric.nets().net_name(r.net).unwrap_or("");
            let (name, text) = (name.to_owned(), format!("{:?}", r.condition));
            self.note(now, name, text);
        }
        if !u.changes.is_empty() {
            self.record(now, &u.changes);
            self.reset_pins(now, &u.changes);
        }
    }

    fn pad_event(&mut self, now: SimTime, bank: BankId, event: PadEvent) {
        let i = bank.index();
        let unit = &mut self.units[i];
        match event {
            PadEvent::Drive { .. } => return,
            PadEvent::Level { pad, level } => unit.mcu.sys.pad_level(now, unit.mscrs[&pad], level),
            PadEvent::Input { input, level } => unit.mcu.sys.input(now, unit.imcrs[&input], level),
            PadEvent::Analog { pad, microvolts } => {
                unit.mcu.sys.analog(now, unit.mscrs[&pad], microvolts);
            }
            PadEvent::Wake { pad, at } => {
                let wake = Stimulus::Wake(bank, pad);
                if let Err(e) = self.world.events.schedule(at, Phase::Net, wake) {
                    self.lost(e);
                }
                return;
            }
            PadEvent::Unresolved { pad, value } => {
                let name = self.pad_name(i, pad);
                let text = format!("the enabled input has no defined level: {value:?}");
                return self.note(now, name, text);
            }
            PadEvent::ReservedSelect { selector, select } => {
                let (name, known) = match selector {
                    Selector::Pad(p) => (self.pad_name(i, p), false),
                    Selector::Input(n) => {
                        let known = unit.disabled.contains(&(n, select));
                        (format!("{}.IMCR{}", unit.name, unit.imcrs[&n]), known)
                    }
                };
                if !known {
                    self.note(now, name, format!("reserved source {select} selected"));
                }
                return;
            }
        }
        unit.mcu.settle(now);
    }

    fn pad_name(&self, device: usize, pad: PadId) -> String {
        let bank = self.world.fabric.bank(self.banks[device]);
        let name = bank.and_then(|b| b.def(pad)).map_or("", |d| &d.name);
        format!("{}.{name}", self.units[device].name)
    }

    fn reset_pins(&mut self, now: SimTime, changes: &[Change]) {
        for i in 0..self.units.len() {
            let Some(net) = self.resets[i] else {
                continue;
            };
            if !changes.iter().any(|c| c.node == Node::Net(net)) {
                continue;
            }
            let state = self.world.fabric.nets().net_state(net);
            let low = state.and_then(NetState::digital) == Some(Logic::Low);
            if low != self.world.held[i] {
                self.world.held[i] = low;
                self.units[i].mcu.sys.reset_pin(now, low);
                self.units[i].mcu.settle(now);
            }
        }
    }

    // Observation

    fn show(&self, target: Target) -> (NetState, Option<Drive>, Logic, Option<i64>) {
        let nets = self.world.fabric.nets();
        let (state, drive) = match target {
            Target::Net(n) => (nets.net_state(n), None),
            Target::Pin { pin, .. } => (nets.endpoint_state(pin), nets.drive(pin)),
        };
        let state = state.unwrap_or(NetState::FLOATING);
        let (logic, microvolts) = match state.value {
            NetValue::Digital(l) => (l, None),
            NetValue::Analog(v) => {
                let level = self.thresholds(target).map(|t| t.digitize(state.value));
                (level.unwrap_or(Logic::Unknown), Some(v))
            }
        };
        (state, drive, logic, microvolts)
    }
    /// Input thresholds of the pin. A named net takes those of the first device.
    fn thresholds(&self, target: Target) -> Option<Thresholds> {
        let (device, pad) = match target {
            Target::Pin { device, pad, .. } => (device, pad),
            Target::Net(_) => (0, *self.units.first()?.pads.values().next()?),
        };
        let bank = self.world.fabric.bank(self.banks[device])?;
        Some(bank.def(pad)?.electrical.thresholds)
    }

    /// Purpose: Record the changes of captured endpoints.
    /// Constraints: Several changes at one instant are several edges. The oldest edges go when
    /// the buffer is full, and `edges` counts them.
    /// Reference: Req: SCN-007, BOARD-009, plans/20261230_215228_e200-sim-parallel-build.md
    fn record(&mut self, now: SimTime, changes: &[Change]) {
        for ch in 0..self.world.targets.len() {
            let target = self.world.targets[ch];
            let node = |n: Node| match target {
                Target::Net(net) => n == Node::Net(net),
                Target::Pin { pin, net, .. } => {
                    n == Node::Endpoint(pin) || net.is_some_and(|net| n == Node::Net(net))
                }
            };
            if !changes.iter().any(|c| node(c.node)) {
                continue;
            }
            let (state, _, logic, microvolts) = self.show(target);
            let seen = (logic, microvolts, state.contention);
            let w = &mut self.world;
            if w.seen[ch] == seen {
                continue;
            }
            w.seen[ch] = seen;
            if w.edges.len() >= self.config.limits.captured_edges.max(1) {
                w.edges.pop_front();
            }
            w.edges.push_back(Edge {
                seq: w.next_edge,
                time: now,
                channel: ch as u32,
                logic,
                microvolts,
                contention: state.contention,
            });
            w.next_edge += 1;
        }
    }

    // Time

    fn apply(&mut self, now: SimTime, stimulus: Stimulus) {
        self.change(now, stimulus);
        self.watch_clocks();
        self.show_clocks(now);
    }
    fn change(&mut self, now: SimTime, stimulus: Stimulus) {
        let nets = self.world.fabric.nets_mut();
        let r = match stimulus {
            Stimulus::Cells(fault) => return self.upset(fault),
            Stimulus::Core(name, i, fault) => {
                if let Err(e) = self.units[i].mcu.inject(&name, fault, now) {
                    self.internal(e);
                }
                return;
            }
            Stimulus::Drive(end, drive) => nets.set_drive(now, end, drive),
            Stimulus::Fault(name, fault) => {
                for u in &mut self.units {
                    u.mcu.clear_fault(&name);
                }
                if let Some(id) = self.world.faults.remove(&name) {
                    match nets.remove_fault(now, id) {
                        Ok(u) => self.propagate(u),
                        Err(e) => self.internal(format!("{e:?}")),
                    }
                }
                let Some(fault) = fault else {
                    return;
                };
                let r = self.world.fabric.nets_mut().apply_fault(now, fault);
                r.map(|(id, u)| {
                    self.world.faults.insert(name, id);
                    u
                })
            }
            Stimulus::Wake(bank, pad) => {
                let r = self.world.fabric.wake(now, bank, pad);
                return self.spread(r);
            }
            Stimulus::Can(member, frame, source) => {
                let mut nets = self.world.networks.iter_mut();
                if let Some(n) = nets.find(|n| n.members.contains(&member)) {
                    n.send(now, frame, source);
                }
                return;
            }
        };
        match r {
            Ok(u) => self.propagate(u),
            Err(e) => self.internal(format!("{e:?}")),
        }
    }

    /// Purpose: Make memory cells of a device fail, now or at `at`, so that a test can check how
    /// firmware answers.
    /// Rationale: This is a physical fault like a stuck pin and not a change of guest state. It
    /// shows only when something reads the cells, and it is allowed in a strict run.
    /// Constraints: The fault goes with a write of the doubleword, an erase of the flash, a loss
    /// of the SRAM contents or a new `load`.
    /// Reference: Req: MEM-012, SAFE-001, SAFE-002, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn fault_cells(
        &mut self,
        device: &str,
        address: u32,
        wrong_bits: u8,
        at: Option<SimTime>,
    ) -> Control<()> {
        let i = self.device(device)?;
        let system = &self.units[i].mcu.sys;
        system.can_upset(address, wrong_bits).map_err(invalid)?;
        let fault = CellFault {
            time: at.unwrap_or(self.world.now),
            device: device.into(),
            address,
            wrong_bits,
        };
        self.at(at, Stimulus::Cells(fault))
    }
    fn upset(&mut self, fault: CellFault) {
        let CellFault {
            time,
            device,
            address,
            wrong_bits,
        } = &fault;
        let (time, source) = (*time, device.clone());
        let done = match self.device(device) {
            Ok(i) => self.units[i].mcu.sys.upset(*address, *wrong_bits),
            Err(e) => Err(format!("{e:?}")),
        };
        if let Err(e) = done {
            return self.internal(e);
        }
        let text =
            format!("injected memory cell fault: {wrong_bits} wrong bits at 0x{address:08X}");
        self.world.cells.push(fault);
        self.note(time, source, text);
    }

    fn at(&mut self, at: Option<SimTime>, stimulus: Stimulus) -> Control<()> {
        let now = self.world.now;
        match at {
            Some(t) if t < now => Err(invalid("the requested time is in the past")),
            Some(t) if t > now => {
                let r = self.world.events.schedule(t, Phase::Stimulus, stimulus);
                r.map(|_| ()).map_err(invalid)
            }
            _ => {
                self.apply(now, stimulus);
                self.drain(now);
                Ok(())
            }
        }
    }

    fn next_event(&self) -> Option<(SimTime, Turn)> {
        let own = self.world.events.peek().map(|(k, _)| (k.time, Turn::Own));
        let units = self.units.iter().enumerate();
        let units = units.filter_map(|(i, u)| Some((u.mcu.next_event()?, Turn::Device(i))));
        let can = self.world.networks.iter().enumerate();
        let can = can.filter_map(|(i, n)| Some((n.next_event()?, Turn::Can(i))));
        let clocks = self.world.clocks.iter().enumerate();
        let clocks = clocks.filter(|(_, c)| c.live).filter_map(|(i, c)| {
            let edge = c.clock?.edge(c.shown.map_or(0, |s| s + 1)).ok()?;
            Some((edge, Turn::Clock(i)))
        });
        (own.into_iter().chain(units).chain(can).chain(clocks)).min()
    }

    /// The next step of a lockstep checker, with its device.
    fn next_check(&self) -> Option<(SimTime, usize)> {
        let units = self.units.iter().enumerate();
        let checks = units.filter_map(|(i, u)| Some((u.mcu.next_check()?, i)));
        checks.min()
    }

    fn run_event(&mut self, now: SimTime, turn: Turn) {
        match turn {
            Turn::Own => match self.world.events.pop_due(now) {
                Ok(Some((_, stimulus))) => self.apply(now, stimulus),
                Ok(None) => {}
                Err(e) => self.internal(format!("{e:?}")),
            },
            Turn::Device(i) => self.units[i].mcu.run_event(now),
            Turn::Clock(_) => self.show_clocks(now),
            Turn::Can(n) => {
                let units = &self.units;
                let name = |(d, slot): Member| {
                    let p = &units[d].mcu.device().silicon.peripheral[slot];
                    format!("{}.{}", units[d].name, p.name)
                };
                let limit = self.config.limits.captured_edges;
                let out = self.world.networks[n].advance(now, limit, name);
                for ((d, slot), message) in out {
                    self.units[d].mcu.sys.can(now, slot, &message.encode());
                    self.units[d].mcu.settle(now);
                }
            }
        }
        self.drain(now);
    }

    fn next_core(&self) -> Option<Next> {
        let mut first: Option<(SimTime, usize, usize)> = None;
        let mut second: Option<(SimTime, usize, usize)> = None;
        for (i, u) in self.units.iter().enumerate() {
            for n in 0..u.mcu.cores() {
                let Some(t) = u.mcu.next_start(n) else {
                    continue;
                };
                let this = (t, i, n);
                if first.is_none_or(|f| this < f) {
                    second = first;
                    first = Some(this);
                } else if second.is_none_or(|s| this < s) {
                    second = Some(this);
                }
            }
        }
        let (start, device, core) = first?;
        let before = second.map_or(SimTime::MAX, |(t, i, n)| {
            // At equal times the core that comes first in the order goes first.
            SimTime(t.0.saturating_add(u64::from((device, core) < (i, n))))
        });
        Some(Next {
            start,
            device,
            core,
            before,
        })
    }

    /// Purpose: Advance everything to `until`, or until `goal` instructions of one core retire.
    /// Rationale: A core runs in one go up to the next event or the next instruction of another
    /// core. It stops early after an access with an effect outside the core.
    /// Reference: Req: TIME-004, TIME-005, TIME-009, TIME-010, TIME-011, TIME-019, plans/20261230_215228_e200-sim-parallel-build.md
    fn advance(&mut self, until: SimTime, goal: Option<(usize, usize, u64)>) -> StopReason {
        let mut left = goal.map_or(u64::MAX, |g| g.2);
        let mut budget = self.config.limits.instructions.map_or(u64::MAX, |limit| {
            let mcus = self.units.iter().map(|u| &u.mcu);
            let cores = mcus.flat_map(|m| (0..m.cores()).filter_map(|n| m.core(n)));
            limit.saturating_sub(cores.map(Core::retired).sum())
        });
        let end = self.config.limits.time.map_or(until, |t| t.min(until));
        if left == 0 {
            return StopReason::InstructionLimit;
        }
        self.watch_clocks();
        self.show_clocks(self.world.now);
        self.drain(self.world.now);
        // Between runs anyone may have changed anything, or set a breakpoint.
        for u in &mut self.units {
            u.mcu.sys.interfere();
            (u.mcu.quiet, u.mcu.skip_idle) = (false, self.skip_idle);
        }
        let free = goal.is_none() && budget == u64::MAX && !self.select.instructions;
        // The next event stays the same while cores run without an effect outside them.
        let mut known: Option<Option<(SimTime, Turn)>> = None;
        let mut leapt = None;
        loop {
            if let Some(reason) = self.broken.clone() {
                return reason;
            }
            for i in 0..self.units.len() {
                if let Some(what) = &self.units[i].mcu.sys.problem {
                    return self.failure(i, what);
                }
            }
            let event = known.take().unwrap_or_else(|| self.next_event());
            debug_assert_eq!(event, self.next_event());
            let goal_time = event.map_or(end, |e| e.0.min(end));
            if !free || !self.units.iter().all(|u| u.mcu.looping()) {
                leapt = None;
            } else if leapt != Some(goal_time) {
                leapt = self.leap(goal_time).then_some(goal_time);
            }
            let core = self.next_core();
            let event_time = event.map_or(SimTime::MAX, |e| e.0);
            let core_time = core.as_ref().map_or(SimTime::MAX, |c| c.start);
            let check = self.next_check();
            let check_time = check.map_or(SimTime::MAX, |c| c.0);
            if event_time <= core_time.min(check_time) {
                let Some((t, turn)) = event.filter(|e| e.0 <= end) else {
                    break;
                };
                self.world.now = self.world.now.max(t);
                self.run_event(t, turn);
                continue;
            }
            if let Some((t, i)) = check.filter(|c| c.0 <= core_time) {
                if t > end {
                    break;
                }
                self.world.now = self.world.now.max(t);
                self.units[i].mcu.run_check(t);
                self.drain(t);
                continue;
            }
            let Some(next) = core.filter(|c| c.start < end) else {
                break;
            };
            if budget == 0 {
                let limit = self.config.limits.instructions.unwrap_or(0);
                return StopReason::limit("instructions", limit);
            }
            // A device does the checks of its own cores while it runs.
            let other = |(i, u): (usize, &Unit)| u.mcu.next_check().filter(|_| i != next.device);
            let others = self.units.iter().enumerate().filter_map(other).min();
            let before = next.before.min(others.unwrap_or(SimTime::MAX));
            let limit = end.min(event_time).min(before);
            let mine = goal.is_some_and(|g| (g.0, g.1) == (next.device, next.core));
            let mut count = if mine { left.min(budget) } else { budget };
            if self.select.instructions {
                self.trace_instruction(&next);
                count = 1;
            }
            let (retired, pause) = self.run_core(&next, limit, count);
            if self.units[next.device].mcu.quiet {
                known = Some(event);
            }
            budget = budget.saturating_sub(retired);
            if let Some(reason) = self.stopped(&next, pause) {
                return reason;
            }
            if mine {
                left = left.saturating_sub(retired);
                if left == 0 {
                    return StopReason::InstructionLimit;
                }
            }
        }
        self.world.now = self.world.now.max(end);
        if let Err(e) = self.world.events.advance_to(self.world.now) {
            self.internal(format!("{e:?}"));
        }
        if end < until {
            return StopReason::limit("time", end);
        }
        StopReason::TimeReached
    }

    fn stopped(&self, next: &Next, pause: Pause) -> Option<StopReason> {
        if pause == Pause::Continue {
            return None;
        }
        let core = self.core_ref(next.device, next.core);
        Some(match pause {
            Pause::Continue => return None,
            Pause::Breakpoint { pc } => StopReason::Breakpoint { core, pc },
            Pause::Watchpoint { ea } => {
                let cpu = self.units[next.device].mcu.core(next.core)?;
                let hit = |w: &&Watchpoint| ea.wrapping_sub(w.addr) < w.len;
                let hit = cpu.debugger.watchpoints.iter().find(hit);
                StopReason::Watchpoint {
                    core,
                    address: ea,
                    write: hit.is_some_and(|w| !w.load),
                }
            }
            Pause::Problem(what) => self.failure(next.device, &what),
        })
    }

    /// Skips the rounds of the loops that all cores are in. False if a core may leave its loop
    /// before `limit`.
    fn leap(&mut self, limit: SimTime) -> bool {
        let ends = self.units.iter().map(|u| u.mcu.horizon()).min();
        let ends = ends.unwrap_or(SimTime::MAX);
        let wakes = self.units.iter().filter_map(|u| u.mcu.next_wake());
        let upto = wakes.fold(limit.min(ends), SimTime::min);
        for (u, hits) in self.units.iter_mut().zip(&mut self.world.hits) {
            u.mcu.leap(upto, &mut Probe { hits, taken: None });
        }
        ends >= limit
    }

    fn run_core(&mut self, next: &Next, limit: SimTime, count: u64) -> (u64, Pause) {
        let (i, n) = (next.device, next.core);
        let trace = self.select;
        let unit = &mut self.units[i];
        unit.mcu.sys.traced = trace.registers.then(Vec::new);
        let mut probe = Probe {
            hits: &mut self.world.hits[i],
            taken: trace.interrupts.then(Vec::new),
        };
        let r = unit.mcu.run_core(n, next.start, limit, count, &mut probe);
        let taken = probe.taken.unwrap_or_default();
        let now = unit.mcu.sys.now();
        let touched = unit.mcu.sys.traced.take().unwrap_or_default();
        self.world.now = self.world.now.max(now);
        for (taken, time) in taken {
            self.note(time, self.core_name(i, n), format!("{taken:?}"));
        }
        for a in touched {
            let p = &self.units[i].mcu.device().silicon.peripheral[a.slot];
            let source = format!("{}.{}", self.units[i].name, p.name);
            self.note(now, source, format!("{a:?}"));
        }
        self.drain(now);
        r
    }

    fn core_name(&self, i: usize, n: usize) -> String {
        format!("{}.core{n}", self.units[i].name)
    }
    fn trace_instruction(&mut self, next: &Next) {
        let (i, n) = (next.device, next.core);
        let Some(core) = self.units[i].mcu.core(n) else {
            return;
        };
        let pc = core.cpu.pc;
        let op = self.instruction(i, n, pc);
        let text = op.map_or("?".into(), |op| e200_isa::disassemble(&op));
        self.note(next.start, self.core_name(i, n), format!("{pc:08X} {text}"));
    }
    fn instruction(&self, i: usize, n: usize, pc: u32) -> Option<Op> {
        let sys = &self.units[i].mcu.sys;
        let half = |a: u32| sys.look(a, Width::Half).map(|v| v as u32);
        let first = half(pc)?;
        let word = if Decoder::vle_length(first as u16) == 2 {
            first
        } else {
            first << 16 | half(pc.wrapping_add(2))?
        };
        self.decoders[i].get(n)?.decode(word, pc).ok()
    }

    /// Adds the time and the place in the program to a diagnostic.
    fn explain(&self, i: usize, what: &str) -> String {
        let u = &self.units[i];
        let cores = (0..u.mcu.cores()).filter_map(|n| Some((n, u.mcu.core(n)?)));
        let place: Vec<String> = cores
            .filter(|(_, c)| c.state() == RunState::Running && c.retired() > 0)
            .map(|(n, c)| format!("core {n} at PC 0x{:08X}, ", c.cpu.pc))
            .collect();
        let time = self.world.now.0;
        format!("{}: {what} ({}time {time} ps)", u.name, place.concat())
    }

    fn runnable(&self, operation: &str) -> Control<()> {
        match self.world.state {
            SimState::Ready | SimState::Paused | SimState::Halted => Ok(()),
            state => Err(ControlError::State {
                state,
                operation: operation.into(),
            }),
        }
    }
    fn finish(&mut self, reason: StopReason) -> StopReason {
        self.show_clocks(self.world.now);
        self.drain(self.world.now);
        // After a lost event the state is not that of the hardware any more.
        let lost = self.broken.is_some() || self.units.iter().any(|u| u.mcu.sys.full);
        self.world.state = match reason {
            StopReason::ResourceLimit { .. } if !lost => SimState::Completed,
            StopReason::ResourceLimit { .. } => SimState::Error,
            StopReason::Unsupported { .. } | StopReason::Internal { .. } => SimState::Error,
            StopReason::Breakpoint { .. } | StopReason::Watchpoint { .. } => SimState::Halted,
            _ => SimState::Paused,
        };
        self.world.stop = Some(reason.clone());
        reason
    }
    fn debugger_write(&self, operation: &str) -> Control<()> {
        if self.config.strict {
            return Err(ControlError::Strict {
                operation: operation.into(),
            });
        }
        Ok(())
    }

    /// Puts the pads of a freshly started device at rest and shows it its pins.
    fn present(&mut self, i: usize) {
        let now = self.world.now;
        let bank = self.banks[i];
        for c in self.world.clocks.iter_mut().filter(|c| c.device == i) {
            (c.clock, c.shown, c.live) = (None, None, false);
            c.pads.clear();
        }
        let r = self.world.fabric.reset(now, bank);
        self.spread(r);
        for (signal, drive) in self.units[i].signals.clone() {
            let r = (self.world.fabric).set_signal(now, bank, SignalId(signal), drive);
            self.spread(r);
        }
        let Some(b) = self.world.fabric.bank(bank).cloned() else {
            return;
        };
        let unit = &mut self.units[i];
        for (mscr, pad) in &unit.pads {
            if let Some(level) = b.level(*pad) {
                unit.mcu.sys.pad_level(now, *mscr, level);
            }
            let microvolts = b.status(*pad).and_then(|s| s.analog);
            unit.mcu.sys.analog(now, *mscr, microvolts);
        }
        for (imcr, input) in &unit.inputs {
            if let Some(level) = b.input_level(*input) {
                unit.mcu.sys.input(now, *imcr, level);
            }
        }
        unit.mcu.settle(now);
        self.drain(now);
    }

    /// Takes the controllers of a device off their networks before a power-on reset.
    fn leave_networks(&mut self, i: usize) {
        let now = self.world.now;
        for n in &mut self.world.networks {
            for node in 0..n.members.len() {
                if n.members[node].0 == i {
                    n.request(now, node, CanRequest::Detach);
                }
            }
        }
    }

    fn started(&mut self) {
        self.broken = None;
        self.world.stop = None;
        self.world.state = if self.world.loaded.iter().all(Option::is_some) {
            SimState::Ready
        } else {
            SimState::Unconfigured
        };
    }

    pub(crate) fn saved(&self) -> (SimConfig, World, Vec<Saved>) {
        let units = self.units.iter().map(|u| u.mcu.save()).collect();
        (self.config.clone(), self.world.clone(), units)
    }
    pub(crate) fn from_saved(
        config: SimConfig,
        world: World,
        units: Vec<Saved>,
    ) -> Result<Self, String> {
        let mut b = Bench::new(config).map_err(|e| e.to_string())?;
        let n = b.units.len();
        if [
            units.len(),
            world.loaded.len(),
            world.held.len(),
            world.hits.len(),
        ] != [n; 4]
        {
            return Err("it has another number of devices".into());
        }
        for (u, saved) in b.units.iter_mut().zip(units) {
            u.mcu.restore(saved)?;
        }
        b.world = world;
        Ok(b)
    }

    /// Joins CAN networks into one with the name `name`.
    fn join(&mut self, name: &str, mut parts: Vec<usize>) -> Control<()> {
        let now = self.world.now;
        parts.extend(self.network(name).ok());
        parts.sort_unstable();
        parts.dedup();
        let mut joined = Network::new(name.into(), vec![]);
        for i in &parts {
            let part = self.world.networks[*i].clone();
            joined = Network::join(name, now, joined, part).map_err(invalid)?;
        }
        for i in parts.into_iter().rev() {
            self.world.networks.remove(i);
        }
        self.world.networks.push(joined);
        Ok(())
    }

    fn endpoint_info(&self, name: String) -> EndpointInfo {
        let nets = self.world.fabric.nets();
        let mut info = EndpointInfo {
            name,
            pad: None,
            net: None,
            drivable: false,
            detail: String::new(),
        };
        let net = match self.target(&info.name) {
            Ok(Target::Pin {
                device, pad, net, ..
            }) => {
                let bank = self.world.fabric.bank(self.banks[device]);
                if let Some(d) = bank.and_then(|b| b.def(pad)) {
                    info.pad = Some(d.name.clone());
                    info.drivable = matches!(d.kind, PadKind::Drivable | PadKind::InputOnly);
                    info.detail = format!("{:?}", d.kind);
                }
                net
            }
            Ok(Target::Net(net)) => {
                info.drivable = true;
                info.detail = "reset pin".into();
                Some(net)
            }
            Err(e) => {
                info.detail = e.to_string();
                None
            }
        };
        let joined = net.map_or(&[][..], |n| nets.joined_nets(n)).iter();
        let mut named = joined.filter_map(|n| nets.net_name(*n)?.strip_prefix("net:"));
        info.net = named.next().map(str::to_owned);
        info
    }
}

fn net_of(fabric: &Fabric, bank: BankId, pad: PadId) -> Option<NetId> {
    fabric.nets().attached_net(fabric.pin(bank, pad)?)
}

fn pad_config(c: PadSetting) -> PadConfig {
    PadConfig {
        select: c.source,
        invert: c.invert,
        output_enable: c.output_enable,
        input_enable: c.input_enable,
        mode: if c.open_drain {
            DriverMode::OpenDrain
        } else {
            DriverMode::PushPull
        },
        pull_enable: c.pull.is_some(),
        pull: if c.pull == Some(true) {
            Pull::Up
        } else {
            Pull::Down
        },
        hysteresis: c.hysteresis,
        analog_enable: c.analog,
        // The SIUL2 model applies SMC itself before it reports `output_enable`.
        safe_mode_output: true,
        drive_strength: c.drive,
        slew: 0,
    }
}

/// Whether a watchpoint kind covers loads and stores.
fn sides(kind: BreakKind) -> (bool, bool) {
    (kind != BreakKind::Write, kind != BreakKind::Read)
}

/// Part of a buffer from a cursor, and the next cursor.
fn window<T: Clone>(list: &VecDeque<T>, end: u64, cursor: u64, max: usize) -> (Vec<T>, u64) {
    let first = end - list.len() as u64;
    let start = cursor.clamp(first, end);
    let part = list.iter().skip((start - first) as usize).take(max);
    let part: Vec<T> = part.cloned().collect();
    let next = start + part.len() as u64;
    (part, next)
}

impl SimControl for Bench {
    fn config(&self) -> &SimConfig {
        &self.config
    }

    fn describe(&self) -> Description {
        let networks = self.world.networks.iter();
        let mut d = Description {
            nets: self.world.nets.clone(),
            can_networks: networks.map(|n| n.name.clone()).collect(),
            ..Description::default()
        };
        for (i, u) in self.units.iter().enumerate() {
            for n in 0..u.mcu.cores() {
                let profile = u.mcu.core(n).map_or("", |c| c.profile().name);
                d.cores.push((self.core_ref(i, n), profile.into()));
            }
            for alias in u.names() {
                let info = self.endpoint_info(format!("{}.{alias}", u.name));
                d.endpoints.push(info);
            }
            if !u.clocks.is_empty() {
                d.capabilities.push((
                    format!("{}.clock output pins", u.name),
                    "partial".into(),
                    "assumed: a duty cycle of one half, a start with the low half, and an \
                     unknown level while the clock is off"
                        .into(),
                ));
            }
            let mut assumed = |feature: &str, note: &str| {
                let feature = format!("{}.{feature}", u.name);
                d.capabilities
                    .push((feature, "partial".into(), note.into()));
            };
            assumed(
                "pad levels",
                "assumed for the MPC5744P: the input thresholds of the MPC5748G at 3.3 V (Data \
                 Sheet Rev. 6, Table 15), because the references hold no MPC5744P data sheet",
            );
            assumed(
                "pad functions from reset",
                "a function without a model that a pad has from reset does not stop a strict run",
            );
            for c in u.mcu.sys.capabilities() {
                let status = match c.status {
                    CapabilityStatus::Modeled => "modeled",
                    CapabilityStatus::Partial => "partial",
                    CapabilityStatus::Unsupported => "unsupported",
                    CapabilityStatus::NotApplicable => "not-applicable",
                };
                let feature = format!("{}.{}", u.name, c.feature);
                d.capabilities.push((feature, status.into(), c.note));
            }
        }
        d
    }

    fn state(&self) -> SimState {
        self.world.state
    }
    fn stop_reason(&self) -> Option<&StopReason> {
        self.world.stop.as_ref()
    }
    fn now(&self) -> SimTime {
        self.world.now
    }
    fn retired(&self, core: &CoreRef) -> Control<u64> {
        Ok(self.cpu(core)?.1.retired())
    }
    fn pending_events(&self) -> usize {
        let devices = self.units.iter().map(|u| u.mcu.sys.st.events.len());
        self.world.events.len() + devices.sum::<usize>()
    }
    fn flaws(&self) -> Vec<Flaw> {
        let guessed = self.units.iter().any(|u| u.mcu.sys.st.guessed);
        let flaws = [
            (self.world.dirty, Flaw::GuestChanged),
            (guessed, Flaw::NoModel),
        ];
        flaws.into_iter().filter(|f| f.0).map(|f| f.1).collect()
    }

    fn resets(&self) -> &[ResetCount] {
        &self.world.resets
    }
    fn cell_faults(&self) -> &[CellFault] {
        &self.world.cells
    }
    fn core_faults(&self) -> Vec<CoreFaultRecord> {
        let of = |u: &Unit| u.mcu.core_faults(&u.name, self.world.now);
        self.units.iter().flat_map(of).collect()
    }
    fn lockstep(&self) -> Vec<LockstepState> {
        let units = self.units.iter();
        units.filter_map(|u| u.mcu.lockstep(&u.name)).collect()
    }

    fn load(&mut self, device: &str, image: &Image, boot: BootMode) -> Control<()> {
        let i = self.device(device)?;
        let now = self.world.now;
        self.units[i].mcu.load(now, image, boot).map_err(invalid)?;
        self.leave_networks(i);
        self.world.loaded[i] = Some(image.sha256);
        self.world.resets.retain(|r| r.device != device);
        self.world.cells.retain(|c| c.device != device);
        self.started();
        self.present(i);
        Ok(())
    }

    fn reset(&mut self, device: Option<&str>) -> Control<()> {
        let list = match device {
            Some(d) => vec![self.device(d)?],
            None => (0..self.units.len()).collect(),
        };
        if self.world.state == SimState::Unconfigured {
            return Err(ControlError::State {
                state: self.world.state,
                operation: "reset".into(),
            });
        }
        self.started();
        for i in list {
            self.units[i].mcu.reset(self.world.now).map_err(invalid)?;
            let cause = "request from outside".into();
            self.count_reset(self.world.now, i, ResetKind::PowerOn, cause);
            self.leave_networks(i);
            self.present(i);
        }
        Ok(())
    }

    fn run_until(&mut self, until: SimTime) -> Control<StopReason> {
        self.runnable("run")?;
        if until < self.world.now {
            return Err(invalid("the requested time is in the past"));
        }
        let reason = self.advance(until, None);
        Ok(self.finish(reason))
    }

    fn step(&mut self, core: &CoreRef) -> Control<StopReason> {
        self.runnable("step")?;
        let (i, n) = self.core(core)?;
        let until = SimTime(self.world.now.0.saturating_add(STEP_LIMIT));
        let before = self.retired(core)?;
        let mut reason = self.advance(until, Some((i, n, 1)));
        if reason == StopReason::InstructionLimit && self.retired(core)? > before {
            reason = StopReason::StepDone { core: core.clone() };
        }
        Ok(self.finish(reason))
    }

    fn run_instructions(
        &mut self,
        core: &CoreRef,
        count: u64,
        until: SimTime,
    ) -> Control<StopReason> {
        self.runnable("run")?;
        let (i, n) = self.core(core)?;
        if until < self.world.now {
            return Err(invalid("the requested time is in the past"));
        }
        let reason = self.advance(until, Some((i, n, count)));
        Ok(self.finish(reason))
    }

    /// CAN networks join in the same way: `connect("body", ["a.CAN0", "b.CAN0"])`.
    fn connect(&mut self, net: &str, endpoints: &[String]) -> Control<()> {
        let now = self.world.now;
        if net.is_empty() {
            return Err(invalid("a net needs a name"));
        }
        let can = endpoints.iter().filter_map(|e| self.network(e).ok());
        let can: Vec<usize> = can.collect();
        if !can.is_empty() {
            if can.len() != endpoints.len() {
                return Err(invalid("CAN networks and pins cannot join"));
            }
            return self.join(net, can);
        }
        let ends = endpoints.iter().map(|e| self.wired(e));
        let ends: Vec<NetId> = ends.collect::<Control<_>>()?;
        let key = format!("net:{net}");
        let nets = self.world.fabric.nets_mut();
        let id = match nets.net_id(&key) {
            Some(id) => id,
            None => {
                let id = nets.add_net(&key).map_err(odd)?;
                self.world.nets.push(net.into());
                id
            }
        };
        for end in ends.into_iter().filter(|e| *e != id) {
            let nets = self.world.fabric.nets_mut();
            let link = format!("link:{net}:{}", nets.net_name(end).unwrap_or(""));
            let link = match nets.link_id(&link) {
                Some(l) => l,
                None => nets.add_link(&link, id, end).map_err(odd)?,
            };
            let u = nets.set_link(now, link, true).map_err(odd)?;
            self.propagate(u);
        }
        self.drain(now);
        Ok(())
    }

    fn disconnect(&mut self, endpoint: &str) -> Control<()> {
        let now = self.world.now;
        let end = self.wired(endpoint)?;
        for net in self.world.nets.clone() {
            let nets = self.world.fabric.nets_mut();
            let link = format!("link:{net}:{}", nets.net_name(end).unwrap_or(""));
            if let Some(link) = nets.link_id(&link) {
                let u = nets.set_link(now, link, false).map_err(odd)?;
                self.propagate(u);
            }
        }
        self.drain(now);
        Ok(())
    }

    fn drive(
        &mut self,
        source: &str,
        endpoint: &str,
        drive: Drive,
        at: Option<SimTime>,
    ) -> Control<()> {
        if at.is_some_and(|t| t < self.world.now) {
            return Err(invalid("the requested time is in the past"));
        }
        if let Target::Pin { device, pad, .. } = self.target(endpoint)? {
            let bank = self.world.fabric.bank(self.banks[device]);
            let bank = bank.ok_or_else(|| invalid("no pads"))?;
            bank.check_external_drive(pad, DriveReason::Stimulus)
                .map_err(|e| invalid(format!("{endpoint} cannot be driven: {e:?}")))?;
        }
        let net = self.wired(endpoint)?;
        let nets = self.world.fabric.nets_mut();
        let name = nets.net_name(net).unwrap_or("").to_owned();
        let key = (source.to_owned(), name);
        let end = match self.world.sources.get(&key) {
            Some(e) => *e,
            None => {
                let e = nets.add_endpoint(&format!("source:{}:{source}", key.1), Some(net));
                let e = e.map_err(odd)?;
                self.world.sources.insert(key, e);
                e
            }
        };
        self.at(at, Stimulus::Drive(end, drive))
    }

    fn fault(&mut self, name: &str, fault: Option<FaultSpec>, at: Option<SimTime>) -> Control<()> {
        let stuck = |endpoint: &str, high| -> Control<Fault> {
            Ok(match self.target(endpoint)? {
                Target::Pin { pin, .. } => Fault::StuckEndpoint {
                    endpoint: pin,
                    high,
                },
                Target::Net(net) => Fault::StuckNet { net, high },
            })
        };
        let fault = match fault {
            None => None,
            Some(FaultSpec::MemoryCell {
                device,
                address,
                wrong_bits,
            }) => return self.fault_cells(&device, address, wrong_bits, at),
            Some(FaultSpec::Core { device, fault }) => {
                let i = self.device(&device)?;
                self.units[i].mcu.can_inject(&fault).map_err(invalid)?;
                return self.at(at, Stimulus::Core(name.into(), i, fault));
            }
            Some(FaultSpec::Disconnect { endpoint }) => match self.target(&endpoint)? {
                Target::Pin { pin, .. } => Some(Fault::Disconnect(pin)),
                Target::Net(_) => return Err(invalid("only a pin can be disconnected")),
            },
            Some(FaultSpec::Short { a, b }) => Some(Fault::Short(self.wired(&a)?, self.wired(&b)?)),
            Some(FaultSpec::StuckHigh { endpoint }) => Some(stuck(&endpoint, true)?),
            Some(FaultSpec::StuckLow { endpoint }) => Some(stuck(&endpoint, false)?),
        };
        self.at(at, Stimulus::Fault(name.into(), fault))
    }

    fn observe(&self, endpoint: &str) -> Control<Observation> {
        let (state, pad_drive, logic, microvolts) = self.show(self.target(endpoint)?);
        let led = endpoint.split_once('.').and_then(|(device, part)| {
            let unit = self.units.iter().find(|u| u.name == device)?;
            let mut leds = unit.board.as_ref()?.file.led.iter();
            let high = leds.find(|l| l.name == part)?.active == Active::High;
            let analog = microvolts.is_some();
            Some(LedState::of(logic, analog, state.contention, high))
        });
        Ok(Observation {
            time: self.world.now,
            logic,
            microvolts,
            pad_drive,
            contention: state.contention,
            led,
        })
    }

    fn capture(&mut self, endpoints: &[String]) -> Control<Vec<u32>> {
        let targets = endpoints.iter().map(|e| self.target(e));
        let targets: Vec<Target> = targets.collect::<Control<_>>()?;
        let mut out = vec![];
        for (name, target) in endpoints.iter().zip(targets) {
            let known = self.world.channels.iter().position(|c| c == name);
            let ch = known.unwrap_or_else(|| {
                let (state, _, logic, microvolts) = self.show(target);
                self.world.channels.push(name.clone());
                self.world.targets.push(target);
                self.world.seen.push((logic, microvolts, state.contention));
                self.world.channels.len() - 1
            });
            out.push(ch as u32);
        }
        Ok(out)
    }
    fn channels(&self) -> &[String] {
        &self.world.channels
    }
    fn edges(&self, cursor: u64, max: usize) -> EdgeBatch {
        let w = &self.world;
        let (edges, next) = window(&w.edges, w.next_edge, cursor, max);
        let first = w.next_edge - w.edges.len() as u64;
        EdgeBatch {
            edges,
            next,
            lost: first.saturating_sub(cursor),
        }
    }

    fn can_send(&mut self, network: &str, frame: CanFrame) -> Control<()> {
        let n = self.network(network)?;
        frame.check_flags().map_err(invalid)?;
        let format = if !frame.fd {
            can::CanFormat::Classic
        } else if frame.remote {
            return Err(invalid("CAN FD has no remote frames"));
        } else if let Some(format) = self.world.networks[n].fd_format(frame.brs, frame.esi) {
            format
        } else {
            return Err(ControlError::Unsupported {
                message: "CAN FD frames, because no controller of the network has CAN FD on".into(),
            });
        };
        let mut f = can::CanFrame::with_format(frame.id, frame.extended, format, &frame.data)
            .ok_or_else(|| invalid("the identifier or the length is out of range"))?;
        f.remote = frame.remote;
        let member = self.world.networks[n].members.first();
        let member = *member.ok_or_else(|| invalid("the network has no controller"))?;
        let at = frame.time.max(self.world.now);
        self.at(Some(at), Stimulus::Can(member, f, frame.source))
    }
    fn can_frames(&self, network: &str, cursor: u64, max: usize) -> Control<CanBatch> {
        let n = &self.world.networks[self.network(network)?];
        let end = n.dropped + n.frames.len() as u64;
        let (frames, next) = window(&n.frames, end, cursor, max);
        Ok(CanBatch {
            frames,
            next,
            lost: n.dropped.saturating_sub(cursor),
        })
    }

    fn snapshot(&self) -> Control<Vec<u8>> {
        snapshot::write(self)
    }
    fn restore(&mut self, bytes: &[u8]) -> Control<()> {
        let mut new = snapshot::read(bytes, &self.config)?;
        // The debugger and the trace choice belong to the front end, not to the simulation.
        for (old, new) in self.units.iter().zip(&mut new.units) {
            for n in 0..old.mcu.cores() {
                if let (Some(a), Some(b)) = (old.mcu.core(n), new.mcu.core_mut(n)) {
                    b.debugger = a.debugger.clone();
                }
            }
        }
        (new.select, new.skip_idle) = (self.select, self.skip_idle);
        *self = new;
        Ok(())
    }

    fn coverage(&self) -> Coverage {
        let mut forms: BTreeMap<String, u64> = BTreeMap::new();
        let mut registers = vec![];
        for (i, u) in self.units.iter().enumerate() {
            for (core, pc, count) in self.world.hits[i].iter() {
                let op = self.instruction(i, core.into(), pc);
                let id = op.map_or("unknown".to_owned(), |op| op.def.id.to_string());
                *forms.entry(id).or_default() += count;
            }
            let device = u.mcu.device();
            for ((slot, offset), (reads, writes)) in &u.mcu.sys.st.coverage {
                let name = format!("{}.{}", u.name, device.silicon.peripheral[*slot].name);
                registers.push((name, *offset, *reads, *writes));
            }
        }
        Coverage {
            instructions: forms.into_iter().collect(),
            registers,
        }
    }
    fn set_trace(&mut self, select: TraceSelect) {
        self.select = select;
    }
    fn skip_idle(&mut self, on: bool) {
        self.skip_idle = on;
    }
    fn trace(&self, cursor: u64, max: usize) -> TraceBatch {
        let w = &self.world;
        let (events, next) = window(&w.trace, w.next_trace, cursor, max);
        let first = w.next_trace - w.trace.len() as u64;
        TraceBatch {
            events,
            next,
            lost: first.saturating_sub(cursor),
        }
    }

    fn read_register(&self, core: &CoreRef, reg: Register) -> Control<u64> {
        let (_, c) = self.cpu(core)?;
        let cpu = &c.cpu;
        Ok(match reg {
            Register::Gpr(r) if r < 32 => cpu.gpr64(r.into()),
            Register::Gpr(r) => return Err(invalid(format!("no register r{r}"))),
            Register::Pc => cpu.pc.into(),
            Register::Lr => cpu.lr.into(),
            Register::Ctr => cpu.ctr.into(),
            Register::Cr => cpu.cr.into(),
            Register::Xer => cpu.xer.into(),
            Register::Msr => cpu.msr.into(),
            Register::Acc => cpu.acc,
            Register::Spefscr => cpu.spefscr.into(),
            Register::Spr(s) => match c.debug_read_spr(s) {
                Some(v) => v.into(),
                None => {
                    return Err(ControlError::Unsupported {
                        message: format!("SPR {s} on the {}", c.profile().name),
                    });
                }
            },
        })
    }
    fn write_register(&mut self, core: &CoreRef, reg: Register, value: u64) -> Control<()> {
        self.core(core)?;
        self.debugger_write("register writes")?;
        let (i, n) = self.core(core)?;
        if !self.units[i].mcu.write_register(n, reg, value) {
            return Err(match reg {
                Register::Spr(s) => ControlError::Unsupported {
                    message: format!("writing SPR {s}"),
                },
                _ => invalid(format!("no register {}", CoreTarget::Register(reg))),
            });
        }
        self.world.dirty = true;
        Ok(())
    }
    fn read_memory(&self, core: &CoreRef, address: u32, len: usize) -> Control<Vec<u8>> {
        let (i, c) = self.cpu(core)?;
        if len as u64 > (1 << 32) - u64::from(address) {
            return Err(invalid("the range leaves the address space"));
        }
        let sys = &self.units[i].mcu.sys;
        let read = |k| {
            let a = address + k;
            let byte = c.debug_read_byte(sys, a);
            byte.ok_or_else(|| invalid(format!("0x{a:08X} cannot be read without side effects")))
        };
        (0..len as u32).map(read).collect()
    }
    fn write_memory(&mut self, core: &CoreRef, address: u32, data: &[u8]) -> Control<()> {
        let (i, _) = self.core(core)?;
        self.debugger_write("memory writes")?;
        let mcu = &mut self.units[i].mcu;
        mcu.sys.poke(address, data).map_err(invalid)?;
        for n in 0..mcu.cores() {
            if let Some(c) = mcu.core_mut(n) {
                c.clear_decoded();
            }
        }
        self.world.dirty = true;
        Ok(())
    }

    fn set_breakpoint(
        &mut self,
        core: &CoreRef,
        kind: BreakKind,
        address: u32,
        len: u32,
    ) -> Control<()> {
        let d = &mut self.cpu_mut(core)?.debugger;
        if kind == BreakKind::Execute {
            if !d.breakpoints.contains(&address) {
                d.breakpoints.push(address);
            }
            return Ok(());
        }
        let (load, store) = sides(kind);
        d.watchpoints.push(Watchpoint {
            addr: address,
            len: len.max(1),
            load,
            store,
        });
        Ok(())
    }
    fn clear_breakpoint(&mut self, core: &CoreRef, kind: BreakKind, address: u32) -> Control<()> {
        let d = &mut self.cpu_mut(core)?.debugger;
        if kind == BreakKind::Execute {
            d.breakpoints.retain(|a| *a != address);
        } else {
            let s = sides(kind);
            d.watchpoints
                .retain(|w| w.addr != address || (w.load, w.store) != s);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::tests::attach;

    /// Purpose: CAN FD frames from outside keep their flags, and BRS shortens the data phase.
    /// Rationale: The controller is put on the bus directly, because the subject is the way of a
    /// frame through the bench.
    /// Reference: Req: BOARD-011, BOARD-015, plans/20261230_215228_e200-sim-parallel-build.md
    /// Verifies BOARD-011.
    #[test]
    fn can_fd_frames_from_outside() {
        let device = DeviceConfig {
            name: "dut".into(),
            device: "MPC5748G".into(),
            revision: String::new(),
            package: None,
            board: Some("DEVKIT-MPC5748G-rev-D".into()),
            jumpers: vec![],
            watchdog: false,
            crystals: vec![],
            environment: vec![],
            lockstep: Lockstep::default(),
        };
        let config = SimConfig {
            devices: vec![device],
            fidelity: Fidelity::Functional,
            strict: true,
            allow_unmodeled: vec![],
            limits: Limits::default(),
        };
        let mut b = Bench::new(config).unwrap();
        let entry = 0x0100_0000;
        let segments = vec![Segment {
            address: entry,
            // se_b .
            data: vec![0xE8, 0x00, 0xE8, 0x00],
            zero_fill: 0,
        }];
        let sha256 = [0; 32];
        let image = Image {
            entry,
            segments,
            sha256,
        };
        b.load("dut", &image, BootMode::Entry).unwrap();
        let us = |n: u64| SimTime(n * 1_000_000);
        let frame = |at: u64, fd, brs, esi| CanFrame {
            time: us(at),
            id: 0x555,
            extended: false,
            remote: false,
            fd,
            brs,
            esi,
            data: vec![0x55; 64],
            source: "external".into(),
        };
        let full = frame(1000, true, false, false);
        let early = b.can_send("dut.CAN0", full.clone());
        assert!(matches!(early, Err(ControlError::Unsupported { .. })));
        for (brs, esi) in [(true, false), (false, true)] {
            let classic = CanFrame {
                data: vec![],
                ..frame(0, false, brs, esi)
            };
            let message = "brs and esi exist only in CAN FD frames, so they need fd".into();
            let refused = Err(ControlError::Invalid { message });
            assert_eq!(b.can_send("dut.CAN0", classic), refused);
        }
        let n = b.network("dut.CAN0").unwrap();
        b.world.networks[n].request(SimTime::ZERO, 0, attach(Some(true)));
        let fast = frame(3000, true, true, false);
        let passive = frame(5000, true, true, true);
        for f in [&full, &fast, &passive] {
            b.can_send("dut.CAN0", f.clone()).unwrap();
        }
        b.run_until(us(7000)).unwrap();
        let got = b.can_frames("dut.CAN0", 0, 9).unwrap().frames;
        // 500 kbit/s and 2 Mbit/s. With the switch the frame takes 327 us, as in the test of the
        // network. ESI replaces a dominant bit, which moves no stuff bit in this frame.
        let ends: Vec<_> = got.iter().map(|f| f.time).collect();
        assert_eq!(ends[1], us(3327));
        assert!(ends[0] > us(2000), "{ends:?}");
        for (sent, got) in [full, fast, passive].iter().zip(&got) {
            let time = got.time;
            assert_eq!(
                *got,
                CanFrame {
                    time,
                    ..sent.clone()
                }
            );
        }
        assert_eq!(got.len(), 3);
    }
}
