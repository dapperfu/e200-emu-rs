//! Recognizes a loop that waits for an event.
use crate::flash_port::Buffers;
use e200_core::Core;

/// The first look at the core comes after this many steps without a change outside it.
const FIRST: u64 = 16;
/// A longer round is not worth its memory.
const LONGEST: usize = 1 << 16;

/// What one round of a loop does and costs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Round {
    /// Address of each instruction that ran.
    pub path: Vec<u32>,
    pub ticks: u64,
    /// Slot and offset of each register that was read.
    pub polls: Vec<(usize, u32)>,
}

struct Anchor {
    core: Core,
    buffers: Buffers,
    tick: u64,
}

#[derive(Default)]
enum Phase {
    #[default]
    Watch,
    /// The core may come back to this state.
    Anchored(Box<Anchor>),
    /// It did, and does the next round.
    Record(Box<Anchor>, Vec<u32>),
    /// It did again. From now on it stays in this loop.
    Known(Round),
}

/// Purpose: Find out that a core does the same thing over and over, so that the rounds up to the
/// next event need no execution.
/// Rationale: Most programs spend most of their time in an idle loop. When all state that a core
/// can see is as it was before, the next round must be equal to the last. A loop stays known over
/// events that do not reach it, because some programs have an event every few hundred instructions.
/// Assumptions: Every source of change outside the core adds to `changes`.
/// Constraints: The result is the same as without this search, including counts and time. Looks at
/// steps 16, 32, 64 and so on keep the cost of copies small (algorithm of Brent).
/// Reference: Req: TIME-004, plans/20261231_111250_simulation-speed.md
#[derive(Default)]
pub struct Search {
    steps: u64,
    changes: u64,
    phase: Phase,
}

/// State outside the core that decides what an instruction does and how long it takes.
pub struct Outside<'a> {
    pub changes: u64,
    pub buffers: &'a Buffers,
    pub tick: u64,
    /// The steady register reads of the core since they were last taken.
    pub polls: &'a mut Vec<(usize, u32)>,
}

impl Search {
    /// The loop that the core is in, unless something changed.
    pub fn round(&self, changes: u64) -> Option<&Round> {
        match &self.phase {
            Phase::Known(round) if self.changes == changes => Some(round),
            _ => None,
        }
    }

    /// Call before each instruction of core number `n`. True when a loop was found just now.
    #[inline]
    pub fn step(&mut self, n: usize, core: &Core, now: Outside<'_>) -> bool {
        if self.changes != now.changes {
            self.changes = now.changes;
            self.steps = 0;
            self.phase = Phase::Watch;
            now.polls.clear();
        }
        self.steps += 1;
        match &mut self.phase {
            Phase::Known(_) => {
                now.polls.clear();
                return false;
            }
            Phase::Anchored(a) | Phase::Record(a, _) if a.core.cpu.pc == core.cpu.pc => {
                if a.buffers.same_for(now.buffers, n) && a.core.same_state(core) {
                    return self.returned(core, now);
                }
            }
            _ => {}
        }
        if let Phase::Record(_, path) = &mut self.phase {
            path.push(core.cpu.pc);
            if path.len() > LONGEST {
                self.phase = Phase::Watch;
            }
        } else if self.steps >= FIRST && self.steps.is_power_of_two() {
            self.look(core, now);
        }
        false
    }

    #[cold]
    fn look(&mut self, core: &Core, now: Outside<'_>) {
        now.polls.clear();
        self.phase = Phase::Watch;
        if core.repeatable() {
            self.phase = Phase::Anchored(Box::new(Anchor {
                core: core.copy(),
                buffers: now.buffers.clone(),
                tick: now.tick,
            }));
        }
    }

    #[cold]
    fn returned(&mut self, core: &Core, now: Outside<'_>) -> bool {
        let polls = std::mem::take(now.polls);
        self.phase = match std::mem::take(&mut self.phase) {
            Phase::Anchored(mut a) => {
                a.tick = now.tick;
                Phase::Record(a, vec![core.cpu.pc])
            }
            Phase::Record(a, path) => Phase::Known(Round {
                path,
                ticks: now.tick - a.tick,
                polls,
            }),
            other => other,
        };
        matches!(self.phase, Phase::Known(_))
    }
}
