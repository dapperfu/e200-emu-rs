//! Execution counts by address.
use e200_core::Taken;
use serde::{Deserialize, Serialize};
use sim_kernel::{SimTime, TickClock};
use sim_mcu::Observer;
use std::collections::BTreeMap;

/// Halfwords in a page of counters.
const PAGE: usize = 2048;

/// Purpose: Count executed instructions cheaply enough to be always on.
/// Rationale: The instruction form is looked up only when someone asks for the coverage.
/// Constraints: Code that RAM no longer holds at that time is counted by what is there instead.
/// Reference: Req: SCN-021, SCN-022, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hits {
    pages: BTreeMap<(u8, u32), usize>,
    counts: Vec<Vec<u64>>,
    /// The page used last.
    last: Option<((u8, u32), usize)>,
}

impl Hits {
    fn count(&mut self, core: u8, pc: u32, times: u64) {
        let key = (core, pc >> 12);
        let page = match self.last {
            Some((k, page)) if k == key => page,
            _ => {
                let page = *self.pages.entry(key).or_insert_with(|| {
                    self.counts.push(vec![0; PAGE]);
                    self.counts.len() - 1
                });
                self.last = Some((key, page));
                page
            }
        };
        self.counts[page][pc as usize >> 1 & (PAGE - 1)] += times;
    }
    /// Core, address and count of every executed instruction.
    pub fn iter(&self) -> impl Iterator<Item = (u8, u32, u64)> + '_ {
        self.pages.iter().flat_map(|(&(core, page), &i)| {
            let used = self.counts[i].iter().enumerate().filter(|c| *c.1 > 0);
            used.map(move |(n, count)| (core, page << 12 | (n as u32) << 1, *count))
        })
    }
}

/// Collects what one run of a core reports.
pub struct Probe<'a> {
    pub hits: &'a mut Hits,
    /// Filled when the trace asks for interrupts.
    pub taken: Option<Vec<(Taken, SimTime)>>,
}

impl Observer for Probe<'_> {
    fn instruction(&mut self, core: u8, pc: u32, _: &TickClock, _: u64) {
        self.hits.count(core, pc, 1);
    }
    fn repeat(&mut self, core: u8, path: &[u32], times: u64) {
        for pc in path {
            self.hits.count(core, *pc, times);
        }
    }
    fn interrupt(&mut self, _: u8, taken: &Taken, time: SimTime) {
        if let Some(t) = &mut self.taken {
            t.push((*taken, time));
        }
    }
}
