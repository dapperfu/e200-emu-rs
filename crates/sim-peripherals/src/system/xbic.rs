//! Crossbar integrity checker. Source: MPC5744P Reference Manual Rev. 6, chapter 18, with the
//! ports of 7.4.2 and of Addendum Rev. 2, 2.4.1.
//!
//! The simulated crossbar passes each transfer unchanged, so the only errors are those that the
//! program injects. The device calls `observe` for each transfer while `injects` is true.
use super::regs::*;
use crate::{Capability, CapabilityStatus::*, Ctx, Effect, Peripheral, ResetKind};
use serde::{Deserialize, Serialize};

/// Trigger output: a pulse for each transfer with an error.
pub const ERROR: u16 = 0;

const MCR: usize = 0;
const EIR: usize = 1;
const ESR: usize = 2;
const EAR: usize = 3;

const EIE: u32 = 1 << 31;
const VLD: u32 = 1 << 31;
/// Slave port, master and syndrome, at the same place in EIR and ESR.
const TARGET: u32 = 0x7FFF;

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len()
    }
}

/// Purpose: Let firmware test its reaction to a crossbar error with the injection registers.
/// Assumptions: EAR holds the last transfer with an error, as its field description and the note
/// in 18.5.4 say; the first sentence of that section says the first one. Enables of ports that a
/// device does not have can be written and do nothing. The error signal is a pulse.
/// Constraints: The data phase flags of ESR stay 0, because no register injects such an error.
/// Reference: Req: MCU-008, MCU-031, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Xbic {
    map: Map,
    st: St,
    user: bool,
}

impl Default for Xbic {
    fn default() -> Self {
        Self::new()
    }
}

impl Xbic {
    pub fn new() -> Self {
        let regs = vec![
            Reg::new("MCR", 0, 0xFFFF_0000, 0xFFFF_0000),
            Reg::new("EIR", 4, 0, EIE | TARGET),
            Reg::ro("ESR", 8, 0).write_widths(0),
            Reg::ro("EAR", 12, 0).write_widths(0),
        ];
        let map = Map::new(regs, Reserved::Denied).word_only();
        Xbic {
            st: St {
                regs: map.reset_values(),
            },
            map,
            user: false,
        }
    }

    /// Tells who makes the next register access. User mode gets a bus error.
    pub fn set_supervisor(&mut self, supervisor: bool) {
        self.user = !supervisor;
    }

    /// Whether a transfer can have an error now.
    pub fn injects(&self) -> bool {
        let eir = self.st.regs[EIR];
        let slave = eir >> 12 & 7;
        eir & EIE != 0 && eir & 0xFF != 0 && self.st.regs[MCR] << slave & 1 << 31 != 0
    }

    /// Checks one transfer. Returns whether it has an error.
    pub fn observe(&mut self, slave: u8, master: u8, addr: u32, ctx: &mut Ctx) -> bool {
        let target = self.st.regs[EIR] & TARGET;
        let this = u32::from(slave) << 4 | u32::from(master);
        if !self.injects() || target >> 8 != this {
            return false;
        }
        self.st.regs[ESR] = VLD | target;
        self.st.regs[EAR] = addr;
        for level in [true, false] {
            ctx.push(Effect::Trigger {
                source: ERROR,
                level,
            });
        }
        true
    }
}

impl Block for Xbic {
    block_store!("XBIC");

    fn get(&mut self, h: Hit, _ctx: &mut Ctx) -> Result<u32, Fault> {
        if self.user {
            return Err(Fault::Denied);
        }
        Ok(self.val(h.slot))
    }
    fn set(&mut self, h: Hit, data: u32, lanes: u32, _ctx: &mut Ctx) -> Result<(), Fault> {
        if self.user {
            return Err(Fault::Denied);
        }
        self.store(h, data, lanes);
        Ok(())
    }
}

impl Peripheral for Xbic {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, _ctx: &mut Ctx) {
        self.st.regs = self.map.reset_values();
    }
    fn capabilities(&self) -> Vec<Capability> {
        vec![
            cap(
                "error injection, syndrome and address capture",
                Modeled,
                "RM 18.6",
            ),
            cap(
                "transfers of the core",
                Partial,
                "Each access of the program counts as one transfer. Caches and line buffers, which would hide accesses from the crossbar, are not considered",
            ),
            cap(
                "errors without injection",
                Unsupported,
                "The simulated crossbar makes none, and no stimulus creates one",
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use e200_memory::{BusErrorKind, Width};
    use sim_kernel::SimTime;

    fn ctx() -> Ctx {
        Ctx::new(SimTime::ZERO)
    }
    fn read(x: &mut Xbic, offset: u32) -> u32 {
        x.read(offset, Width::Word, &mut ctx()).unwrap()
    }
    fn write(x: &mut Xbic, offset: u32, v: u32) {
        x.write(offset, Width::Word, v, &mut ctx()).unwrap();
    }

    /// Verifies MCU-008. RM 18.5: reset values, writable bits and error terminations.
    #[test]
    fn registers() {
        let mut x = Xbic::new();
        assert_eq!(
            [0, 4, 8, 12].map(|o| read(&mut x, o)),
            [0xFFFF_0000, 0, 0, 0]
        );
        write(&mut x, 0, 0x2020_FFFF);
        write(&mut x, 4, u32::MAX);
        assert_eq!([0, 4].map(|o| read(&mut x, o)), [0x2020_0000, 0x8000_7FFF]);
        let denied = |r: Result<u32, e200_memory::BusError>| {
            assert_eq!(r.map_err(|e| e.kind), Err(BusErrorKind::Denied));
        };
        denied(x.read(16, Width::Word, &mut ctx()));
        denied(x.read(0, Width::Half, &mut ctx()));
        denied(x.write(0, Width::Byte, 0, &mut ctx()).map(|()| 0));
        for offset in [8, 12] {
            denied(x.write(offset, Width::Word, 0, &mut ctx()).map(|()| 0));
        }
        x.set_supervisor(false);
        denied(x.read(0, Width::Word, &mut ctx()));
        denied(x.write(4, Width::Word, 0, &mut ctx()).map(|()| 0));
        x.set_supervisor(true);
        assert_eq!(read(&mut x, 4), 0x8000_7FFF);
    }

    /// Verifies MCU-031. RM 18.5.2 and 18.6: only the selected slave port and master get the
    /// error, as long as EIE and the enable of the slave port are set and the syndrome is not 0.
    #[test]
    fn only_the_target_gets_an_error() {
        let mut x = Xbic::new();
        let mut c = ctx();
        write(&mut x, 4, 0x0000_220F);
        assert!(!x.observe(2, 2, 0x4000_0000, &mut c), "EIE = 0");
        write(&mut x, 4, 0x8000_220F);
        assert!(!x.observe(0, 2, 0x4000_0000, &mut c), "another slave");
        assert!(!x.observe(2, 0, 0x4000_0000, &mut c), "another master");
        write(&mut x, 0, 0xDFFF_0000);
        assert!(!x.observe(2, 2, 0x4000_0000, &mut c), "SE2 = 0");
        write(&mut x, 0, 0x2000_0000);
        write(&mut x, 4, 0x8000_2200);
        assert!(!x.observe(2, 2, 0x4000_0000, &mut c), "syndrome 0");
        assert_eq!([8, 12].map(|o| read(&mut x, o)), [0, 0]);
        assert!(c.into_effects().is_empty());

        let mut c = ctx();
        write(&mut x, 4, 0x8000_220F);
        assert!(x.observe(2, 2, 0x4000_0000, &mut c));
        assert!(x.observe(2, 2, 0x4000_1000, &mut c), "every later one too");
        assert_eq!([8, 12].map(|o| read(&mut x, o)), [0x8000_220F, 0x4000_1000]);
        assert_eq!(c.into_effects().len(), 4);
        // Clearing EIE ends the injection and keeps the record until a reset.
        write(&mut x, 4, 0);
        assert!(!x.injects());
        assert_eq!(read(&mut x, 8), 0x8000_220F);
        x.reset(ResetKind::Functional, &mut ctx());
        assert_eq!(
            [0, 4, 8, 12].map(|o| read(&mut x, o)),
            [0xFFFF_0000, 0, 0, 0]
        );
    }
}
