use crate::{Mas, Permission};
use serde::{Deserialize, Serialize};

const VALID: u32 = 1 << 31;
const IPROT: u32 = 1 << 30;
const SEL_MPU: u32 = 2 << 28;
const RO: u32 = 1 << 26;
const DEBUG: u32 = 1 << 25;
const INST: u32 = 1 << 24;
const SHD: u32 = 1 << 23;
const IOVR: u32 = 1 << 7;
const GOVR: u32 = 1 << 6;
const I: u32 = 1 << 3;
const G: u32 = 1 << 1;
/// Bits 26 and 27 of MAS0 read as ones.
const MAS0_ONES: u32 = 3 << 4;
/// Bits kept in an entry. SEL and ESEL come from its position.
const ENTRY: u32 = VALID | IPROT | RO | DEBUG | INST | SHD | 0x7FC0 | I | G;

/// MPU0CSR0 bits.
pub mod mpu0csr0 {
    pub const TIDCTL: u32 = 1 << 3;
    pub const MPUFI: u32 = 1 << 1;
    pub const MPUEN: u32 = 1;
    pub const DEBUG_ENABLES: u32 = 7 << 5;
    /// Everything software can write except the self-clearing invalidate.
    pub const WRITABLE: u32 = 0xFC00 | DEBUG_ENABLES | TIDCTL | MPUEN;
}
use mpu0csr0::{DEBUG_ENABLES, MPUEN, TIDCTL};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    mas0: u32,
    mas1: u32,
    upper: u32,
    lower: u32,
}

/// Who makes an access, for matching and permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MpuAccess {
    pub ea: u32,
    pub len: u32,
    pub pid: u8,
    pub user: bool,
    pub want: Permission,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MpuResult {
    pub allowed: bool,
    pub cache_inhibited: bool,
    pub guarded: bool,
}

/// The core MPU of the MPC57xx cores with 24 entries: 6 instruction, 12 data, 6 shared.
///
/// Purpose: Check each access against address ranges and serve mpure and mpuwe.
/// Assumptions: With several matching entries, one that permits the access is enough. The
/// manual does not state the rule. Attributes are the OR of the matching entries unless an
/// entry overrides them.
/// Constraints: Debug entries are not modeled, so using one is reported.
/// Reference: MPC5744PRM Rev. 6, 15.9
/// Reference: Req: MEM-005, CPU-017, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mpu {
    inst: [Entry; 6],
    data: [Entry; 12],
    shared: [Entry; 6],
    pub csr0: u32,
}

impl Default for Mpu {
    fn default() -> Self {
        let e = Entry::default();
        Mpu {
            inst: [e; 6],
            data: [e; 12],
            shared: [e; 6],
            csr0: 0,
        }
    }
}

impl Mpu {
    /// Implemented bits of MAS0 to MAS3 as software writes them.
    pub fn mas_mask(n: u8) -> u32 {
        match n {
            0 => ENTRY | 3 << 28 | 0xF << 16,
            1 => 0x00FF_00FF,
            2 | 3 => u32::MAX,
            _ => 0,
        }
    }
    /// Bits that always read as one.
    pub fn mas_ones(n: u8) -> u32 {
        if n == 0 { MAS0_ONES } else { 0 }
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    fn all(&self) -> impl Iterator<Item = &Entry> {
        self.inst.iter().chain(&self.data).chain(&self.shared)
    }

    fn slot(&mut self, mas0: u32) -> Option<&mut Entry> {
        let i = (mas0 >> 16 & 0xF) as usize;
        match (mas0 & SHD != 0, mas0 & INST != 0) {
            (true, _) => self.shared.get_mut(i),
            (false, true) => self.inst.get_mut(i),
            (false, false) => self.data.get_mut(i),
        }
    }

    /// mpure. `Err` names a selection the manual leaves undefined.
    pub fn read(&mut self, mas: &mut Mas) -> Result<(), &'static str> {
        if mas.mas0 & 3 << 28 != SEL_MPU {
            return Ok(());
        }
        let position = mas.mas0 & (3 << 28 | 0xF << 16 | SHD);
        let inst = if mas.mas0 & SHD == 0 {
            mas.mas0 & INST
        } else {
            0
        };
        let e = *self.slot(mas.mas0).ok_or("MAS0[ESEL] is out of range")?;
        mas.mas0 = e.mas0 | position | inst | MAS0_ONES;
        (mas.mas1, mas.mas2, mas.mas3) = (e.mas1, e.upper, e.lower);
        Ok(())
    }

    /// mpuwe. A read-only entry keeps its contents.
    pub fn write(&mut self, mas: &Mas) -> Result<(), &'static str> {
        if mas.mas0 & 3 << 28 != SEL_MPU {
            return Ok(());
        }
        if mas.mas0 & VALID != 0 && mas.mas0 >> 13 & 3 == 3 {
            return Err("reserved MAS0[UAMSK]");
        }
        // Dedicated instruction entries have no guarded attribute.
        let absent = if mas.mas0 & (INST | SHD) == INST {
            GOVR | G
        } else {
            0
        };
        let e = self.slot(mas.mas0).ok_or("MAS0[ESEL] is out of range")?;
        if e.mas0 & RO == 0 {
            *e = Entry {
                mas0: mas.mas0 & ENTRY & !absent,
                mas1: mas.mas1 & Self::mas_mask(1),
                upper: mas.mas2,
                lower: mas.mas3,
            };
        }
        Ok(())
    }

    /// MPU0CSR0[MPUFI].
    pub fn flash_invalidate(&mut self) {
        for e in self
            .inst
            .iter_mut()
            .chain(&mut self.data)
            .chain(&mut self.shared)
        {
            if e.mas0 & IPROT == 0 {
                e.mas0 &= !VALID;
            }
        }
    }

    fn matches(&self, e: &Entry, a: &MpuAccess) -> bool {
        let inst = e.mas0 & INST != 0;
        if e.mas0 & VALID == 0 || inst != (a.want == Permission::Execute) {
            return false;
        }
        let tid = (e.mas1 >> 16) as u8;
        let ignore_tid = tid == 0 || (!a.user && self.csr0 & TIDCTL != 0);
        if !ignore_tid && (tid ^ a.pid) & !(e.mas1 as u8) != 0 {
            return false;
        }
        let ea = a.ea & u32::MAX >> (e.mas0 >> 12 & 7);
        (e.lower..=e.upper).contains(&ea)
    }

    /// Without protection every access is allowed, with no attributes.
    pub fn enabled(&self) -> bool {
        self.csr0 & MPUEN != 0
    }

    /// Checks one access. The range is tested at its first and last byte.
    pub fn check(&self, a: MpuAccess) -> Result<MpuResult, &'static str> {
        if !self.enabled() {
            return Ok(MpuResult {
                allowed: true,
                ..Default::default()
            });
        }
        let first = self.check_byte(&a)?;
        let end = a.ea.wrapping_add(a.len.saturating_sub(1));
        if end == a.ea {
            return Ok(first);
        }
        let last = self.check_byte(&MpuAccess { ea: end, ..a })?;
        Ok(MpuResult {
            allowed: first.allowed && last.allowed,
            cache_inhibited: first.cache_inhibited || last.cache_inhibited,
            guarded: first.guarded || last.guarded,
        })
    }

    fn check_byte(&self, a: &MpuAccess) -> Result<MpuResult, &'static str> {
        // MAS0[20:23] is UW, SW, UX/UR, SX/SR.
        let perm = 1 << (8 + u32::from(a.user) + 2 * u32::from(a.want == Permission::Write));
        let (mut hit, mut allowed) = (false, false);
        let (mut or, mut over, mut over_mask) = (0, 0, 0);
        for e in self.all().filter(|e| self.matches(e, a)) {
            if e.mas0 & DEBUG != 0 {
                if self.csr0 & DEBUG_ENABLES != 0 {
                    return Err("MPU debug entries");
                }
                continue;
            }
            hit = true;
            allowed |= e.mas0 & perm != 0;
            or |= e.mas0 & (I | G);
            for (ctl, bit) in [(IOVR, I), (GOVR, G)] {
                if e.mas0 & ctl != 0 {
                    over_mask |= bit;
                    over |= e.mas0 & bit;
                }
            }
        }
        // MPU0CSR0[16:21] is BYPSR, BYPSW, BYPSX, BYPUR, BYPUW, BYPUX.
        let n = match a.want {
            Permission::Read => 0,
            Permission::Write => 1,
            Permission::Execute => 2,
        } + 3 * u32::from(a.user);
        let attrs = (or & !over_mask) | over;
        Ok(MpuResult {
            allowed: if hit {
                allowed
            } else {
                self.csr0 & 0x8000 >> n != 0
            },
            cache_inhibited: attrs & I != 0,
            guarded: attrs & G != 0 && a.want != Permission::Execute,
        })
    }
}
