//! Single-precision arithmetic of the embedded floating-point units, on integers only.
//!
//! Purpose: Give bit-identical results on every host.
//! Rationale: The units are not IEEE 754 machines. They never produce infinity, NaN or a
//! denormalized number: invalid inputs saturate, tiny results become zero, and denormalized
//! inputs count as zero.
//! Reference: e200_references/cores/e200z4_Power_Architecture_Core_Reference_Manual_[e200z4RM].pdf, sections 6.2 to 6.4, tables 6-2 to 6-12
//! Reference: Req: CPU-015, ISA-027, plans/20261230_215228_e200-sim-parallel-build.md

/// SPEFSCR\[FRMC\].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Round {
    Nearest,
    Zero,
    Up,
    Down,
}

impl Round {
    pub const fn from_bits(b: u32) -> Round {
        match b & 3 {
            0 => Round::Nearest,
            1 => Round::Zero,
            2 => Round::Up,
            _ => Round::Down,
        }
    }
}

/// One result element with its status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Elem {
    pub val: u32,
    /// The result a round interrupt handler gets: truncated, with `fg` and `fx` telling it how
    /// to finish the rounding.
    pub trunc: u32,
    pub fg: bool,
    pub fx: bool,
    pub inv: bool,
    pub dbz: bool,
    pub unf: bool,
    pub ovf: bool,
}

const SIGN: u32 = 1 << 31;
const MAX: u32 = 0x7F7F_FFFF;
const HALF_MAX: u32 = 0x7BFF;

impl Elem {
    fn exact(val: u32) -> Elem {
        Elem {
            val,
            trunc: val,
            ..Elem::default()
        }
    }
    fn invalid(val: u32) -> Elem {
        Elem {
            inv: true,
            ..Elem::exact(val)
        }
    }
    pub fn inexact(&self) -> bool {
        self.fg | self.fx | self.unf | self.ovf
    }
    /// Marks an invalid input. Guard and sticky are then cleared.
    fn with_inv(mut self, inv: bool) -> Elem {
        if inv {
            self.inv = true;
            self.fg = false;
            self.fx = false;
        }
        self
    }
    fn negated(mut self) -> Elem {
        self.val ^= SIGN;
        self.trunc ^= SIGN;
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Zero,
    Denorm,
    Norm,
    Inf,
    Nan,
}

fn class(v: u32) -> Class {
    match ((v >> 23) & 0xFF, v & 0x7F_FFFF) {
        (0, 0) => Class::Zero,
        (0, _) => Class::Denorm,
        (0xFF, 0) => Class::Inf,
        (0xFF, _) => Class::Nan,
        _ => Class::Norm,
    }
}
fn huge(v: u32) -> bool {
    matches!(class(v), Class::Inf | Class::Nan)
}
fn tiny(v: u32) -> bool {
    matches!(class(v), Class::Zero | Class::Denorm)
}
fn special(v: u32) -> bool {
    !matches!(class(v), Class::Zero | Class::Norm)
}
fn max_of(sign: u32) -> u32 {
    (sign & SIGN) | MAX
}

/// An exact value: `mant * 2^exp`.
#[derive(Clone, Copy)]
struct Num {
    neg: bool,
    mant: u128,
    exp: i32,
}

/// A normalized operand. Denormalized operands count as zero.
fn num(v: u32) -> Num {
    let neg = v & SIGN != 0;
    if tiny(v) {
        return Num {
            neg,
            mant: 0,
            exp: 0,
        };
    }
    Num {
        neg,
        mant: u128::from(v & 0x7F_FFFF | 0x80_0000),
        exp: ((v >> 23) & 0xFF) as i32 - 150,
    }
}

/// Right shift that reports whether a set bit was lost.
fn shr_sticky(v: u128, n: u32) -> (u128, bool) {
    if n >= 128 {
        (0, v != 0)
    } else {
        (v >> n, v & ((1 << n) - 1) != 0)
    }
}

/// Whether the magnitude grows by one unit.
fn round_up(neg: bool, odd: bool, g: bool, x: bool, mode: Round) -> bool {
    match mode {
        Round::Nearest => g && (x || odd),
        Round::Zero => false,
        Round::Up => !neg && (g || x),
        Round::Down => neg && (g || x),
    }
}

/// Destination format: fraction bits, exponent bias and the largest finite magnitude.
struct Format {
    frac: u32,
    bias: i32,
    sign: u32,
    max: u32,
}
const SINGLE: Format = Format {
    frac: 23,
    bias: 127,
    sign: SIGN,
    max: MAX,
};
const HALF: Format = Format {
    frac: 10,
    bias: 15,
    sign: 0x8000,
    max: HALF_MAX,
};

/// Rounds a nonzero value to `f`. Overflow and underflow are found after rounding.
/// `below` tells that a nonzero amount under the last bit of `n.mant` is missing.
/// `tiny_neg` is the sign of an underflowed result.
///
/// Assumptions: when only the rounded value reaches the smallest normal number, the truncated
/// result keeps the fraction with a zero exponent. One unit added to it gives the rounded value.
fn pack(n: Num, below: bool, f: &Format, mode: Round, tiny_neg: bool) -> Elem {
    let msb = 127 - n.mant.leading_zeros();
    let (kept, g, x) = if msb > f.frac {
        let s = msb - f.frac;
        let (k, x) = shr_sticky(n.mant, s - 1);
        (k >> 1, k & 1 != 0, x | below)
    } else {
        (n.mant << (f.frac - msb), false, below)
    };
    let e = msb as i32 + n.exp + f.bias;
    let up = round_up(n.neg, kept & 1 != 0, g, x, mode);
    let sign = if n.neg { f.sign } else { 0 };
    let carry = up && kept + 1 == 1 << (f.frac + 1);
    let final_e = e + i32::from(carry);
    // The bias is also the largest exponent.
    if final_e > 2 * f.bias {
        return Elem {
            ovf: true,
            ..Elem::exact(sign | f.max)
        };
    }
    if final_e < 1 {
        return Elem {
            unf: true,
            ..Elem::exact(if tiny_neg { f.sign } else { 0 })
        };
    }
    let trunc = ((e as u32) << f.frac) | (kept as u32 & ((1 << f.frac) - 1));
    Elem {
        val: sign | (trunc + u32::from(up)),
        trunc: sign | trunc,
        fg: g,
        fx: x,
        ..Elem::default()
    }
}

/// Sum of two exact values. The second result reports a missing nonzero amount below the sum.
fn sum(a: Num, b: Num) -> (Num, bool) {
    let (h, l) = if a.mant != 0 && (b.mant == 0 || a.exp >= b.exp) {
        (a, b)
    } else {
        (b, a)
    };
    if l.mant == 0 {
        return (h, false);
    }
    // Operands have at most 48 bits, so 64 more bits lose nothing that affects rounding.
    let gap = h.exp.wrapping_sub(l.exp) as u32;
    let left = gap.min(64);
    let hm = h.mant << left;
    let (lm, below) = shr_sticky(l.mant, gap - left);
    let exp = h.exp - left as i32;
    if h.neg == l.neg {
        (
            Num {
                neg: h.neg,
                mant: hm + lm,
                exp,
            },
            below,
        )
    } else if hm >= lm + u128::from(below) {
        (
            Num {
                neg: h.neg,
                mant: hm - lm - u128::from(below),
                exp,
            },
            below,
        )
    } else {
        (
            Num {
                neg: l.neg,
                mant: lm - hm,
                exp,
            },
            false,
        )
    }
}

/// Rounds a sum. A zero sum of unlike signs is +0, or -0 when rounding down.
fn pack_sum(a: Num, b: Num, mode: Round) -> Elem {
    let down = mode == Round::Down;
    let (s, below) = sum(a, b);
    if s.mant == 0 {
        let neg = if a.mant == 0 && b.mant == 0 && a.neg == b.neg {
            a.neg
        } else {
            down
        };
        return Elem::exact(if neg { SIGN } else { 0 });
    }
    pack(s, below, &SINGLE, mode, down)
}

pub fn add(a: u32, b: u32, mode: Round) -> Elem {
    if huge(a) {
        return Elem::invalid(max_of(a));
    }
    if huge(b) {
        return Elem::invalid(max_of(b));
    }
    pack_sum(num(a), num(b), mode).with_inv(special(a) | special(b))
}

pub fn sub(a: u32, b: u32, mode: Round) -> Elem {
    add(a, b ^ SIGN, mode)
}

fn product(a: u32, b: u32) -> Num {
    let (x, y) = (num(a), num(b));
    Num {
        neg: x.neg != y.neg,
        mant: x.mant * y.mant,
        exp: x.exp + y.exp,
    }
}

pub fn mul(a: u32, b: u32, mode: Round) -> Elem {
    let sign = (a ^ b) & SIGN;
    let inv = special(a) | special(b);
    if tiny(a) || tiny(b) {
        return Elem::exact(sign).with_inv(inv);
    }
    if inv {
        return Elem::invalid(max_of(sign));
    }
    pack(product(a, b), false, &SINGLE, mode, sign != 0)
}

pub fn div(a: u32, b: u32, mode: Round) -> Elem {
    let sign = (a ^ b) & SIGN;
    if huge(b) {
        return Elem::invalid(sign);
    }
    if class(b) == Class::Zero && class(a) == Class::Norm {
        return Elem {
            dbz: true,
            ..Elem::exact(max_of(sign))
        };
    }
    if tiny(b) || huge(a) {
        return Elem::invalid(max_of(sign));
    }
    if tiny(a) {
        return Elem::exact(sign).with_inv(special(a));
    }
    let (x, y) = (num(a), num(b));
    let n = x.mant << 40;
    let q = Num {
        neg: sign != 0,
        mant: n / y.mant,
        exp: x.exp - y.exp - 40,
    };
    pack(q, n % y.mant != 0, &SINGLE, mode, sign != 0)
}

/// The fused forms `[-](a * b [-] d)`. `negate` flips the rounded result.
///
/// Constraints: e200z4RM Rev. 0, table 6-3 prints -operand_d for nmsub with A zero, B zero or
/// norm and D norm. All other rows and the definition of the form give +operand_d, used here.
pub fn madd(a: u32, b: u32, d: u32, subtract: bool, negate: bool, mode: Round) -> Elem {
    let d = if subtract { d ^ SIGN } else { d };
    let inv = special(a) | special(b) | special(d);
    let r = if !tiny(a) && !tiny(b) && (huge(a) || huge(b)) {
        Elem::exact(max_of(a ^ b))
    } else if huge(d) {
        Elem::exact(max_of(d))
    } else {
        pack_sum(product(a, b), num(d), mode)
    };
    let r = r.with_inv(inv);
    if negate { r.negated() } else { r }
}

pub fn sqrt(a: u32, mode: Round) -> Elem {
    match class(a) {
        Class::Zero => return Elem::exact(a),
        Class::Denorm => return Elem::invalid(a & SIGN),
        _ if a & SIGN != 0 => return Elem::invalid(SIGN),
        Class::Inf | Class::Nan => return Elem::invalid(MAX),
        Class::Norm => {}
    }
    let n = num(a);
    // An even exponent with enough fraction bits for guard and sticky.
    let s = 38 + (n.exp & 1);
    let m = (n.mant << s) as u64;
    let root = m.isqrt();
    let r = Num {
        neg: false,
        mant: u128::from(root),
        exp: (n.exp - s) / 2,
    };
    pack(r, root * root != m, &SINGLE, mode, false)
}

/// Orders by value, with -0 below +0 and NaN beyond infinity.
fn total_order(v: u32) -> i32 {
    let m = (v & !SIGN) as i32;
    if v & SIGN != 0 { -1 - m } else { m }
}

pub fn min_max(a: u32, b: u32, max: bool) -> Elem {
    let nan = |v| class(v) == Class::Nan;
    let pick = match (nan(a), nan(b)) {
        (true, false) => b,
        (false, true) => a,
        _ if (total_order(a) >= total_order(b)) == max => a,
        _ => b,
    };
    let r = match class(pick) {
        Class::Denorm => pick & SIGN,
        Class::Inf | Class::Nan => max_of(pick),
        _ => pick,
    };
    Elem::exact(r).with_inv(special(a) | special(b))
}

/// Orders two operands as plain numbers. Infinity and NaN are large numbers here.
pub fn compare(a: u32, b: u32) -> std::cmp::Ordering {
    let key = |v: u32| {
        let m = (v & !SIGN) as i32;
        if v & SIGN != 0 { -m } else { m }
    };
    key(a).cmp(&key(b))
}
pub fn compare_invalid(a: u32, b: u32) -> bool {
    special(a) | special(b)
}

/// Sign operations: `(v & and) ^ xor`. Special operands only set the invalid flag.
pub fn sign_op(v: u32, and: u32, xor: u32) -> Elem {
    Elem::exact((v & and) ^ xor).with_inv(special(v))
}

/// Integer or fraction to single. A fraction has its binary point at the top.
pub fn from_int(v: u32, signed: bool, fraction: bool, mode: Round) -> Elem {
    if v == 0 {
        return Elem::exact(0);
    }
    let neg = signed && v & SIGN != 0;
    let mag = if neg { v.wrapping_neg() } else { v };
    let exp = match (fraction, signed) {
        (false, _) => 0,
        (true, true) => -31,
        (true, false) => -32,
    };
    pack(
        Num {
            neg,
            mant: u128::from(mag),
            exp,
        },
        false,
        &SINGLE,
        mode,
        neg,
    )
}

/// Single to integer or fraction, saturating.
pub fn to_int(v: u32, signed: bool, fraction: bool, mode: Round) -> Elem {
    let neg = v & SIGN != 0;
    let limit = match (signed, neg) {
        (true, false) => 0x7FFF_FFFF,
        (true, true) => 0x8000_0000,
        (false, false) => 0xFFFF_FFFF,
        (false, true) => 0,
    };
    match class(v) {
        Class::Zero => return Elem::exact(0),
        Class::Denorm | Class::Nan => return Elem::invalid(0),
        Class::Inf => return Elem::invalid(limit),
        Class::Norm if neg && !signed => return Elem::exact(0),
        Class::Norm => {}
    }
    let n = num(v);
    let exp = n.exp
        + match (fraction, signed) {
            (false, _) => 0,
            (true, true) => 31,
            (true, false) => 32,
        };
    // A 24-bit mantissa above 2^9 units exceeds 32 bits.
    if exp > 8 {
        return Elem::invalid(limit);
    }
    let (int, g, x) = if exp >= 0 {
        (n.mant << exp, false, false)
    } else {
        let (k, x) = shr_sticky(n.mant, exp.unsigned_abs() - 1);
        (k >> 1, k & 1 != 0, x)
    };
    let up = round_up(neg, int & 1 != 0, g, x, mode);
    let rounded = int + u128::from(up);
    if rounded > u128::from(limit) {
        return Elem::invalid(limit);
    }
    let sign = |m: u128| {
        if neg {
            (m as u32).wrapping_neg()
        } else {
            m as u32
        }
    };
    Elem {
        val: sign(rounded),
        trunc: sign(int),
        fg: g,
        fx: x,
        ..Elem::default()
    }
}

/// Half precision, in the low halfword of `v`, to single.
pub fn from_half(v: u32) -> Elem {
    let sign = (v & 0x8000) << 16;
    let (e, f) = ((v >> 10) & 0x1F, v & 0x3FF);
    match (e, f) {
        (0, 0) => Elem::exact(sign),
        (0, _) => Elem::invalid(sign),
        (0x1F, _) => Elem::invalid(max_of(sign)),
        _ => Elem::exact(sign | ((e + 112) << 23) | (f << 13)),
    }
}

/// Single to half precision, zero-extended.
pub fn to_half(v: u32, mode: Round) -> Elem {
    let sign = (v & SIGN) >> 16;
    match class(v) {
        Class::Zero => Elem::exact(sign),
        Class::Denorm => Elem::invalid(sign),
        Class::Inf | Class::Nan => Elem::invalid(sign | HALF_MAX),
        Class::Norm => pack(num(v), false, &HALF, mode, sign != 0),
    }
}
