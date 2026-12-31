//! What the crossbar integrity checkers of the MPC5744P see of an access: slave port and master
//! number.
//!
//! XBIC_0 watches the crossbar. XBIC_1 watches the concentrator that joins DMA, SIPI and Ethernet
//! before the crossbar, with its own master numbers and one slave port. The MPC5748G has no
//! checker in its memory map.
//!
//! Sources: MPC5744PRM Addendum Rev. 2, 2.4.1 and Figure 2-2; Rev. 6, 7.4.2 and Table 7-8
use super::System;
use crate::definition::MemoryKind;
use crate::layout::slot;
use crate::unit::Block;
use e200_memory::MasterId;
use sim_peripherals::Ctx;
use sim_peripherals::system::Xbic;

/// Flash, system RAM, both peripheral bridges and the data memory of the core.
const FLASH: u8 = 0;
const RAM: u8 = 2;
const BRIDGE_0: u8 = 4;
const BRIDGE_1: u8 = 5;
const LOCAL: u8 = 7;

/// The master number of XBIC_1.
fn concentrated(master: MasterId) -> Option<u8> {
    match master.0 {
        2 => Some(0),
        4 => Some(1),
        5 => Some(2),
        _ => None,
    }
}

impl System {
    fn checker(&mut self, name: &str) -> Option<(usize, &mut Xbic)> {
        let slot = slot(&self.device, name)?;
        match self.units[slot].block_mut() {
            Some(Block::Xbic(x)) => Some((slot, x)),
            _ => None,
        }
    }

    /// Works out whether any access needs `check_crossbar`. Must follow each change of a checker.
    pub(super) fn refresh_injection(&mut self) {
        let mut on = |name| self.checker(name).is_some_and(|(_, x)| x.injects());
        self.injecting = on("XBIC_0") | on("XBIC_1");
    }

    /// Whether a core reaches this address in its own data memory, without the crossbar.
    pub(super) fn is_own_memory(&self, addr: u32, master: MasterId) -> bool {
        let memory = self.device.memory_at(addr);
        memory.is_some_and(|m| m.kind == MemoryKind::LocalData && m.core == Some(master.0))
    }

    /// `None` for an access that does not cross the crossbar.
    fn slave_port(&self, addr: u32, master: MasterId) -> Option<u8> {
        if let Some(m) = self.device.memory_at(addr) {
            return match m.kind {
                MemoryKind::Sram => Some(RAM),
                MemoryKind::LocalData => (!self.is_own_memory(addr, master)).then_some(LOCAL),
                _ => Some(FLASH),
            };
        }
        match addr >> 26 {
            0x3F => Some(BRIDGE_0),
            0x3E => Some(BRIDGE_1),
            _ => None,
        }
    }

    /// Purpose: Show one access to the checkers while one of them injects errors.
    /// Rationale: The access itself goes on unchanged and without a bus error.
    /// Assumptions: An access that the protection unit refuses does not reach the checkers. The
    /// faults NCF[38] and NCF[59] are those of XBIC_0 and XBIC_1: the fault table names the
    /// crossbar and the concentrator, and these are what the two check.
    /// Reference: MPC5744PRM Rev. 6, 18.6; Addendum Rev. 2, Tables 2-12, 2-14 and 2-22
    /// Reference: Req: MCU-031, plans/20261230_215228_e200-sim-parallel-build.md
    #[cold]
    pub(super) fn check_crossbar(&mut self, addr: u32, master: MasterId) {
        let at_crossbar = self.slave_port(addr, master).map(|s| (s, master.0));
        let Some(at_crossbar) = at_crossbar else {
            return;
        };
        let at_concentrator = concentrated(master).map(|m| (0, m));
        for (name, seen) in [("XBIC_1", at_concentrator), ("XBIC_0", Some(at_crossbar))] {
            let mut ctx = Ctx::new(self.now());
            if let (Some((slave, master)), Some((slot, x))) = (seen, self.checker(name))
                && x.observe(slave, master, addr, &mut ctx)
            {
                self.queue(slot, ctx);
                // A loop with such an access is not idle: each round reports again.
                self.interfere();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::{mpc5744p, mpc5748g};
    use crate::factory::Surroundings;
    use e200_memory::{Access, Attrs, Bus, BusErrorKind, Width};
    use std::sync::Arc;

    const XBIC_0: u32 = 0xFC01_8000;
    const XBIC_1: u32 = 0xFC03_4000;
    const CORE: u8 = 0;
    const DMA: u8 = 2;
    const ETHERNET: u8 = 5;

    fn system() -> System {
        let device = Arc::new(mpc5744p().unwrap());
        let mut s = System::new(device, &Surroundings::default(), 100, None, 0);
        s.st.gated.fill(false);
        for a in [0x4000_0000, 0x5080_0000] {
            s.poke(a, &[1; 32]).unwrap();
        }
        s
    }
    fn read(s: &mut System, addr: u32, master: u8) -> u64 {
        let attrs = Attrs::supervisor(MasterId(master));
        let r = s.read(addr, Width::Word, Access::Read, attrs);
        r.unwrap().data
    }
    fn write(s: &mut System, addr: u32, v: u64) {
        let attrs = Attrs::supervisor(MasterId(CORE));
        s.write(addr, Width::Word, v, attrs).unwrap();
    }
    /// ESR and EAR, read without an access.
    fn record(s: &System, base: u32) -> [u64; 2] {
        [8, 12].map(|o| s.look(base + o, Width::Word).unwrap())
    }
    /// NCF_S1 of the FCCU, inputs 32 to 63.
    fn faults(s: &System) -> u64 {
        let slot = slot(&s.device, "FCCU").unwrap();
        let base = s.device.silicon.peripheral[slot].base.unwrap();
        s.look(base + 0x84, Width::Word).unwrap()
    }

    /// Verifies MCU-031. MPC5744PRM Addendum Rev. 2, Tables 2-12 and 2-22: the port of each
    /// slave, and fault NCF[38], bit 6 of the second status register.
    #[test]
    fn slave_ports_of_the_crossbar() {
        for (addr, master, slave) in [
            (0x0100_0000, CORE, 0),
            (0x4000_0000, CORE, 2),
            (0x4000_0010, DMA, 2),
            (0x4000_0010, ETHERNET, 2),
            (0xFC00_0000, CORE, 4),
            (0xF800_0000, CORE, 5),
            (0x5080_0000, DMA, 7),
        ] {
            let mut s = system();
            let clean = read(&mut s, addr, master);
            let target = slave << 12 | u64::from(master) << 8 | 0xC1;
            write(&mut s, XBIC_0 + 4, 1 << 31 | target);
            assert_eq!((record(&s, XBIC_0), faults(&s)), ([0, 0], 0));
            assert_eq!(read(&mut s, addr, master), clean, "the data stay");
            let expected = [1 << 31 | target, addr.into()];
            assert_eq!(record(&s, XBIC_0), expected, "{addr:X} {master}");
            assert_eq!(faults(&s), 1 << 6);
            assert_eq!(s.problem, None);
        }
    }

    /// Verifies MCU-031. The core and its data memory are connected without the crossbar.
    #[test]
    fn local_memory_of_the_core() {
        let mut s = system();
        write(&mut s, XBIC_0 + 4, 0x8000_70C1);
        read(&mut s, 0x5080_0000, CORE);
        assert_eq!((record(&s, XBIC_0), faults(&s)), ([0, 0], 0));
    }

    /// Verifies MEM-006. MPC5744PRM Rev. 6, 7.4.4: the protection unit is on the slave side of the
    /// crossbar. Without a region for either memory it refuses the SRAM to the core and the data
    /// memory to the DMA, which reaches it through the crossbar, but not the data memory to its core.
    #[test]
    fn protection_unit_does_not_see_the_local_memory_of_the_core() {
        const SMPU: u32 = 0xFC01_0000;
        let mut s = system();
        // One region for the registers, open to all masters.
        for (offset, v) in [(0x400, 0xF800_0000), (0x404, u32::MAX), (0x408, u32::MAX)] {
            write(&mut s, SMPU + offset, v.into());
        }
        write(&mut s, SMPU + 0x40C, 1);
        write(&mut s, SMPU, 1);
        let mut denied = |addr, master| {
            let attrs = Attrs::supervisor(MasterId(master));
            let r = s.read(addr, Width::Word, Access::Read, attrs);
            let w = s.write(addr, Width::Word, 0, attrs);
            let refused = |k| k == Some(BusErrorKind::Denied);
            [
                refused(r.err().map(|e| e.kind)),
                refused(w.err().map(|e| e.kind)),
            ]
        };
        assert_eq!(denied(0x5080_0000, CORE), [false; 2]);
        assert_eq!(denied(0x5080_0000, DMA), [true; 2]);
        assert_eq!(denied(0x4000_0000, CORE), [true; 2]);
        assert_eq!(denied(0x4000_0000, DMA), [true; 2]);
    }

    /// Verifies MCU-031. MPC5744PRM Addendum Rev. 2, Tables 2-14 and 2-22: own master numbers,
    /// one slave port and fault NCF[59], bit 27 of the second status register.
    #[test]
    fn concentrator() {
        for (master, number) in [(DMA, 0), (ETHERNET, 2)] {
            let mut s = system();
            write(&mut s, XBIC_1 + 4, 0x8000_000F | number << 8);
            read(&mut s, 0x4000_0000, CORE);
            assert_eq!((record(&s, XBIC_1), faults(&s)), ([0, 0], 0));
            read(&mut s, 0x4000_0004, master);
            let expected = [0x8000_000F | number << 8, 0x4000_0004];
            assert_eq!(record(&s, XBIC_1), expected);
            assert_eq!(record(&s, XBIC_0), [0, 0]);
            assert_eq!(faults(&s), 1 << 27);
        }
    }

    /// Verifies MCU-031. The way of an error through the FCCU: status, clearing with the key,
    /// and a new error of the next transfer.
    #[test]
    fn fault_is_cleared_and_comes_again() {
        let mut s = system();
        let slot = slot(&s.device, "FCCU").unwrap();
        let fccu = s.device.silicon.peripheral[slot].base.unwrap();
        write(&mut s, XBIC_0 + 4, 0x8000_220F);
        read(&mut s, 0x4000_0000, DMA);
        assert_eq!(faults(&s), 1 << 6);
        write(&mut s, fccu + 0x90, 0xAB34_98FE);
        write(&mut s, fccu + 0x84, 1 << 6);
        assert_eq!(faults(&s), 0);
        read(&mut s, 0x4000_0008, DMA);
        assert_eq!(faults(&s), 1 << 6);
        assert_eq!(record(&s, XBIC_0)[1], 0x4000_0008);
    }

    /// Verifies MCU-031. A loop over an access with an error is not idle, and one without is.
    #[test]
    fn loops_with_errors_are_not_idle() {
        let mut s = system();
        let round = |s: &mut System| {
            let before = s.changes();
            read(s, 0x4000_0000, CORE);
            s.changes() != before
        };
        assert!(!round(&mut s));
        write(&mut s, XBIC_0 + 4, 0x8000_200F);
        assert!(round(&mut s));
        write(&mut s, XBIC_0 + 4, 0);
        assert!(!round(&mut s));
    }

    /// The memory map of the MPC5748G marks the place as reserved.
    #[test]
    fn the_mpc5748g_has_no_checker() {
        let device = Arc::new(mpc5748g().unwrap());
        let mut s = System::new(device, &Surroundings::default(), 100, None, 0);
        assert!(s.checker("XBIC_0").is_none());
        s.refresh_injection();
        assert!(!s.injecting);
    }
}
