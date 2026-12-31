use crate::model::Model;
use e200_isa::msr;

/// Debug control and status bits.
pub mod dbcr0 {
    pub const IDM: u32 = 1 << 30;
    pub const RST: u32 = 3 << 28;
    pub const ICMP: u32 = 1 << 27;
    pub const BRT: u32 = 1 << 26;
    pub const IRPT: u32 = 1 << 25;
    pub const TRAP: u32 = 1 << 24;
    pub const RET: u32 = 1 << 15;
    pub const CIRPT: u32 = 1 << 6;
    pub const CRET: u32 = 1 << 5;
    pub const FT: u32 = 1;
    /// Events other than address compares that one instruction can raise.
    pub const INSN: u32 = BRT | TRAP | RET | CRET;
}
pub mod dbsr {
    pub const IDE: u32 = 1 << 31;
    pub const UDE: u32 = 1 << 30;
    pub const DEVT1: u32 = 1 << 10;
    pub const DEVT2: u32 = 1 << 9;
    /// Status that never causes an interrupt: MRR, VLES, DAC_OFST and CNT1TRG.
    pub const STATUS: u32 = 3 << 28 | 0x1F;
}

/// The debug registers an address compare reads.
#[derive(Clone, Copy, Debug)]
pub struct Compare<'a> {
    pub model: Model,
    pub msr: u32,
    pub dbcr0: u32,
    /// DBCR1 for IAC1 to IAC4 and DBCR5 for IAC5 to IAC8.
    pub iac_control: [u32; 2],
    pub iac: [&'a [u32]; 2],
    pub dbcr2: u32,
    pub dbcr4: u32,
    pub dac: [u32; 2],
}

impl Compare<'_> {
    /// `control` holds the user and address-space fields in its low four bits.
    fn mode(&self, control: u32, space: u32) -> bool {
        let test = |field: u32, bit: bool| match field & 3 {
            0 => true,
            1 => false,
            f => bit == (f == 3),
        };
        // The cores without an MMU have no address spaces.
        test(control >> 2, self.msr & msr::PR != 0)
            && (self.model == Model::Mpc57xx || test(control, self.msr & space != 0))
    }

    /// DBSR bits of the instruction address compares that hit `pc`.
    ///
    /// Reference: e200z4RM Rev. 0, 11.2.1 and 11.3.3; MPC5748GRM Rev. 7.1, 60.3
    /// Reference: Req: CPU-025, DBG-001, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn instruction(&self, pc: u32) -> u32 {
        let mut status = 0;
        if self.dbcr0 & dbcr0::IDM == 0 {
            return status;
        }
        for (bank, (control, regs)) in self.iac_control.iter().zip(self.iac).enumerate() {
            for (pair, r) in regs.as_chunks::<2>().0.iter().enumerate() {
                let c = control >> (16 - 16 * pair);
                // Fields of one pair: US ER of the first, US ER of the second, mode.
                let (first, second, mode) = (c >> 12 & 15, c >> 8 & 15, c >> 6 & 3);
                let in_range = pc >= r[0] && pc < r[1];
                let hit = match mode {
                    0 => [pc == r[0], pc == r[1]],
                    1 => [pc & r[1] == r[0] & r[1], false],
                    2 => [in_range, false],
                    _ => [!in_range, false],
                };
                for (i, (hit, control)) in hit.into_iter().zip([first, second]).enumerate() {
                    let n = bank * 4 + pair * 2 + i;
                    let enable = 0x8000_0000 >> if n < 4 { 8 + n } else { 13 + n };
                    if hit && self.dbcr0 & enable != 0 && self.mode(control, msr::IS) {
                        status |= match self.model {
                            Model::Mpc57xx => 1 << 23,
                            _ => 0x8000_0000 >> (8 + n.min(3)),
                        };
                    }
                }
            }
        }
        status
    }

    /// DBSR bits of the data address compares that hit an access to `ea`.
    ///
    /// Reference: e200z4RM Rev. 0, 11.2.2 and 11.3.3
    /// Reference: Req: CPU-025, DBG-001, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn data(&self, ea: u32, store: bool) -> u32 {
        if self.dbcr0 & dbcr0::IDM == 0 {
            return 0;
        }
        let [a, b] = self.dac;
        let mask = |field: u32| u32::MAX << (field & 15).min(12);
        let in_range = ea >= a && ea < b;
        let hit = match self.dbcr2 >> 22 & 3 {
            0 => [
                (ea ^ a) & mask(self.dbcr4 >> 12) == 0,
                (ea ^ b) & mask(self.dbcr4 >> 8) == 0,
            ],
            1 => [ea & b == a & b, false],
            2 => [in_range, false],
            _ => [!in_range, false],
        };
        let mut status = 0;
        for (n, hit) in hit.into_iter().enumerate() {
            let enable = self.dbcr0 >> (18 - 2 * n) & if store { 1 } else { 2 };
            let control = self.dbcr2 >> (28 - 4 * n) & 15;
            if hit && enable != 0 && self.mode(control, msr::DS) {
                status |= match self.model {
                    Model::Mpc57xx => 1 << 19 >> u32::from(store),
                    _ => 1 << 19 >> (2 * n as u32 + u32::from(store)),
                };
            }
        }
        status
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Watchpoint {
    pub addr: u32,
    pub len: u32,
    pub load: bool,
    pub store: bool,
}

/// Breakpoints and watchpoints of an attached debugger. They use no guest register, are not
/// part of a snapshot, and only add a stop to a step.
///
/// Reference: Req: DBG-001, DBG-003, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Debugger {
    pub breakpoints: Vec<u32>,
    pub watchpoints: Vec<Watchpoint>,
    /// A breakpoint already reported. The next step runs its instruction.
    pub(crate) passed: Option<u32>,
}

impl Debugger {
    pub(crate) fn breaks_at(&mut self, pc: u32) -> bool {
        if self.passed == Some(pc) || !self.breakpoints.contains(&pc) {
            return false;
        }
        self.passed = Some(pc);
        true
    }
    pub(crate) fn watches(&self, ea: u32, len: u32, store: bool) -> bool {
        let hit = |w: &Watchpoint| {
            (if store { w.store } else { w.load })
                && (ea.wrapping_sub(w.addr) < w.len || w.addr.wrapping_sub(ea) < len)
        };
        self.watchpoints.iter().any(hit)
    }
}
