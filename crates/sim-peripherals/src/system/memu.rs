//! Memory error management unit. Sources: MPC5744P Reference Manual, 7.12.2 and chapter 68;
//! MPC5748G Reference Manual, chapter 75, with two instances of other table sizes.
//!
//! Memory models report ECC events with `report`. `Effect::Trigger` sources, in the order of
//! the FCCU inputs: for the system RAM (0), peripheral RAM (3) and flash (6), the correctable
//! flag, the uncorrectable flag and the overflow flags.
use super::regs::*;
use crate::{Capability, CapabilityStatus::*, Ctx, Peripheral, ResetKind};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryKind {
    SystemRam,
    PeripheralRam,
    Flash,
}

use MemoryKind::{Flash, PeripheralRam, SystemRam};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryError {
    pub kind: MemoryKind,
    /// Error source number, the bit number in the overflow registers.
    pub source: u8,
    pub addr: u32,
    pub corrected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemuConfig {
    /// Entries of the correctable error tables: system RAM, peripheral RAM and flash.
    pub correctable: [u32; 3],
    /// Overflow registers of the system RAM.
    pub overflow: u32,
    pub flash: bool,
}

impl MemuConfig {
    /// Also MEMU_0 of the MPC5748G.
    pub const MPC5744P: Self = MemuConfig {
        correctable: [10, 2, 20],
        overflow: 3,
        flash: true,
    };
    pub const MPC5748G_1: Self = MemuConfig {
        correctable: [3, 1, 0],
        overflow: 1,
        flash: false,
    };
}

const VLD: u32 = 1 << 31;
const FLAG: usize = 1;
const DEBUG: usize = 2;

/// Flag bits within the byte of a memory kind: CE, UCE, CEO, UCO, EBO.
const CE: u32 = 16;
const UCE: u32 = 8;
const CEO: u32 = 4;
const UCO: u32 = 2;
const EBO: u32 = 1;

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    signals: Signals,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len()
    }
}

/// Reference: Req: MEM-012, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Memu {
    cfg: MemuConfig,
    map: Map,
    st: St,
}

/// Register names of a kind: correctable and uncorrectable status and address, overflow.
fn names(kind: MemoryKind) -> [&'static str; 5] {
    match kind {
        SystemRam => [
            "SR_CERR_STS",
            "SR_CERR_ADDR",
            "SR_UNCERR_STS",
            "SR_UNCERR_ADDR",
            "SR_OFLW",
        ],
        PeripheralRam => [
            "PR_CERR_STS",
            "PR_CERR_ADDR",
            "PR_UNCERR_STS",
            "PR_UNCERR_ADDR",
            "PR_OFLW",
        ],
        Flash => [
            "F_CERR_STS",
            "F_CERR_ADDR",
            "F_UNCERR_STS",
            "F_UNCERR_ADDR",
            "F_OFLW",
        ],
    }
}

fn shift(kind: MemoryKind) -> u32 {
    match kind {
        SystemRam => 0,
        Flash => 8,
        PeripheralRam => 16,
    }
}

impl Memu {
    pub fn new(cfg: MemuConfig) -> Self {
        let mut flags = 0x001F_001F;
        // Base offsets of the tables, and overflow registers. The registers of the uncorrectable
        // errors follow the last entry: MPC5748GRM Rev. 7.1, Tables 75-10 and 75-11.
        let mut kinds = vec![(SystemRam, 0x20, cfg.overflow), (PeripheralRam, 0x620, 1)];
        if cfg.flash {
            flags |= 0x1F00;
            kinds.push((Flash, 0xC20, 1));
        }
        let mut regs = vec![
            Reg::new("CTRL", 0, 0, 0),
            Reg::w1c("ERR_FLAG", 4, 0, flags),
            Reg::new("DEBUG", 0xC, 0, flags),
        ];
        if !cfg.flash {
            // MPC5748GRM Rev. 7.1, 75.1.7: these reserved words give no bus error.
            regs.push(Reg::new("RESERVED", 0xC20, 0, 0).array(5, 4));
        }
        for (kind, base, overflow) in kinds {
            let [cs, ca, us, ua, o] = names(kind);
            let n = cfg.correctable[kind as usize];
            let end = base + 8 * n;
            regs.extend([
                Reg::new(cs, base, 0, VLD | 0xFF).array(n, 8),
                Reg::new(ca, base + 4, 0, u32::MAX).array(n, 8),
                Reg::new(us, end, 0, VLD),
                Reg::new(ua, end + 4, 0, u32::MAX),
                Reg::w1c(o, end + 8, 0, u32::MAX).array(overflow, 4),
            ]);
        }
        let map = Map::new(regs, Reserved::Denied);
        Memu {
            cfg,
            st: St {
                regs: map.reset_values(),
                signals: Signals::default(),
            },
            map,
        }
    }

    /// Purpose: Take an ECC event of a memory into the reporting tables.
    /// Constraints: A known address is dropped, and a full table sets the overflow flag and the
    /// bit of the source.
    /// Reference: MPC5744PRM Rev. 6, 7.12.2 and 68.6.5; MPC5748GRM Rev. 7.1, chapter 75
    /// Reference: Req: MEM-012, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn report(&mut self, e: MemoryError, ctx: &mut Ctx) {
        if e.kind == Flash && !self.cfg.flash {
            return;
        }
        let [cs, ca, us, ua, overflow] = names(e.kind).map(|n| self.map.slot(n));
        let (status, address, n, flag, full) = match e.corrected {
            true => (cs, ca, self.cfg.correctable[e.kind as usize], CE, CEO),
            false => (us, ua, 1, UCE, UCO),
        };
        let n = n as usize;
        let valid = |m: &Self, i: usize| m.val(status + i) & VLD != 0;
        if (0..n).any(|i| valid(self, i) && self.val(address + i) == e.addr) {
            return;
        }
        let flag = if let Some(i) = (0..n).find(|i| !valid(self, *i)) {
            // BAD_BIT names a bit only for the memory self-test. An entry for an uncorrectable
            // error has no such field.
            self.put(status + i, VLD | if e.corrected { 0xFF } else { 0 });
            self.put(address + i, e.addr);
            flag
        } else {
            let slot = overflow + usize::from(e.source / 32);
            let bit = 1 << (31 - e.source % 32);
            self.put(slot, self.val(slot) | bit);
            full
        };
        self.raise(flag << shift(e.kind), ctx);
    }
    fn raise(&mut self, flags: u32, ctx: &mut Ctx) {
        self.put(FLAG, self.val(FLAG) | flags);
        self.update(ctx);
    }
    fn update(&mut self, ctx: &mut Ctx) {
        let v = self.val(FLAG);
        for (first, kind) in (0..).step_by(3).zip([SystemRam, PeripheralRam, Flash]) {
            let flags = v >> shift(kind);
            for (i, mask) in (0..).zip([CE, UCE, CEO | UCO | EBO]) {
                self.st.signals.set(first + i, flags & mask != 0, ctx);
            }
        }
    }
}

impl Block for Memu {
    block_store!("MEMU");

    fn set(&mut self, h: Hit, data: u32, lanes: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        self.store(h, data, lanes);
        let data = data & lanes;
        let flags = match h.reg.name {
            "CTRL" => {
                if data & 0x8000 != 0 {
                    self.put(FLAG, 0);
                    for kind in [SystemRam, PeripheralRam, Flash] {
                        let first = self.map.slot(names(kind)[4]);
                        let n = if kind == SystemRam {
                            self.cfg.overflow as usize
                        } else {
                            1
                        };
                        (0..n).for_each(|i| self.put(first.saturating_add(i), 0));
                    }
                }
                0
            }
            // A software entry reports like an error.
            "SR_CERR_STS" if data & VLD != 0 => CE,
            "SR_UNCERR_STS" if data & VLD != 0 => UCE,
            "F_CERR_STS" if data & VLD != 0 => CE << 8,
            "F_UNCERR_STS" if data & VLD != 0 => UCE << 8,
            "PR_CERR_STS" if data & VLD != 0 => CE << 16,
            "PR_UNCERR_STS" if data & VLD != 0 => UCE << 16,
            _ => 0,
        };
        // A forced flag stays until software clears it after the force.
        self.raise(flags | self.val(DEBUG), ctx);
        Ok(())
    }
}

impl Peripheral for Memu {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        self.st.regs = self.map.reset_values();
        self.update(ctx);
    }
    fn capabilities(&self) -> Vec<Capability> {
        vec![
            cap("reporting tables, flags and overflow", Modeled, "RM 68.7"),
            cap(
                "error buffer",
                Unsupported,
                "Reports are processed one at a time, so EBO is set only by DEBUG",
            ),
            cap("MBIST reports", Unsupported, "RM 68.4"),
            cap(
                "ECC errors of peripheral memories",
                Unsupported,
                "No peripheral model has memory cells that can fail. Only software sets these flags",
            ),
        ]
    }
}
