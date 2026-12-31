//! Faults that a test puts into core 0 or its checker.
use crate::control::{
    CoreFault, CoreFaultMode, CoreFaultOutcome, CoreFaultRecord, CoreSide, CoreTarget,
};
use crate::registers;
use e200_core::Core;
use e200_memory::Width;
use serde::{Deserialize, Serialize};
use sim_kernel::SimTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Stage {
    /// It has not begun.
    Armed,
    /// It changes the next access that has its bits.
    Pending,
    /// It holds its bits.
    Stuck,
    /// It was a single flip, or it was cleared.
    Over,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    name: String,
    fault: CoreFault,
    stage: Stage,
    time: SimTime,
    /// Core 0 has retired so many instructions when the fault begins.
    from: u64,
    /// When it first changed something, and the instructions of core 0 until then.
    began: Option<(SimTime, u64)>,
    outcome: Option<CoreFaultOutcome>,
}

/// Purpose: Apply the injected faults of a device at the right step, and keep a list of them.
/// Constraints: A fault that sticks outlives a reset, like broken hardware.
/// Reference: Req: SAFE-012, plans/20261231_155226_lockstep-and-fault-injection.md
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreFaults {
    list: Vec<Entry>,
    /// Entries that are not over.
    active: usize,
}

fn apply(mode: CoreFaultMode, mask: u64, value: u64) -> u64 {
    match mode {
        CoreFaultMode::Flip => value ^ mask,
        CoreFaultMode::StuckHigh => value | mask,
        CoreFaultMode::StuckLow => value & !mask,
    }
}

impl CoreFaults {
    /// Purpose: Refuse a fault that could never change anything.
    /// Reference: Req: SAFE-012, plans/20261231_155226_lockstep-and-fault-injection.md
    pub fn check(core: &Core, fault: &CoreFault) -> Result<(), String> {
        let CoreFault { target, mask, .. } = *fault;
        let bits = target.bits();
        if mask == 0 || mask & !bits != 0 {
            return Err(format!(
                "the mask 0x{mask:X} must have bits of {target}, which are 0x{bits:X}"
            ));
        }
        if let CoreTarget::Register(r) = target {
            let value = registers::read(core, r);
            let changed = value.is_some_and(|v| registers::write(&mut core.copy(), r, v));
            if !changed {
                let name = core.profile().name;
                return Err(format!("{target} cannot be changed on the {name}"));
            }
        }
        Ok(())
    }

    pub fn add(&mut self, name: &str, fault: CoreFault, time: SimTime, retired: u64) {
        self.clear(name);
        self.list.push(Entry {
            name: name.into(),
            fault,
            stage: Stage::Armed,
            time,
            from: fault.after.map_or(0, |n| retired.saturating_add(n)),
            began: None,
            outcome: None,
        });
        self.count();
    }
    /// Ends the fault. Its entry stays.
    pub fn clear(&mut self, name: &str) {
        for e in self.list.iter_mut().filter(|e| e.name == name) {
            e.stage = Stage::Over;
        }
        self.count();
    }
    fn count(&mut self) {
        self.active = self.list.iter().filter(|e| e.stage != Stage::Over).count();
    }

    /// Whether [`Self::begin`] and [`Self::bend`] have nothing to do.
    pub fn idle(&self) -> bool {
        self.active == 0
    }
    /// Instructions that core 0 may skip without passing the start of a fault.
    pub fn free(&self, retired: u64) -> u64 {
        let on = self.list.iter().filter(|e| e.stage != Stage::Over);
        let left = on.map(|e| match e.stage {
            Stage::Armed => e.from.saturating_sub(retired),
            _ => 0,
        });
        left.min().unwrap_or(u64::MAX)
    }

    /// Purpose: Change the registers of a core before its step that follows `retired` instructions
    /// of core 0. Returns whether a fault is at work.
    /// Constraints: Called for each step while the list is not idle.
    /// Reference: Req: SAFE-012, plans/20261231_155226_lockstep-and-fault-injection.md
    pub fn begin(&mut self, side: CoreSide, core: &mut Core, retired: u64, now: SimTime) -> bool {
        let mut busy = false;
        for e in self.list.iter_mut().filter(|e| e.fault.side == side) {
            if e.stage == Stage::Over || e.stage == Stage::Armed && retired < e.from {
                continue;
            }
            busy = true;
            let flip = e.fault.mode == CoreFaultMode::Flip;
            let CoreTarget::Register(r) = e.fault.target else {
                e.stage = if flip { Stage::Pending } else { Stage::Stuck };
                continue;
            };
            e.stage = if flip { Stage::Over } else { Stage::Stuck };
            let old = registers::read(core, r).unwrap_or(0);
            let new = apply(e.fault.mode, e.fault.mask, old);
            if new != old {
                registers::write(core, r, new);
                e.began.get_or_insert((now, retired));
            }
        }
        if busy {
            self.count();
        }
        busy
    }

    /// The value of a bus signal of an access of `width` with the faults that are at work.
    pub fn bend(
        &mut self,
        side: CoreSide,
        target: CoreTarget,
        width: Width,
        value: u64,
        (now, retired): (SimTime, u64),
    ) -> u64 {
        let mut value = value;
        let here = |e: &&mut Entry| (e.fault.side, e.fault.target) == (side, target);
        for e in self.list.iter_mut().filter(here) {
            let lanes = match target {
                CoreTarget::Address => u64::MAX,
                _ => width.mask(),
            };
            let mask = e.fault.mask & lanes;
            if mask == 0 || !matches!(e.stage, Stage::Pending | Stage::Stuck) {
                continue;
            }
            if e.stage == Stage::Pending {
                e.stage = Stage::Over;
            }
            let new = apply(e.fault.mode, mask, value);
            if new != value {
                value = new;
                e.began.get_or_insert((now, retired));
            }
        }
        self.count();
        value
    }

    /// The outputs differed at `time`, before the step that follows `retired` instructions.
    pub fn detect(&mut self, time: SimTime, retired: u64, cause: &str) {
        for e in &mut self.list {
            if let (Some((_, start)), None) = (e.began, &e.outcome) {
                e.outcome = Some(CoreFaultOutcome::Detected {
                    time,
                    instructions: retired.saturating_sub(start),
                    cause: cause.into(),
                });
            }
        }
    }
    /// Nothing can show the flips that have begun any more. A fault that sticks stays open.
    pub fn end(&mut self, outcome: &CoreFaultOutcome) {
        let over = |e: &&mut Entry| e.stage == Stage::Over && e.began.is_some();
        for e in self.list.iter_mut().filter(over) {
            e.outcome.get_or_insert_with(|| outcome.clone());
        }
    }

    /// The list for a report. `open` is the outcome of the faults that have begun and are not settled.
    pub fn records(&self, device: &str, open: &CoreFaultOutcome) -> Vec<CoreFaultRecord> {
        let record = |e: &Entry| CoreFaultRecord {
            name: e.name.clone(),
            device: device.into(),
            fault: e.fault,
            time: e.time,
            began: e.began.map(|b| b.0),
            outcome: match (&e.outcome, e.began, e.stage) {
                (Some(o), ..) => o.clone(),
                (None, Some(_), _) => open.clone(),
                // It holds bits that have that value anyway, or was cleared before it began.
                (None, None, Stage::Stuck | Stage::Over) => CoreFaultOutcome::NoEffect,
                (None, None, _) => CoreFaultOutcome::Waiting,
            },
        };
        self.list.iter().map(record).collect()
    }
    /// Whether a fault has begun and its outcome is open.
    pub fn is_open(&self) -> bool {
        (self.list.iter()).any(|e| e.began.is_some() && e.outcome.is_none())
    }
}
