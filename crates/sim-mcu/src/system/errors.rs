//! What a memory error does: data for the master, MEMU, flash controller and machine check
//! output.
//!
//! The master that reads a doubleword checks it. It corrects one wrong bit and gets a bus error
//! for two, and either way it reports to the MEMU. A write below 64 bits is read, corrected and
//! written back by the RAM controller, which reports for itself.
//!
//! Assumptions, because the manuals do not decide them:
//! - The check in the cores is on. `E2ECTL0` can turn it off, but the core model has no such
//!   register, and a program that uses it stops as unsupported.
//! - An entry holds the address of the doubleword as the master gave it.
//! - A MEMU without a clock misses the error.
//!
//! Sources: MPC5744PRM Rev. 6, 7.12.2, Table 7-31, 30.5.1.1 and 31.5.10; MPC5748GRM Rev. 7.1,
//! 16.1.1, 73.6.12 and 75.1
use super::System;
use crate::definition::MemoryKind;
use crate::layout::{Slot, is_p, slot};
use crate::unit::Block;
use e200_memory::{Access, BusErrorKind, Ecc, MasterId, Memory, Width};
use sim_peripherals::Ctx;
use sim_peripherals::system::memu;

/// The doublewords of an access that are not clean. An access touches at most two.
pub(super) type Errors = [Option<(u32, Ecc)>; 2];

pub(super) fn errors(m: &Memory, addr: u32, width: Width) -> Errors {
    let first = addr & !7;
    let last = (addr + (width.bytes() - 1)) & !7;
    let look = |a| (a, m.ecc(a, Width::Double));
    let second = (last != first).then(|| look(last));
    [Some(look(first)), second].map(|e| e.filter(|e| e.1 != Ecc::Clean))
}

/// Who reads or writes, as far as the MEMU tells them apart.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reader {
    Core { id: u8, fetch: bool },
    Dma,
    Ethernet,
}

impl System {
    fn reader(&self, master: MasterId, access: Access) -> Reader {
        let fetch = access == Access::Fetch;
        let mut cores = self.device.silicon.core.iter().filter(|c| c.programmable);
        match master.0 {
            id if cores.any(|c| c.id == id) => Reader::Core { id, fetch },
            2 | 4 => Reader::Dma,
            _ => Reader::Ethernet,
        }
    }

    /// Purpose: Name the MEMU and the error source number for an error that a master found in
    /// data from the system bus.
    /// Constraints: The MPC5744P has no source for its Ethernet controller.
    /// Reference: MPC5744PRM Rev. 6, Table 7-31; MPC5748GRM Rev. 7.1, 75.1.4 and 75.1.5
    /// Reference: Req: MEM-012, plans/20261230_215228_e200-sim-parallel-build.md
    fn bus_source(&self, by: Reader) -> Option<(&'static str, u8)> {
        Some(match (is_p(&self.device), by) {
            (true, Reader::Core { fetch: true, .. }) => ("MEMU", 3),
            (true, Reader::Core { .. }) => ("MEMU", 4),
            (true, Reader::Dma) => ("MEMU", 9),
            (true, Reader::Ethernet) => return None,
            (false, Reader::Core { id: 2, fetch }) => ("MEMU_1", u8::from(!fetch)),
            (false, Reader::Core { id, fetch }) => ("MEMU_0", 2 + 4 * id + u8::from(!fetch)),
            (false, Reader::Dma) => ("MEMU_0", 8),
            (false, Reader::Ethernet) => ("MEMU_0", 10),
        })
    }
    /// The same for a RAM access. Partial writes are found by the controller of the RAM.
    fn ram_source(&self, addr: u32, by: Reader, access: Access) -> Option<(&'static str, u8)> {
        let p = is_p(&self.device);
        let memory = self.device.memory_at(addr);
        if memory.is_some_and(|m| m.kind == MemoryKind::LocalData) {
            return match by {
                Reader::Core { .. } => Some(("MEMU", 0)),
                _ => Some(("MEMU", 11)),
            };
        }
        match (p, access, memory.map(|m| m.name.as_str())) {
            (true, Access::Write, _) => Some(("MEMU", 5)),
            (false, Access::Write, Some("SRAM_0")) => Some(("MEMU_1", 2)),
            (false, Access::Write, Some("SRAM_1")) => Some(("MEMU_0", 16)),
            (false, Access::Write, Some("SRAM_2")) => Some(("MEMU_0", 17)),
            (false, Access::Write, _) => None,
            _ => self.bus_source(by),
        }
    }
    /// Port of the flash controller that serves a master.
    ///
    /// Reference: MPC5748GRM Rev. 7.1, Table 16-1
    fn flash_source(&self, by: Reader) -> (&'static str, u8) {
        if is_p(&self.device) {
            return ("MEMU", 0);
        }
        let port = match by {
            Reader::Core { id: 0, fetch } => u8::from(!fetch),
            Reader::Core { id: 1, fetch } => u8::from(fetch),
            _ => 2,
        };
        ("MEMU_0", port)
    }

    fn report(&mut self, to: Option<(&str, u8)>, kind: memu::MemoryKind, addr: u32, ecc: Ecc) {
        let Some((name, source)) = to else {
            return self.fail(format!(
                "ECC error at 0x{addr:08X}: the manual names no error source for this master"
            ));
        };
        let Some(slot) = slot(&self.device, name) else {
            return;
        };
        if self.st.gated[slot] {
            return;
        }
        let mut ctx = Ctx::new(self.now());
        if let Some(Block::Memu(m)) = self.units[slot].block_mut() {
            let corrected = ecc == Ecc::Corrected;
            let error = memu::MemoryError {
                kind,
                source,
                addr,
                corrected,
            };
            m.report(error, &mut ctx);
        }
        self.queue(slot, ctx);
    }
    pub(super) fn queue(&mut self, slot: Slot, ctx: Ctx) {
        let effects = ctx.into_effects().into_iter().rev();
        self.stack.extend(effects.map(|e| (slot, e)));
    }

    /// Purpose: Report the errors that a RAM access found.
    /// Reference: MPC5744PRM Rev. 6, 7.12.2.1 and 30.5.1.1
    /// Reference: Req: MEM-012, plans/20261230_215228_e200-sim-parallel-build.md
    #[cold]
    pub(super) fn ram_errors(&mut self, found: Errors, access: Access, master: MasterId) {
        // A loop that reads a faulty cell is not idle: each round reports again.
        self.interfere();
        let by = self.reader(master, access);
        for (addr, ecc) in found.into_iter().flatten() {
            let source = self.ram_source(addr, by, access);
            self.report(source, memu::MemoryKind::SystemRam, addr, ecc);
        }
    }

    /// Purpose: Report the errors that a flash read found, and give what the master gets.
    /// Rationale: The flash controller reports for itself and passes wrong data of the code
    /// flash on with its check bits, so the master finds the uncorrectable error once more. For
    /// data flash it sends a fixed pattern with good check bits instead.
    /// Constraints: The MPC5744P does not tell the MEMU about data flash.
    /// Reference: MPC5744PRM Rev. 6, 7.12.2.2 and 31.5.10; MPC5748GRM Rev. 7.1, 73.6.12 and 75.1.4
    /// Reference: Req: MEM-012, plans/20261230_215228_e200-sim-parallel-build.md
    #[cold]
    pub(super) fn flash_errors(
        &mut self,
        addr: u32,
        target: u32,
        width: Width,
        access: Access,
        master: MasterId,
    ) -> Result<u64, BusErrorKind> {
        let by = self.reader(master, access);
        let p = is_p(&self.device);
        let memory = self.device.memory_at(addr);
        let data_flash = memory.is_some_and(|m| m.kind == MemoryKind::DataFlash);
        let Some(Block::Flash(f)) = self.units[self.flash].block_mut() else {
            return Err(BusErrorKind::Unmapped);
        };
        let region = f.array().0.iter().find(|m| m.contains(target, 1));
        let found = region.map_or([None; 2], |m| errors(m, target, width));
        let result = f.array().read(target, width);
        for (a, ecc) in found.into_iter().flatten() {
            f.report_ecc(a, ecc == Ecc::Corrected);
        }
        for (a, ecc) in found.into_iter().flatten() {
            let a = a + (addr - target);
            if !(p && data_flash) {
                let source = self.flash_source(by);
                self.report(Some(source), memu::MemoryKind::Flash, a, ecc);
            }
            if ecc == Ecc::Uncorrectable && !data_flash {
                let source = self.bus_source(by);
                self.report(source, memu::MemoryKind::SystemRam, a, ecc);
            }
        }
        if data_flash && result == Err(BusErrorKind::DataError) {
            let word: u32 = if p { u32::MAX } else { 0x1555_1555 };
            let bytes = word.to_be_bytes();
            let byte = |i| u64::from(bytes[(target.wrapping_add(i) & 3) as usize]);
            return Ok((0..width.bytes()).fold(0, |v, i| v << 8 | byte(i)));
        }
        result
    }

    /// Purpose: Give memory cells a fault of one or two wrong bits in one doubleword.
    /// Rationale: The fault is in the cells. Guest contents and registers change only through
    /// what the program and the hardware then do with it.
    /// Reference: Req: MEM-012, SAFE-001, SAFE-002, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn upset(&mut self, addr: u32, bits: u8) -> Result<(), String> {
        self.can_upset(addr, bits)?;
        self.interfere();
        let target = self.flash_address(addr);
        let ram = self.st.rams.iter().position(|m| m.contains(addr, 1));
        let done = match (ram, target) {
            (Some(i), _) => self.st.rams[i].upset(addr, bits == 2).is_ok(),
            (None, Some(t)) => self
                .flash_mut()
                .and_then(|f| f.region(t, 1))
                .is_some_and(|m| m.upset(t, bits == 2).is_ok()),
            _ => false,
        };
        done.then_some(()).ok_or_else(|| self.no_cells(addr))
    }
    fn no_cells(&self, addr: u32) -> String {
        let device = self.device.name();
        format!("no memory with ECC at 0x{addr:08X} on {device}")
    }
    /// Whether [`System::upset`] accepts the fault.
    ///
    /// Constraints: Two wrong bits in the data memory of a core are refused, because the core
    /// model has no syndrome bits for them.
    pub fn can_upset(&self, addr: u32, bits: u8) -> Result<(), String> {
        if !matches!(bits, 1 | 2) {
            return Err(format!(
                "{bits} wrong bits: the ECC defines the result of 1 or 2 in a doubleword"
            ));
        }
        match self.device.memory_at(addr).map(|m| m.kind) {
            Some(MemoryKind::LocalData) if bits == 2 => Err(format!(
                "an uncorrectable error in the core data memory at 0x{addr:08X} is not modeled"
            )),
            None | Some(MemoryKind::BootCode) => Err(self.no_cells(addr)),
            Some(_) => Ok(()),
        }
    }

    /// Purpose: Pass the machine check output of a core on to the FCCU.
    /// Returns whether it changed.
    /// Reference: MPC5744PRM Addendum Rev. 2, Table 2-22; MPC5748GRM Rev. 7.1, Table 76-2
    /// Reference: Req: MCU-031, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn machine_check(&mut self, core: usize, level: bool) -> bool {
        if self.st.checks[core] == level {
            return false;
        }
        self.st.checks[core] = level;
        self.interfere();
        if let Some(to) = self.layout.checks.get(&(core as u8)) {
            self.deliver(*to, level);
            self.settle();
        }
        true
    }
    pub fn has_machine_check(&self, core: usize) -> bool {
        self.st.checks[core]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::{Device, mpc5744p, mpc5748g};
    use crate::factory::Surroundings;
    use e200_memory::{Attrs, Bus, Width};
    use sim_kernel::SimTime;
    use sim_nets::Logic;
    use std::sync::Arc;

    const SR_UNCERR: u32 = 0x70;
    const SR_OFLW: u32 = 0x78;
    const F_OFLW: u32 = 0xCC8;

    fn system(device: Device) -> System {
        let mut s = System::new(Arc::new(device), &Surroundings::default(), 100, None, 0);
        s.st.gated.fill(false);
        for a in [0x4000_0000, 0x4004_0000, 0x5080_0000] {
            let _ = s.poke(a, &[1; 32]);
        }
        s
    }
    fn word(s: &System, name: &str, offset: u32) -> u64 {
        let slot = slot(&s.device, name).unwrap();
        let base = s.device.silicon.peripheral[slot].base.unwrap();
        s.look(base + offset, Width::Word).unwrap()
    }
    fn access(s: &mut System, addr: u32, a: Access, master: u8) -> Result<u64, BusErrorKind> {
        let attrs = Attrs::supervisor(MasterId(master));
        let r = match a {
            Access::Write => s.write(addr, Width::Word, 0, attrs),
            _ => s.read(addr, Width::Word, a, attrs),
        };
        r.map(|r| r.data).map_err(|e| e.kind)
    }
    /// The uncorrectable table has one entry, so the second error shows its source.
    fn second_source(mut s: System, addr: u32, a: Access, master: u8, at: (&str, u32)) -> u32 {
        for addr in [addr, addr + 8] {
            s.upset(addr, 2).unwrap();
            assert_eq!(
                access(&mut s, addr, a, master),
                Err(BusErrorKind::DataError)
            );
        }
        assert_eq!(s.problem, None);
        (word(&s, at.0, at.1) as u32).leading_zeros()
    }

    /// Verifies MEM-012. MPC5744PRM Rev. 6, Table 7-31.
    #[test]
    fn sources_of_the_mpc5744p() {
        use Access::*;
        for (addr, a, master, expected) in [
            (0x4000_0000, Fetch, 0, 3),
            (0x4000_0000, Read, 0, 4),
            (0x4000_0000, Read, 2, 9),
            (0x4000_0000, Write, 0, 5),
            (0x4000_0000, Write, 2, 5),
        ] {
            let s = system(mpc5744p().unwrap());
            let at = ("MEMU", SR_OFLW);
            assert_eq!(second_source(s, addr, a, master, at), expected);
        }
        let s = system(mpc5744p().unwrap());
        assert_eq!(second_source(s, 0x0100_0000, Read, 0, ("MEMU", F_OFLW)), 0);
        // The Ethernet controller has no source, so the run ends instead of losing the error.
        let mut s = system(mpc5744p().unwrap());
        s.upset(0x4000_0000, 1).unwrap();
        assert!(access(&mut s, 0x4000_0000, Read, 5).is_ok());
        assert!(s.problem.unwrap().contains("no error source"));
    }

    /// Verifies MEM-012. MPC5748GRM Rev. 7.1, 16.1.1, 75.1.4 and 75.1.5.
    #[test]
    fn sources_of_the_mpc5748g() {
        use Access::*;
        const SRAM_0: u32 = 0x4000_0000;
        const SRAM_1: u32 = 0x4004_0000;
        let (first, second) = (("MEMU_0", SR_OFLW), ("MEMU_1", 0x40));
        for (addr, a, master, at, expected) in [
            (SRAM_0, Fetch, 0, first, 2),
            (SRAM_0, Read, 0, first, 3),
            (SRAM_0, Fetch, 1, first, 6),
            (SRAM_0, Read, 1, first, 7),
            (SRAM_0, Fetch, 2, second, 0),
            (SRAM_1, Read, 2, second, 1),
            (SRAM_0, Read, 4, first, 8),
            (SRAM_0, Read, 14, first, 10),
            (SRAM_0, Write, 0, second, 2),
            (SRAM_1, Write, 0, first, 16),
            (0x0100_0000, Fetch, 0, ("MEMU_0", F_OFLW), 0),
            (0x0100_0000, Read, 0, ("MEMU_0", F_OFLW), 1),
            (0x0100_0000, Fetch, 1, ("MEMU_0", F_OFLW), 1),
            (0x0100_0000, Read, 1, ("MEMU_0", F_OFLW), 0),
            (0x0100_0000, Read, 2, ("MEMU_0", F_OFLW), 2),
        ] {
            let s = system(mpc5748g().unwrap());
            let found = second_source(s, addr, a, master, at);
            assert_eq!(found, expected, "{addr:X} {a:?} {master}");
        }
    }

    /// Verifies MEM-012. MPC5748GRM Rev. 7.1, 73.6.12 and 75.1.4.
    #[test]
    fn flash_errors_of_the_mpc5748g() {
        let mut s = system(mpc5748g().unwrap());
        s.upset(0x00F8_0000, 2).unwrap();
        s.upset(0x0100_0000, 2).unwrap();
        assert_eq!(
            access(&mut s, 0x00F8_0004, Access::Read, 0),
            Ok(0x1555_1555)
        );
        assert_eq!(word(&s, "MEMU_0", 0xCC4), 0x00F8_0000);
        assert_eq!(word(&s, "MEMU_0", SR_UNCERR), 0);
        // The core finds the error of the code flash once more.
        let r = access(&mut s, 0x0100_0000, Access::Read, 0);
        assert_eq!(r, Err(BusErrorKind::DataError));
        assert_eq!(word(&s, "MEMU_0", SR_UNCERR), 1 << 31);
        assert_eq!(word(&s, "MEMU_0", SR_UNCERR + 4), 0x0100_0000);
    }

    /// Verifies MEM-012. A partial write repairs one wrong bit and reports it, a whole write
    /// does not read, and an unaligned access can meet two doublewords.
    #[test]
    fn writes_and_unaligned_reads() {
        let mut s = system(mpc5744p().unwrap());
        let a = 0x4000_0000;
        let cpu = Attrs::supervisor(MasterId(0));
        s.upset(a, 1).unwrap();
        s.write(a, Width::Double, 5, cpu).unwrap();
        assert_eq!(word(&s, "MEMU", 4), 0);
        s.upset(a, 1).unwrap();
        s.write(a, Width::Byte, 1, cpu).unwrap();
        assert_eq!(
            [4, 0x20, 0x24].map(|o| word(&s, "MEMU", o)),
            [0x10, 0x8000_00FF, a.into()]
        );
        assert_eq!(
            s.read(a, Width::Double, Access::Read, cpu).unwrap().data,
            1 << 56 | 5
        );
        s.upset(a + 8, 1).unwrap();
        s.upset(a + 16, 1).unwrap();
        s.read(a + 14, Width::Word, Access::Read, cpu).unwrap();
        let second = [0x2C, 0x34].map(|o| word(&s, "MEMU", o));
        assert_eq!(second, [u64::from(a) + 8, u64::from(a) + 16]);
        // Each access that meets a fault counts, so that no loop over it looks idle.
        let changes = |s: &System| s.outside(0).changes;
        for addr in [a + 8, a + 9] {
            let before = changes(&s);
            s.read(addr, Width::Byte, Access::Read, cpu).unwrap();
            assert!(changes(&s) > before);
        }
        let before = changes(&s);
        s.read(a, Width::Byte, Access::Read, cpu).unwrap();
        assert_eq!(changes(&s), before);
        s.upset(a, 1).unwrap();
        assert!(changes(&s) > before);
        // Core data memory has its own source, 0.
        s.upset(0x5080_0000, 1).unwrap();
        access(&mut s, 0x5080_0000, Access::Read, 0).unwrap();
        assert_eq!(word(&s, "MEMU", 0x3C), 0x5080_0000);
    }

    /// Verifies MCU-031. MPC5744PRM Addendum Rev. 2, Table 2-22; MPC5748GRM Rev. 7.1,
    /// Table 76-2.
    #[test]
    fn error_pins_and_machine_checks_reach_the_fccu() {
        const NCF_S1: u32 = 0x84;
        let mut s = system(mpc5744p().unwrap());
        let siul2 = slot(&s.device, "SIUL2").unwrap();
        let ireer = s.device.silicon.peripheral[siul2].base.unwrap() + 0x28;
        let cpu = Attrs::supervisor(MasterId(0));
        s.write(ireer, Width::Word, 1, cpu).unwrap();
        s.input(SimTime::ZERO, 173, Logic::High);
        assert_eq!(word(&s, "FCCU", NCF_S1), 1, "NCF[32]");
        assert!(s.machine_check(0, true) && !s.machine_check(0, true));
        assert_eq!(word(&s, "FCCU", NCF_S1), 1 << 12 | 1, "NCF[44]");

        let mut s = system(mpc5748g().unwrap());
        for core in 0..3 {
            s.machine_check(core, true);
        }
        assert_eq!(word(&s, "FCCU", NCF_S1), 7 << 19, "NCF[51] to NCF[53]");
        s.input(SimTime::ZERO, 501, Logic::High);
        assert_eq!(word(&s, "FCCU", NCF_S1), 15 << 19, "NCF[54]");
        let all = s.capabilities();
        let silent = |n: u32| {
            let start = format!("FCCU fault NCF{n}: ");
            all.iter().any(|c| c.feature.starts_with(&start))
        };
        let expected = [19, 20, 21, 55, 59, 60, 61];
        let found: Vec<_> = (16..25).chain(51..62).filter(|n| silent(*n)).collect();
        assert_eq!(found, expected);
    }
}
