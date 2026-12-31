//! Hardware semaphores (SEMA42) of the MPC5748G: 16 gates with an owner and the two-write gate
//! reset. Source: MPC5748G Reference Manual, chapter 19.
//!
//! A gate accepts only the core that locks it, so the device calls `set_master` with the
//! logical bus master number before each access.
use super::regs::*;
use crate::{Capability, CapabilityStatus::*, Ctx, Peripheral, ResetKind};
use serde::{Deserialize, Serialize};

const GATES: u32 = 16;

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    master: u8,
    /// The first write of the reset sequence and its master.
    armed: Option<u8>,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len() && n.master < 16 && n.armed.is_none_or(|m| m < 16)
    }
}

/// Reference: Req: MCU-008, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Sema42 {
    map: Map,
    st: St,
}

impl Default for Sema42 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sema42 {
    pub fn new() -> Self {
        let map = Map::new(
            vec![
                Reg::new("GATE", 0, 0, 0xF)
                    .size(1)
                    .array(GATES, 1)
                    .write_widths(1),
                Reg::new("RSTGT", 0x40, 0, 0xFFFF).size(2).widths(2),
            ],
            Reserved::Denied,
        );
        Sema42 {
            st: St {
                regs: map.reset_values(),
                master: 0,
                armed: None,
            },
            map,
        }
    }
    /// Logical bus master of the following accesses. Core `n` is master `n`.
    pub fn set_master(&mut self, master: u8) {
        self.st.master = master & 0xF;
    }
}

impl Block for Sema42 {
    block_store!("SEMA42");

    fn view(&self, h: Hit) -> Option<u32> {
        let v = self.val(h.slot);
        Some(match h.reg.name {
            "RSTGT" => v | u32::from(self.st.armed.is_some()) << 12,
            _ => v,
        })
    }
    fn steady(&self, _: Hit) -> bool {
        true
    }
    fn get(&mut self, h: Hit, _ctx: &mut Ctx) -> Result<u32, Fault> {
        Ok(self.view(h).unwrap_or(0))
    }
    fn set(&mut self, h: Hit, data: u32, _lanes: u32, _ctx: &mut Ctx) -> Result<(), Fault> {
        let master = u32::from(self.st.master);
        if h.reg.name == "GATE" {
            let own = master + 1;
            match (self.val(h.slot), data) {
                (0, v) if v == own && own < 16 => self.put(h.slot, own),
                (v, 0) if v == own => self.put(h.slot, 0),
                _ => {}
            }
            return Ok(());
        }
        let mut gate = self.val(h.slot) & 0xFF;
        match (self.st.armed.take(), data >> 8) {
            (Some(m), 0x1D) if m == self.st.master => {
                gate = data & 0xFF;
                for g in (0..GATES).filter(|g| gate >= 64 || *g == gate) {
                    self.put(g as usize, 0);
                }
            }
            (None, 0xE2) => self.st.armed = Some(self.st.master),
            _ => {}
        }
        self.put(h.slot, master << 8 | gate);
        Ok(())
    }
}

impl Peripheral for Sema42 {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, _ctx: &mut Ctx) {
        self.st.regs = self.map.reset_values();
        self.st.armed = None;
    }
    fn capabilities(&self) -> Vec<Capability> {
        vec![
            cap("gates and gate reset", Modeled, "RM 19.2 and 19.3"),
            cap(
                "bus master check",
                Partial,
                "The device must call set_master before each access",
            ),
        ]
    }
}
