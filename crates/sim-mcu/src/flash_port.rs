//! Line buffers of the flash controller, and what a read costs because of them.
//!
//! Reference: MPC5744PRM Rev. 6, 31.4 and 31.5; MPC5748GRM Rev. 7.1, 73.5 and 73.6
use serde::{Deserialize, Serialize};

const LINE: u32 = 32;
/// No line starts at this address.
const EMPTY: u32 = 1;
const PORTS: usize = 3;

/// The buffers of one port: four sets of two ways.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Port {
    /// Line address in each way of each set.
    lines: [[u32; 2]; 4],
    /// The way of each set that was used last.
    recent: [u8; 4],
}

const CLEAR: Port = Port {
    lines: [[EMPTY; 2]; 4],
    recent: [1; 4],
};

/// Purpose: Hold what decides how long the next read of a core takes.
/// Constraints: It never holds data, so it cannot return an outdated value as the chip could.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Buffers {
    ports: [Port; PORTS],
    /// The last word that each core fetched.
    fetched: [u32; 3],
}

impl Default for Buffers {
    fn default() -> Self {
        Buffers {
            ports: [CLEAR; PORTS],
            fetched: [EMPTY; 3],
        }
    }
}

impl Buffers {
    /// Purpose: Tell whether a fetch needs the bus. The bus has 64 bits, so the second word of a
    /// doubleword is already there.
    /// Assumptions: A fetch at a lower address is a branch, which reads the doubleword again. An
    /// instruction that branches to itself is not told apart from two in one word.
    #[inline]
    pub fn needs_bus(&mut self, core: u8, addr: u32) -> bool {
        let Some(last) = self.fetched.get_mut(usize::from(core)) else {
            return true;
        };
        let there = *last & !7 == addr & !7 && *last <= addr;
        *last = addr;
        !there
    }

    /// Whether the next reads of a core take the same time with both.
    pub fn same_for(&self, other: &Self, core: usize) -> bool {
        self.ports == other.ports && self.fetched.get(core) == other.fetched.get(core)
    }

    /// An interlock write clears the buffers of the port that it comes through.
    pub fn clear(&mut self, port: usize) {
        if let Some(p) = self.ports.get_mut(port) {
            *p = CLEAR;
        }
    }
}

/// The settings of one port, from PFCR1, PFCR2 or PFCR4, and PFCR3.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Setting {
    /// BFEN and a PFLIM other than 0, which "performs no buffering".
    fill: bool,
    enabled: bool,
    /// PFLIM 2 or 3: a hit prefetches the next line.
    next: bool,
    instructions: bool,
    data: bool,
    /// Bit n: master n may cause a prefetch.
    masters: u16,
    /// Way 0 for instructions and way 1 for data.
    split: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Settings {
    waits: u32,
    ports: [Setting; PORTS],
}

/// One read that reaches the controller.
#[derive(Clone, Copy, Debug)]
pub struct Read {
    pub port: usize,
    pub master: u8,
    pub fetch: bool,
    pub addr: u32,
}

impl Settings {
    /// `control` holds PFCR1, PFCR2 and PFCR4, and `ways` PFCR3.
    pub fn new(control: [u32; PORTS], ways: u32) -> Self {
        let mut n = 0;
        let ports = control.map(|v| {
            let limit = v >> 1 & 3;
            let enabled = v & 1 != 0;
            let split = ways >> (30 - 2 * n) & 3 == 2;
            n += 1;
            Setting {
                fill: enabled && limit != 0,
                enabled,
                next: limit >= 2,
                instructions: v & 1 << 4 != 0,
                data: v & 1 << 6 != 0,
                masters: (v >> 16) as u16,
                split,
            }
        });
        Settings {
            waits: control[0] >> 8 & 0x1F,
            ports,
        }
    }

    /// Whether a read through any port can change its buffers.
    #[inline]
    pub fn fills(&self) -> bool {
        self.ports.iter().any(|p| p.fill)
    }

    /// A port whose BFEN is 0 loses its lines.
    pub fn apply(&self, buffers: &mut Buffers) {
        for (n, _) in self.ports.iter().enumerate().filter(|(_, p)| !p.enabled) {
            buffers.clear(n);
        }
    }

    /// Purpose: Give the wait states of a read, and update the buffers.
    /// Rationale: A hit takes one clock. A miss takes the array access of 1 + RWSC clocks and one
    /// more for the controller (MPC5744PRM 31.5.8.1, MPC5748GRM 73.6.10.1).
    /// Assumptions: Address bits 27 and 28 select the set, because lines in sequence then use all
    /// buffers. A lookup searches both ways also when they are split. A reserved WCFG does not
    /// split. A prefetched line is there at the next read, because no manual says when.
    /// Constraints: `exists` tells whether the array has a line, so that nothing is fetched from
    /// beyond its end. Pipelining (APC) and arbitration between ports have no effect.
    /// Reference: Req: MEM-016, MODE-008, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn read(&self, b: &mut Buffers, r: Read, exists: impl FnOnce(u32) -> bool) -> u32 {
        let (Some(s), Some(port)) = (self.ports.get(r.port), b.ports.get_mut(r.port)) else {
            return self.waits + 1;
        };
        let line = r.addr & !(LINE - 1);
        let set = (line / LINE % 4) as usize;
        if let Some(way) = port.lines[set].iter().position(|l| *l == line) {
            port.recent[set] = way as u8;
            let kind = if r.fetch { s.instructions } else { s.data };
            if s.next && kind && u32::from(s.masters) >> r.master & 1 != 0 {
                let next = line.wrapping_add(LINE);
                let set = (next / LINE % 4) as usize;
                if !port.lines[set].contains(&next) && exists(next) {
                    let way = s.way(port, set, r.fetch);
                    port.lines[set][way] = next;
                }
            }
            return 0;
        }
        if s.fill {
            let way = s.way(port, set, r.fetch);
            port.lines[set][way] = line;
            port.recent[set] = way as u8;
        }
        self.waits + 1
    }
}

impl Setting {
    /// The way that takes a new line: the one used longer ago, or the one for this kind.
    fn way(&self, port: &Port, set: usize, fetch: bool) -> usize {
        match self.split {
            true => usize::from(!fetch),
            false => usize::from(port.recent[set] == 0),
        }
    }
}

/// The counts are worked out by hand from the rules in the manuals. RWSC is 6 after a reset, so a
/// miss has 6 + 1 wait states.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition;
    use crate::factory::Surroundings;
    use crate::system::System;
    use e200_memory::{Access, Attrs, Bus, MasterId, Width};
    use std::sync::Arc;

    const MISS: u32 = 7;
    /// PFLIM = 0, the reset value. PFLIM = 1. PFLIM = 3 with IPFEN for master 0.
    const NONE: u32 = 0x601;
    const FILL: u32 = 0x603;
    const AHEAD: u32 = 0x1_0617;

    struct Rig(Settings, Buffers);
    impl Rig {
        fn new(control: u32, ways: u32) -> Self {
            Rig(Settings::new([control, 1, 1], ways), Buffers::default())
        }
        fn read(&mut self, master: u8, fetch: bool, line: u32) -> u32 {
            let r = Read {
                port: 0,
                master,
                fetch,
                addr: 0x0100_0000 + line * LINE + 8,
            };
            self.0
                .read(&mut self.1, r, |l| l < 0x0100_0000 + 100 * LINE)
        }
        fn fetch<const N: usize>(&mut self, lines: [u32; N]) -> [u32; N] {
            lines.map(|l| self.read(0, true, l))
        }
    }

    /// Verifies MEM-016: PFLIM = 0 "performs no buffering", and BFEN = 0 forbids hits.
    #[test]
    fn hits_need_both_enables() {
        assert_eq!(Rig::new(NONE, 0).fetch([0, 0, 0]), [MISS; 3]);
        assert_eq!(Rig::new(FILL & !1, 0).fetch([0, 0, 0]), [MISS; 3]);
        assert_eq!(Rig::new(FILL, 0).fetch([0, 0, 1, 0]), [MISS, 0, MISS, 0]);
    }

    /// Verifies MEM-016.
    #[test]
    fn the_ninth_line_replaces_the_oldest() {
        let mut r = Rig::new(FILL, 0);
        let eight = [0, 1, 2, 3, 4, 5, 6, 7];
        assert_eq!(r.fetch(eight), [MISS; 8]);
        assert_eq!(r.fetch(eight), [0; 8]);
        // Line 8 belongs to set 0 with lines 0 and 4.
        assert_eq!(r.fetch([8, 4, 1, 0]), [MISS, 0, 0, MISS]);
        // The oldest is the one used longest ago, not the first to arrive: 0 stays, 4 goes.
        let mut r = Rig::new(FILL, 0);
        assert_eq!(r.fetch([0, 4, 0, 8, 0, 4]), [MISS, MISS, 0, MISS, 0, MISS]);
    }

    /// Verifies MEM-016.
    #[test]
    fn a_hit_fetches_the_next_line() {
        // The miss loads line 0 alone. Its hit brings line 1, whose hit brings line 2.
        assert_eq!(Rig::new(AHEAD, 0).fetch([0, 0, 1, 2]), [MISS, 0, 0, 0]);
        assert_eq!(Rig::new(AHEAD, 0).fetch([0, 1]), [MISS, MISS]);
        assert_eq!(Rig::new(FILL, 0).fetch([0, 0, 1]), [MISS, 0, MISS]);
        // Not for a data read without DPFEN, and not for master 1.
        for (master, fetch) in [(0, false), (1, true)] {
            let mut r = Rig::new(AHEAD, 0);
            let got = [0, 0, 1].map(|l| r.read(master, fetch, l));
            assert_eq!(got, [MISS, 0, MISS]);
        }
        // Nothing comes from beyond the end of the array.
        assert_eq!(Rig::new(AHEAD, 0).fetch([99, 99, 100]), [MISS, 0, MISS]);
    }

    /// Verifies MEM-016: a line that was fetched ahead counts as used only after a hit.
    #[test]
    fn an_unused_line_goes_first() {
        let mut r = Rig::new(AHEAD, 0);
        // Set 0 holds 0 and 4. The hit of 7 replaces 0 by 8.
        assert_eq!(r.fetch([0, 4, 7, 7]), [MISS, MISS, MISS, 0]);
        // So 12 replaces 8, and 4 stays.
        assert_eq!(r.fetch([12, 4, 8]), [MISS, 0, MISS]);
        // When 8 is used first, 12 replaces 4.
        let mut r = Rig::new(AHEAD, 0);
        r.fetch([0, 4, 7, 7]);
        assert_eq!(r.fetch([8, 12, 8, 4]), [0, MISS, 0, MISS]);
    }

    /// Verifies MEM-016: WCFG = 2 gives way 0 to instructions and way 1 to data.
    #[test]
    fn split_ways_keep_code_and_data_apart() {
        let mut r = Rig::new(FILL, 2 << 30);
        assert_eq!(r.read(0, true, 0), MISS);
        assert_eq!([4, 8, 8].map(|l| r.read(0, false, l)), [MISS, MISS, 0]);
        assert_eq!(r.read(0, true, 0), 0);
        assert_eq!(r.read(0, false, 4), MISS);
    }

    struct Chip(System);
    impl Chip {
        fn new(device: definition::Device) -> Self {
            let mut s = System::new(Arc::new(device), &Surroundings::default(), 100, None, 0);
            s.timed = true;
            Chip(s)
        }
        fn read(&mut self, master: u8, access: Access, addr: u32) -> u32 {
            let attrs = Attrs::supervisor(MasterId(master));
            let r = self.0.read(addr, Width::Word, access, attrs);
            r.unwrap().wait_states
        }
        fn write(&mut self, addr: u32, width: Width, data: u64) {
            let attrs = Attrs::supervisor(MasterId(0));
            self.0.write(addr, width, data, attrs).unwrap();
        }
    }

    /// Verifies MEM-016. MPC5748GRM Table 16-1: port 0 has Z4a instructions and Z4b data, port 1 Z4a
    /// data and Z4b instructions, port 2 the Z2 and the DMA.
    #[test]
    fn each_port_has_its_own_buffers() {
        const PFLASH: u32 = 0xFC03_0000;
        let mut c = Chip::new(definition::mpc5748g().unwrap());
        for (offset, v) in [(0, 0x603), (4, 3), (0x18, 3)] {
            c.write(PFLASH + offset, Width::Word, v);
        }
        let line = 0x0100_0000;
        use Access::{Fetch, Read};
        assert_eq!(c.read(0, Fetch, line), MISS);
        assert_eq!(c.read(1, Read, line), 0);
        assert_eq!(c.read(0, Read, line), MISS);
        assert_eq!(c.read(1, Fetch, line), 0);
        assert_eq!(c.read(2, Fetch, line), MISS);
        assert_eq!(c.read(4, Read, line), 0);
        // BFEN = 0 clears port 2 alone.
        c.write(PFLASH + 0x18, Width::Word, 2);
        c.write(PFLASH + 0x18, Width::Word, 3);
        assert_eq!(c.read(2, Read, line), MISS);
        assert_eq!(c.read(1, Read, line), 0);
        // An interlock write of the Z4a clears port 1 alone (MPC5748GRM 73.5, note 1).
        c.write(0xFFFE_0000, Width::Word, 0x10);
        c.write(line, Width::Double, 0);
        c.write(0xFFFE_0000, Width::Word, 0);
        assert_eq!(c.read(0, Read, line), MISS);
        assert_eq!(c.read(1, Read, line), 0);
    }

    /// Verifies MEM-016: the MPC5744P has one port for all masters.
    #[test]
    fn one_port_serves_code_and_data() {
        let mut c = Chip::new(definition::mpc5744p().unwrap());
        c.write(0xFC03_0000, Width::Word, 0x603);
        assert_eq!(c.read(0, Access::Fetch, 0x0100_0000), MISS);
        assert_eq!(c.read(0, Access::Read, 0x0100_0010), 0);
        assert_eq!(c.read(2, Access::Read, 0x0100_0010), 0);
        c.0.timed = false;
        assert_eq!(c.read(0, Access::Read, 0x0100_0100), 0);
    }
}
