//! Core 0 together with its checker and the faults injected into either.
use crate::control::{CoreFault, CoreFaultOutcome, CoreFaultRecord, CoreSide, Mismatch, Register};
use crate::core_faults::CoreFaults;
use crate::lockstep::{Bent, Checker, DISABLED, Heard, Pulse, Tap};
use crate::system::System;
use e200_core::{Autovector, Core, InterruptAck, StepResult};
use e200_memory::Bus;
use serde::{Deserialize, Serialize};
use sim_kernel::{SimTime, TickClock};

/// After a failed look, so many chances to skip a loop pass before the next look.
const PATIENCE: u32 = 1 << 12;

/// Purpose: Decide when core 0 is observed, when the checker acts, and when a loop may be skipped.
/// Rationale: Without a checker and without faults core 0 runs as if this did not exist.
/// Reference: Req: MCU-034, MCU-035, SAFE-012, TIME-024, plans/20261231_155226_lockstep-and-fault-injection.md
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Pair {
    checker: Option<Checker>,
    /// The DCF record turns the checker off.
    disabled: bool,
    pub faults: CoreFaults,
    pub mismatch: Option<Mismatch>,
    /// Both cores were found equal after the last fault. No result depends on it.
    #[serde(skip)]
    equal: bool,
    /// Chances to skip that pass before the next look, and how many passed before the last one.
    #[serde(skip)]
    wait: (u32, u32),
}

impl Pair {
    pub fn new(checker: Option<Checker>, disabled: bool) -> Self {
        Pair {
            checker,
            disabled,
            ..Pair::default()
        }
    }

    fn comparing(&self) -> Option<&Checker> {
        self.checker.as_ref().filter(|c| !c.is_lost())
    }
    /// Whether core 0 can run on the bus itself.
    pub fn is_plain(&self) -> bool {
        self.faults.idle() && self.comparing().is_none()
    }

    pub fn pulse(&mut self, pulse: Pulse) {
        if let Some(c) = &mut self.checker {
            c.pulse(pulse);
        }
    }
    pub fn write(&mut self, register: Register, value: u64) {
        self.pulse(Pulse::Write(register, value));
    }
    pub fn rebase(&mut self, ticks: u64) {
        if let Some(c) = &mut self.checker {
            c.rebase(ticks);
        }
    }

    /// Purpose: End the comparison before a reset of the device or of the core.
    /// Constraints: The fault inputs fall before the FCCU is reset, or it would report them again.
    /// Reference: Req: MCU-035, SAFE-012, plans/20261231_155226_lockstep-and-fault-injection.md
    pub fn stop(&mut self, sys: &mut System, main: &Core, now: SimTime) {
        let open = self.outcome(main, now);
        self.faults.end(&open);
        if let Some(m) = self.mismatch.take() {
            sys.set_now(now);
            sys.fault(m.fault, false);
        }
    }
    /// Starts the comparison after a reset.
    pub fn start(&mut self, sys: &mut System, main: &Core) {
        if let Some(c) = &mut self.checker {
            c.follow(main);
        }
        if self.disabled {
            sys.fault(DISABLED, true);
        }
    }
    /// As after power-on, for a new program.
    pub fn forget(&mut self) {
        self.faults = CoreFaults::default();
        self.mismatch = None;
    }

    /// Purpose: Do one step of core 0 with its faults, and keep it for the checker.
    /// Reference: Req: MCU-034, SAFE-012, plans/20261231_155226_lockstep-and-fault-injection.md
    pub fn step(
        &mut self,
        core: &mut Core,
        sys: &mut System,
        tick: u64,
        levels: (bool, bool),
        interrupt: Option<&mut dyn Bus>,
    ) -> StepResult {
        let retired = core.retired();
        let now = match self.faults.idle() {
            true => SimTime::ZERO,
            false => sys.now(),
        };
        let checker = self.checker.as_mut().filter(|c| !c.is_lost());
        let mut step = checker.map(|c| c.open(tick, retired, levels));
        let (r, vector) = if let Some(nothing) = interrupt {
            let mut ack = Heard::new(crate::mcu::FromIntc(sys, 0));
            let r = core.step_with(nothing, &mut ack);
            (r, ack.vector)
        } else {
            let mut ack = Heard::new(Autovector);
            let mut bus = Tap {
                sys,
                step: step.as_mut(),
                bent: Bent {
                    faults: &mut self.faults,
                    now,
                    retired,
                },
            };
            let r = core.step_free(&mut bus, &mut ack as &mut dyn InterruptAck);
            (r, ack.vector)
        };
        if let (Some(c), Some(step)) = (&mut self.checker, step) {
            c.close(step, vector, &r);
        }
        r
    }

    /// The clock edge of the next step of the checker.
    pub fn due(&self) -> Option<u64> {
        self.checker.as_ref()?.due()
    }

    /// Purpose: Let the checker do its next step. Returns whether the cores differ, which the FCCU
    /// knows then.
    /// Reference: Req: MCU-034, MCU-035, plans/20261231_155226_lockstep-and-fault-injection.md
    pub fn check(&mut self, sys: &mut System, clock: &TickClock) -> bool {
        let Some(c) = &mut self.checker else {
            return false;
        };
        let Some(due) = c.due() else {
            return false;
        };
        let edge = || clock.edge(due).unwrap_or(SimTime::MAX);
        let mut now = SimTime::ZERO;
        if !self.faults.idle() {
            self.equal = false;
            now = edge();
        }
        let retired = c.retired();
        let Some(d) = c.step(sys, &mut self.faults, now) else {
            return false;
        };
        c.lose();
        now = edge();
        self.faults.detect(now, retired, &d.cause);
        self.mismatch = Some(Mismatch {
            time: now,
            fault: d.fault,
            cause: d.cause,
        });
        sys.set_now(now);
        sys.fault(d.fault, true);
        sys.touched = true;
        true
    }

    /// Whether no fault can make an output differ before something else happens.
    pub fn is_calm(&self) -> bool {
        self.faults.idle() && (self.comparing().is_none() || !self.faults.is_open() || self.equal)
    }

    /// Purpose: Tell how many instructions core 0 may skip, and how many cycles it must then run so
    /// that the checker is behind it again.
    /// Rationale: Equal cores stay equal in a loop that nothing disturbs. A comparison of all state
    /// takes a while, so it is done only after a fault, and less often while the cores differ.
    /// Reference: Req: TIME-024, plans/20261231_155226_lockstep-and-fault-injection.md
    pub fn slack(&mut self, main: &Core) -> (u64, u64) {
        let free = self.faults.free(main.retired());
        let Some(c) = self.checker.as_ref().filter(|c| !c.is_lost()) else {
            return (free, 0);
        };
        if free == 0 {
            self.equal = false;
            return (0, 0);
        }
        if self.faults.is_open() && !self.equal {
            if self.wait.0 > 0 {
                self.wait.0 -= 1;
                return (0, 0);
            }
            self.equal = c.agrees(main, SimTime::ZERO);
            let next = match self.equal {
                true => 0,
                false => (2 * self.wait.1 + 1).min(PATIENCE),
            };
            self.wait = (next, next);
            if !self.equal {
                return (0, 0);
            }
        }
        (free, c.delay() + 1)
    }
    /// Must follow each skip, with the core after it.
    pub fn skipped(&mut self, main: &Core) {
        if let Some(c) = self.checker.as_mut().filter(|c| !c.is_lost()) {
            c.follow(main);
        }
    }

    /// What became of the faults that have begun and that no output has shown.
    fn outcome(&self, main: &Core, now: SimTime) -> CoreFaultOutcome {
        match self.comparing() {
            _ if !self.faults.is_open() => CoreFaultOutcome::NotCompared,
            None => CoreFaultOutcome::NotCompared,
            Some(c) if c.agrees(main, now) => CoreFaultOutcome::NoEffect,
            Some(_) => CoreFaultOutcome::Hidden,
        }
    }
    pub fn records(&self, device: &str, main: &Core, now: SimTime) -> Vec<CoreFaultRecord> {
        self.faults.records(device, &self.outcome(main, now))
    }

    /// Purpose: Add a fault to one of the cores.
    /// Reference: Req: SAFE-012, plans/20261231_155226_lockstep-and-fault-injection.md
    pub fn inject(
        &mut self,
        name: &str,
        fault: CoreFault,
        main: &Core,
        now: SimTime,
    ) -> Result<(), String> {
        self.accepts(&fault, main)?;
        // A later difference has nothing to do with a fault that is gone without a trace.
        if self.outcome(main, now) == CoreFaultOutcome::NoEffect {
            self.faults.end(&CoreFaultOutcome::NoEffect);
        }
        self.faults.add(name, fault, now, main.retired());
        self.equal = false;
        self.wait = (0, 0);
        Ok(())
    }
    /// Whether [`Self::inject`] takes the fault.
    pub fn accepts(&self, fault: &CoreFault, main: &Core) -> Result<(), String> {
        if fault.side == CoreSide::Checker && self.checker.is_none() {
            return Err("the checker core does not run. Turn lockstep on".into());
        }
        CoreFaults::check(main, fault)
    }
}
