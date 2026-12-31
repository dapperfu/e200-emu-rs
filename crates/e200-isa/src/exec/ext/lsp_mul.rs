//! LSP multiplies and dot products. Each handler covers one family, and the opcode fields HS, TY,
//! ACC and R/S select the form.
//!
//! Purpose: Compute exact products, combine them with the accumulator, then round, saturate or
//! wrap once.
//! Rationale: The manual describes 55 groups of forms that differ only in these fields. An exact
//! sum in `i128` replaces their intermediate widths.
//! Reference: e200_references, Lightweight Signal Processing APU reference manual (LSPAPURM) Rev. 3, section 1.6.5 and table 16
//! Reference: Req: ISA-028, IMPL-005, CPU-013, plans/20261230_215228_e200-sim-parallel-build.md

use super::lsp::{pair, set_pair};
use super::prim::*;
use crate::{CpuState, Exception, ExecEnv, Flow, Op};

type R = Result<Flow, Exception>;

/// Opcode fields of a multiply.
#[derive(Clone, Copy)]
struct Form {
    /// Bits 25:26, the halfword selection.
    hs: u32,
    /// Bits 27:28.
    ty: Ty,
    /// Bits 29:30: none, add, subtract, or subtract high and add low.
    acc: u32,
    /// Bit 31: round for fractions, saturate for integers.
    last: bool,
}

impl Form {
    fn new(op: &Op) -> Form {
        let w = op.word;
        Form {
            hs: w >> 5 & 3,
            ty: Ty::from_bits(w >> 3),
            acc: w >> 1 & 3,
            last: w & 1 != 0,
        }
    }
    fn fraction(self) -> bool {
        self.ty == Ty::Sf
    }
    /// Combines a product with the accumulator value `d` of the same element.
    fn accumulate(self, d: i128, p: i128, high: bool) -> i128 {
        match self.acc {
            0 => p,
            1 => d + p,
            2 => d - p,
            _ if high => d - p,
            _ => d + p,
        }
    }
    /// A 32-bit result with the overflow of its saturation.
    fn word(self, d: u32, p: i128, high: bool) -> (u32, bool) {
        let v = self.accumulate(ext(d.into(), 32, self.ty.signed()), p, high);
        let (v, ov) = match (self.fraction(), self.last) {
            (true, true) => {
                let (v, ov) = sat(round(v, 16) >> 16, 16, true);
                (v << 16, ov)
            }
            (true, false) => sat(v, 32, true),
            (false, true) => sat(v, 32, self.ty.signed()),
            (false, false) => (v, false),
        };
        (v as u32, ov)
    }
    /// Rounds an exact fraction to a guarded format with `n` fewer fraction bits.
    fn guard(self, p: i128, n: u32) -> i128 {
        if self.last { round(p, n) >> n } else { p >> n }
    }
}

/// Halfword product. The saturating fractional forms limit minus one times minus one.
fn limited(a: u16, b: u16, ty: Ty) -> i128 {
    let p = mul16(a, b, ty);
    if ty == Ty::Sf { p.min(0x7FFF_FFFF) } else { p }
}

/// Operands of a single halfword product: even/even, even/odd, odd/odd.
fn single(a: u32, b: u32, hs: u32) -> (u16, u16) {
    (
        if hs & 2 == 0 { even(a) } else { odd(a) },
        if hs == 0 { even(b) } else { odd(b) },
    )
}

/// Operands of the high and the low product of the vector forms UL, LL, UU and XL.
fn vector(a: u32, b: u32, hs: u32) -> [(u16, u16); 2] {
    match hs {
        0 => [(even(a), even(b)), (odd(a), odd(b))],
        1 => [(odd(a), even(b)), (odd(a), odd(b))],
        2 => [(even(a), even(b)), (even(a), odd(b))],
        _ => [(odd(a), odd(b)), (even(a), odd(b))],
    }
}

/// Sum or difference of the two halfword products of a dot product.
fn dot_product(a: u32, b: u32, f: Form, mul: fn(u16, u16, Ty) -> i128) -> i128 {
    let (h, l) = if f.hs & 1 == 0 {
        (even(a), odd(a))
    } else {
        (odd(a), even(a))
    };
    let (h, l) = (mul(h, even(b), f.ty), mul(l, odd(b), f.ty));
    if f.hs & 2 == 0 { h + l } else { h - l }
}

/// Reads the operands: opcode fields, rD, and the values of rA and rB.
fn decode(cpu: &CpuState, op: &Op) -> (Form, u32, u32, u32) {
    let [rd, ra, rb, ..] = op.args;
    (Form::new(op), rd, cpu.gpr(ra), cpu.gpr(rb))
}

/// Adds an exact product to rD:rD+1, modulo 2^64.
fn put_guarded(cpu: &mut CpuState, rd: u32, f: Form, p: i128) -> R {
    let v = f.accumulate(pair(cpu, rd).into(), p, true);
    set_pair(cpu, rd, v as u64);
    Ok(Flow::Next)
}

/// zmh{e,eo,o}g{ui,si,sui,smf}\[aa,an\]: halfword product into a doubleword.
pub fn mh_guarded(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let (f, rd, a, b) = decode(cpu, op);
    let (x, y) = single(a, b, f.hs);
    put_guarded(cpu, rd, f, mul16(x, y, f.ty))
}

/// zvdotph\[x\]g{a,s}{ui,si,sui,smf}\[aa,an\]: dot product into a doubleword.
pub fn dot_guarded(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let (f, rd, a, b) = decode(cpu, op);
    put_guarded(cpu, rd, f, dot_product(a, b, f, mul16))
}

/// zmwg{ui,si,sui}\[aa,an\]\[s\] and zmwgsmf\[r\]\[aa,an\]: word product into a doubleword.
pub fn mw_guarded(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let (f, rd, a, b) = decode(cpu, op);
    let p = mul32(a, b, f.ty);
    if f.fraction() {
        return put_guarded(cpu, rd, f, f.guard(p, 16));
    }
    if !f.last {
        return put_guarded(cpu, rd, f, p);
    }
    let signed = f.ty.signed();
    let (v, ov) = sat(
        f.accumulate(ext(pair(cpu, rd), 64, signed), p, true),
        64,
        signed,
    );
    set_ov(cpu, ov);
    set_pair(cpu, rd, v as u64);
    Ok(Flow::Next)
}

/// Fraction forms with a 9.23 result. Their TY field does not hold the operand type.
fn guarded_word(cpu: &CpuState, op: &Op) -> (Form, u32, u32, u32) {
    let (f, rd, a, b) = decode(cpu, op);
    (Form { ty: Ty::Sf, ..f }, rd, a, b)
}

/// zmh{e,eo,o}gwsmf\[r\]\[aa,an\].
pub fn mh_gw(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let (f, rd, a, b) = guarded_word(cpu, op);
    let (x, y) = single(a, b, f.hs);
    let v = f.accumulate(cpu.gpr(rd).into(), f.guard(mul16(x, y, f.ty), 8), true);
    cpu.set_gpr(rd, v as u32);
    Ok(Flow::Next)
}

/// zvdotph\[x\]gw{a,s}smf\[r\]\[aa,an\].
pub fn dot_gw(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let (f, rd, a, b) = guarded_word(cpu, op);
    let p = f.guard(dot_product(a, b, f, mul16), 8);
    let v = f.accumulate(cpu.gpr(rd).into(), p, true);
    cpu.set_gpr(rd, v as u32);
    Ok(Flow::Next)
}

/// zvmh{ul,ll,uu,xl}gwsmf\[r\]\[aa,an,anp\].
pub fn vmh_gw(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let (f, rd, a, b) = guarded_word(cpu, op);
    let [(xh, yh), (xl, yl)] = vector(a, b, f.hs);
    let (ph, pl) = (
        f.guard(mul16(xh, yh, f.ty), 8),
        f.guard(mul16(xl, yl, f.ty), 8),
    );
    let h = f.accumulate(cpu.gpr(rd).into(), ph, true);
    let l = f.accumulate(cpu.gpr(rd | 1).into(), pl, false);
    set_pair(cpu, rd, join(h as u32, l as u32));
    Ok(Flow::Next)
}

/// Whether a form reports overflow. A plain fractional product is limited without a report.
fn reports(f: Form) -> bool {
    if f.fraction() { f.acc != 0 } else { f.last }
}

/// zmh{e,eo,o}{ui,si,sui}\[aa,an\]\[s\] and zmh{e,eo,o}sf\[r\]\[aas,ans\].
pub fn mh(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let (f, rd, a, b) = decode(cpu, op);
    let (x, y) = single(a, b, f.hs);
    let (v, ov) = f.word(cpu.gpr(rd), limited(x, y, f.ty), true);
    if reports(f) {
        set_ov(cpu, ov);
    }
    cpu.set_gpr(rd, v);
    Ok(Flow::Next)
}

/// zvmh{ul,ll,uu,xl}{ui,si,sui}\[aa,an,anp\]\[s\] and the sf forms.
pub fn vmh(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let (f, rd, a, b) = decode(cpu, op);
    let [(xh, yh), (xl, yl)] = vector(a, b, f.hs);
    let (h, oh) = f.word(cpu.gpr(rd), limited(xh, yh, f.ty), true);
    let (l, ol) = f.word(cpu.gpr(rd | 1), limited(xl, yl, f.ty), false);
    if reports(f) {
        set_ov(cpu, oh | ol);
    }
    set_pair(cpu, rd, join(h, l));
    Ok(Flow::Next)
}

/// zvdotph\[x\]{a,s}{ui,si,sui}\[aa,an\]\[s\] and the sf forms, which always report overflow.
pub fn dot(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let (f, rd, a, b) = decode(cpu, op);
    let (v, ov) = f.word(cpu.gpr(rd), dot_product(a, b, f, limited), true);
    if f.fraction() || f.last {
        set_ov(cpu, ov);
    }
    cpu.set_gpr(rd, v);
    Ok(Flow::Next)
}

/// zvmh{ui,si,sui}\[aa,an\]h\[s\] and zvmhsf\[r\]\[aa,an\]h\[s\]: two halfword results.
///
/// Constraints: LSPAPURM Rev. 3, section 1.6.5.12 adds the high product to the low element. Its
/// text and figure use the low product, as is done here.
pub fn vmh_h(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let (f, rd, a, b) = decode(cpu, op);
    let old = cpu.gpr(rd);
    let element = |d: u16, x: u16, y: u16| {
        let (d, p) = (ext(d.into(), 16, f.ty.signed()), limited(x, y, f.ty));
        match (f.fraction(), f.last) {
            (true, r) => {
                let v = f.accumulate(d << 16, p, true);
                sat(if r { round(v, 16) } else { v } >> 16, 16, true)
            }
            (false, true) => sat(f.accumulate(d, p, true), 16, f.ty.signed()),
            (false, false) => (f.accumulate(d, p, true), false),
        }
    };
    let (h, oh) = element(even(old), even(a), even(b));
    let (l, ol) = element(odd(old), odd(a), odd(b));
    if reports(f) {
        set_ov(cpu, oh | ol);
    }
    cpu.set_gpr(rd, join16(h as u16, l as u16));
    Ok(Flow::Next)
}

/// zmwl{ui,si,sui}\[aa,an\]\[s\] and zmwsf\[r\]\[aas,ans\]: the low or the fractional high word.
pub fn mw(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let (f, rd, a, b) = decode(cpu, op);
    let p = mul32(a, b, f.ty);
    let (v, ov) = if f.fraction() {
        let d = ext(cpu.gpr(rd).into(), 32, true) << 32;
        let v = f.accumulate(d, p.min(i64::MAX.into()), true);
        sat(if f.last { round(v, 32) } else { v } >> 32, 32, true)
    } else {
        let (v, ov) = f.word(cpu.gpr(rd), p, true);
        (v.into(), ov)
    };
    if reports(f) {
        set_ov(cpu, ov);
    }
    cpu.set_gpr(rd, v as u32);
    Ok(Flow::Next)
}
