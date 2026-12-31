//! A scripted `SimControl` for testing front ends without a device. It executes no code.
//!
//! Purpose: Let the front ends be tested apart from the device model.
//! Reference: Req: QUAL-005, plans/20261230_215228_e200-sim-parallel-build.md

use crate::control::*;
use serde::{Deserialize, Serialize};
use sim_kernel::{EventKey, Phase, Scheduler, SimTime};
use sim_nets::{Drive, Logic, NetValue, resolve};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Event {
    Drive {
        source: String,
        endpoint: String,
        drive: Drive,
    },
    Fault {
        name: String,
        fault: Option<FaultSpec>,
    },
    Stop(StopReason),
    Can {
        network: String,
        frame: CanFrame,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Core {
    regs: BTreeMap<String, u64>,
    retired: u64,
    breaks: Vec<(BreakKind, u32, u32)>,
}

/// Endpoints are independent one-pad nets named in `new`. Each instruction takes 1 ns and
/// adds 4 to the PC of core 0 of the first device.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FakeSim {
    config: SimConfig,
    state: SimState,
    stop: Option<StopReason>,
    sched: Scheduler<Event>,
    drives: BTreeMap<String, BTreeMap<String, Drive>>,
    faults: BTreeMap<String, FaultSpec>,
    cells: Vec<CellFault>,
    channels: Vec<String>,
    edges: Vec<Edge>,
    frames: BTreeMap<String, Vec<CanFrame>>,
    core: Core,
    memory: BTreeMap<u32, u8>,
    dirty: bool,
}

fn limit<T>(r: Result<T, sim_kernel::SchedError>) -> Control<T> {
    r.map_err(|e| ControlError::Invalid {
        message: e.to_string(),
    })
}

impl FakeSim {
    /// The endpoints are those of the list. The only network is `<first device>.CAN0`.
    pub fn new(config: SimConfig, endpoints: &[&str]) -> Self {
        let device = config.devices.first().map_or("dut", |d| d.name.as_str());
        let network = format!("{device}.CAN0");
        FakeSim {
            sched: Scheduler::new(config.limits.queued_events, 1 << 20),
            config,
            state: SimState::Unconfigured,
            stop: None,
            drives: endpoints
                .iter()
                .map(|e| (e.to_string(), BTreeMap::new()))
                .collect(),
            faults: BTreeMap::new(),
            cells: vec![],
            channels: vec![],
            edges: vec![],
            frames: BTreeMap::from([(network, vec![])]),
            core: Core {
                regs: BTreeMap::new(),
                retired: 0,
                breaks: vec![],
            },
            memory: BTreeMap::new(),
            dirty: false,
        }
    }
    /// A configuration with one MPC5744P named `dut`.
    pub fn config(strict: bool) -> SimConfig {
        SimConfig {
            devices: vec![DeviceConfig {
                name: "dut".into(),
                device: "MPC5744P".into(),
                revision: "2".into(),
                package: None,
                board: None,
                jumpers: vec![],
                watchdog: true,
                crystals: vec![],
                environment: vec![],
                lockstep: Default::default(),
            }],
            fidelity: Fidelity::Functional,
            strict,
            allow_unmodeled: vec![],
            limits: Limits::default(),
        }
    }
    /// Scripts a pad output of the pretended firmware.
    pub fn script_output(&mut self, at: SimTime, endpoint: &str, drive: Drive) -> Control<()> {
        self.drive("firmware", endpoint, drive, Some(at))
    }
    pub fn script_stop(&mut self, at: SimTime, reason: StopReason) -> Control<()> {
        limit(self.sched.schedule(at, Phase::Core, Event::Stop(reason))).map(|_| ())
    }
    pub fn active_faults(&self) -> &BTreeMap<String, FaultSpec> {
        &self.faults
    }
    fn core0(&self, c: &CoreRef) -> Control<()> {
        if c.core == 0
            && self
                .config
                .devices
                .first()
                .is_some_and(|d| d.name == c.device)
        {
            return Ok(());
        }
        Err(ControlError::UnknownName {
            name: format!("{}.core{}", c.device, c.core),
        })
    }
    fn known(&self, endpoint: &str) -> Control<()> {
        if self.drives.contains_key(endpoint) {
            return Ok(());
        }
        Err(ControlError::UnknownName {
            name: endpoint.into(),
        })
    }
    fn runnable(&self, operation: &str) -> Control<()> {
        match self.state {
            SimState::Ready | SimState::Paused | SimState::Halted => Ok(()),
            state => Err(ControlError::State {
                state,
                operation: operation.into(),
            }),
        }
    }
    fn edge(&mut self, channel: u32, o: &Observation) {
        let seq = self.edges.len() as u64;
        self.edges.push(Edge {
            seq,
            time: o.time,
            channel,
            logic: o.logic,
            microvolts: o.microvolts,
            contention: o.contention,
        });
    }
    fn apply(&mut self, event: Event) -> Option<StopReason> {
        match event {
            Event::Drive {
                source,
                endpoint,
                drive,
            } => {
                let before = self.observe(&endpoint).ok();
                self.drives
                    .entry(endpoint.clone())
                    .or_default()
                    .insert(source, drive);
                let after = self.observe(&endpoint).ok();
                let channel = self.channels.iter().position(|c| *c == endpoint);
                if let (Some(b), Some(a), Some(ch)) = (before, after, channel)
                    && (b.logic, b.microvolts, b.contention)
                        != (a.logic, a.microvolts, a.contention)
                {
                    self.edge(ch as u32, &a);
                }
            }
            Event::Fault {
                fault:
                    Some(FaultSpec::MemoryCell {
                        device,
                        address,
                        wrong_bits,
                    }),
                ..
            } => self.cells.push(CellFault {
                time: self.sched.now(),
                device,
                address,
                wrong_bits,
            }),
            Event::Fault {
                name,
                fault: Some(f),
            } => {
                self.faults.insert(name, f);
            }
            Event::Fault { name, fault: None } => {
                self.faults.remove(&name);
            }
            Event::Can { network, mut frame } => {
                frame.time = self.sched.now();
                self.frames.entry(network).or_default().push(frame);
            }
            Event::Stop(reason) => return Some(reason),
        }
        None
    }
    fn queue(
        &mut self,
        at: Option<SimTime>,
        phase: Phase,
        event: Event,
    ) -> Control<Option<EventKey>> {
        match at {
            Some(t) if t != self.sched.now() || self.state == SimState::Unconfigured => {
                limit(self.sched.schedule(t, phase, event)).map(Some)
            }
            _ => {
                self.apply(event);
                Ok(None)
            }
        }
    }
    fn finish(&mut self, reason: StopReason) -> StopReason {
        self.state = match reason {
            StopReason::Unsupported { .. } | StopReason::Internal { .. } => SimState::Error,
            StopReason::ResourceLimit { .. } => SimState::Completed,
            StopReason::Breakpoint { .. } | StopReason::Watchpoint { .. } => SimState::Halted,
            _ => SimState::Paused,
        };
        self.stop = Some(reason.clone());
        reason
    }
    fn debug_write(&mut self, operation: &str) -> Control<()> {
        if self.config.strict {
            return Err(ControlError::Strict {
                operation: operation.into(),
            });
        }
        self.dirty = true;
        Ok(())
    }
}

impl SimControl for FakeSim {
    fn config(&self) -> &SimConfig {
        &self.config
    }
    fn describe(&self) -> Description {
        Description {
            cores: self
                .config
                .devices
                .first()
                .map(|d| {
                    (
                        CoreRef {
                            device: d.name.clone(),
                            core: 0,
                        },
                        "e200z4251n3".into(),
                    )
                })
                .into_iter()
                .collect(),
            endpoints: self
                .drives
                .keys()
                .map(|n| EndpointInfo {
                    name: n.clone(),
                    pad: None,
                    net: None,
                    drivable: true,
                    detail: "fake".into(),
                })
                .collect(),
            nets: vec![],
            can_networks: self.frames.keys().cloned().collect(),
            capabilities: vec![("fake".into(), "partial".into(), "test double".into())],
        }
    }
    fn state(&self) -> SimState {
        self.state
    }
    fn stop_reason(&self) -> Option<&StopReason> {
        self.stop.as_ref()
    }
    fn now(&self) -> SimTime {
        self.sched.now()
    }
    fn retired(&self, core: &CoreRef) -> Control<u64> {
        self.core0(core).map(|()| self.core.retired)
    }
    fn pending_events(&self) -> usize {
        self.sched.len()
    }
    fn flaws(&self) -> Vec<Flaw> {
        self.dirty
            .then_some(Flaw::GuestChanged)
            .into_iter()
            .collect()
    }
    fn load(&mut self, device: &str, image: &Image, _boot: BootMode) -> Control<()> {
        self.core0(&CoreRef {
            device: device.into(),
            core: 0,
        })?;
        for s in &image.segments {
            for (i, b) in s.data.iter().enumerate() {
                self.memory.insert(s.address.wrapping_add(i as u32), *b);
            }
        }
        self.core.regs.insert("Pc".into(), image.entry.into());
        self.state = SimState::Ready;
        self.stop = None;
        self.cells.clear();
        Ok(())
    }
    fn cell_faults(&self) -> &[CellFault] {
        &self.cells
    }
    fn reset(&mut self, _device: Option<&str>) -> Control<()> {
        if self.state == SimState::Unconfigured {
            return Err(ControlError::State {
                state: self.state,
                operation: "reset".into(),
            });
        }
        self.state = SimState::Ready;
        self.stop = None;
        Ok(())
    }
    fn run_until(&mut self, until: SimTime) -> Control<StopReason> {
        self.runnable("run")?;
        if until < self.now() {
            return Err(ControlError::Invalid {
                message: "the requested time is in the past".into(),
            });
        }
        let end = self.config.limits.time.map_or(until, |t| t.min(until));
        while let Some((_, e)) = limit(self.sched.pop_due(end))? {
            if let Some(reason) = self.apply(e) {
                return Ok(self.finish(reason));
            }
        }
        limit(self.sched.advance_to(end.max(self.now())))?;
        Ok(self.finish(match end < until {
            true => StopReason::limit("time", end),
            false => StopReason::TimeReached,
        }))
    }
    fn step(&mut self, core: &CoreRef) -> Control<StopReason> {
        self.core0(core)?;
        let until = SimTime(self.now().0.saturating_add(1000));
        let reason = self.run_until(until)?;
        if reason != StopReason::TimeReached {
            return Ok(reason);
        }
        self.core.retired += 1;
        let pc = self.core.regs.entry("Pc".into()).or_default();
        *pc = (*pc + 4) & 0xFFFF_FFFF;
        let pc = *pc as u32;
        if self
            .core
            .breaks
            .iter()
            .any(|b| b.0 == BreakKind::Execute && b.1 == pc)
        {
            return Ok(self.finish(StopReason::Breakpoint {
                core: core.clone(),
                pc,
            }));
        }
        Ok(self.finish(StopReason::StepDone { core: core.clone() }))
    }
    fn run_instructions(
        &mut self,
        core: &CoreRef,
        count: u64,
        until: SimTime,
    ) -> Control<StopReason> {
        for _ in 0..count {
            if self.now() >= until {
                return Ok(self.finish(StopReason::TimeReached));
            }
            match self.step(core)? {
                StopReason::StepDone { .. } => {}
                other => return Ok(other),
            }
        }
        Ok(self.finish(StopReason::InstructionLimit))
    }
    fn connect(&mut self, _net: &str, endpoints: &[String]) -> Control<()> {
        endpoints.iter().try_for_each(|e| self.known(e))
    }
    fn disconnect(&mut self, endpoint: &str) -> Control<()> {
        self.known(endpoint)
    }
    fn drive(
        &mut self,
        source: &str,
        endpoint: &str,
        drive: Drive,
        at: Option<SimTime>,
    ) -> Control<()> {
        self.known(endpoint)?;
        let event = Event::Drive {
            source: source.into(),
            endpoint: endpoint.into(),
            drive,
        };
        self.queue(at, Phase::Stimulus, event).map(|_| ())
    }
    fn fault(&mut self, name: &str, fault: Option<FaultSpec>, at: Option<SimTime>) -> Control<()> {
        if let Some(FaultSpec::MemoryCell {
            device, wrong_bits, ..
        }) = &fault
        {
            self.core0(&CoreRef {
                device: device.clone(),
                core: 0,
            })?;
            if !matches!(wrong_bits, 1 | 2) {
                let message = format!("{wrong_bits} wrong bits: only 1 or 2 are possible");
                return Err(ControlError::Invalid { message });
            }
        }
        self.queue(
            at,
            Phase::Stimulus,
            Event::Fault {
                name: name.into(),
                fault,
            },
        )
        .map(|_| ())
    }
    fn observe(&self, endpoint: &str) -> Control<Observation> {
        self.known(endpoint)?;
        let s = resolve(
            self.drives
                .get(endpoint)
                .into_iter()
                .flat_map(|d| d.values().copied()),
        );
        let logic = s.digital().unwrap_or(Logic::Unknown);
        let microvolts = match s.value {
            NetValue::Analog(v) => Some(v),
            _ => None,
        };
        // An endpoint such as `dut.LED_RED` is an LED that a low level lights.
        let led = endpoint.contains(".LED");
        let led = led.then(|| LedState::of(logic, microvolts.is_some(), s.contention, false));
        Ok(Observation {
            time: self.now(),
            logic,
            microvolts,
            pad_drive: None,
            contention: s.contention,
            led,
        })
    }
    fn capture(&mut self, endpoints: &[String]) -> Control<Vec<u32>> {
        endpoints.iter().try_for_each(|e| self.known(e))?;
        let mut out = vec![];
        for e in endpoints {
            let ch = self
                .channels
                .iter()
                .position(|c| c == e)
                .unwrap_or_else(|| {
                    self.channels.push(e.clone());
                    self.channels.len() - 1
                });
            out.push(ch as u32);
        }
        Ok(out)
    }
    fn channels(&self) -> &[String] {
        &self.channels
    }
    fn edges(&self, cursor: u64, max: usize) -> EdgeBatch {
        let edges: Vec<_> = self
            .edges
            .iter()
            .filter(|e| e.seq >= cursor)
            .take(max)
            .cloned()
            .collect();
        let next = edges.last().map_or(cursor, |e| e.seq + 1);
        EdgeBatch {
            edges,
            next,
            lost: 0,
        }
    }
    fn can_send(&mut self, network: &str, frame: CanFrame) -> Control<()> {
        if !self.frames.contains_key(network) {
            return Err(ControlError::UnknownName {
                name: network.into(),
            });
        }
        frame
            .check_flags()
            .map_err(|message| ControlError::Invalid { message })?;
        let at = frame.time.max(self.now());
        self.queue(
            Some(at),
            Phase::Stimulus,
            Event::Can {
                network: network.into(),
                frame,
            },
        )
        .map(|_| ())
    }
    fn can_frames(&self, network: &str, cursor: u64, max: usize) -> Control<CanBatch> {
        let Some(all) = self.frames.get(network) else {
            return Err(ControlError::UnknownName {
                name: network.into(),
            });
        };
        let start = usize::try_from(cursor).unwrap_or(usize::MAX).min(all.len());
        let frames: Vec<_> = all.iter().skip(start).take(max).cloned().collect();
        let next = (start + frames.len()) as u64;
        Ok(CanBatch {
            frames,
            next,
            lost: 0,
        })
    }
    fn snapshot(&self) -> Control<Vec<u8>> {
        postcard::to_stdvec(self).map_err(|e| ControlError::Snapshot {
            message: e.to_string(),
        })
    }
    fn restore(&mut self, bytes: &[u8]) -> Control<()> {
        let new: FakeSim = postcard::from_bytes(bytes).map_err(|e| ControlError::Snapshot {
            message: e.to_string(),
        })?;
        if new.config != self.config {
            return Err(ControlError::Snapshot {
                message: "different configuration".into(),
            });
        }
        *self = new;
        Ok(())
    }
    fn coverage(&self) -> Coverage {
        Coverage {
            instructions: vec![("fake.nop".into(), self.core.retired)],
            registers: vec![],
        }
    }
    fn set_trace(&mut self, _select: TraceSelect) {}
    fn trace(&self, cursor: u64, _max: usize) -> TraceBatch {
        TraceBatch {
            next: cursor,
            ..TraceBatch::default()
        }
    }
    fn read_register(&self, core: &CoreRef, reg: Register) -> Control<u64> {
        self.core0(core)?;
        Ok(self
            .core
            .regs
            .get(&format!("{reg:?}"))
            .copied()
            .unwrap_or(0))
    }
    fn write_register(&mut self, core: &CoreRef, reg: Register, value: u64) -> Control<()> {
        self.core0(core)?;
        self.debug_write("a register write")?;
        self.core.regs.insert(format!("{reg:?}"), value);
        Ok(())
    }
    fn read_memory(&self, core: &CoreRef, address: u32, len: usize) -> Control<Vec<u8>> {
        self.core0(core)?;
        (0..len as u32)
            .map(|i| {
                let a = address.wrapping_add(i);
                self.memory.get(&a).copied().ok_or(ControlError::Invalid {
                    message: format!("no memory at 0x{a:08X}"),
                })
            })
            .collect()
    }
    fn write_memory(&mut self, core: &CoreRef, address: u32, data: &[u8]) -> Control<()> {
        self.core0(core)?;
        self.debug_write("a memory write")?;
        for (i, b) in data.iter().enumerate() {
            self.memory.insert(address.wrapping_add(i as u32), *b);
        }
        Ok(())
    }
    fn set_breakpoint(
        &mut self,
        core: &CoreRef,
        kind: BreakKind,
        address: u32,
        len: u32,
    ) -> Control<()> {
        self.core0(core)?;
        self.core.breaks.push((kind, address, len));
        Ok(())
    }
    fn clear_breakpoint(&mut self, core: &CoreRef, kind: BreakKind, address: u32) -> Control<()> {
        self.core0(core)?;
        self.core.breaks.retain(|b| (b.0, b.1) != (kind, address));
        Ok(())
    }
}
