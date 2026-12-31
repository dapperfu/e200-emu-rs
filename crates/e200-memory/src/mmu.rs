use serde::{Deserialize, Serialize};

/// The access an address check is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Read,
    Write,
    Execute,
}

/// MMU and MPU assist registers. One set serves both, since a core has one or the other.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mas {
    pub mas0: u32,
    pub mas1: u32,
    pub mas2: u32,
    pub mas3: u32,
    pub mas4: u32,
    pub mas6: u32,
}

const VALID: u32 = 1 << 31;
const IPROT: u32 = 1 << 30;
const TS: u32 = 1 << 12;
const VLE: u32 = 1 << 5;
const W: u32 = 1 << 4;
const I: u32 = 1 << 3;
const G: u32 = 1 << 1;
const E: u32 = 1;
/// Bits 20:24, the page size as a power of two in KB.
const TSIZE: u32 = 0x1F << 7;
const TLB1: u32 = 1 << 28;
const TLBSEL: u32 = 3 << 28;
/// The largest size code, 4 GB.
const SIZE_4G: u32 = 22;

/// How a core numbers page sizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PageSizes {
    /// Four-bit TSIZE at MAS1[20:23]: 4^n KB, up to the given n (e200z1, z3, z6).
    PowersOfFour { max: u8 },
    /// Five-bit TSIZE at MAS1[20:24]: 2^n KB from 1 KB to 4 GB (e200z4, z7).
    PowersOfTwo,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    mas1: u32,
    mas2: u32,
    mas3: u32,
}

impl Entry {
    fn size(&self) -> u32 {
        (self.mas1 & TSIZE) >> 7
    }
    /// Offset bits inside the page.
    fn offset_mask(&self) -> u32 {
        (1u64 << (10 + self.size().min(SIZE_4G))).wrapping_sub(1) as u32
    }
    fn maps(&self, ea: u32) -> bool {
        self.mas1 & VALID != 0 && (ea ^ self.mas2) & !self.offset_mask() == 0
    }
    fn matches(&self, ea: u32, ts: bool, pid: u8) -> bool {
        let tid = (self.mas1 >> 16) as u8;
        self.maps(ea) && (self.mas1 & TS != 0) == ts && (tid == 0 || tid == pid)
    }
}

/// A TLB hit: the real address and the page attributes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Translation {
    pub real: u32,
    pub write_through: bool,
    pub cache_inhibited: bool,
    pub guarded: bool,
    pub little_endian: bool,
    pub vle: bool,
    /// Whether the page permits the requested access.
    pub allowed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TlbFault {
    Miss,
    /// Something the manual leaves undefined: overlapping entries, a reserved size or TLB.
    Undefined(&'static str),
}

/// The software-managed TLB1.
///
/// Purpose: Translate addresses and serve the TLB instructions.
/// Constraints: An overlap of two valid entries is a programming error, so it is reported
/// instead of picking one.
/// Reference: e200z4RM Rev. 0, chapter 10 and table 10-15; e200z1CORERM Rev. 0, table 6-1
/// Reference: Req: MEM-004, CPU-017, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tlb {
    entries: Vec<Entry>,
    sizes: PageSizes,
}

impl Tlb {
    pub fn new(entries: u8, sizes: PageSizes) -> Self {
        Tlb {
            entries: vec![Entry::default(); usize::from(entries)],
            sizes,
        }
    }

    fn mas1_mask(&self) -> u32 {
        let tsize = match self.sizes {
            PageSizes::PowersOfFour { .. } => 0xF << 8,
            PageSizes::PowersOfTwo => TSIZE,
        };
        VALID | IPROT | 0xFF << 16 | TS | tsize
    }
    fn mas2_mask(&self) -> u32 {
        match self.sizes {
            PageSizes::PowersOfFour { .. } => 0xFFFF_F03F,
            PageSizes::PowersOfTwo => 0xFFFF_FC3F,
        }
    }
    fn mas3_mask(&self) -> u32 {
        (self.mas2_mask() & !0x3F) | 0x3FF
    }
    /// Implemented bits of MAS0 to MAS4 and MAS6, by register number.
    pub fn mas_mask(&self, n: u8) -> u32 {
        let idx = (self.entries.len() as u32).saturating_sub(1);
        match n {
            0 => TLBSEL | idx << 16 | idx,
            1 => self.mas1_mask(),
            2 => self.mas2_mask(),
            3 => self.mas3_mask(),
            4 => TLBSEL | 3 << 16 | (self.mas1_mask() & TSIZE) | 0x3F,
            6 => 0xFF << 16 | 1,
            _ => 0,
        }
    }

    /// Reset leaves one valid page at the reset vector: 4 KB, all permissions, cache
    /// inhibited, protected from invalidation.
    pub fn reset(&mut self, vector: u32, vle: bool) {
        self.entries.fill(Entry::default());
        if let Some(e) = self.entries.first_mut() {
            let page = vector & 0xFFFF_F000;
            e.mas1 = VALID | IPROT | 2 << 7;
            e.mas2 = page | I | if vle { VLE } else { 0 };
            e.mas3 = page | 0x3F;
        }
    }

    fn find(&self, ea: u32, ts: bool, pid: u8) -> Result<usize, TlbFault> {
        let mut hits = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.matches(ea, ts, pid));
        let (i, _) = hits.next().ok_or(TlbFault::Miss)?;
        match hits.next() {
            None => Ok(i),
            Some(_) => Err(TlbFault::Undefined("overlapping TLB entries")),
        }
    }

    pub fn translate(
        &self,
        ea: u32,
        ts: bool,
        pid: u8,
        user: bool,
        want: Permission,
    ) -> Result<Translation, TlbFault> {
        let e = self.entries[self.find(ea, ts, pid)?];
        let off = e.offset_mask();
        // MAS3[26:31] is UX SX UW SW UR SR.
        let bit = match want {
            Permission::Execute => 4,
            Permission::Write => 2,
            Permission::Read => 0,
        } + u32::from(user);
        Ok(Translation {
            real: (e.mas3 & 0xFFFF_FC00 & !off) | (ea & off),
            write_through: e.mas2 & W != 0,
            cache_inhibited: e.mas2 & I != 0,
            guarded: e.mas2 & G != 0,
            little_endian: e.mas2 & E != 0,
            vle: e.mas2 & VLE != 0,
            allowed: e.mas3 >> bit & 1 != 0,
        })
    }

    fn selected(&self, mas: &Mas) -> Result<usize, TlbFault> {
        if mas.mas0 & TLBSEL != TLB1 {
            return Err(TlbFault::Undefined("MAS0[TLBSEL] does not select TLB1"));
        }
        let i = (mas.mas0 >> 16) as usize & 0x3F;
        if i < self.entries.len() {
            Ok(i)
        } else {
            Err(TlbFault::Undefined("MAS0[ESEL] is out of range"))
        }
    }

    pub fn read(&self, mas: &mut Mas) -> Result<(), TlbFault> {
        let e = self.entries[self.selected(mas)?];
        (mas.mas1, mas.mas2, mas.mas3) = (e.mas1, e.mas2, e.mas3);
        Ok(())
    }

    pub fn write(&mut self, mas: &Mas) -> Result<(), TlbFault> {
        let i = self.selected(mas)?;
        let e = Entry {
            mas1: mas.mas1 & self.mas1_mask(),
            mas2: mas.mas2 & self.mas2_mask(),
            mas3: mas.mas3 & self.mas3_mask(),
        };
        let ok = match self.sizes {
            PageSizes::PowersOfFour { max } => (1..=u32::from(max)).contains(&(e.size() / 2)),
            PageSizes::PowersOfTwo => e.size() <= SIZE_4G,
        };
        if e.mas1 & VALID != 0 && !ok {
            return Err(TlbFault::Undefined("reserved page size"));
        }
        self.entries[i] = e;
        Ok(())
    }

    /// Loads the MAS registers for software to refill a missing page.
    pub fn record_miss(&self, mas: &mut Mas, ea: u32, ts: bool, pid: u8) {
        self.defaults(mas, ea, ts);
        // TIDSELD 00 selects PID0; the other codes give a zero TID.
        let tid = if mas.mas4 >> 16 & 3 == 0 { pid } else { 0 };
        mas.mas1 |= VALID | u32::from(tid) << 16;
        mas.mas6 = u32::from(pid) << 16 | u32::from(ts);
    }

    fn defaults(&self, mas: &mut Mas, ea: u32, ts: bool) {
        let nv = mas.mas0 & 0x3F;
        mas.mas0 = (mas.mas4 & TLBSEL) | nv << 16 | nv;
        mas.mas1 = if ts { TS } else { 0 } | (mas.mas4 & TSIZE);
        mas.mas2 = (ea & self.mas2_mask() & !0x3F) | (mas.mas4 & 0x3F);
        mas.mas3 = 0;
    }

    pub fn search(&self, mas: &mut Mas, ea: u32) -> Result<(), TlbFault> {
        let (pid, ts) = ((mas.mas6 >> 16) as u8, mas.mas6 & 1 != 0);
        match self.find(ea, ts, pid) {
            Ok(i) => {
                mas.mas0 = TLB1 | (i as u32) << 16 | (mas.mas0 & 0x3F);
                self.read(mas)
            }
            Err(TlbFault::Miss) => {
                self.defaults(mas, ea, ts);
                mas.mas1 |= u32::from(pid) << 16;
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// The tlbivax operand: EA[28] selects the TLB and EA[29] asks for all entries.
    pub fn invalidate(&mut self, ea: u32) -> Result<(), TlbFault> {
        if ea & 8 == 0 {
            return Err(TlbFault::Undefined("tlbivax does not select TLB1"));
        }
        for e in &mut self.entries {
            if e.mas1 & IPROT == 0 && (ea & 4 != 0 || e.maps(ea & 0xFFFF_FC00)) {
                e.mas1 &= !VALID;
            }
        }
        Ok(())
    }

    /// MMUCSR0[TLB1_FI].
    pub fn flash_invalidate(&mut self) {
        for e in &mut self.entries {
            if e.mas1 & IPROT == 0 {
                e.mas1 &= !VALID;
            }
        }
    }
}
