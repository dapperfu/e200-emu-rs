//! One core with plain memory and no device around it.

use e200_core::{
    Core, CoreConfig, ResetKind, RunState, StopReason as CoreStop, TimingMode, Watchpoint,
};
use e200_isa::{CoreProfile, Feature};
use e200_memory::{
    Access, Attrs, Bus, BusError, BusErrorKind, BusResponse, Memory, MemoryKind, Width,
};
use sim_kernel::{Rate, SimTime, TickClock};
use sim_mcu::control::*;
use sim_nets::Drive;

/// Memory grows in units of this size around the segments of a program.
const PAGE: u64 = 4096;

/// Plain memory blocks. Every access elsewhere stops the simulation.
struct Blocks(Vec<Memory>);

impl Blocks {
    /// Purpose: Give a program the memory it is linked for, plus what the user adds.
    /// Constraints: Blocks are aligned to `PAGE` and merged, so none overlap.
    fn new(image: &Image, extra: &[(u32, u32)], limit: u64) -> Control<Self> {
        let segments = image.segments.iter().map(|s| {
            let len = s.data.len() as u64 + u64::from(s.zero_fill);
            (u64::from(s.address), len)
        });
        let extra = extra.iter().map(|(b, n)| (u64::from(*b), u64::from(*n)));
        let mut ranges: Vec<_> = segments
            .chain(extra)
            .filter(|(_, len)| *len > 0)
            .map(|(at, len)| (at / PAGE * PAGE, (at + len).div_ceil(PAGE) * PAGE))
            .collect();
        ranges.sort_unstable();
        let mut merged: Vec<(u64, u64)> = vec![];
        for (from, to) in ranges {
            match merged.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(to),
                _ => merged.push((from, to)),
            }
        }
        let total: u64 = merged.iter().map(|(a, b)| b - a).sum();
        if total > limit {
            return invalid(format!(
                "the program needs {total} bytes of memory, the limit is {limit}"
            ));
        }
        let kind = MemoryKind::Sram {
            ecc: false,
            keep_destructive: true,
            keep_functional: true,
        };
        let mut blocks = vec![];
        for (from, to) in merged {
            let block = u32::try_from(from).ok().zip(u32::try_from(to - from).ok());
            let block = block.and_then(|(base, size)| Memory::new(kind, base, size).ok());
            let Some(block) = block else {
                let last = to - 1;
                return invalid(format!(
                    "no memory can be placed at 0x{from:X} to 0x{last:X}"
                ));
            };
            blocks.push(block);
        }
        let mut this = Blocks(blocks);
        for s in &image.segments {
            this.load(s.address, &s.data)?;
        }
        Ok(this)
    }
    fn load(&mut self, address: u32, data: &[u8]) -> Control<()> {
        if data.is_empty() {
            return Ok(());
        }
        let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
        let block = self.0.iter_mut().find(|m| m.contains(address, len));
        match block.map(|m| m.load(address, data)) {
            Some(Ok(())) => Ok(()),
            _ => invalid(format!("no memory for {len} bytes at 0x{address:08X}")),
        }
    }
    fn at(&mut self, addr: u32, width: Width) -> Result<&mut Memory, BusErrorKind> {
        let what = || BusErrorKind::Unsupported {
            what: format!("the bare core has no memory or device at 0x{addr:08X}"),
        };
        self.0
            .iter_mut()
            .find(|m| m.contains(addr, width.bytes()))
            .ok_or_else(what)
    }
}

impl Bus for Blocks {
    fn read(
        &mut self,
        addr: u32,
        width: Width,
        access: Access,
        _: Attrs,
    ) -> Result<BusResponse, BusError> {
        let data = self.at(addr, width).and_then(|m| m.read(addr, width));
        let data = data.map_err(|kind| BusError {
            addr,
            access,
            width,
            kind,
        })?;
        Ok(BusResponse {
            data,
            wait_states: 0,
        })
    }
    fn write(
        &mut self,
        addr: u32,
        width: Width,
        data: u64,
        _: Attrs,
    ) -> Result<BusResponse, BusError> {
        let done = self
            .at(addr, width)
            .and_then(|m| m.write(addr, width, data));
        let access = Access::Write;
        done.map_err(|kind| BusError {
            addr,
            access,
            width,
            kind,
        })?;
        Ok(BusResponse::default())
    }
    fn write_conditional(
        &mut self,
        addr: u32,
        width: Width,
        data: u64,
        attrs: Attrs,
    ) -> Result<bool, BusError> {
        // Nothing else can break a reservation here.
        self.write(addr, width, data, attrs).map(|_| true)
    }
    fn peek(&self, addr: u32, width: Width) -> Option<u64> {
        self.0.iter().find_map(|m| m.peek(addr, width))
    }
}

fn invalid<T>(message: String) -> Control<T> {
    Err(ControlError::Invalid { message })
}
fn none<T>(what: &str) -> Control<T> {
    Err(ControlError::Unsupported {
        message: format!("a bare core has no {what}"),
    })
}

/// Purpose: Run and debug a program on a chosen core profile without a device.
/// Constraints: There is no peripheral, no interrupt controller and no reset controller. A
/// program that needs one stops the simulation.
/// Reference: Req: CPU-030, CLI-003, plans/20261230_215228_e200-sim-parallel-build.md
pub struct BareCore {
    config: SimConfig,
    name: CoreRef,
    core: Core,
    entry: u32,
    memory: Blocks,
    clock: TickClock,
    stop: Option<StopReason>,
    changed: bool,
}

impl BareCore {
    /// `extra` holds the base and size of memory besides the segments of the program.
    pub fn new(
        config: SimConfig,
        profile: &'static CoreProfile,
        image: &Image,
        vle: bool,
        extra: &[(u32, u32)],
        clock: Rate,
    ) -> Control<Self> {
        let timing = match config.fidelity {
            Fidelity::Functional => TimingMode::Functional,
            Fidelity::InstructionTimed => TimingMode::InstructionTimed,
            Fidelity::CycleAccurate => TimingMode::CycleAccurate,
        };
        let settings = CoreConfig {
            reset_vector: image.entry,
            vle,
            timing,
            ..Default::default()
        };
        let core = Core::new(profile, settings).or_else(|e| invalid(e.to_string()))?;
        let Some(device) = config.devices.first() else {
            return invalid("a bare core needs an instance name".into());
        };
        let mut this = BareCore {
            name: CoreRef {
                device: device.name.clone(),
                core: 0,
            },
            memory: Blocks::new(image, extra, config.limits.guest_memory)?,
            entry: image.entry,
            clock: TickClock::new(SimTime::ZERO, clock),
            stop: None,
            changed: false,
            core,
            config,
        };
        this.core.cpu.pc = this.entry;
        Ok(this)
    }

    /// Base and size of each memory block.
    pub fn memory(&self) -> Vec<(u32, u32)> {
        self.memory.0.iter().map(|m| (m.base(), m.size())).collect()
    }

    fn known(&self, core: &CoreRef) -> Control<()> {
        if *core == self.name {
            return Ok(());
        }
        Err(ControlError::UnknownName {
            name: format!("{}.{}", core.device, core.core),
        })
    }

    fn writable(&self, what: &str) -> Control<()> {
        if self.config.strict {
            return Err(ControlError::Strict {
                operation: what.into(),
            });
        }
        Ok(())
    }

    /// One step of the core, or time up to the next timer event while it sleeps.
    fn advance(&mut self, until: SimTime) -> Option<StopReason> {
        let r = self.core.step(&mut self.memory);
        let unsupported = |message: String| Some(StopReason::Unsupported { message });
        if let Some(stop) = r.stop {
            return match stop.reason {
                CoreStop::Breakpoint => Some(StopReason::Breakpoint {
                    core: self.name.clone(),
                    pc: stop.pc,
                }),
                CoreStop::Watchpoint { ea } => Some(StopReason::Watchpoint {
                    core: self.name.clone(),
                    address: ea,
                    write: {
                        let hit = |w: &Watchpoint| w.store && ea.wrapping_sub(w.addr) < w.len;
                        self.core.debugger.watchpoints.iter().any(hit)
                    },
                }),
                _ => unsupported(stop.to_string()),
            };
        }
        if r.reset.is_some() {
            return unsupported("the program asks for a reset, which needs a device".into());
        }
        if r.state == RunState::Checkstop {
            let pc = self.core.cpu.pc;
            return unsupported(format!("the core is in checkstop at pc=0x{pc:08X}"));
        }
        if r.cycles == 0 && r.state != RunState::Running && !self.core.interrupt_pending() {
            let left = self
                .clock
                .ticks_at(until)
                .saturating_sub(self.core.cycles());
            // Edge times round up, so one more tick always reaches `until`.
            let left = left.saturating_add(1);
            let next = self.core.ticks_to_timer_event().unwrap_or(left);
            self.core.idle(next.clamp(1, left));
        }
        None
    }
}

impl SimControl for BareCore {
    fn config(&self) -> &SimConfig {
        &self.config
    }
    fn describe(&self) -> Description {
        Description {
            cores: vec![(self.name.clone(), self.core.profile().name.into())],
            ..Default::default()
        }
    }
    fn state(&self) -> SimState {
        match &self.stop {
            None => SimState::Ready,
            Some(StopReason::Unsupported { .. } | StopReason::Internal { .. }) => SimState::Error,
            Some(StopReason::Breakpoint { .. } | StopReason::Watchpoint { .. }) => SimState::Halted,
            _ => SimState::Paused,
        }
    }
    fn stop_reason(&self) -> Option<&StopReason> {
        self.stop.as_ref()
    }
    fn now(&self) -> SimTime {
        self.clock.edge(self.core.cycles()).unwrap_or(SimTime::MAX)
    }
    fn retired(&self, core: &CoreRef) -> Control<u64> {
        self.known(core).map(|()| self.core.retired())
    }
    fn pending_events(&self) -> usize {
        0
    }
    fn flaws(&self) -> Vec<Flaw> {
        self.changed
            .then_some(Flaw::GuestChanged)
            .into_iter()
            .collect()
    }
    fn load(&mut self, _: &str, _: &Image, _: BootMode) -> Control<()> {
        none("loader: its program is fixed")
    }
    /// Memory keeps its contents.
    fn reset(&mut self, _: Option<&str>) -> Control<()> {
        self.core.reset(ResetKind::PowerOn);
        self.core.cpu.pc = self.entry;
        self.stop = None;
        Ok(())
    }
    fn run_until(&mut self, until: SimTime) -> Control<StopReason> {
        self.run_instructions(&self.name.clone(), u64::MAX, until)
    }
    fn step(&mut self, core: &CoreRef) -> Control<StopReason> {
        match self.run_instructions(core, 1, SimTime::MAX)? {
            StopReason::InstructionLimit => {
                let done = StopReason::StepDone { core: core.clone() };
                self.stop = Some(done.clone());
                Ok(done)
            }
            other => Ok(other),
        }
    }
    /// The last instruction may end after `until`, by less than its own duration.
    fn run_instructions(
        &mut self,
        core: &CoreRef,
        count: u64,
        until: SimTime,
    ) -> Control<StopReason> {
        self.known(core)?;
        if self.state() == SimState::Error {
            return Err(ControlError::State {
                state: SimState::Error,
                operation: "running".into(),
            });
        }
        let end = self.core.retired().saturating_add(count);
        let reason = loop {
            if self.core.retired() >= end {
                break StopReason::InstructionLimit;
            }
            if self.now() >= until {
                break StopReason::TimeReached;
            }
            if let Some(r) = self.advance(until) {
                break r;
            }
        };
        self.stop = Some(reason.clone());
        Ok(reason)
    }
    fn connect(&mut self, _: &str, _: &[String]) -> Control<()> {
        none("nets")
    }
    fn disconnect(&mut self, _: &str) -> Control<()> {
        none("nets")
    }
    fn drive(&mut self, _: &str, _: &str, _: Drive, _: Option<SimTime>) -> Control<()> {
        none("pins")
    }
    fn fault(&mut self, _: &str, _: Option<FaultSpec>, _: Option<SimTime>) -> Control<()> {
        none("pins")
    }
    fn observe(&self, _: &str) -> Control<Observation> {
        none("pins")
    }
    fn capture(&mut self, _: &[String]) -> Control<Vec<u32>> {
        none("pins")
    }
    fn channels(&self) -> &[String] {
        &[]
    }
    fn edges(&self, _: u64, _: usize) -> EdgeBatch {
        EdgeBatch::default()
    }
    fn can_send(&mut self, _: &str, _: CanFrame) -> Control<()> {
        none("CAN controller")
    }
    fn can_frames(&self, _: &str, _: u64, _: usize) -> Control<CanBatch> {
        none("CAN controller")
    }
    fn snapshot(&self) -> Control<Vec<u8>> {
        none("snapshots")
    }
    fn restore(&mut self, _: &[u8]) -> Control<()> {
        none("snapshots")
    }
    fn coverage(&self) -> Coverage {
        Coverage::default()
    }
    fn set_trace(&mut self, _: TraceSelect) {}
    fn trace(&self, cursor: u64, _: usize) -> TraceBatch {
        TraceBatch {
            next: cursor,
            ..TraceBatch::default()
        }
    }
    fn read_register(&self, core: &CoreRef, reg: Register) -> Control<u64> {
        self.known(core)?;
        let c = &self.core.cpu;
        Ok(match reg {
            Register::Gpr(n) => c.gpr64((n & 31).into()),
            Register::Acc => c.acc,
            Register::Pc => c.pc.into(),
            Register::Lr => c.lr.into(),
            Register::Ctr => c.ctr.into(),
            Register::Cr => c.cr.into(),
            Register::Xer => c.xer.into(),
            Register::Msr => c.msr.into(),
            Register::Spefscr => c.spefscr.into(),
            Register::Spr(n) => match self.core.debug_read_spr(n) {
                Some(v) => v.into(),
                None => return none(&format!("readable SPR {n}")),
            },
        })
    }
    fn write_register(&mut self, core: &CoreRef, reg: Register, value: u64) -> Control<()> {
        self.known(core)?;
        self.writable("a register write")?;
        let c = &mut self.core.cpu;
        let word = value as u32;
        match reg {
            Register::Gpr(n) => c.set_gpr64((n & 31).into(), value),
            Register::Acc => c.acc = value,
            Register::Pc => c.pc = word,
            Register::Lr => c.lr = word,
            Register::Ctr => c.ctr = word,
            Register::Cr => c.cr = word,
            Register::Xer => c.xer = word,
            Register::Msr => c.msr = word,
            Register::Spefscr => c.spefscr = word,
            Register::Spr(n) if self.core.debug_write_spr(n, word) => {}
            Register::Spr(n) => return none(&format!("writable SPR {n}")),
        }
        self.changed = true;
        Ok(())
    }
    fn read_memory(&self, core: &CoreRef, address: u32, len: usize) -> Control<Vec<u8>> {
        self.known(core)?;
        let byte = |i: usize| {
            let at = address.wrapping_add(i as u32);
            let read = self.core.debug_read_byte(&self.memory, at);
            read.map_or_else(|| none(&format!("memory at 0x{at:08X}")), Ok)
        };
        (0..len).map(byte).collect()
    }
    fn write_memory(&mut self, core: &CoreRef, address: u32, data: &[u8]) -> Control<()> {
        self.known(core)?;
        self.writable("a memory write")?;
        if self.core.profile().has(Feature::Mmu) {
            return none("address translation for a debugger write");
        }
        self.core.clear_decoded();
        self.memory.load(address, data)?;
        self.changed = true;
        Ok(())
    }
    fn set_breakpoint(
        &mut self,
        core: &CoreRef,
        kind: BreakKind,
        address: u32,
        len: u32,
    ) -> Control<()> {
        self.known(core)?;
        let d = &mut self.core.debugger;
        match kind {
            BreakKind::Execute => d.breakpoints.push(address),
            _ => d.watchpoints.push(Watchpoint {
                addr: address,
                len,
                load: kind != BreakKind::Write,
                store: kind != BreakKind::Read,
            }),
        }
        Ok(())
    }
    fn clear_breakpoint(&mut self, core: &CoreRef, kind: BreakKind, address: u32) -> Control<()> {
        self.known(core)?;
        let d = &mut self.core.debugger;
        match kind {
            BreakKind::Execute => d.breakpoints.retain(|a| *a != address),
            _ => d.watchpoints.retain(|w| {
                let same = (w.load, w.store) == (kind != BreakKind::Write, kind != BreakKind::Read);
                w.addr != address || !same
            }),
        }
        Ok(())
    }
}
