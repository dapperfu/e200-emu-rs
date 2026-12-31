//! One device: its cores on virtual time around the [`System`].
//!
//! # Order of execution
//!
//! An instruction acts at the clock edge where it starts and takes its cycles from there. At one
//! instant, events come before instructions, and instructions of several cores run in the order
//! of the core numbers. So an event at `t` happens before an instruction that starts at `t`,
//! and a run to `t` includes the events at `t` but not the instructions that start there. An
//! instruction that has started is not undone: the core continues after its last cycle.
//!
//! A clock change does not cut the running instruction short. The core takes up the new rate at
//! the end of that instruction, or at the time of the change if that is later.
//!
//! Reference: Req: TIME-004, TIME-005, TIME-010, TIME-011, TIME-019, plans/20261230_215228_e200-sim-parallel-build.md
use crate::boot::{self, BootInfo};
use crate::control::{BootMode, Fidelity, Image};
use crate::count::Count;
use crate::definition::Device;
use crate::factory::{self, Surroundings};
use crate::layout::slot;
use crate::repeat::{Found, Search};
use crate::system::{CoreOp, Outgoing, State, System};
use crate::unit::{Block, FlashStore, Unit};
use e200_core::{
    Autovector, Core, CoreConfig, Interrupt, InterruptAck, RunState, StepResult, StopReason, Taken,
    TimingMode, mcsr,
};
use e200_isa::CoreProfile;
use e200_memory::{Access, Attrs, Bus, BusError, BusErrorKind, BusResponse, MasterId, Width};
use serde::{Deserialize, Serialize};
use sim_kernel::{Rate, SimTime, TickClock};
use sim_peripherals::ResetKind;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct McuOptions {
    pub env: Surroundings,
    pub fidelity: Fidelity,
    pub queue_limit: usize,
    /// Ranges, first and last address, where registers without a model read as zero.
    pub allow_unmodeled: Vec<(u32, u32)>,
}

/// A core and its place in time.
#[derive(Clone, Serialize, Deserialize)]
struct Lane {
    core: Core,
    clock: Option<TickClock>,
    /// Clock edge where the next instruction starts.
    tick: u64,
}

impl Lane {
    fn end(&self) -> Option<SimTime> {
        self.clock?.edge(self.tick).ok()
    }

    /// Purpose: Skip the whole rounds of a known loop that start and end up to edge `last`, and
    /// give the number of instructions in them.
    /// Rationale: A core in a loop is in the same state after each round, wherever the round starts.
    /// Constraints: At least one instruction is left, so that the run ends as usual.
    /// Reference: Req: TIME-004, plans/20261231_111250_simulation-speed.md
    fn leap(
        &mut self,
        n: usize,
        search: &Search,
        last: u64,
        instructions: u64,
        sys: &mut System,
        observer: &mut dyn Observer,
    ) -> u64 {
        let Some(round) = search.round(sys.seen(), self.core.cpu.pc) else {
            return 0;
        };
        let length = round.path.len() as u64;
        let times = last.saturating_sub(self.tick) / round.ticks;
        let times = times.min(instructions.saturating_sub(1) / length);
        let count = search.count(sys.seen());
        let times = count.map_or(times, |c| times.min(c.rounds(&self.core, sys)));
        // `False` leaves the rounds to be executed.
        if times > 0 && count.is_none_or(|c| c.advance(&mut self.core, sys, times)) {
            self.core.repeated(times * length, times * round.ticks);
            sys.repeat_polls(&round.polls, times);
            observer.repeat(n as u8, &round.path, times);
            self.tick += times * round.ticks;
            return times * length;
        }
        0
    }
}

/// Why [`Mcu::run_core`] returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pause {
    /// The limit is reached, the core sleeps, or its surroundings changed.
    Continue,
    Breakpoint {
        pc: u32,
    },
    Watchpoint {
        ea: u32,
    },
    Problem(String),
}

/// What a run of one core reports for traces and coverage.
pub trait Observer {
    /// Called before each instruction with its address and the clock edge where it starts.
    fn instruction(&mut self, _core: u8, _pc: u32, _clock: &TickClock, _tick: u64) {}
    /// The instructions at `path` run `times` more times. Not called while `instruction` has to
    /// see each time.
    fn repeat(&mut self, _core: u8, _path: &[u32], _times: u64) {}
    fn interrupt(&mut self, _core: u8, _taken: &Taken, _time: SimTime) {}
}
/// Records nothing.
pub struct Silent;
impl Observer for Silent {}

/// Purpose: One microcontroller with its cores, memories and peripherals.
/// Constraints: Pads and nets are outside. The owner passes [`System::outbox`] on to them after
/// each call and brings pin levels back.
/// Reference: Req: MCU-001, MCU-007, TIME-016, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Mcu {
    pub sys: System,
    lanes: Vec<Lane>,
    /// The loop of each core. Not part of the state, because it changes no result.
    searches: Vec<Search>,
    /// The last run of a core had no effect outside it.
    pub quiet: bool,
    options: McuOptions,
    mode: BootMode,
    entry: u32,
    pub boot: Option<BootInfo>,
    /// Skip the rounds of an idle loop that change nothing.
    pub skip_idle: bool,
}

/// Bus of a step that takes an interrupt. The step makes no access.
struct NoBus;
impl Bus for NoBus {
    fn read(&mut self, addr: u32, w: Width, a: Access, _: Attrs) -> Result<BusResponse, BusError> {
        Err(unmapped(addr, w, a))
    }
    fn write(&mut self, addr: u32, w: Width, _: u64, _: Attrs) -> Result<BusResponse, BusError> {
        Err(unmapped(addr, w, Access::Write))
    }
    fn write_conditional(
        &mut self,
        addr: u32,
        w: Width,
        _: u64,
        _: Attrs,
    ) -> Result<bool, BusError> {
        Err(unmapped(addr, w, Access::Write))
    }
    fn peek(&self, _: u32, _: Width) -> Option<u64> {
        None
    }
}
fn unmapped(addr: u32, width: Width, access: Access) -> BusError {
    BusError {
        addr,
        access,
        width,
        kind: BusErrorKind::Unmapped,
    }
}

/// Level of the machine check output of a core.
///
/// Constraints: "Async Mchk" and "Error Report" bits of MCSR assert it. The NMI bit and the status
/// bits do not. It stays high until software has cleared those bits.
/// Assumptions: The manuals of the MPC5744P and MPC5748G do not describe this output. The rule of
/// the e200z4 and e200z7 core manuals is taken for their cores too.
/// Reference: e200z4RM Rev. 0, 2.4.7 and 13.3.16.6; e200z759n3CRM Rev. 2, 14.2.16.6
fn has_machine_check(core: &Core) -> bool {
    const MCSR: u16 = 572;
    let syndrome = core.debug_read_spr(MCSR).unwrap_or(0);
    syndrome & mcsr::OUTPUT != 0
}

struct FromIntc<'a>(&'a mut System, usize);
impl InterruptAck for FromIntc<'_> {
    fn acknowledge(&mut self, kind: Interrupt) -> Option<u32> {
        (kind == Interrupt::External)
            .then(|| self.0.acknowledge(self.1))
            .flatten()
    }
}

impl Mcu {
    pub fn new(device: Arc<Device>, options: McuOptions) -> Result<Self, String> {
        factory::known(&device)?;
        let timing = match options.fidelity {
            Fidelity::Functional => TimingMode::Functional,
            Fidelity::InstructionTimed => TimingMode::InstructionTimed,
            Fidelity::CycleAccurate => TimingMode::CycleAccurate,
        };
        let mut lanes = vec![];
        for c in device.silicon.core.iter().filter(|c| c.programmable) {
            let profile = CoreProfile::by_name(&c.profile)
                .ok_or_else(|| format!("no core profile {}", c.profile))?;
            let config = CoreConfig {
                reset_vector: 0,
                vle: true,
                cpu_id: c.id,
                master: MasterId(c.id),
                timing,
                svr: None,
            };
            let core = Core::new(profile, config).map_err(|e| e.to_string())?;
            lanes.push(Lane {
                core,
                clock: None,
                tick: 0,
            });
        }
        let mut sys = System::new(device, &options.env, options.queue_limit, None, 0);
        sys.allow = options.allow_unmodeled.clone();
        sys.timed = timing != TimingMode::Functional;
        Ok(Mcu {
            sys,
            searches: lanes.iter().map(|_| Search::default()).collect(),
            lanes,
            quiet: false,
            options,
            mode: BootMode::BootHeader,
            entry: 0,
            boot: None,
            skip_idle: true,
        })
    }

    pub fn device(&self) -> &Device {
        &self.sys.device
    }
    pub fn cores(&self) -> usize {
        self.lanes.len()
    }
    pub fn core(&self, n: usize) -> Option<&Core> {
        self.lanes.get(n).map(|l| &l.core)
    }
    pub fn core_mut(&mut self, n: usize) -> Option<&mut Core> {
        self.lanes.get_mut(n).map(|l| &mut l.core)
    }

    /// Purpose: Put a program into flash and RAM and start the device from power-on.
    /// Constraints: On an error the device is as before. RAM segments are written after the
    /// reset, as a debugger does it, because RAM has no contents before power-on.
    /// Reference: Req: FW-003, FW-004, FW-005, FW-006, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn load(&mut self, now: SimTime, image: &Image, mode: BootMode) -> Result<(), String> {
        let mut store = self.sys.flash().cloned().unwrap_or_default();
        let blank: Vec<_> = store.0.iter().map(|m| (m.base(), m.size())).collect();
        for (base, size) in blank {
            use sim_peripherals::system::FlashArray;
            store.erase(base, size);
        }
        let mut fresh = System::new(
            self.sys.device.clone(),
            &self.options.env,
            self.options.queue_limit,
            Some(store),
            0,
        );
        let mut spans: Vec<(u64, u64)> = vec![];
        for s in &image.segments {
            let start = u64::from(s.address);
            let end = start + s.data.len() as u64 + u64::from(s.zero_fill);
            if end > 1 << 32 || spans.iter().any(|(a, b)| start < *b && *a < end) {
                return Err(format!(
                    "segment at 0x{:08X} overlaps another one or the end of the address space",
                    s.address
                ));
            }
            if start < end {
                spans.push((start, end));
            }
            fresh.poke(s.address, &s.data)?;
            let tail = s.address.wrapping_add(s.data.len() as u32);
            fresh.poke(tail, &vec![0; s.zero_fill as usize])?;
        }
        let info = Self::plan(&fresh, mode, image.entry)?;
        let store = fresh.flash().cloned().unwrap_or_default();
        (self.mode, self.entry) = (mode, image.entry);
        self.power_on(now, store, info);
        let ram = |a: u32| {
            let m = self.sys.device.memory_at(a);
            m.is_some_and(|m| {
                use crate::definition::MemoryKind::*;
                matches!(m.kind, Sram | LocalData)
            })
        };
        let segments: Vec<_> = image.segments.iter().filter(|s| ram(s.address)).collect();
        for s in segments {
            self.sys.poke(s.address, &s.data)?;
            let tail = s.address.wrapping_add(s.data.len() as u32);
            self.sys.poke(tail, &vec![0; s.zero_fill as usize])?;
        }
        Ok(())
    }

    fn plan(sys: &System, mode: BootMode, entry: u32) -> Result<BootInfo, String> {
        let device = &sys.device;
        if mode == BootMode::Entry {
            let core = device
                .silicon
                .core
                .iter()
                .find(|c| c.boot)
                .map_or(0, |c| c.id);
            return Ok(BootInfo {
                header: 0,
                vle: true,
                starts: vec![(core, entry)],
            });
        }
        let found = sys.flash().and_then(|f| boot::search(device, f));
        let info = found.ok_or_else(|| boot::missing(device))?;
        if !info.vle {
            return Err(format!(
                "the boot header at 0x{:08X} asks for Book E code, which the {} cannot run",
                info.header,
                device.name()
            ));
        }
        Ok(info)
    }

    /// Power-on reset. Flash keeps its contents.
    pub fn reset(&mut self, now: SimTime) -> Result<(), String> {
        let info = Self::plan(&self.sys, self.mode, self.entry)?;
        let store = self.sys.flash().cloned().unwrap_or_default();
        self.power_on(now, store, info);
        Ok(())
    }

    fn power_on(&mut self, now: SimTime, store: FlashStore, info: BootInfo) {
        let start = self.start_address(&info);
        let queue = self.options.queue_limit;
        let mut sys = System::new(
            self.sys.device.clone(),
            &self.options.env,
            queue,
            Some(store),
            start,
        );
        sys.allow = self.options.allow_unmodeled.clone();
        sys.timed = self.sys.timed;
        sys.traced = self.sys.traced.take().map(|_| vec![]);
        // Bring the queue to the present, so that nothing can be scheduled in the past.
        if let Err(e) = sys.st.events.advance_to(now) {
            sys.fail(e.to_string());
        }
        self.sys = sys;
        for lane in &mut self.lanes {
            (lane.clock, lane.tick) = (None, 0);
        }
        self.restart(now, ResetKind::PowerOn, info);
    }

    /// Address of the boot code, on a device that starts with it instead of the program.
    fn boot_code_entry(&self) -> Option<u32> {
        let entry = self.sys.device.silicon.boot.entry;
        entry.filter(|_| self.mode == BootMode::BootHeader)
    }

    fn start_address(&self, info: &BootInfo) -> u32 {
        if let Some(entry) = self.boot_code_entry() {
            return entry;
        }
        let boot = self.sys.device.silicon.core.iter().find(|c| c.boot);
        let starts = info.starts.iter();
        let of = |id| starts.clone().find(|s| Some(s.0) == id).map(|s| s.1);
        of(boot.map(|c| c.id))
            .or(info.starts.first().map(|s| s.1))
            .unwrap_or(0)
    }

    fn restart(&mut self, now: SimTime, kind: ResetKind, info: BootInfo) {
        let start = self.start_address(&info);
        self.sys.st.core_on.fill(false);
        if let Some(s) = slot(&self.sys.device, "SSCM") {
            let block = factory::sscm(&self.sys.device, start, info.vle);
            self.sys.units[s] = Unit::Plain(Block::other(block));
        }
        let crystals = self.options.env.crystals.clone();
        self.sys.reset(now, kind, start, &crystals);
        self.sys.interfere();
        for lane in &mut self.lanes {
            lane.core.set_reset_vector(start);
            lane.core.reset(match kind {
                ResetKind::PowerOn => e200_core::ResetKind::PowerOn,
                _ => e200_core::ResetKind::External,
            });
            lane.core.clear_decoded();
        }
        if self.boot_code_entry().is_some() {
            self.sys.boot_code(&info.starts);
        }
        self.boot = Some(info);
        self.sync(now);
    }

    fn core_ops(&mut self) {
        for op in std::mem::take(&mut self.sys.core_ops) {
            self.sys.interfere();
            match op {
                CoreOp::Nmi(c) => self.lanes[usize::from(c)].core.nmi(),
                CoreOp::MachineCheck(c) => {
                    self.lanes[usize::from(c)].core.machine_check();
                    self.sys.suspect();
                }
                CoreOp::Reset(c) => {
                    let address = self.sys.core_address(c);
                    let core = &mut self.lanes[usize::from(c)].core;
                    core.set_reset_vector(address);
                    core.reset(e200_core::ResetKind::External);
                }
            }
        }
    }

    /// Purpose: Bring the machine check outputs of the cores up to date. Returns whether one
    /// changed.
    /// Constraints: This looks at a core only after something that can change its syndrome,
    /// because it runs for every effect of a program.
    /// Reference: Req: MCU-031, plans/20261230_215228_e200-sim-parallel-build.md
    fn machine_checks(&mut self, now: SimTime) -> bool {
        let mut changed = false;
        let suspect = std::mem::take(&mut self.sys.suspicious);
        for (n, lane) in self.lanes.iter().enumerate() {
            if !suspect && !self.sys.has_machine_check(n) {
                continue;
            }
            let level = has_machine_check(&lane.core);
            if level != self.sys.has_machine_check(n) {
                self.sys.set_now(now);
                changed |= self.sys.machine_check(n, level);
            }
        }
        changed
    }

    /// Purpose: Carry what the system tells the cores over to them.
    /// Reference: Req: TIME-011, TIME-014, MCU-013, plans/20261230_215228_e200-sim-parallel-build.md
    fn sync(&mut self, now: SimTime) {
        self.sys.touched = false;
        self.core_ops();
        // The FCCU may answer a machine check with an interrupt or another machine check.
        while self.machine_checks(now) {
            self.sys.touched = false;
            self.core_ops();
        }
        for (n, lane) in self.lanes.iter_mut().enumerate() {
            lane.core.set_external(self.sys.st.external[n]);
            lane.core.set_critical(self.sys.st.critical[n]);
            let rate: Option<Rate> = self.sys.st.core_rate[n].filter(|_| self.sys.st.core_on[n]);
            if lane.clock.map(|c| c.rate()) != rate {
                let from = lane.end().unwrap_or(now).max(now);
                lane.clock = rate.map(|r| TickClock::new(from, r));
                lane.tick = 0;
                // The ticks of a round that began before do not count from here.
                self.sys.interfere();
                self.searches[n].stop_trial();
            }
        }
        for n in 0..self.lanes.len() {
            let core = &self.lanes[n].core;
            if core.state() != RunState::Running && core.interrupt_pending() {
                self.wake(n, now);
            }
        }
        if let Some((kind, cause)) = self.sys.st.reset.take() {
            self.sys.outbox.push(Outgoing::Reset { kind, cause });
            match Self::plan(&self.sys, self.mode, self.entry) {
                Ok(info) => self.restart(now, kind, info),
                Err(e) => self.sys.fail(e),
            }
        }
    }

    pub fn next_event(&self) -> Option<SimTime> {
        self.sys.next_event()
    }
    pub fn run_event(&mut self, now: SimTime) {
        self.sys.run_event(now);
        self.settle(now);
    }
    /// Must follow every change from outside, such as a pad level.
    pub fn settle(&mut self, now: SimTime) {
        if self.sys.touched {
            self.sync(now);
        }
    }

    /// Start time of the next instruction, or of the timer event that ends a wait.
    pub fn next_start(&self, core: usize) -> Option<SimTime> {
        let lane = self.lanes.get(core)?;
        let c = &lane.core;
        if c.state() == RunState::Running || c.interrupt_pending() {
            return lane.end();
        }
        let ticks = c.ticks_to_timer_event()?;
        lane.clock?.edge(lane.tick.checked_add(ticks)?).ok()
    }

    /// Lets a waiting core catch up with the time of its next step.
    fn wake(&mut self, core: usize, now: SimTime) {
        let lane = &mut self.lanes[core];
        let Some(clock) = lane.clock else {
            return;
        };
        let mut tick = clock.ticks_at(now);
        if clock.edge(tick).is_ok_and(|t| t < now) {
            tick += 1;
        }
        if tick > lane.tick {
            lane.core.idle(tick - lane.tick);
            lane.tick = tick;
        }
    }

    /// Whether every running core is in a known loop, and none has an interrupt to take.
    pub fn looping(&self) -> bool {
        self.skip_idle
            && self.lanes.iter().zip(&self.searches).all(|(l, s)| {
                let known = || s.round(self.sys.seen(), l.core.cpu.pc).is_some();
                let still = l.core.state() != RunState::Running || known();
                l.clock.is_none() || still && !l.core.interrupt_pending()
            })
    }

    /// The first time at which a core that counts may leave its loop.
    pub fn horizon(&self) -> SimTime {
        let lanes = self.lanes.iter().zip(&self.searches);
        let ends = lanes.filter_map(|(l, s)| {
            let count = s.count(self.sys.seen())?;
            let round = s.round(self.sys.seen(), l.core.cpu.pc)?;
            let ticks = count.rounds(&l.core, &self.sys).saturating_mul(round.ticks);
            l.clock?.edge(l.tick.saturating_add(ticks)).ok()
        });
        ends.min().unwrap_or(SimTime::MAX)
    }

    /// Purpose: Let all cores skip rounds of their loops up to `limit`.
    /// Rationale: No round changes anything that another core sees, so the order in which the
    /// cores do them makes no difference. Without this, cores that run at the same time take
    /// turns after each instruction.
    /// Assumptions: [`Self::looping`] holds for all devices of the board, and `limit` is not after
    /// [`Self::horizon`] of any.
    /// Constraints: Each core still runs its last instructions one by one, in the right order.
    /// Reference: Req: TIME-004, TIME-019, plans/20261231_111250_simulation-speed.md
    pub fn leap(&mut self, limit: SimTime, observer: &mut dyn Observer) {
        let Some(limit) = limit.0.checked_sub(1).map(SimTime) else {
            return;
        };
        for (n, (lane, search)) in self.lanes.iter_mut().zip(&self.searches).enumerate() {
            if let Some(clock) = lane.clock
                && lane.core.state() == RunState::Running
            {
                let last = clock.ticks_at(limit);
                lane.leap(n, search, last, u64::MAX, &mut self.sys, observer);
            }
        }
    }

    /// When the first core that waits has a timer event.
    pub fn next_wake(&self) -> Option<SimTime> {
        let waits = |n: &usize| self.lanes[*n].core.state() != RunState::Running;
        let waiting = (0..self.lanes.len()).filter(waits);
        waiting.filter_map(|n| self.next_start(n)).min()
    }

    /// Purpose: Run one core from its next start for as long as nothing else can interfere.
    /// Constraints: Instructions start before `limit`. `now` is the time all events up to which
    /// are done. The run ends early when an access has an effect outside the core.
    /// Reference: Req: TIME-004, TIME-009, TIME-019, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn run_core(
        &mut self,
        n: usize,
        now: SimTime,
        limit: SimTime,
        instructions: u64,
        observer: &mut dyn Observer,
    ) -> (u64, Pause) {
        if self.lanes[n].core.state() != RunState::Running {
            self.wake(n, now);
        }
        let lane = &mut self.lanes[n];
        let Some(clock) = lane.clock else {
            return (0, Pause::Continue);
        };
        if limit == SimTime::ZERO {
            return (0, Pause::Continue);
        }
        let last = clock.ticks_at(SimTime(limit.0 - 1));
        let mut retired = 0;
        let mut pause = Pause::Continue;
        let (before, rest) = self.searches.split_at_mut(n);
        let Some((search, after)) = rest.split_first_mut() else {
            return (0, Pause::Continue);
        };
        if self.sys.order_matters() {
            search.stop_trial();
        }
        if self.skip_idle && !lane.core.interrupt_pending() {
            retired += lane.leap(n, search, last, instructions, &mut self.sys, observer);
        }
        while lane.tick <= last && retired < instructions {
            let found = match self.skip_idle {
                true => search.step(n, &lane.core, self.sys.outside(n, lane.tick)),
                false => Found::Nothing,
            };
            let known = match found {
                Found::Nothing => false,
                Found::Loop => true,
                Found::Path(path, ticks) => {
                    let count = lane.core.is_unobserved().then_some(());
                    let count = count.and_then(|()| Count::new(&path, &mut lane.core, &self.sys));
                    let count = count.filter(|c| self.sys.reserve(n, &c.cells, &c.polls));
                    let found = count.is_some();
                    if let Some(count) = count {
                        search.set_count(path, ticks, count);
                        before.iter_mut().chain(&mut *after).for_each(Search::doubt);
                    }
                    found
                }
            };
            if known {
                let left = instructions - retired;
                retired += lane.leap(n, search, last, left, &mut self.sys, observer);
                // The search sees the instruction again, now as a part of the loop.
                continue;
            }
            self.sys.set_tick(clock, lane.tick);
            let r: StepResult = if lane.core.interrupt_pending() {
                self.sys.interfere();
                lane.core
                    .step_with(&mut NoBus, &mut FromIntc(&mut self.sys, n))
            } else {
                let pc = lane.core.cpu.pc;
                let r = lane.core.step_with(&mut self.sys, &mut Autovector);
                if r.retired {
                    observer.instruction(n as u8, pc, &clock, lane.tick);
                } else {
                    self.sys.interfere();
                }
                r
            };
            lane.tick += u64::from(r.cycles);
            retired += u64::from(r.retired);
            if let Some(t) = &r.interrupt {
                observer.interrupt(n as u8, t, self.sys.now());
            }
            let taken = r.interrupt.map(|t| t.kind);
            if let Some(stop) = r.stop {
                pause = match stop.reason {
                    StopReason::Breakpoint => Pause::Breakpoint { pc: stop.pc },
                    StopReason::Watchpoint { ea } => Pause::Watchpoint { ea },
                    StopReason::UnimplementedForm { id } => {
                        Pause::Problem(format!("instruction {id} is not implemented"))
                    }
                    StopReason::Unsupported { what } => Pause::Problem(what),
                };
                break;
            }
            if let Some(request) = r.reset {
                pause = Pause::Problem(format!(
                    "the core asks for a reset ({request:?}), which the manuals do not route"
                ));
                break;
            }
            // Until the program clears the syndrome, any instruction may be the one that does.
            let cleared = self.sys.has_machine_check(n) && !has_machine_check(&lane.core);
            if cleared || taken == Some(Interrupt::MachineCheck) {
                self.sys.suspect();
            }
            if self.sys.touched || r.state != RunState::Running {
                break;
            }
        }
        self.quiet = !self.sys.touched && self.sys.outbox.is_empty();
        let time = self.sys.now();
        if let Some(what) = &self.sys.problem {
            pause = Pause::Problem(what.clone());
        }
        self.settle(time);
        (retired, pause)
    }

    pub fn save(&self) -> Saved {
        Saved {
            st: self.sys.st.clone(),
            flash: self.sys.flash().cloned().unwrap_or_default(),
            units: (self.sys.units.iter())
                .map(|u| u.model().map(|m| m.save()))
                .collect(),
            lanes: self.lanes.clone(),
            mode: self.mode,
            entry: self.entry,
            start: self
                .boot
                .as_ref()
                .map(|b| (b.header, b.vle, b.starts.clone())),
        }
    }

    /// Replaces the state. `self` must be fresh from [`Mcu::new`] with the same options.
    ///
    /// Reference: Req: SNAP-001, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn restore(&mut self, saved: Saved) -> Result<(), String> {
        let boot = saved.start.map(|(header, vle, starts)| BootInfo {
            header,
            vle,
            starts,
        });
        if let (Some(info), Some(s)) = (&boot, slot(&self.sys.device, "SSCM")) {
            let start = self.start_address(info);
            let block = factory::sscm(&self.sys.device, start, info.vle);
            self.sys.units[s] = Unit::Plain(Block::other(block));
        }
        if saved.units.len() != self.sys.units.len() || saved.lanes.len() != self.lanes.len() {
            return Err("the snapshot is from another device".into());
        }
        for (u, bytes) in self.sys.units.iter_mut().zip(&saved.units) {
            match (u.model_mut(), bytes) {
                (Some(m), Some(b)) => m.load(b).map_err(|e| e.to_string())?,
                (None, None) => {}
                _ => return Err("the snapshot is from another device".into()),
            }
        }
        if let Some(f) = self.sys.flash_mut() {
            *f = saved.flash;
        }
        self.sys.st = saved.st;
        self.sys.renew();
        self.lanes = saved.lanes;
        (self.mode, self.entry, self.boot) = (saved.mode, saved.entry, boot);
        Ok(())
    }
}

/// The complete state of a device.
#[derive(Clone, Serialize, Deserialize)]
pub struct Saved {
    st: State,
    flash: FlashStore,
    units: Vec<Option<Vec<u8>>>,
    lanes: Vec<Lane>,
    mode: BootMode,
    entry: u32,
    start: Option<Start>,
}

/// Boot header, VLE flag, and the cores to start with their addresses.
type Start = (u32, bool, Vec<(u8, u32)>);
