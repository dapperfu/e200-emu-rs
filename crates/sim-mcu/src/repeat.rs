//! Recognizes a loop that waits for an event.
use crate::flash_port::Buffers;
use e200_core::Core;

/// The first look at the core comes after this many steps of a run.
const FIRST: u64 = 64;
/// A longer round is not worth its memory.
const LONGEST: usize = 1 << 16;

/// What one round of a loop costs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Round {
    /// Address of each instruction that ran.
    pub path: Vec<u32>,
    pub ticks: u64,
}

struct Anchor {
    core: Core,
    changes: u64,
    buffers: Buffers,
    tick: u64,
}

/// Purpose: Find out that a core does the same thing over and over, so that the rounds up to the
/// next event need no execution.
/// Rationale: Most programs spend most of their time in an idle loop. When all state that a core
/// can see is as it was before, the next round must be equal to the last.
/// Assumptions: Every source of change outside the core adds to `changes`.
/// Constraints: The result is the same as without this search, including counts and time. Looks at
/// steps 64, 128, 256 and so on keep the cost of copies small (algorithm of Brent).
/// Reference: Req: TIME-004, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Default)]
pub struct Search {
    steps: u64,
    anchor: Option<Anchor>,
    /// Set in the second round, which is recorded.
    path: Option<Vec<u32>>,
}

/// State outside the core that decides what an instruction does and how long it takes.
#[derive(Clone, Copy)]
pub struct Outside<'a> {
    pub changes: u64,
    pub buffers: &'a Buffers,
    pub tick: u64,
}

impl Search {
    /// Call before each instruction. The answer is a round that the core is about to repeat.
    #[inline]
    pub fn step(&mut self, core: &Core, now: Outside<'_>) -> Option<Round> {
        self.steps += 1;
        let steps = self.steps;
        if let Some(a) = &self.anchor
            && a.core.cpu.pc == core.cpu.pc
            && let Some(round) = self.compare(core, now)
        {
            return Some(round);
        }
        if let Some(path) = &mut self.path {
            path.push(core.cpu.pc);
            if path.len() > LONGEST {
                (self.path, self.anchor) = (None, None);
            }
        } else if steps >= FIRST && steps.is_power_of_two() {
            self.look(core, now);
        }
        None
    }

    #[cold]
    fn look(&mut self, core: &Core, now: Outside<'_>) {
        self.anchor = core.repeatable().then(|| Anchor {
            core: core.copy(),
            changes: now.changes,
            buffers: now.buffers.clone(),
            tick: now.tick,
        });
    }

    fn compare(&mut self, core: &Core, now: Outside<'_>) -> Option<Round> {
        let a = self.anchor.as_mut()?;
        if a.changes != now.changes {
            (self.anchor, self.path) = (None, None);
            return None;
        }
        if a.buffers != *now.buffers || !a.core.same_state(core) {
            return None;
        }
        let ticks = now.tick - a.tick;
        match self.path.take() {
            Some(path) => {
                self.anchor = None;
                Some(Round { path, ticks })
            }
            None => {
                a.tick = now.tick;
                self.path = Some(Vec::new());
                None
            }
        }
    }
}
