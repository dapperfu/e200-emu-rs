//! The checker core: it repeats the instructions of core 0 some cycles later, and compares.
//!
//! # How it works
//!
//! Core 0 runs on the real bus. Each of its steps is kept with its inputs, its accesses and their
//! answers. The checker takes the step when its delay is over. Its accesses do not reach the bus:
//! they are compared with those of core 0 and get the same answers. So each access happens once.
//!
//! The delay is a chain of registers on the clock of the core. It counts cycles, stands still with
//! the clock and keeps its contents when the rate changes.
//!
//! # Limits
//!
//! Both cores run the same code of the simulator, so a mistake in it is no difference. The pipeline
//! is not modeled, so an output is compared at the cycle where its instruction starts.
//!
//! Reference: MPC5744PRM Rev. 6, 7.2, 11.3; MPC5777MRM Rev. 4.3, 6.4.2
//! Reference: Req: MCU-034, plans/20261231_155226_lockstep-and-fault-injection.md
use crate::control::{CoreSide, CoreTarget, Register};
use crate::core_faults::CoreFaults;
use crate::registers;
use crate::system::System;
use e200_core::{Core, Interrupt, InterruptAck, RunState, StepResult, StopReason};
use e200_memory::{Access, Attrs, Bus, BusError, BusErrorKind, BusResponse, Width};
use serde::{Deserialize, Serialize};
use sim_kernel::SimTime;
use std::collections::VecDeque;

/// Fault inputs of the FCCU. Reference: MPC5744PRM Addendum Rev. 2, Table 2-22
pub const INTERFACE: u16 = 11;
pub const DATA_MEMORY: u16 = 12;
pub const DISABLED: u16 = 45;

/// What a core puts on the bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Request {
    address: u32,
    access: Access,
    width: Width,
    /// Of a write.
    data: u64,
    attrs: Attrs,
    conditional: bool,
}

/// Data and wait states, or for a conditional store whether it was done.
type Answer = Result<(u64, u32), BusError>;

/// An input that acts once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pulse {
    Nmi,
    MachineCheck,
    /// So many cycles passed while the core did not execute.
    Idle(u64),
    /// A debugger wrote a register of both cores.
    Write(Register, u64),
}

impl Pulse {
    pub fn give(self, core: &mut Core) {
        match self {
            Pulse::Nmi => core.nmi(),
            Pulse::MachineCheck => core.machine_check(),
            Pulse::Idle(cycles) => core.idle(cycles),
            Pulse::Write(register, value) => {
                registers::write(core, register, value);
            }
        }
    }
}

/// One step of core 0, as the checker needs it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Step {
    /// Clock edge where the checker takes it.
    due: u64,
    /// Instructions that core 0 retired before it.
    retired: u64,
    external: bool,
    critical: bool,
    pulses: Vec<Pulse>,
    transfers: Vec<(Request, Answer)>,
    /// The vector of an acknowledged interrupt.
    vector: Option<Option<u32>>,
    cycles: u32,
    state: Option<RunState>,
}

/// The first output that differed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Difference {
    pub fault: u16,
    pub cause: String,
}

/// The faults at work in the present step.
pub struct Bent<'a> {
    pub faults: &'a mut CoreFaults,
    pub now: SimTime,
    pub retired: u64,
}

impl Bent<'_> {
    fn request(&mut self, side: CoreSide, r: &mut Request) {
        if r.access == Access::Fetch || self.faults.idle() {
            return;
        }
        let at = (self.now, self.retired);
        let address = r.address.into();
        let f = &mut *self.faults;
        r.address = f.bend(side, CoreTarget::Address, r.width, address, at) as u32;
        if r.access == Access::Write {
            r.data = f.bend(side, CoreTarget::WriteData, r.width, r.data, at);
        }
    }
    fn answer(&mut self, side: CoreSide, r: &Request, data: u64) -> u64 {
        if r.access != Access::Read || self.faults.idle() {
            return data;
        }
        let at = (self.now, self.retired);
        (self.faults).bend(side, CoreTarget::ReadData, r.width, data, at)
    }
}

/// The bus of core 0 while its accesses are kept or changed.
pub struct Tap<'a> {
    pub sys: &'a mut System,
    /// `None` without a checker.
    pub step: Option<&'a mut Step>,
    pub bent: Bent<'a>,
}

impl Tap<'_> {
    fn keep(&mut self, r: Request, answer: Answer) {
        if let Some(step) = &mut self.step {
            step.transfers.push((r, answer));
        }
    }
    fn simple(&mut self, mut r: Request) -> Result<BusResponse, BusError> {
        self.bent.request(CoreSide::Main, &mut r);
        let (a, w) = (r.address, r.width);
        let mut answer = match r.access {
            Access::Write => self.sys.write(a, w, r.data, r.attrs),
            _ => self.sys.read(a, w, r.access, r.attrs),
        };
        let kept = answer.as_ref().map(|b| (b.data, b.wait_states));
        self.keep(r, kept.map_err(Clone::clone));
        if let Ok(b) = &mut answer {
            b.data = self.bent.answer(CoreSide::Main, &r, b.data);
        }
        answer
    }
}

impl Bus for Tap<'_> {
    fn read(
        &mut self,
        address: u32,
        width: Width,
        access: Access,
        attrs: Attrs,
    ) -> Result<BusResponse, BusError> {
        self.simple(Request {
            address,
            access,
            width,
            data: 0,
            attrs,
            conditional: false,
        })
    }
    fn write(
        &mut self,
        address: u32,
        width: Width,
        data: u64,
        attrs: Attrs,
    ) -> Result<BusResponse, BusError> {
        self.simple(Request {
            address,
            access: Access::Write,
            width,
            data,
            attrs,
            conditional: false,
        })
    }
    fn write_conditional(
        &mut self,
        address: u32,
        width: Width,
        data: u64,
        attrs: Attrs,
    ) -> Result<bool, BusError> {
        let mut r = Request {
            address,
            access: Access::Write,
            width,
            data,
            attrs,
            conditional: true,
        };
        self.bent.request(CoreSide::Main, &mut r);
        let answer = (self.sys).write_conditional(r.address, width, r.data, attrs);
        let kept = answer.as_ref().map(|done| (u64::from(*done), 0));
        self.keep(r, kept.map_err(Clone::clone));
        answer
    }
    fn peek(&self, address: u32, width: Width) -> Option<u64> {
        self.sys.peek(address, width)
    }
}

/// Keeps the vector that core 0 got.
pub struct Heard<A> {
    from: A,
    pub vector: Option<Option<u32>>,
}
impl<A> Heard<A> {
    pub fn new(from: A) -> Self {
        Heard { from, vector: None }
    }
}
impl<A: InterruptAck> InterruptAck for Heard<A> {
    fn acknowledge(&mut self, kind: Interrupt) -> Option<u32> {
        let vector = self.from.acknowledge(kind);
        self.vector = Some(vector);
        vector
    }
}

/// The bus of the checker.
struct Echo<'a> {
    transfers: &'a [(Request, Answer)],
    next: usize,
    /// Core 0 and the checker, where they first differ.
    differ: Option<(Option<Request>, Option<Request>)>,
    bent: Bent<'a>,
}

impl Echo<'_> {
    fn ask(&mut self, mut r: Request) -> Answer {
        self.bent.request(CoreSide::Checker, &mut r);
        let kept = self.transfers.get(self.next);
        self.next += 1;
        if kept.map(|k| k.0) != Some(r) {
            self.differ.get_or_insert((kept.map(|k| k.0), Some(r)));
        }
        let (data, waits) = kept.map_or_else(
            || {
                Err(BusError {
                    addr: r.address,
                    access: r.access,
                    width: r.width,
                    kind: BusErrorKind::Unmapped,
                })
            },
            |k| k.1.clone(),
        )?;
        let data = match r.conditional {
            true => data,
            false => self.bent.answer(CoreSide::Checker, &r, data),
        };
        Ok((data, waits))
    }
}

impl Bus for Echo<'_> {
    fn read(
        &mut self,
        address: u32,
        width: Width,
        access: Access,
        attrs: Attrs,
    ) -> Result<BusResponse, BusError> {
        let r = Request {
            address,
            access,
            width,
            data: 0,
            attrs,
            conditional: false,
        };
        let (data, wait_states) = self.ask(r)?;
        Ok(BusResponse { data, wait_states })
    }
    fn write(
        &mut self,
        address: u32,
        width: Width,
        data: u64,
        attrs: Attrs,
    ) -> Result<BusResponse, BusError> {
        let r = Request {
            address,
            access: Access::Write,
            width,
            data,
            attrs,
            conditional: false,
        };
        let (data, wait_states) = self.ask(r)?;
        Ok(BusResponse { data, wait_states })
    }
    fn write_conditional(
        &mut self,
        address: u32,
        width: Width,
        data: u64,
        attrs: Attrs,
    ) -> Result<bool, BusError> {
        let r = Request {
            address,
            access: Access::Write,
            width,
            data,
            attrs,
            conditional: true,
        };
        self.ask(r).map(|a| a.0 != 0)
    }
    fn peek(&self, _: u32, _: Width) -> Option<u64> {
        None
    }
}

/// Gives the checker the vector that core 0 got.
struct Same {
    vector: Option<Option<u32>>,
    asked: bool,
}
impl InterruptAck for Same {
    fn acknowledge(&mut self, _: Interrupt) -> Option<u32> {
        self.asked = true;
        self.vector.flatten()
    }
}

fn show(r: Option<Request>) -> String {
    let Some(r) = r else {
        return "makes no access".into();
    };
    let (address, bits) = (r.address, 8 * r.width.bytes());
    match r.access {
        Access::Fetch => format!("fetches 0x{address:08X}"),
        Access::Read => format!("reads {bits} bits at 0x{address:08X}"),
        Access::Write => format!("writes 0x{:X}, {bits} bits, at 0x{address:08X}", r.data),
    }
}

/// Purpose: Run the checker core behind core 0 and find the first output that differs.
/// Constraints: After a difference it stands still until a reset, as cores that are out of lock need
/// one. The checker has the profile of core 0: its own lacks the cache registers, although the
/// cache control is a part of the redundant core.
/// Assumptions: A reset gives both cores the same registers. Software has to set them on the chip.
/// Reference: MPC5777MRM Rev. 4.3, 6.4.2
/// Reference: Req: MCU-034, plans/20261231_155226_lockstep-and-fault-injection.md
#[derive(Clone, Serialize, Deserialize)]
pub struct Checker {
    core: Core,
    delay: u64,
    queue: VecDeque<Step>,
    /// Inputs since the last step of core 0.
    pulses: Vec<Pulse>,
    lost: bool,
    /// Steps that are done with, for their memory.
    #[serde(skip)]
    spare: Vec<Step>,
}

impl Checker {
    pub fn new(core: &Core, delay: u32) -> Self {
        Checker {
            core: core.copy(),
            delay: delay.into(),
            queue: VecDeque::new(),
            pulses: vec![],
            lost: false,
            spare: vec![],
        }
    }

    /// Starts again with the state of core 0.
    pub fn follow(&mut self, core: &Core) {
        self.core.assume(core);
        self.spare.extend(self.queue.drain(..));
        self.pulses.clear();
        self.lost = false;
    }
    /// Whether the cores are out of lock.
    pub fn is_lost(&self) -> bool {
        self.lost
    }
    pub fn lose(&mut self) {
        self.lost = true;
        self.queue.clear();
        self.pulses.clear();
    }

    pub fn pulse(&mut self, pulse: Pulse) {
        if !self.lost {
            self.pulses.push(pulse);
        }
    }

    /// The clock edge of the next step.
    pub fn due(&self) -> Option<u64> {
        self.queue.front().map(|s| s.due)
    }
    /// Instructions that core 0 retired before the next step.
    pub fn retired(&self) -> u64 {
        self.queue.front().map_or(0, |s| s.retired)
    }
    pub fn delay(&self) -> u64 {
        self.delay
    }
    /// The clock starts to count again, `ticks` edges later than before.
    pub fn rebase(&mut self, ticks: u64) {
        for s in &mut self.queue {
            s.due = s.due.saturating_sub(ticks);
        }
    }

    /// A record for the step of core 0 that starts at `tick`.
    pub fn open(&mut self, tick: u64, retired: u64, (external, critical): (bool, bool)) -> Step {
        let mut step = self.spare.pop().unwrap_or_default();
        step.transfers.clear();
        step.pulses.clear();
        Step {
            due: tick + self.delay,
            retired,
            external,
            critical,
            vector: None,
            ..step
        }
    }
    /// Takes the record after the step, unless core 0 stopped before it did anything.
    pub fn close(&mut self, mut step: Step, vector: Option<Option<u32>>, r: &StepResult) {
        let done = |s: &StopReason| matches!(s, StopReason::Watchpoint { .. });
        if self.lost || r.stop.as_ref().is_some_and(|s| !done(&s.reason)) {
            self.spare.push(step);
            return;
        }
        (step.vector, step.cycles, step.state) = (vector, r.cycles, Some(r.state));
        std::mem::swap(&mut step.pulses, &mut self.pulses);
        self.queue.push_back(step);
    }

    /// Purpose: Do the next step and compare it.
    /// Reference: Req: MCU-034, SAFE-012, plans/20261231_155226_lockstep-and-fault-injection.md
    pub fn step(
        &mut self,
        sys: &System,
        faults: &mut CoreFaults,
        now: SimTime,
    ) -> Option<Difference> {
        let step = self.queue.pop_front()?;
        let found = self.repeat(&step, faults, now);
        self.spare.push(step);
        let (main, checker, cause) = found?;
        let local = main.or(checker).is_some_and(|r| sys.is_local(r.address));
        Some(Difference {
            fault: if local { DATA_MEMORY } else { INTERFACE },
            cause,
        })
    }

    #[allow(clippy::type_complexity)] // The two requests and the text go to one place.
    fn repeat(
        &mut self,
        step: &Step,
        faults: &mut CoreFaults,
        now: SimTime,
    ) -> Option<(Option<Request>, Option<Request>, String)> {
        let core = &mut self.core;
        for p in &step.pulses {
            p.give(core);
        }
        core.set_external(step.external);
        core.set_critical(step.critical);
        if !faults.idle() {
            faults.begin(CoreSide::Checker, core, step.retired, now);
        }
        let mut bus = Echo {
            transfers: &step.transfers,
            next: 0,
            differ: None,
            bent: Bent {
                faults,
                now,
                retired: step.retired,
            },
        };
        let mut ack = Same {
            vector: step.vector,
            asked: false,
        };
        let r = core.step_with(&mut bus, &mut ack);
        let rest = step.transfers.get(bus.next).map(|t| (Some(t.0), None));
        if let Some((main, checker)) = bus.differ.or(rest) {
            let text = format!("core 0 {}, the checker {}", show(main), show(checker));
            return Some((main, checker, text));
        }
        let cause = if ack.asked != step.vector.is_some() {
            "only one core acknowledges an interrupt"
        } else if Some(r.state) != step.state {
            "only one core stops or waits"
        } else if r.cycles != step.cycles {
            "the cores need different numbers of cycles"
        } else if r
            .stop
            .is_some_and(|s| !matches!(s.reason, StopReason::Watchpoint { .. }))
        {
            "the checker does something without a model"
        } else {
            return None;
        };
        Some((None, None, cause.into()))
    }

    /// Purpose: Tell whether both cores will have the same state, once the checker has done all steps.
    /// Rationale: Then no output will differ as long as nothing else changes a core.
    /// Constraints: Faults that are still at work are left out.
    /// Reference: Req: TIME-024, SAFE-012, plans/20261231_155226_lockstep-and-fault-injection.md
    pub fn agrees(&self, main: &Core, now: SimTime) -> bool {
        let mut copy = Checker {
            core: self.core.copy(),
            queue: self.queue.clone(),
            pulses: vec![],
            spare: vec![],
            ..*self
        };
        let mut none = CoreFaults::default();
        while let Some(step) = copy.queue.pop_front() {
            if copy.repeat(&step, &mut none, now).is_some() {
                return false;
            }
        }
        for p in &self.pulses {
            p.give(&mut copy.core);
        }
        let mut main = main.copy();
        for core in [&mut main, &mut copy.core] {
            core.set_external(false);
            core.set_critical(false);
        }
        copy.core.same_state(&main)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::mpc5744p;
    use crate::factory::Surroundings;
    use e200_core::{CoreConfig, TimingMode};
    use e200_isa::CoreProfile;
    use e200_memory::MasterId;
    use std::sync::Arc;

    type Change = fn(&mut Step);

    const CODE: u32 = 0x4000_0000;
    const DATA: u32 = 0x5080_0000;

    /// Core 0 and its checker have done `e_stw r4,0(r3)`, which `change` alters in the record.
    fn after(change: impl FnOnce(&mut Step)) -> Option<Difference> {
        let device = Arc::new(mpc5744p().unwrap());
        let mut sys = System::new(device, &Surroundings::default(), 100, None, 0);
        sys.poke(CODE, &0x5483_0000_u32.to_be_bytes()).unwrap();
        sys.poke(DATA, &[0; 8]).unwrap();
        let config = CoreConfig {
            reset_vector: CODE,
            vle: true,
            cpu_id: 0,
            master: MasterId(0),
            timing: TimingMode::Functional,
            svr: None,
        };
        let profile = CoreProfile::by_name("e200z4251n3").unwrap();
        let mut core = Core::new(profile, config).unwrap();
        core.cpu.set_gpr(3, DATA);
        core.cpu.set_gpr(4, 5);
        let mut checker = Checker::new(&core, 2);
        let mut step = checker.open(10, 0, (false, false));
        let mut none = CoreFaults::default();
        let mut bus = Tap {
            sys: &mut sys,
            step: Some(&mut step),
            bent: Bent {
                faults: &mut none,
                now: SimTime::ZERO,
                retired: 0,
            },
        };
        let r = core.step(&mut bus);
        assert!(
            r.retired && step.transfers.len() == 2,
            "a fetch and a store"
        );
        checker.close(step, None, &r);
        assert_eq!(checker.due(), Some(12));
        change(checker.queue.front_mut().unwrap());
        checker.step(&sys, &mut none, SimTime::ZERO)
    }

    /// Verifies MCU-034, MCU-035.
    #[test]
    fn every_output_is_compared() {
        let of = |change: Change| {
            let d = after(change).unwrap();
            (d.fault, d.cause)
        };
        assert_eq!(after(|_| ()), None);
        let store = "the checker writes 0x5, 32 bits, at 0x50800000";
        let cases: [(u16, &str, Change); 7] = [
            (12, "core 0 writes 0x4", |s| s.transfers[1].0.data = 4),
            (12, "core 0 writes 0x5, 8", |s| {
                s.transfers[1].0.width = Width::Byte
            }),
            (12, "core 0 reads", |s| {
                s.transfers[1].0.access = Access::Read
            }),
            (11, "at 0x40000008", |s| s.transfers[1].0.address = CODE + 8),
            (12, "core 0 writes", |s| {
                s.transfers[1].0.attrs.supervisor = false
            }),
            (12, "core 0 makes no access", |s| {
                s.transfers.pop();
            }),
            (11, "core 0 fetches 0x40000004", |s| {
                s.transfers[0].0.address = CODE + 4
            }),
        ];
        for (fault, text, change) in cases {
            let (n, cause) = of(change);
            assert_eq!(n, fault, "{cause}");
            assert!(cause.contains(text), "{cause}");
            assert!(cause.contains(store) || text.contains("fetches"), "{cause}");
        }
        let more = |s: &mut Step| {
            let last = s.transfers[1].clone();
            s.transfers.push(last);
        };
        assert!(of(more).1.ends_with("the checker makes no access"));
        let cases: [(&str, Change); 3] = [
            ("acknowledges", |s| s.vector = Some(None)),
            ("numbers of cycles", |s| s.cycles += 1),
            ("stops or waits", |s| s.state = Some(RunState::Checkstop)),
        ];
        for (text, change) in cases {
            let (n, cause) = of(change);
            assert!(n == INTERFACE && cause.contains(text), "{cause}");
        }
    }
}
