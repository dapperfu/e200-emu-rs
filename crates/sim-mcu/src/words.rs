//! A cache of the words that cores read from flash.
use e200_memory::Width;

/// 8 KiB of flash, a power of two. Loops are shorter.
const LINES: usize = 1024;

#[derive(Clone, Copy, Default)]
struct Line {
    /// The version of the flash that this is from. 0: none.
    version: u64,
    data: u64,
    /// Bus address of the doubleword.
    addr: u32,
}

/// Purpose: Read code and constants from flash without a walk through the memory map.
/// Rationale: The core fetches every instruction from the bus. The way through the regions, the
/// pages and the ECC state was a third of the work of a step.
/// Assumptions: The caller raises the version at each event that can change what a read of the
/// flash returns: the contents, an error, an operation in progress or a protection.
/// Constraints: Not part of a snapshot. Each hit is compared with the flash in debug builds.
/// Reference: Req: IMPL-011, TIME-004, plans/20261231_111250_simulation-speed.md
pub struct Words {
    version: u64,
    lines: Box<[Line]>,
}

impl Words {
    pub fn new() -> Self {
        Words {
            version: 1,
            lines: vec![Line::default(); LINES].into(),
        }
    }
    /// Forgets all words.
    pub fn renew(&mut self) {
        self.version += 1;
    }
    #[inline]
    pub fn get(&self, addr: u32, width: Width) -> Option<u64> {
        let line = self.lines.get(addr as usize / 8 % LINES)?;
        let end = addr % 8 + width.bytes();
        if line.addr != addr & !7 || line.version != self.version || end > 8 {
            return None;
        }
        Some(line.data >> (64 - 8 * end) & width.mask())
    }
    /// Keeps the doubleword at an address.
    pub fn set(&mut self, addr: u32, data: u64) {
        if let Some(line) = self.lines.get_mut(addr as usize / 8 % LINES) {
            *line = Line {
                version: self.version,
                data,
                addr: addr & !7,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_known_until_the_version_changes() {
        let mut w = Words::new();
        assert_eq!(w.get(0, Width::Word), None);
        w.set(0x0100_000C, 0x0011_2233_4455_6677);
        let read = |w: &Words, a, width| w.get(0x0100_0008 + a, width);
        assert_eq!(read(&w, 0, Width::Double), Some(0x0011_2233_4455_6677));
        assert_eq!(read(&w, 0, Width::Word), Some(0x0011_2233));
        assert_eq!(read(&w, 4, Width::Word), Some(0x4455_6677));
        assert_eq!(read(&w, 2, Width::Half), Some(0x2233));
        assert_eq!(read(&w, 7, Width::Byte), Some(0x77));
        // Across the end of the doubleword, another one, and one with the same line.
        assert_eq!(read(&w, 6, Width::Word), None);
        assert_eq!(read(&w, 8, Width::Word), None);
        assert_eq!(read(&w, 8 * LINES as u32, Width::Word), None);
        w.renew();
        assert_eq!(read(&w, 0, Width::Word), None);
    }
}
