//! Recognizes a loop that waits for an event.
use crate::count::{self, Count};
use crate::flash_port::Buffers;
use e200_core::Core;

/// The first look at the core comes after this many steps without a change outside it.
const FIRST: u64 = 16;
/// A loop that counts is looked for once in this many steps.
const TRIAL: u64 = 256;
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
    /// It counts in memory, and stays in this loop for a number of rounds. The number here is the
    /// position of the next instruction in the round.
    Counts(Round, Count, usize),
}

/// A round that may be one of a counting loop.
struct Trial {
    path: Vec<u32>,
    tick: u64,
    buffers: Buffers,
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
/// Purpose: Tell two kinds of loops which changes end them.
/// Rationale: The cores of an example count at the same time. Each writes its own word, and that must
/// not end the loops of the others.
/// Assumptions: A counting loop depends on its words, its code and the registers that it polls only.
/// Reference: Req: TIME-004, IMPL-011, plans/20261231_111250_simulation-speed.md
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// Every change outside the cores.
    pub changes: u64,
    /// The changes that may matter to a counting loop.
    pub concerns: u64,
}

#[derive(Default)]
pub struct Search {
    steps: u64,
    seen: Seen,
    phase: Phase,
    /// Steps in all.
    age: u64,
    trial: Option<Trial>,
}

/// State outside the core that decides what an instruction does and how long it takes.
pub struct Outside<'a> {
    pub seen: Seen,
    pub buffers: &'a Buffers,
    pub tick: u64,
    /// The steady register reads of the core since they were last taken.
    pub polls: &'a mut Vec<(usize, u32)>,
    /// Core and address of each word that a counting loop has for itself.
    pub private: &'a mut Vec<(u8, u32)>,
}

/// What a step of the search found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    Nothing,
    /// The core is in a known loop.
    Loop,
    /// The core did this round, in so many ticks, and is back at its first instruction.
    Path(Vec<u32>, u64),
}

impl Search {
    /// The loop that counts, if the core is in one.
    pub fn count(&self, seen: Seen) -> Option<&Count> {
        match &self.phase {
            Phase::Counts(_, count, _) if self.seen.concerns == seen.concerns => Some(count),
            _ => None,
        }
    }
    pub fn set_count(&mut self, path: Vec<u32>, ticks: u64, count: Count) {
        let polls = count.polls.clone();
        self.phase = Phase::Counts(Round { path, ticks, polls }, count, 0);
    }
    /// Another core begins to change words without a notice. A loop that is not known to leave them
    /// alone has to be found again.
    pub fn doubt(&mut self) {
        if !matches!(self.phase, Phase::Counts(..)) {
            self.phase = Phase::Watch;
            self.steps = 0;
        }
    }
    /// Another master may have used the flash buffers, or the clock is a new one.
    pub fn stop_trial(&mut self) {
        self.trial = None;
    }

    /// Follows a possible round of a counting loop.
    #[inline]
    fn try_round(&mut self, n: usize, pc: u32, now: &Outside<'_>) -> Option<(Vec<u32>, u64)> {
        self.age += 1;
        if !matches!(self.phase, Phase::Watch) {
            // A state that may come back is the better sign.
            self.trial = None;
            return None;
        }
        let Some(t) = &mut self.trial else {
            if self.age.is_multiple_of(TRIAL) {
                self.trial = Some(Trial {
                    path: vec![pc],
                    tick: now.tick,
                    buffers: now.buffers.clone(),
                });
            }
            return None;
        };
        if t.path.first() != Some(&pc) {
            t.path.push(pc);
            if t.path.len() > count::LONGEST {
                self.trial = None;
            }
            return None;
        }
        let t = self.trial.take()?;
        let same = t.buffers.same_for(now.buffers, n);
        same.then(|| (t.path, now.tick - t.tick))
    }

    /// The loop that the core at `pc` is in, unless something changed.
    pub fn round(&self, seen: Seen, pc: u32) -> Option<&Round> {
        match &self.phase {
            Phase::Known(round) if self.seen == seen => Some(round),
            Phase::Counts(round, _, at) if self.seen.concerns == seen.concerns => {
                (round.path.get(*at) == Some(&pc)).then_some(round)
            }
            _ => None,
        }
    }

    /// Call before each instruction of core number `n`.
    #[inline]
    pub fn step(&mut self, n: usize, core: &Core, now: Outside<'_>) -> Found {
        if self.seen != now.seen {
            let counts = matches!(self.phase, Phase::Counts(..));
            if !counts || self.seen.concerns != now.seen.concerns {
                if counts {
                    now.private.retain(|p| usize::from(p.0) != n);
                }
                self.steps = 0;
                self.phase = Phase::Watch;
                now.polls.clear();
            }
            self.seen = now.seen;
        }
        self.steps += 1;
        if let Some((path, ticks)) = self.try_round(n, core.cpu.pc, &now) {
            return Found::Path(path, ticks);
        }
        match &mut self.phase {
            Phase::Known(_) => {
                now.polls.clear();
                return Found::Nothing;
            }
            Phase::Counts(round, _, at) => {
                now.polls.clear();
                if round.path.get(*at) == Some(&core.cpu.pc) {
                    *at = (*at + 1) % round.path.len();
                } else {
                    // The count is at its end.
                    now.private.retain(|p| usize::from(p.0) != n);
                    self.phase = Phase::Watch;
                    self.steps = 0;
                }
                return Found::Nothing;
            }
            Phase::Anchored(a) | Phase::Record(a, _)
                if a.core.cpu.pc == core.cpu.pc
                    && a.buffers.same_for(now.buffers, n)
                    && a.core.same_state(core) =>
            {
                return self.returned(core, now);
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
        Found::Nothing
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
    fn returned(&mut self, core: &Core, now: Outside<'_>) -> Found {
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
        match self.phase {
            Phase::Known(_) => Found::Loop,
            _ => Found::Nothing,
        }
    }
}
