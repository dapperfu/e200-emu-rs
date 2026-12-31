use crate::cache::DecodeCache;
use crate::debug::{Debugger, dbcr0, dbsr};
use crate::env::{Detail, Env, Fetched};
use crate::interrupt::{Class, Interrupt, debug_apu, entry_msr};
use crate::model::{Model, hid0};
use crate::spr;
use crate::system::{System, mcsr, num, unsupported};
use crate::timer::{tcr, tsr};
use crate::timing::{self, Fidelity, TimingMode, Work};
use e200_isa::{CoreProfile, CpuState, DecodeError, Exception, Feature, Flow, Op, msr};
use e200_memory::{Bus, MasterId, Permission, Width};
use serde::{Deserialize, Serialize};
use std::fmt;

/// What a device decides about a core.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreConfig {
    pub reset_vector: u32,
    /// Encoding of the reset page on a core with an MMU.
    pub vle: bool,
    /// Processor number, in PIR.
    pub cpu_id: u8,
    pub master: MasterId,
    pub timing: TimingMode,
    /// System version register, a device property.
    pub svr: Option<u32>,
}

impl Default for CoreConfig {
    fn default() -> Self {
        CoreConfig {
            reset_vector: 0,
            vle: true,
            cpu_id: 0,
            master: MasterId(0),
            timing: TimingMode::Functional,
            svr: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoreError {
    /// No system model exists for the family of the profile.
    UnknownFamily(&'static str),
    TimingUnavailable(TimingMode),
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoreError::UnknownFamily(name) => write!(f, "no core model for family {name}"),
            CoreError::TimingUnavailable(mode) => write!(f, "timing mode {mode:?} is unavailable"),
        }
    }
}
impl std::error::Error for CoreError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResetKind {
    PowerOn,
    /// General registers and the registers the manuals call unaffected keep their values.
    External,
}

/// A reset the core asks the device for, with the control field that selects its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResetRequest {
    /// TCR[WRC] at the final watchdog time-out.
    Watchdog(u8),
    /// DBCR0[RST].
    Debug(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunState {
    Running,
    /// After `wait`, until an interrupt.
    Waiting,
    /// MSR[WE] with DOZE, NAP or SLEEP, until an interrupt.
    LowPower,
    /// A machine check with MSR[ME] clear on the older cores. Only a reset leaves it.
    Checkstop,
}

/// Supplies the vector of an interrupt at the moment the core accepts it.
///
/// Reference: Req: CPU-024, CPU-025, plans/20261230_215228_e200-sim-parallel-build.md
pub trait InterruptAck {
    /// Called once for each accepted external or critical input. `Some` is the vector offset
    /// of a controller in hardware vector mode, `None` selects the autovector.
    fn acknowledge(&mut self, kind: Interrupt) -> Option<u32>;
}

/// Every interrupt uses its own vector.
pub struct Autovector;
impl InterruptAck for Autovector {
    fn acknowledge(&mut self, _: Interrupt) -> Option<u32> {
        None
    }
}

/// An interrupt entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    pub kind: Interrupt,
    pub vector: u32,
    /// The address in the save register.
    pub return_pc: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopReason {
    /// A legal instruction form without an implementation.
    UnimplementedForm {
        id: &'static str,
    },
    /// Hardware behavior that is not modeled.
    Unsupported {
        what: String,
    },
    Breakpoint,
    /// The access was done. `ea` is its address.
    Watchpoint {
        ea: u32,
    },
}

/// Why the simulation, not the guest, stops.
///
/// Reference: Req: CPU-023, DBG-003, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub reason: StopReason,
    pub core: &'static str,
    pub pc: u32,
    /// The encoding, when one was fetched.
    pub word: Option<u32>,
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.reason {
            StopReason::UnimplementedForm { id } => write!(f, "instruction {id} not implemented")?,
            StopReason::Unsupported { what } => write!(f, "not modeled: {what}")?,
            StopReason::Breakpoint => write!(f, "breakpoint")?,
            StopReason::Watchpoint { ea } => write!(f, "watchpoint at 0x{ea:08X}")?,
        }
        write!(f, " ({} pc=0x{:08X}", self.core, self.pc)?;
        match self.word {
            Some(w) => write!(f, " insn=0x{w:X})"),
            None => write!(f, ")"),
        }
    }
}

/// Outcome of one step: one instruction, one interrupt entry, both (sc), or neither.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepResult {
    pub retired: bool,
    /// Core clock cycles. Zero while the core waits or is stopped.
    pub cycles: u32,
    pub interrupt: Option<Taken>,
    pub state: RunState,
    pub reset: Option<ResetRequest>,
    pub stop: Option<Box<Stop>>,
}

/// One e200 core.
///
/// Reference: Req: CPU-001, CPU-003, CPU-028, SNAP-002, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Core {
    pub cpu: CpuState,
    sys: System,
    state: RunState,
    /// The last step entered an interrupt handler. A failing fetch is then a machine check.
    entering: bool,
    retired: u64,
    cycles: u64,
    #[serde(skip)]
    decoded: DecodeCache,
    /// Hooks for a debugger. Not part of a snapshot.
    #[serde(skip)]
    pub debugger: Debugger,
}

/// ESR bits.
mod esr {
    pub const PIL: u32 = 1 << 27;
    pub const PPR: u32 = 1 << 26;
    pub const PTR: u32 = 1 << 25;
    pub const ST: u32 = 1 << 23;
    pub const DLK: u32 = 1 << 21;
    pub const ILK: u32 = 1 << 20;
    pub const PUO: u32 = 1 << 18;
    pub const BO: u32 = 1 << 17;
    pub const SPE: u32 = 1 << 7;
    pub const VLEMI: u32 = 1 << 5;
    pub const MIF: u32 = 1 << 1;
    pub const XTE: u32 = 1;
}

fn uses_spe(op: &Op) -> bool {
    use Feature::*;
    let unit = |f: &Feature| {
        matches!(
            f,
            Spe | SpeVleExtra | Spe2 | EfpuScalar | EfpuVector | Efpu2 | Lsp
        )
    };
    op.def.requires.iter().any(unit)
}

/// DBSR bit of the event that `op` raises by finishing with `outcome`.
fn insn_event(op: &Op, outcome: &Result<Flow, Exception>) -> u32 {
    match outcome {
        Ok(Flow::Branch(_)) => dbcr0::BRT,
        Ok(Flow::Return(_)) if op.def.mnemonic.ends_with("rfi") => dbcr0::RET,
        Ok(Flow::Return(_)) if op.def.mnemonic.ends_with("rfci") => dbcr0::CRET,
        Err(Exception::Trap) => dbcr0::TRAP,
        _ => 0,
    }
}

impl Core {
    pub fn new(profile: &'static CoreProfile, config: CoreConfig) -> Result<Self, CoreError> {
        let model = Model::of(profile).ok_or(CoreError::UnknownFamily(profile.family))?;
        if config.timing.fidelity() == Fidelity::Unavailable {
            return Err(CoreError::TimingUnavailable(config.timing));
        }
        let mut core = Core {
            cpu: CpuState::default(),
            sys: System::new(profile, model, config),
            state: RunState::Running,
            entering: false,
            retired: 0,
            cycles: 0,
            decoded: DecodeCache::default(),
            debugger: Debugger::default(),
        };
        core.reset(ResetKind::PowerOn);
        Ok(core)
    }

    /// Purpose: Put the registers in their reset state.
    /// Assumptions: Registers that the manuals leave undefined after power-on start at zero.
    /// Constraints: Interrupt input levels and the retired and cycle counts are kept.
    /// Reference: e200z4RM Rev. 0, 2.6
    /// Reference: Req: CPU-003, CPU-026, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn reset(&mut self, kind: ResetKind) {
        match kind {
            ResetKind::PowerOn => {
                let old = self.sys.clone();
                self.cpu = CpuState::default();
                self.sys = System::new(old.profile, old.model, old.config);
                (self.sys.critical, self.sys.external) = (old.critical, old.external);
            }
            ResetKind::External => {
                self.sys.reset();
                self.cpu.msr = 0;
                self.cpu.xer = 0;
                self.cpu.spefscr = 0;
            }
        }
        self.cpu.pc = self.sys.config.reset_vector & !3;
        self.state = RunState::Running;
        self.entering = false;
    }

    /// Changes the address the next reset starts from. A boot device sets it.
    pub fn set_reset_vector(&mut self, vector: u32) {
        self.sys.config.reset_vector = vector;
    }

    pub fn profile(&self) -> &'static CoreProfile {
        self.sys.profile
    }
    pub fn config(&self) -> &CoreConfig {
        &self.sys.config
    }
    pub fn model(&self) -> Model {
        self.sys.model
    }
    pub fn state(&self) -> RunState {
        self.state
    }
    /// Instructions retired since construction.
    pub fn retired(&self) -> u64 {
        self.retired
    }
    pub fn cycles(&self) -> u64 {
        self.cycles
    }

    /// Level of the external interrupt input.
    pub fn set_external(&mut self, level: bool) {
        self.sys.external = level;
    }
    /// Level of the critical interrupt input.
    pub fn set_critical(&mut self, level: bool) {
        self.sys.critical = level;
    }
    /// An edge on the non-maskable interrupt input.
    pub fn nmi(&mut self) {
        self.sys.nmi = true;
    }
    /// An edge on the machine check input. HID0[EMCP] gates it.
    pub fn machine_check(&mut self) {
        if self.sys.get(num::HID0) & hid0::EMCP != 0 {
            if self.sys.model.has_mcsrr() {
                self.sys.log_machine_check(mcsr::MCP, None);
            } else {
                self.sys.checks |= mcsr::MCP;
            }
        }
    }
    /// The unconditional debug event input.
    pub fn unconditional_debug(&mut self) {
        self.sys.record_debug(self.cpu.msr, dbsr::UDE);
    }
    /// An external debug event input, 1 or 2.
    pub fn debug_event(&mut self, input: u8) {
        let bit = if input == 1 { dbsr::DEVT1 } else { dbsr::DEVT2 };
        let enabled = self.sys.get(num::DBCR0) & bit;
        self.sys.record_debug(self.cpu.msr, enabled);
    }

    /// Whether equal state means equal behavior. A running time base would make time a part of
    /// the state.
    pub fn repeatable(&self) -> bool {
        !self.sys.timebase_runs()
    }
    /// Copies the state without the decode cache.
    pub fn copy(&self) -> Core {
        Core {
            cpu: self.cpu.clone(),
            sys: self.sys.clone(),
            decoded: DecodeCache::default(),
            debugger: Debugger::default(),
            ..*self
        }
    }
    /// Purpose: Take the state of another core of the same kind, and keep the decoded instructions.
    /// Rationale: A copy starts with an empty decoder, which takes longer to fill than all the rest.
    /// Reference: Req: TIME-024, plans/20261231_155226_lockstep-and-fault-injection.md
    pub fn assume(&mut self, other: &Core) {
        let decoded = std::mem::take(&mut self.decoded);
        *self = Core {
            decoded,
            ..other.copy()
        };
    }
    /// Whether both would behave in the same way from now on.
    pub fn same_state(&self, other: &Core) -> bool {
        self.cpu == other.cpu
            && self.state == other.state
            && self.entering == other.entering
            && self.sys == other.sys
    }
    /// Purpose: Count instructions that a caller knows to change nothing else.
    /// Reference: Req: TIME-004, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn repeated(&mut self, instructions: u64, cycles: u64) {
        self.retired = self.retired.wrapping_add(instructions);
        self.cycles = self.cycles.wrapping_add(cycles);
    }

    /// Lets time pass while the core does not execute.
    ///
    /// Reference: Req: CPU-027, TIME-016, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn idle(&mut self, cycles: u64) {
        self.cycles = self.cycles.wrapping_add(cycles);
        if self.sys.timebase_runs() && self.sys.get(num::HID0) & hid0::SEL_TBCLK == 0 {
            self.sys.tick_timers(cycles);
        }
    }
    /// Ticks of the external time base clock. They count only with HID0[SEL_TBCLK].
    pub fn tick_timebase(&mut self, ticks: u64) {
        if self.sys.timebase_runs() && self.sys.get(num::HID0) & hid0::SEL_TBCLK != 0 {
            self.sys.tick_timers(ticks);
        }
    }
    /// Time base ticks until an armed timer event, for a scheduler that skips idle time.
    pub fn ticks_to_timer_event(&self) -> Option<u64> {
        if self.sys.timebase_runs() {
            self.sys.timers.next_event()
        } else {
            None
        }
    }

    /// Whether the next step takes an interrupt.
    pub fn interrupt_pending(&self) -> bool {
        self.pending().is_some() || self.fatal_check()
    }

    fn fatal_check(&self) -> bool {
        self.sys.checks != 0 && self.cpu.msr & msr::ME == 0
    }

    /// The enabled interrupt with the highest priority at an instruction boundary.
    ///
    /// Reference: e200z4RM Rev. 0, 5.8; e200z0CORERM Rev. 0, 5.8; MPC5744PRM Rev. 6, 15.8
    /// Reference: Req: CPU-024, CPU-025, IMPL-007, plans/20261230_215228_e200-sim-parallel-build.md
    fn pending(&self) -> Option<Interrupt> {
        let on = |bit: u32| self.cpu.msr & bit != 0;
        let s = &self.sys;
        let t = &s.timers;
        let checks = if s.model.has_mcsrr() {
            s.get(num::MCSR) & !mcsr::STATUS
        } else {
            s.checks
        };
        let debug = s.get(num::DBCR0) & dbcr0::IDM != 0 && s.get(num::DBSR) & !dbsr::STATUS != 0;
        let timer = |enable: u32, status: u32| t.tcr & enable != 0 && t.tsr & status != 0;
        if s.nmi {
            Some(Interrupt::NonMaskable)
        } else if checks != 0 && on(msr::ME) {
            Some(Interrupt::MachineCheck)
        } else if debug && on(msr::DE) {
            Some(Interrupt::Debug)
        } else if s.critical && on(msr::CE) {
            Some(Interrupt::Critical)
        } else if timer(tcr::WIE, tsr::WIS) && on(msr::CE) {
            Some(Interrupt::Watchdog)
        } else if s.external && on(msr::EE) {
            Some(Interrupt::External)
        } else if timer(tcr::FIE, tsr::FIS) && on(msr::EE) {
            Some(Interrupt::FixedInterval)
        } else if timer(tcr::DIE, tsr::DIS) && on(msr::EE) {
            Some(Interrupt::Decrementer)
        } else {
            None
        }
    }

    fn result(&self) -> StepResult {
        StepResult {
            retired: false,
            cycles: 0,
            interrupt: None,
            state: self.state,
            reset: None,
            stop: None,
        }
    }
    #[cold]
    fn stopped(&self, reason: StopReason, word: Option<u32>) -> StepResult {
        StepResult {
            stop: Some(Box::new(Stop {
                reason,
                core: self.sys.profile.name,
                pc: self.cpu.pc,
                word,
            })),
            ..self.result()
        }
    }

    /// Enters an interrupt handler. `return_pc` goes to the save register.
    ///
    /// Reference: Req: CPU-024, CPU-025, plans/20261230_215228_e200-sim-parallel-build.md
    fn enter(
        &mut self,
        kind: Interrupt,
        return_pc: u32,
        ack: &mut dyn InterruptAck,
    ) -> Result<Taken, Exception> {
        let (m, class, hid) = (self.sys.model, kind.class(), self.sys.get(num::HID0));
        let supplied = match kind {
            Interrupt::External | Interrupt::Critical => ack.acknowledge(kind),
            _ => None,
        };
        let ivor = match kind.ivor() {
            n if n < 16 => self.sys.get(400 + n),
            n => self.sys.get(528 + n - 32),
        };
        let vector = kind
            .vector(m, self.sys.get(num::IVPR), ivor, supplied)
            .ok_or_else(|| unsupported(format!("{kind:?} interrupt on this core")))?;
        let old = self.cpu.msr;
        let save = match class {
            Class::NonCritical => &mut self.cpu.srr,
            Class::MachineCheck if m.has_mcsrr() => &mut self.cpu.mcsrr,
            Class::Debug if debug_apu(m, hid) => &mut self.cpu.dsrr,
            _ => &mut self.cpu.csrr,
        };
        *save = [return_pc, old];
        self.cpu.msr = entry_msr(m, class, old, hid) & m.msr_mask();
        self.cpu.pc = vector;
        let input = matches!(
            kind,
            Interrupt::External | Interrupt::Critical | Interrupt::NonMaskable
        );
        if input && hid & hid0::ICR != 0 {
            self.sys.reserved = false;
        }
        let event = match class {
            Class::NonCritical => dbcr0::IRPT,
            Class::Critical => dbcr0::CIRPT,
            _ => 0,
        };
        let enabled = event & self.sys.get(num::DBCR0);
        self.sys.record_debug(self.cpu.msr, enabled);
        self.state = RunState::Running;
        self.entering = true;
        self.debugger.passed = None;
        Ok(Taken {
            kind,
            vector,
            return_pc,
        })
    }

    /// Accounts for a finished step.
    fn finish(&mut self, retired: bool, cycles: u32, interrupt: Option<Taken>) -> StepResult {
        self.retired = self.retired.wrapping_add(u64::from(retired));
        self.idle(u64::from(cycles));
        StepResult {
            retired,
            cycles,
            interrupt,
            state: self.state,
            reset: self.sys.reset_request.take(),
            stop: None,
        }
    }

    fn latency(&self) -> Option<timing::Latency> {
        (self.sys.config.timing == TimingMode::InstructionTimed)
            .then(|| timing::latency(self.sys.profile, self.sys.model))
    }

    fn interrupt(
        &mut self,
        kind: Interrupt,
        return_pc: u32,
        completed: bool,
        ack: &mut dyn InterruptAck,
    ) -> StepResult {
        let cycles = self.latency().map_or(1, |l| l.entry());
        match self.enter(kind, return_pc, ack) {
            Ok(taken) => self.finish(completed, cycles, Some(taken)),
            Err(e) => self.stop_for(e, None),
        }
    }

    fn stop_for(&self, e: Exception, word: Option<u32>) -> StepResult {
        let what = match e {
            Exception::Unsupported { what } => what,
            other => format!("{other:?}"),
        };
        self.stopped(StopReason::Unsupported { what }, word)
    }

    fn checkstop(&mut self) -> StepResult {
        self.state = RunState::Checkstop;
        self.result()
    }

    /// Runs one step with autovectored interrupts.
    pub fn step(&mut self, bus: &mut dyn Bus) -> StepResult {
        self.step_with(bus, &mut Autovector)
    }

    /// Takes a pending enabled interrupt, or fetches, decodes and executes one instruction.
    ///
    /// Purpose: Advance the core by its smallest unit.
    /// Constraints: In a wait, low-power or checkstop state the step uses no cycles. The caller
    /// passes time with `idle`.
    /// Reference: Req: CPU-023, CPU-024, CPU-026, CPU-028, IMPL-007, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn step_with(&mut self, bus: &mut dyn Bus, ack: &mut dyn InterruptAck) -> StepResult {
        if self.state == RunState::Checkstop {
            return self.result();
        }
        if let Some(kind) = self.pending() {
            return self.take_input(kind, ack);
        }
        if self.fatal_check() {
            return self.checkstop();
        }
        self.step_free(bus, ack)
    }

    /// Purpose: Do a step when the caller knows that [`Self::interrupt_pending`] is false.
    /// Rationale: The device asks that before each step, and the answer takes a while.
    /// Reference: Req: CPU-020, plans/20261231_111250_simulation-speed.md
    pub fn step_free(&mut self, bus: &mut dyn Bus, ack: &mut dyn InterruptAck) -> StepResult {
        debug_assert!(!self.interrupt_pending());
        if self.state == RunState::Checkstop {
            return self.result();
        }
        if self.state != RunState::Running {
            return StepResult {
                reset: self.sys.reset_request.take(),
                ..self.result()
            };
        }
        let pc = self.cpu.pc;
        if self.debugger.breaks_at(pc) {
            return self.stopped(StopReason::Breakpoint, None);
        }
        // The compares work only with DBCR0[IDM].
        let hit = match self.sys.debugs() {
            true => self.sys.compare(self.cpu.msr).instruction(pc),
            false => 0,
        };
        if hit != 0 {
            self.sys.record_debug(self.cpu.msr, hit);
            if self.pending() == Some(Interrupt::Debug) {
                return self.interrupt(Interrupt::Debug, pc, false, ack);
            }
        }
        let mut env = Env::new(&mut self.sys, bus, &self.debugger);
        let fetched = env.fetch(&self.cpu);
        let (detail, work) = (env.detail, env.work);
        let Fetched { word, real, vle } = match fetched {
            Ok(f) => f,
            Err(e) => return self.raise(e, None, true, detail, ack),
        };
        match self.decoded.decode(self.sys.profile, real, word, vle, pc) {
            Ok(op) => self.run(bus, &op, vle, work, ack),
            Err(DecodeError::Illegal { .. }) => {
                self.raise(Exception::Illegal, None, vle, detail, ack)
            }
            Err(DecodeError::Unimplemented { id, word }) => {
                self.stopped(StopReason::UnimplementedForm { id }, Some(word))
            }
        }
    }

    fn take_input(&mut self, kind: Interrupt, ack: &mut dyn InterruptAck) -> StepResult {
        match kind {
            Interrupt::NonMaskable => {
                self.sys.nmi = false;
                self.sys.set_bits(num::MCSR, mcsr::NMI);
            }
            Interrupt::MachineCheck if !self.sys.model.has_mcsrr() => {
                let checks = std::mem::take(&mut self.sys.checks);
                self.sys.set_bits(num::MCSR, checks);
            }
            _ => {}
        }
        self.interrupt(kind, self.cpu.pc, false, ack)
    }

    /// Executes one decoded instruction at the PC as if it had been fetched there. Interrupt
    /// inputs and breakpoints are not looked at.
    pub fn execute_op(&mut self, bus: &mut dyn Bus, op: &Op) -> StepResult {
        self.run(bus, op, op.def.vle, Work::default(), &mut Autovector)
    }

    /// Forms that exist in the decoder but not in the present core state.
    ///
    /// Reference: e200z4RM Rev. 0, 2.4.11
    /// Reference: Req: CPU-008, IMPL-007, plans/20261230_215228_e200-sim-parallel-build.md
    fn legal(&self, op: &Op) -> Result<(), Exception> {
        let off = !debug_apu(self.sys.model, self.sys.get(num::HID0))
            && op.def.mnemonic.ends_with("rfdi");
        if off { Err(Exception::Illegal) } else { Ok(()) }
    }

    fn run(
        &mut self,
        bus: &mut dyn Bus,
        op: &Op,
        vle: bool,
        fetch: Work,
        ack: &mut dyn InterruptAck,
    ) -> StepResult {
        let pc = self.cpu.pc;
        if let Err(e) = self.legal(op) {
            return self.raise(e, Some(op), vle, Detail::default(), ack);
        }
        let before = self.cpu.msr;
        let control = self.sys.get(num::DBCR0);
        let watched = control & dbcr0::IDM != 0;
        // A debug event of this instruction can undo it, so the registers are kept.
        let saved = (watched && control & dbcr0::INSN != 0).then(|| self.cpu.clone());
        // MPC57xx cores do not look at MSR[SPE].
        let forced = self.sys.model == Model::Mpc57xx && before & msr::SPE == 0 && uses_spe(op);
        if forced {
            self.cpu.msr |= msr::SPE;
        }
        let mut env = Env::new(&mut self.sys, bus, &self.debugger);
        env.work = fetch;
        env.pairs = op.def.timing == "multiple" && !matches!(env.sys.model, Model::Z0 | Model::Z1);
        let mut outcome = op.execute(&mut self.cpu, &mut env);
        if let Err(e) = env.flush(&self.cpu) {
            outcome = Err(e);
        }
        let (detail, work, dac, watch) = (env.detail, env.work, env.dac, env.watch);
        if forced {
            self.cpu.msr &= !msr::SPE;
        }
        self.cpu.msr &= self.sys.model.msr_mask();

        let event = insn_event(op, &outcome) & control;
        if let Some(saved) = saved
            && event != 0
        {
            // A taken branch is not an event while debug interrupts are off.
            let ignored = before & msr::DE == 0 && event == dbcr0::BRT;
            if !ignored {
                self.sys.record_debug(before, event);
            }
            if before & msr::DE != 0 {
                self.cpu = saved;
                return self.interrupt(Interrupt::Debug, pc, false, ack);
            }
        }
        let flow = match outcome {
            Ok(flow) => flow,
            Err(e) => {
                let storage =
                    matches!(e, Exception::DataStorage { .. } | Exception::DataTlb { .. });
                if storage && dac != 0 && watched {
                    // The compare wins over the storage interrupt and is marked imprecise.
                    self.sys.record_debug(before, dac | dbsr::IDE);
                    if before & msr::DE != 0 {
                        return self.interrupt(Interrupt::Debug, pc, false, ack);
                    }
                }
                return self.raise(e, Some(op), vle, detail, ack);
            }
        };
        self.sys.record_debug(before, dac);
        if control & dbcr0::ICMP != 0 && before & msr::DE != 0 {
            self.sys.record_debug(before, dbcr0::ICMP);
        }
        let cycles = self
            .latency()
            .map_or(1, |l| l.cycles(op.def.timing, flow, work));
        let mut r = self.retire(pc.wrapping_add(u32::from(op.def.width / 8)), flow, cycles);
        if let Some(ea) = watch {
            r.stop = self
                .stopped(StopReason::Watchpoint { ea }, Some(op.word))
                .stop;
        }
        r
    }

    /// Moves the PC, applies the state changes of a finished instruction and counts it.
    ///
    /// Reference: Req: CPU-020, CPU-026, CPU-028, IMPL-007, plans/20261230_215228_e200-sim-parallel-build.md
    fn retire(&mut self, next: u32, flow: Flow, cycles: u32) -> StepResult {
        self.cpu.pc = match flow {
            Flow::Next | Flow::Wait => next,
            Flow::Branch(to) | Flow::Return(to) => to,
        };
        self.entering = false;
        self.debugger.passed = None;
        let low_power = self.cpu.msr & msr::WE != 0
            && self.sys.model != Model::Mpc57xx
            && self.sys.get(num::HID0) & hid0::LOW_POWER != 0;
        if flow == Flow::Wait {
            self.state = RunState::Waiting;
        } else if low_power {
            self.state = RunState::LowPower;
        }
        self.finish(true, cycles, None)
    }

    /// Delivers the exception of an instruction: syndrome, address, vector.
    ///
    /// Purpose: Map each exception to its interrupt and to ESR, DEAR and MCSR.
    /// Constraints: The registers keep what the instruction changed before it failed.
    /// Reference: e200z0CORERM Rev. 0, 5.7; e200z3CORERM Rev. 2, 4.6; e200z4RM Rev. 0, 5.7;
    /// MPC5744PRM Rev. 6, 15.8
    /// Reference: Req: CPU-008, CPU-022, CPU-023, CPU-025, plans/20261230_215228_e200-sim-parallel-build.md
    #[cold]
    fn raise(
        &mut self,
        e: Exception,
        op: Option<&Op>,
        vle: bool,
        d: Detail,
        ack: &mut dyn InterruptAck,
    ) -> StepResult {
        let pc = self.cpu.pc;
        let next = op.map_or(pc, Op::next_pc);
        let when = |c: bool, bit: u32| if c { bit } else { 0 };
        let vlemi = when(vle, esr::VLEMI);
        let data =
            |store: bool| vlemi | when(store, esr::ST) | when(op.is_some_and(uses_spe), esr::SPE);
        let insn_fault = matches!(e, Exception::InsnStorage { .. } | Exception::InsnTlb);
        if self.entering
            && (insn_fault || op.is_none() && matches!(e, Exception::MachineCheck { .. }))
        {
            return self.first_fetch_failed(d, ack);
        }
        use Interrupt as I;
        let (kind, syndrome, dear, completed) = match e {
            Exception::Unsupported { what } => {
                return self.stopped(StopReason::Unsupported { what }, op.map(|o| o.word));
            }
            Exception::MachineCheck { .. } => return self.report_check(d, ack),
            Exception::Illegal => (I::Program, Some(esr::PIL | vlemi), None, false),
            Exception::Privileged => (I::Program, Some(esr::PPR | vlemi), None, false),
            Exception::Trap => (I::Program, Some(esr::PTR | vlemi), None, false),
            Exception::UnimplementedOperation => {
                // MPC57xx cores have no separate indication.
                let cause = match self.sys.model {
                    Model::Mpc57xx => esr::PIL,
                    _ => esr::PUO,
                };
                (I::Program, Some(cause | vlemi), None, false)
            }
            Exception::SystemCall => (I::SystemCall, Some(vlemi), None, true),
            Exception::FpUnavailable => (I::FpUnavailable, None, None, false),
            Exception::SpeUnavailable => (I::SpeUnavailable, Some(esr::SPE | vlemi), None, false),
            Exception::EfpData => (I::EfpData, Some(esr::SPE | vlemi), None, false),
            Exception::EfpRound => (I::EfpRound, Some(esr::SPE | vlemi), None, true),
            Exception::Alignment { ea, store } => {
                (I::Alignment, Some(data(store)), Some(ea), false)
            }
            Exception::DataTlb { ea, store } => (I::DataTlb, Some(data(store)), Some(ea), false),
            Exception::DataStorage {
                ea,
                store,
                byte_ordering,
                cache_lock,
            } => {
                let lock = if d.insn_lock { esr::ILK } else { esr::DLK };
                let cause = when(byte_ordering, esr::BO)
                    | when(cache_lock, lock)
                    | when(d.external, esr::XTE);
                (I::DataStorage, Some(data(store) | cause), Some(ea), false)
            }
            Exception::InsnStorage {
                byte_ordering,
                mismatched_vle,
            } => {
                let cause = when(byte_ordering, esr::BO)
                    | when(mismatched_vle, esr::MIF)
                    | when(d.external, esr::XTE);
                // VLEMI tells the encoding of a page, which only these causes have looked at.
                let known = byte_ordering || self.sys.model == Model::Mpc57xx;
                (
                    I::InsnStorage,
                    Some(cause | when(known, vlemi)),
                    None,
                    false,
                )
            }
            Exception::InsnTlb => (I::InsnTlb, Some(when(d.second_half, esr::MIF)), None, false),
        };
        if let Some(v) = syndrome {
            let mask = match spr::find(self.sys.profile, self.sys.model, num::ESR).map(|d| d.rule) {
                Some(spr::Rule::Store(mask)) => mask,
                _ => u32::MAX,
            };
            self.sys.set(num::ESR, v & mask);
        }
        if let Some(ea) = dear {
            self.sys.set(num::DEAR, ea);
        }
        self.interrupt(kind, if completed { next } else { pc }, completed, ack)
    }

    /// A machine check that belongs to one instruction. MSR[ME] does not hold it back on the
    /// cores with MCSRR0.
    fn report_check(&mut self, d: Detail, ack: &mut dyn InterruptAck) -> StepResult {
        if self.sys.model.has_mcsrr() {
            self.sys.log_machine_check(d.mcsr, d.mcar);
        } else if self.cpu.msr & msr::ME == 0 {
            return self.checkstop();
        } else {
            self.sys.set_bits(num::MCSR, d.mcsr);
        }
        self.interrupt(Interrupt::MachineCheck, self.cpu.pc, false, ack)
    }

    /// The first instruction of a handler cannot be fetched.
    ///
    /// Reference: e200z4RM Rev. 0, 5.7.2; e200z6RM Rev. 0, 5.6.2.2
    fn first_fetch_failed(&mut self, d: Detail, ack: &mut dyn InterruptAck) -> StepResult {
        let own = self.sys.model.has_mcsrr();
        self.report_check(
            Detail {
                mcsr: d.mcsr | mcsr::EXCP_ERR | if own { mcsr::IF } else { 0 },
                mcar: Some(self.cpu.pc),
                ..d
            },
            ack,
        )
    }

    /// Runs until `limit` instructions have retired, or a step reports anything else.
    /// Returns the instructions retired and the step that ended the run.
    ///
    /// Reference: Req: CPU-029, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn run_instructions(
        &mut self,
        bus: &mut dyn Bus,
        ack: &mut dyn InterruptAck,
        limit: u64,
    ) -> (u64, StepResult) {
        let mut n = 0;
        let mut last = self.result();
        while n < limit {
            last = self.step_with(bus, ack);
            n += u64::from(last.retired);
            let halted = !last.retired && last.interrupt.is_none();
            if halted || last.stop.is_some() || last.reset.is_some() {
                break;
            }
        }
        (n, last)
    }

    /// Reads an SPR for a debugger, without the privilege check. `None` when the profile has no
    /// such register or its value is not known.
    ///
    /// Reference: Req: DBG-001, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn debug_read_spr(&self, n: u16) -> Option<u32> {
        let mut cpu = self.cpu.clone();
        cpu.msr &= !msr::PR;
        self.sys.read_spr(&cpu, n).ok()
    }
    /// Writes an SPR as supervisor software would. Returns whether the write was accepted.
    pub fn debug_write_spr(&mut self, n: u16, v: u32) -> bool {
        let user = self.cpu.msr & msr::PR;
        self.cpu.msr &= !msr::PR;
        let done = self.sys.write_spr(&mut self.cpu, n, v).is_ok();
        self.cpu.msr |= user;
        done
    }
    /// Reads one byte at an effective address, without side effects and permission checks.
    pub fn debug_read_byte(&self, bus: &dyn Bus, ea: u32) -> Option<u8> {
        let real = match &self.sys.tlb {
            None => ea,
            Some(tlb) => {
                let ts = self.cpu.msr & msr::DS != 0;
                let pid = self.sys.get(48) as u8;
                tlb.translate(ea, ts, pid, false, Permission::Read)
                    .ok()?
                    .real
            }
        };
        bus.peek(real, Width::Byte).map(|v| v as u8)
    }
    /// Decodes a VLE instruction. `None` for one that this core does not have.
    pub fn decode(&mut self, word: u32, pc: u32) -> Option<Op> {
        (self.decoded)
            .decode(self.sys.profile, pc, word, true, pc)
            .ok()
    }
    /// Whether the core only runs its program: nothing looks at the time or at the accesses.
    pub fn is_unobserved(&self) -> bool {
        self.repeatable()
            && self.sys.get(num::DBCR0) == 0
            && self.debugger.breakpoints.is_empty()
            && self.debugger.watchpoints.is_empty()
    }
    /// Drops decoded instructions. Results do not change.
    pub fn clear_decoded(&mut self) {
        self.decoded.clear();
    }
}
