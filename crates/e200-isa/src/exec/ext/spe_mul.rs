//! SPE 1.1 multiplies. Each handler covers one family and reads the form from the opcode bits.
//!
//! Purpose: Compute exact products, combine them with the accumulator, then saturate or wrap.
//! Rationale: Opcode bits 23 to 31 name accumulation, sign, size and type in all forms alike.
//! Constraints: SPEPEM Rev. 0 and e200z4RM Rev. 0 differ for the saturating fractional
//! accumulating forms. The core manual is followed: the accumulation saturates, and OV also
//! reports a saturated product.
//! Reference: e200_references/cores/e200z4_Power_Architecture_Core_Reference_Manual_[e200z4RM].pdf, sections 7.7 and tables 7-10 to 7-14
//! Reference: Req: ISA-025, IMPL-005, CPU-013, plans/20261230_215228_e200-sim-parallel-build.md

use super::prim::*;
use super::require_spe;
use super::spe::set_both;
use crate::{CpuState, Exception, ExecEnv, Flow, Op};

type R = Result<Flow, Exception>;

#[derive(Clone, Copy)]
struct Form {
    /// Bit 23.
    accumulate: bool,
    /// Bit 24: subtract the product from the accumulator.
    negative: bool,
    /// Bit 26 of a form that does not accumulate: copy the result to the accumulator.
    to_acc: bool,
    /// Bit 28.
    modulo: bool,
    /// Bit 29: odd halfwords, or the high part of a word product.
    odd: bool,
    ty: Ty,
}

impl Form {
    fn new(op: &Op) -> Form {
        let bit = |n: u32| op.word & 1 << (31 - n) != 0;
        Form {
            accumulate: bit(23),
            negative: bit(24),
            to_acc: bit(26) && !bit(23),
            modulo: bit(28),
            odd: bit(29),
            ty: match (bit(30), bit(31)) {
                (true, _) => Ty::Sf,
                (_, true) => Ty::Si,
                _ => Ty::Ui,
            },
        }
    }
    fn sum(self, acc: i128, p: i128) -> i128 {
        if self.negative { acc - p } else { acc + p }
    }
    fn halves(self, v: u32) -> u16 {
        if self.odd { odd(v) } else { even(v) }
    }
    /// One 32-bit result element and its overflow. `p` is an exact product of the element size.
    fn element(self, acc: u32, p: i128) -> (u32, bool) {
        let signed = self.ty.signed();
        let mut v = p;
        let mut ov = false;
        if !self.modulo && self.ty == Ty::Sf {
            (v, ov) = sat(v, 32, true);
        }
        if self.accumulate {
            v = self.sum(ext(acc.into(), 32, signed), v);
            if !self.modulo {
                let (limited, over) = sat(v, 32, signed);
                (v, ov) = (limited, ov | over);
            }
        }
        (v as u32, ov)
    }
    /// Writes two elements, the accumulator if the form says so, and the overflow bits.
    fn put(self, cpu: &mut CpuState, rd: u32, h: i128, l: i128) -> R {
        let (h, oh) = self.element(hi(cpu.acc), h);
        let (l, ol) = self.element(lo(cpu.acc), l);
        if !self.modulo {
            set_ov2(cpu, oh, ol);
        }
        self.put64(cpu, rd, join(h, l))
    }
    fn put64(self, cpu: &mut CpuState, rd: u32, v: u64) -> R {
        if self.accumulate || self.to_acc {
            set_both(cpu, rd, v);
        } else {
            cpu.set_gpr64(rd, v);
        }
        Ok(Flow::Next)
    }
}

fn decode(cpu: &CpuState, op: &Op) -> Result<(Form, u32, u64, u64), Exception> {
    require_spe(cpu)?;
    let [rd, ra, rb, ..] = op.args;
    Ok((Form::new(op), rd, cpu.gpr64(ra), cpu.gpr64(rb)))
}

/// evmh{e,o}{umi,smi,smf,ssf}\[a\] and evmh{e,o}{um,us,sm,ss}{i,f}{aa,an}w.
pub fn half(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let (f, rd, a, b) = decode(cpu, op)?;
    let p = |a: u32, b: u32| mul16(f.halves(a), f.halves(b), f.ty);
    f.put(cpu, rd, p(hi(a), hi(b)), p(lo(a), lo(b)))
}

/// evmh{e,o}g{umi,smi,smf}{aa,an}: one product of the low element into the 64-bit accumulator.
pub fn half_guarded(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let (f, rd, a, b) = decode(cpu, op)?;
    let p = mul16(f.halves(lo(a)), f.halves(lo(b)), f.ty);
    let v = f.sum(cpu.acc.into(), p);
    f.put64(cpu, rd, v as u64)
}

/// evmwh{umi,smi,smf,ssf}\[a\], evmwlumi\[a\] and evmwl{um,us,sm,ss}i{aa,an}w: half of each
/// 64-bit word product.
pub fn word_part(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let (f, rd, a, b) = decode(cpu, op)?;
    let p = |a: u32, b: u32| {
        let p = mul32(a, b, f.ty);
        if f.odd {
            p >> 32
        } else {
            ext(p as u64, 32, f.ty.signed())
        }
    };
    f.put(cpu, rd, p(hi(a), hi(b)), p(lo(a), lo(b)))
}

/// evmw{umi,smi,smf,ssf}\[a,aa,an\]: the 64-bit product of the low words.
pub fn word(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let (f, rd, a, b) = decode(cpu, op)?;
    let p = mul32(lo(a), lo(b), f.ty);
    let acc = |cpu: &CpuState| ext(cpu.acc, 64, true);
    if f.modulo {
        let v = if f.accumulate { f.sum(acc(cpu), p) } else { p };
        return f.put64(cpu, rd, v as u64);
    }
    // Only evmwssf\[a,aa,an\] saturates.
    let (mut v, mut ov) = sat(p, 64, true);
    if f.accumulate {
        let (limited, over) = sat(f.sum(acc(cpu), v), 64, true);
        (v, ov) = (limited, ov | over);
    }
    set_ov2(cpu, false, ov);
    f.put64(cpu, rd, v as u64)
}
