//! SPE 1.1 arithmetic, logic, shifts, moves, compares and accumulator forms without a multiply.
//!
//! Purpose: State each form as one exact expression per 32-bit element.
//! Constraints: Every form except brinc needs MSR\[SPE\].
//! Reference: e200_references/cores/e200z4_Power_Architecture_Core_Reference_Manual_[e200z4RM].pdf, section 7.7
//! Reference: Req: ISA-025, IMPL-005, CPU-013, plans/20261230_215228_e200-sim-parallel-build.md

use super::efpu::cr2;
use super::prim::*;
use super::require_spe;
use crate::{CpuState, Exception, ExecEnv, Flow, Op};

type R = Result<Flow, Exception>;

/// Forms where each result element depends on the elements of rA and rB in the same place.
macro_rules! elements {
    ($($name:ident: |$a:ident, $b:ident| $e:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
            require_spe(cpu)?;
            let [rd, ra, rb, ..] = op.args;
            let (a, b) = (cpu.gpr64(ra), cpu.gpr64(rb));
            let f = |$a: u32, $b: u32| -> u32 { $e };
            cpu.set_gpr64(rd, join(f(hi(a), hi(b)), f(lo(a), lo(b))));
            Ok(Flow::Next)
        }
    )*};
}

elements! {
    evaddw: |a, b| a.wrapping_add(b);
    evsubfw: |a, b| b.wrapping_sub(a);
    evand: |a, b| a & b;
    evandc: |a, b| a & !b;
    evxor: |a, b| a ^ b;
    evor: |a, b| a | b;
    evnor: |a, b| !(a | b);
    eveqv: |a, b| !(a ^ b);
    evorc: |a, b| a | !b;
    evnand: |a, b| !(a & b);
    // Word shifts take 6-bit amounts, the rotate takes 5 bits.
    evslw: |a, b| a.unbounded_shl(b & 63);
    evsrwu: |a, b| a.unbounded_shr(b & 63);
    evsrws: |a, b| (a as i32).unbounded_shr(b & 63) as u32;
    evrlw: |a, b| a.rotate_left(b & 31);
}

/// Forms with one source register and an optional 5-bit immediate.
macro_rules! immediates {
    ($($name:ident: |$a:ident, $n:ident| $e:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
            require_spe(cpu)?;
            let [rd, ra, $n, ..] = op.args;
            let a = cpu.gpr64(ra);
            let f = |$a: u32| -> u32 { $e };
            cpu.set_gpr64(rd, join(f(hi(a)), f(lo(a))));
            Ok(Flow::Next)
        }
    )*};
}

immediates! {
    evabs: |a, _n| (a as i32).wrapping_abs() as u32;
    evneg: |a, _n| a.wrapping_neg();
    evextsb: |a, _n| a as i8 as u32;
    evextsh: |a, _n| a as i16 as u32;
    evrndw: |a, _n| a.wrapping_add(0x8000) & 0xFFFF_0000;
    evcntlzw: |a, _n| a.leading_zeros();
    evcntlsw: |a, _n| cntls32(a);
    evslwi: |a, n| a << (n & 31);
    evsrwiu: |a, n| a >> (n & 31);
    evsrwis: |a, n| ((a as i32) >> (n & 31)) as u32;
    evrlwi: |a, n| a.rotate_left(n & 31);
}

/// Forms with the immediate in the rA field.
macro_rules! first_immediate {
    ($($name:ident: |$n:ident, $b:ident| $e:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
            require_spe(cpu)?;
            let [rd, $n, rb, ..] = op.args;
            let b = cpu.gpr64(rb);
            let f = |$b: u32| -> u32 { $e };
            cpu.set_gpr64(rd, join(f(hi(b)), f(lo(b))));
            Ok(Flow::Next)
        }
    )*};
}

first_immediate! {
    evaddiw: |n, b| b.wrapping_add(n);
    evsubifw: |n, b| b.wrapping_sub(n);
    // The splat forms have no rB field, which then reads as r0 and is ignored.
    evsplati: |n, _b| n;
    evsplatfi: |n, _b| n << 27;
}

/// Forms that pick one element of rA and one of rB.
macro_rules! merges {
    ($($name:ident: $a:ident, $b:ident;)*) => {$(
        pub fn $name(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
            require_spe(cpu)?;
            let [rd, ra, rb, ..] = op.args;
            cpu.set_gpr64(rd, join($a(cpu.gpr64(ra)), $b(cpu.gpr64(rb))));
            Ok(Flow::Next)
        }
    )*};
}

merges! {
    evmergehi: hi, hi;
    evmergelo: lo, lo;
    evmergehilo: hi, lo;
    evmergelohi: lo, hi;
}

macro_rules! compares {
    ($($name:ident $ty:ty: $op:tt;)*) => {$(
        pub fn $name(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
            require_spe(cpu)?;
            let [crf, ra, rb, ..] = op.args;
            let (a, b) = (cpu.gpr64(ra), cpu.gpr64(rb));
            let c = |x: u32, y: u32| (x as $ty) $op (y as $ty);
            cpu.set_cr_field(crf, cr2(c(hi(a), hi(b)), c(lo(a), lo(b))));
            Ok(Flow::Next)
        }
    )*};
}

compares! {
    evcmpgtu u32: >;
    evcmpgts i32: >;
    evcmpltu u32: <;
    evcmplts i32: <;
    evcmpeq u32: ==;
}

/// Selects elements by the two most significant bits of CR field crfS.
pub fn evsel(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    require_spe(cpu)?;
    let [rd, ra, rb, crf, ..] = op.args;
    let (a, b, c) = (cpu.gpr64(ra), cpu.gpr64(rb), cpu.cr_field(crf));
    let h = if c & 8 != 0 { a } else { b };
    let l = if c & 4 != 0 { a } else { b };
    cpu.set_gpr64(rd, join(hi(h), lo(l)));
    Ok(Flow::Next)
}

/// Bit-reversed increment. It works on 32-bit registers and is legal with MSR\[SPE\] clear.
/// Reference: e200z4RM Rev. 0, brinc: 16 mask bits
pub fn brinc(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let [rd, ra, rb, ..] = op.args;
    let (a, mask) = (cpu.gpr(ra), odd(cpu.gpr(rb)));
    cpu.set_gpr(rd, join16(even(a), brinc16(odd(a), mask) & mask));
    Ok(Flow::Next)
}

/// Copies rA to rD and the accumulator.
pub fn evmra(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    require_spe(cpu)?;
    let [rd, ra, ..] = op.args;
    let v = cpu.gpr64(ra);
    set_both(cpu, rd, v);
    Ok(Flow::Next)
}

pub(super) fn set_both(cpu: &mut CpuState, rd: u32, v: u64) {
    cpu.acc = v;
    cpu.set_gpr64(rd, v);
}

/// Adds rA to each accumulator element, or subtracts it. The flags are (signed, saturating).
macro_rules! accumulates {
    ($($name:ident: $op:tt, $signed:literal, $sat:literal;)*) => {$(
        pub fn $name(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
            require_spe(cpu)?;
            let [rd, ra, ..] = op.args;
            let (acc, a) = (cpu.acc, cpu.gpr64(ra));
            let x = |v: u32| ext(v.into(), 32, $signed);
            let (h, l) = (x(hi(acc)) $op x(hi(a)), x(lo(acc)) $op x(lo(a)));
            let v = if $sat {
                let ((h, oh), (l, ol)) = (sat(h, 32, $signed), sat(l, 32, $signed));
                set_ov2(cpu, oh, ol);
                join(h as u32, l as u32)
            } else {
                join(h as u32, l as u32)
            };
            set_both(cpu, rd, v);
            Ok(Flow::Next)
        }
    )*};
}

accumulates! {
    evaddumiaaw: +, false, false;
    evaddsmiaaw: +, true, false;
    evaddusiaaw: +, false, true;
    evaddssiaaw: +, true, true;
    evsubfumiaaw: -, false, false;
    evsubfsmiaaw: -, true, false;
    evsubfusiaaw: -, false, true;
    evsubfssiaaw: -, true, true;
}

/// Divides each element. A quotient that does not fit, or a zero divisor, sets the overflow bit
/// of its element.
fn divide(cpu: &mut CpuState, op: &Op, signed: bool) -> R {
    require_spe(cpu)?;
    let [rd, ra, rb, ..] = op.args;
    let (a, b) = (cpu.gpr64(ra), cpu.gpr64(rb));
    let f = |a: u32, b: u32| {
        let (x, y) = (ext(a.into(), 32, signed), ext(b.into(), 32, signed));
        if y == 0 {
            // The limit on the side of the dividend.
            let v = if x < 0 {
                i128::from(i32::MIN)
            } else {
                i128::from(u32::MAX)
            };
            (sat(v, 32, signed).0, true)
        } else {
            sat(x / y, 32, signed)
        }
    };
    let ((h, oh), (l, ol)) = (f(hi(a), hi(b)), f(lo(a), lo(b)));
    set_ov2(cpu, oh, ol);
    cpu.set_gpr64(rd, join(h as u32, l as u32));
    Ok(Flow::Next)
}
pub fn evdivws(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    divide(cpu, op, true)
}
pub fn evdivwu(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    divide(cpu, op, false)
}
