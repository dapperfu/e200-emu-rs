//! Fixed-point building blocks shared by SPE and LSP: lanes, products, rounding, saturation and
//! the SPEFSCR overflow bits.
//!
//! Purpose: Give every form the same few tested primitives.
//! Rationale: All products and sums fit in `i128`, so a range check on the exact value replaces
//! the per-form guard bits of the manuals.
//! Reference: Req: IMPL-005, IMPL-006, CPU-013, plans/20261230_215228_e200-sim-parallel-build.md

use crate::CpuState;

/// SPEFSCR bits (e200z4RM Rev. 0, table 7-1). The H bits belong to the high element.
pub mod spefscr {
    pub const SOVH: u32 = 1 << 31;
    pub const OVH: u32 = 1 << 30;
    pub const FGH: u32 = 1 << 29;
    pub const FXH: u32 = 1 << 28;
    pub const FINVH: u32 = 1 << 27;
    pub const FDBZH: u32 = 1 << 26;
    pub const FUNFH: u32 = 1 << 25;
    pub const FOVFH: u32 = 1 << 24;
    pub const FINXS: u32 = 1 << 21;
    pub const FINVS: u32 = 1 << 20;
    pub const FDBZS: u32 = 1 << 19;
    pub const FUNFS: u32 = 1 << 18;
    pub const FOVFS: u32 = 1 << 17;
    pub const SOV: u32 = 1 << 15;
    pub const OV: u32 = 1 << 14;
    pub const FG: u32 = 1 << 13;
    pub const FX: u32 = 1 << 12;
    pub const FINV: u32 = 1 << 11;
    pub const FDBZ: u32 = 1 << 10;
    pub const FUNF: u32 = 1 << 9;
    pub const FOVF: u32 = 1 << 8;
    pub const FINXE: u32 = 1 << 6;
    pub const FINVE: u32 = 1 << 5;
    pub const FDBZE: u32 = 1 << 4;
    pub const FUNFE: u32 = 1 << 3;
    pub const FOVFE: u32 = 1 << 2;
    pub const FRMC: u32 = 3;
}

pub const fn hi(v: u64) -> u32 {
    (v >> 32) as u32
}
pub const fn lo(v: u64) -> u32 {
    v as u32
}
pub const fn join(h: u32, l: u32) -> u64 {
    ((h as u64) << 32) | l as u64
}
/// The even (more significant) halfword.
pub const fn even(v: u32) -> u16 {
    (v >> 16) as u16
}
/// The odd (less significant) halfword.
pub const fn odd(v: u32) -> u16 {
    v as u16
}
pub const fn join16(e: u16, o: u16) -> u32 {
    ((e as u32) << 16) | o as u32
}

/// Operand interpretation, in the order of the LSP TY field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ty {
    /// Unsigned by unsigned integer.
    Ui,
    /// Signed by signed integer.
    Si,
    /// Signed (first operand) by unsigned integer.
    Sui,
    /// Signed fraction. The product is doubled to drop the redundant sign bit.
    Sf,
}

impl Ty {
    pub const fn from_bits(b: u32) -> Ty {
        match b & 3 {
            0 => Ty::Ui,
            1 => Ty::Si,
            2 => Ty::Sui,
            _ => Ty::Sf,
        }
    }
    pub const fn signed(self) -> bool {
        !matches!(self, Ty::Ui)
    }
}

/// Exact product of two halfwords. Minus one times minus one is plus one, not minus one.
pub const fn mul16(a: u16, b: u16, ty: Ty) -> i128 {
    match ty {
        Ty::Ui => a as i128 * b as i128,
        Ty::Si => a as i16 as i128 * b as i16 as i128,
        Ty::Sui => a as i16 as i128 * b as i128,
        Ty::Sf => 2 * (a as i16 as i128 * b as i16 as i128),
    }
}

/// Exact product of two words.
pub const fn mul32(a: u32, b: u32, ty: Ty) -> i128 {
    match ty {
        Ty::Ui => a as i128 * b as i128,
        Ty::Si => a as i32 as i128 * b as i32 as i128,
        Ty::Sui => a as i32 as i128 * b as i128,
        Ty::Sf => 2 * (a as i32 as i128 * b as i32 as i128),
    }
}

/// Extends a `bits`-wide value to its signed or unsigned meaning.
pub const fn ext(v: u64, bits: u32, signed: bool) -> i128 {
    let s = 128 - bits;
    if signed {
        ((v as i128) << s) >> s
    } else {
        ((v as u128) << s >> s) as i128
    }
}

/// Limits `v` to the signed or unsigned range of `bits`. The flag reports a changed value.
pub const fn sat(v: i128, bits: u32, signed: bool) -> (i128, bool) {
    let (min, max) = if signed {
        (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
    } else {
        (0, (1i128 << bits) - 1)
    };
    if v < min {
        (min, true)
    } else if v > max {
        (max, true)
    } else {
        (v, false)
    }
}

/// Adds half a unit at bit `n` and clears the bits below it (LSPAPURM Rev. 3, section 1.6.1.8).
pub const fn round(v: i128, n: u32) -> i128 {
    ((v + (1 << (n - 1))) >> n) << n
}

/// Records an overflow in the low element. The LSP and the 64-bit SPE forms use this.
pub fn set_ov(cpu: &mut CpuState, ov: bool) {
    cpu.spefscr &= !spefscr::OV;
    if ov {
        cpu.spefscr |= spefscr::OV | spefscr::SOV;
    }
}

/// Records overflow for the high and the low element.
pub fn set_ov2(cpu: &mut CpuState, h: bool, l: bool) {
    set_ov(cpu, l);
    cpu.spefscr &= !spefscr::OVH;
    if h {
        cpu.spefscr |= spefscr::OVH | spefscr::SOVH;
    }
}

/// Increments the masked bits of `a` as if they were in reversed order. Other bits of the
/// result come from the all-ones fill and are not meaningful.
/// Reference: e200z4RM Rev. 0, brinc; LSPAPURM Rev. 3, section 1.6.3.1
pub const fn brinc16(a: u16, mask: u16) -> u16 {
    (a | !mask).reverse_bits().wrapping_add(1).reverse_bits()
}

/// Leading bits equal to the sign bit, counting the sign bit.
pub const fn cntls32(v: u32) -> u32 {
    if (v as i32) < 0 {
        (!v).leading_zeros()
    } else {
        v.leading_zeros()
    }
}
