use crate::{BusErrorKind, Width, flash_check, flash_decode};
use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;

const PAGE: u32 = 4096;
const GRANULE: u32 = 8;
/// Largest single region. It bounds host memory for a hostile image or snapshot.
pub const MAX_REGION: u32 = 256 << 20;

/// Reset classes that decide what memory keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ResetKind {
    PowerOn,
    Destructive,
    Functional,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MemoryKind {
    /// Bus writes are refused. Programming goes through `program` and `erase`.
    Flash,
    Sram {
        /// Track the ECC state of each 64-bit granule. A granule is invalid until a full
        /// 64-bit write reaches it.
        ecc: bool,
        /// Whether contents survive a destructive and a functional reset.
        keep_destructive: bool,
        keep_functional: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MemoryError {
    /// Zero length, above `MAX_REGION`, not 8-byte aligned, or past the end of the 32-bit space.
    BadRegion,
    /// The range is not inside the region.
    OutOfRange,
    /// The operation does not apply to this kind of memory.
    WrongKind,
}

/// What the check bits say about the doublewords behind an access.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Ecc {
    Clean,
    /// One wrong bit, which the reader corrects.
    Corrected,
    /// Two wrong bits, or SRAM that was never written.
    Uncorrectable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Page {
    data: Vec<u8>,
    /// One bit for each granule with a valid ECC code word.
    valid: Vec<u64>,
}

/// The cells of a flash doubleword that was programmed twice and is no valid code word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Cells {
    data: u64,
    check: u8,
}

/// One flash or SRAM array. Pages exist only once written, so a snapshot stays small.
///
/// Purpose: Hold guest memory with overflow-safe ranges and per-reset retention.
/// Assumptions: Lost SRAM reads as zero when ECC is not tracked. Hardware leaves it undefined.
/// Constraints: MPC5744PRM Rev. 6, 30.4: a location must be written before it is read, and a
/// write below 64 bits reads the granule first, so both report a data error on lost SRAM.
/// Reference: Req: MEM-001, MEM-002, MEM-003, MEM-010, MEM-012, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    kind: MemoryKind,
    base: u32,
    size: u32,
    pages: Pages,
    /// Doublewords with faulty cells, by offset, and whether two bits are wrong.
    upsets: BTreeMap<u32, bool>,
    /// Flash doublewords whose check bits do not fit, by offset. The pages hold what the code
    /// makes of them.
    misfits: BTreeMap<u32, Cells>,
}

/// The pages of a region by number, with `None` for pages never written.
///
/// Rationale: Every fetch and load looks up a page, so the lookup is an index. The stored form
/// is a map of the pages that exist, which keeps snapshots small.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Pages(Vec<Option<Box<Page>>>);

impl Pages {
    fn get(&self, n: u32) -> Option<&Page> {
        self.0.get(n as usize)?.as_deref()
    }
}

impl Serialize for Pages {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let used = (0u32..)
            .zip(&self.0)
            .filter_map(|(n, p)| Some((n, p.as_deref()?)));
        used.collect::<BTreeMap<u32, &Page>>().serialize(s)
    }
}
impl<'de> Deserialize<'de> for Pages {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let used = BTreeMap::<u32, Page>::deserialize(d)?;
        let count = used
            .last_key_value()
            .map_or(0, |(n, _)| n.saturating_add(1));
        if count > MAX_REGION / PAGE {
            return Err(D::Error::custom("a memory page is outside every region"));
        }
        let mut pages = vec![];
        pages.resize_with(count as usize, || None);
        for (n, p) in used {
            if p.data.len() != PAGE as usize || p.valid.len() != (PAGE / GRANULE / 64) as usize {
                return Err(D::Error::custom("a memory page has a wrong size"));
            }
            pages[n as usize] = Some(Box::new(p));
        }
        Ok(Pages(pages))
    }
}

impl Memory {
    pub fn new(kind: MemoryKind, base: u32, size: u32) -> Result<Self, MemoryError> {
        let end = u64::from(base) + u64::from(size);
        if size == 0 || size > MAX_REGION || end > 1 << 32 || !(base | size).is_multiple_of(GRANULE)
        {
            return Err(MemoryError::BadRegion);
        }
        Ok(Memory {
            kind,
            base,
            size,
            pages: Pages::default(),
            upsets: BTreeMap::new(),
            misfits: BTreeMap::new(),
        })
    }
    pub fn base(&self) -> u32 {
        self.base
    }
    pub fn size(&self) -> u32 {
        self.size
    }
    pub fn kind(&self) -> MemoryKind {
        self.kind
    }
    /// Host pages in use, for resource reports.
    pub fn resident_pages(&self) -> usize {
        self.pages.0.iter().flatten().count()
    }

    pub fn contains(&self, addr: u32, len: u32) -> bool {
        self.offset(addr, u64::from(len)).is_some()
    }
    fn offset(&self, addr: u32, len: u64) -> Option<u32> {
        let off = addr.checked_sub(self.base)?;
        (u64::from(off) + len <= u64::from(self.size)).then_some(off)
    }

    fn fill(&self) -> u8 {
        match self.kind {
            MemoryKind::Flash => 0xFF,
            MemoryKind::Sram { .. } => 0,
        }
    }
    fn tracks_ecc(&self) -> bool {
        matches!(self.kind, MemoryKind::Sram { ecc: true, .. })
    }
    fn byte(&self, off: u32) -> u8 {
        self.pages
            .get(off / PAGE)
            .and_then(|p| p.data.get((off % PAGE) as usize))
            .copied()
            .unwrap_or_else(|| self.fill())
    }
    fn granule_valid(&self, off: u32) -> bool {
        let g = off % PAGE / GRANULE;
        self.pages
            .get(off / PAGE)
            .and_then(|p| p.valid.get((g / 64) as usize))
            .is_some_and(|w| w >> (g % 64) & 1 == 1)
    }
    fn page(&mut self, off: u32) -> &mut Page {
        let fill = self.fill();
        let n = (off / PAGE) as usize;
        let pages = &mut self.pages.0;
        if pages.len() <= n {
            pages.resize_with(n + 1, || None);
        }
        pages[n].get_or_insert_with(|| {
            Box::new(Page {
                data: vec![fill; PAGE as usize],
                valid: vec![0; (PAGE / GRANULE / 64) as usize],
            })
        })
    }
    fn put(&mut self, off: u32, v: u8) {
        if let Some(b) = self.page(off).data.get_mut((off % PAGE) as usize) {
            *b = v;
        }
    }
    fn mark_valid(&mut self, off: u32) {
        let g = off % PAGE / GRANULE;
        if let Some(w) = self.page(off).valid.get_mut((g / 64) as usize) {
            *w |= 1 << (g % 64);
        }
    }
    /// First and last granule offsets of an access.
    fn granules(off: u32, len: u32) -> impl Iterator<Item = u32> {
        (off / GRANULE..=(off + len - 1) / GRANULE).map(|g| g * GRANULE)
    }

    /// Whether every granule of an access has valid ECC. An aligned access has one.
    fn valid(&self, off: u32, len: u32) -> bool {
        let last = off + len - 1;
        self.granule_valid(off) && (off / GRANULE == last / GRANULE || self.granule_valid(last))
    }

    /// Purpose: Give one doubleword cells with one or two wrong bits.
    /// Rationale: The code corrects one bit and detects two, whichever they are, so the number
    /// is enough. The intended contents stay, and every read decides from the number what it
    /// returns. More wrong bits are not offered, because their result is not defined.
    /// Constraints: A new fault replaces the one in the same doubleword. SRAM loses a fault with
    /// the next write of the doubleword, flash with the next erase.
    /// Reference: MPC5744PRM Rev. 6, 7.12.2 and 30.5.1.1
    /// Reference: Req: MEM-012, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn upset(&mut self, addr: u32, double: bool) -> Result<(), MemoryError> {
        let off = self.offset(addr, 1).ok_or(MemoryError::OutOfRange)?;
        if self.kind != MemoryKind::Flash && !self.tracks_ecc() {
            return Err(MemoryError::WrongKind);
        }
        self.upsets.insert(off / GRANULE * GRANULE, double);
        Ok(())
    }
    fn has_faults(&self) -> bool {
        !self.upsets.is_empty() || !self.misfits.is_empty()
    }
    /// Whether an access meets wrong cells. This costs nothing without any.
    #[inline]
    pub fn is_upset(&self, addr: u32, width: Width) -> bool {
        self.has_faults() && self.upset_state(addr, width) != Ecc::Clean
    }
    fn upset_state(&self, addr: u32, width: Width) -> Ecc {
        let len = width.bytes();
        let Some(off) = self.offset(addr, u64::from(len)) else {
            return Ecc::Clean;
        };
        let state = |g| {
            let injected = match self.upsets.get(&g) {
                None => Ecc::Clean,
                Some(false) => Ecc::Corrected,
                Some(true) => Ecc::Uncorrectable,
            };
            let cells = self.misfits.get(&g);
            injected.max(cells.map_or(Ecc::Clean, |c| flash_decode(c.data, c.check).1))
        };
        let worst = Self::granules(off, len).map(state).max();
        worst.unwrap_or(Ecc::Clean)
    }
    /// The ECC state that a read, or a write below 64 bits, finds.
    pub fn ecc(&self, addr: u32, width: Width) -> Ecc {
        match self.offset(addr, u64::from(width.bytes())) {
            Some(off) if self.tracks_ecc() && !self.valid(off, width.bytes()) => Ecc::Uncorrectable,
            _ => self.upset_state(addr, width),
        }
    }
    /// Removes the faults of the doublewords in a range. Returns whether there was one.
    fn heal(&mut self, off: u32, len: u32) -> bool {
        let count = |m: &Self| m.upsets.len() + m.misfits.len();
        let before = count(self);
        if before > 0 && len > 0 {
            let last = off + (len - 1);
            let outside = |g: u32| g + 7 < off || g > last;
            self.upsets.retain(|g, _| outside(*g));
            self.misfits.retain(|g, _| outside(*g));
        }
        count(self) != before
    }

    pub fn read(&self, addr: u32, width: Width) -> Result<u64, BusErrorKind> {
        let len = width.bytes();
        let off = self
            .offset(addr, u64::from(len))
            .ok_or(BusErrorKind::Unmapped)?;
        if self.tracks_ecc() && !self.valid(off, len)
            || self.has_faults() && self.upset_state(addr, width) == Ecc::Uncorrectable
        {
            return Err(BusErrorKind::DataError);
        }
        Ok(self.assemble(off, len))
    }
    fn assemble(&self, off: u32, len: u32) -> u64 {
        let at = (off % PAGE) as usize;
        let page = self.pages.get(off / PAGE);
        if let Some(bytes) = page.and_then(|p| p.data.get(at..at + len as usize)) {
            return match *bytes {
                [a] => a.into(),
                [a, b] => u16::from_be_bytes([a, b]).into(),
                [a, b, c, d] => u32::from_be_bytes([a, b, c, d]).into(),
                _ => bytes.iter().fold(0, |v, b| v << 8 | u64::from(*b)),
            };
        }
        (0..len).fold(0, |v, i| v << 8 | u64::from(self.byte(off + i)))
    }

    pub fn write(&mut self, addr: u32, width: Width, data: u64) -> Result<(), BusErrorKind> {
        self.replace(addr, width, data).map(|_| ())
    }

    /// Writes and tells whether that changed anything.
    pub fn replace(&mut self, addr: u32, width: Width, data: u64) -> Result<bool, BusErrorKind> {
        let len = width.bytes();
        let off = self
            .offset(addr, u64::from(len))
            .ok_or(BusErrorKind::Unmapped)?;
        if self.kind == MemoryKind::Flash {
            return Err(BusErrorKind::Denied);
        }
        let full = len == GRANULE && off.is_multiple_of(GRANULE);
        if self.tracks_ecc() && !full && self.ecc(addr, width) == Ecc::Uncorrectable {
            return Err(BusErrorKind::DataError);
        }
        // Good check bits are written back even when the data stays.
        let healed = self.heal(off, len);
        let at = (off % PAGE) as usize;
        let bytes = data.to_be_bytes();
        let bytes = &bytes[8 - len as usize..];
        let same = |old: &[u8]| old == bytes;
        if (self.page(off).data.get(at..at + len as usize)).is_some_and(same)
            && (!self.tracks_ecc() || self.valid(off, len))
            && !healed
        {
            return Ok(false);
        }
        if let Some(to) = self.page(off).data.get_mut(at..at + len as usize) {
            to.copy_from_slice(bytes);
        } else {
            for (o, b) in (off..).zip(bytes) {
                self.put(o, *b);
            }
        }
        for g in Self::granules(off, len) {
            self.mark_valid(g);
        }
        Ok(true)
    }

    /// Debugger read of the intended contents: no ECC check, no side effect.
    pub fn peek(&self, addr: u32, width: Width) -> Option<u64> {
        let len = width.bytes();
        self.offset(addr, u64::from(len))
            .map(|off| self.assemble(off, len))
    }

    /// Places an image before the run. It bypasses flash rules and leaves valid ECC behind.
    pub fn load(&mut self, addr: u32, bytes: &[u8]) -> Result<(), MemoryError> {
        let off = self
            .offset(addr, bytes.len() as u64)
            .ok_or(MemoryError::OutOfRange)?;
        for (o, b) in (off..).zip(bytes) {
            self.put(o, *b);
            self.mark_valid(o);
            self.misfits.remove(&(o / GRANULE * GRANULE));
        }
        if self.kind != MemoryKind::Flash {
            self.heal(off, bytes.len() as u32);
        }
        Ok(())
    }

    /// Purpose: Program the aligned doubleword at `addr` and its check bits.
    /// Rationale: Programming only turns ones into zeros. A second program therefore leaves the
    /// AND of both code words, and the code then decides what a read makes of it.
    /// Constraints: Returns false if a data or check bit should have changed from zero to one.
    /// Assumptions: The verify step looks at the check bits as well. The manual says that a
    /// second program in a segment probably fails, which data bits alone would not explain.
    /// Reference: MPC5744PRM Rev. 6, 32.4.1.2 and 31.5.9.1.1; MPC5748GRM Rev. 7.1, 74.6.1.2.4
    /// Reference: Req: MEM-011, MEM-012, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn program(&mut self, addr: u32, data: u64) -> Result<bool, MemoryError> {
        if self.kind != MemoryKind::Flash {
            return Err(MemoryError::WrongKind);
        }
        let off = self
            .offset(addr, 8)
            .filter(|off| off.is_multiple_of(GRANULE))
            .ok_or(MemoryError::OutOfRange)?;
        let stored = self.assemble(off, GRANULE);
        let old = self.misfits.get(&off).copied().unwrap_or(Cells {
            data: stored,
            check: flash_check(stored),
        });
        let check = flash_check(data);
        let new = Cells {
            data: old.data & data,
            check: old.check & check,
        };
        let (value, ecc) = flash_decode(new.data, new.check);
        if ecc == Ecc::Clean {
            self.misfits.remove(&off);
        } else {
            self.misfits.insert(off, new);
        }
        for (o, b) in (off..).zip(value.to_be_bytes()) {
            self.put(o, b);
        }
        Ok(new.data == data && new.check == check)
    }

    /// Erases a flash range to ones.
    pub fn erase(&mut self, addr: u32, len: u32) -> Result<(), MemoryError> {
        if self.kind != MemoryKind::Flash {
            return Err(MemoryError::WrongKind);
        }
        let off = self
            .offset(addr, u64::from(len))
            .ok_or(MemoryError::OutOfRange)?;
        for o in off..off + len {
            if self.pages.get(o / PAGE).is_some() {
                self.put(o, 0xFF);
            }
        }
        self.heal(off, len);
        Ok(())
    }

    /// Applies the retention rule of a reset. Flash always keeps its contents.
    pub fn reset(&mut self, kind: ResetKind) {
        let keep = match (self.kind, kind) {
            (MemoryKind::Flash, _) => true,
            (MemoryKind::Sram { .. }, ResetKind::PowerOn) => false,
            (
                MemoryKind::Sram {
                    keep_destructive, ..
                },
                ResetKind::Destructive,
            ) => keep_destructive,
            (
                MemoryKind::Sram {
                    keep_functional, ..
                },
                ResetKind::Functional,
            ) => keep_functional,
        };
        if !keep {
            self.pages.0.clear();
            self.upsets.clear();
            self.misfits.clear();
        }
    }
}
