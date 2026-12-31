//! LSP arithmetic, shifts, packs, moves and compares: every form that does not multiply or
//! access memory.
//!
//! Purpose: State each form as an exact expression on extended operands, followed by one
//! truncating or saturating result step.
//! Constraints: Registers are 32 bits wide. Doubleword operands are register pairs, whose odd rD
//! the decoder already rejects. LSP forms do not need MSR\[SPE\].
//! Reference: e200_references, Lightweight Signal Processing APU reference manual (LSPAPURM) Rev. 3, section 1.6.3
//! Reference: Req: ISA-028, IMPL-005, CPU-013, plans/20261230_215228_e200-sim-parallel-build.md

use super::efpu::cr2;
use super::prim::*;
use crate::{CpuState, Exception, ExecEnv, Flow, Op};

type R = Result<Flow, Exception>;

/// The result step: element width, saturation range (`None` wraps) and a final left shift.
#[derive(Clone, Copy)]
struct Out {
    bits: u32,
    sat: Option<bool>,
    shl: u32,
}
const fn out(bits: u32, sat: Option<bool>, shl: u32) -> Out {
    Out { bits, sat, shl }
}
const M16: Out = out(16, None, 0);
const S16: Out = out(16, Some(true), 0);
const U16: Out = out(16, Some(false), 0);
/// A saturated halfword placed in the high half of a word.
const S16H: Out = out(16, Some(true), 16);
const M32: Out = out(32, None, 0);
const S32: Out = out(32, Some(true), 0);
const U32: Out = out(32, Some(false), 0);
const M64: Out = out(64, None, 0);
const S64: Out = out(64, Some(true), 0);
const U64: Out = out(64, Some(false), 0);

impl Out {
    /// Limits both elements. Saturating forms record an overflow of either one.
    fn apply(self, cpu: &mut CpuState, h: i128, l: i128) -> (u64, u64) {
        let Some(signed) = self.sat else {
            return (h as u64, l as u64);
        };
        let ((h, oh), (l, ol)) = (sat(h, self.bits, signed), sat(l, self.bits, signed));
        set_ov(cpu, oh | ol);
        ((h as u64) << self.shl, (l as u64) << self.shl)
    }
}

/// Operand extension of a form.
const S: bool = true;
const U: bool = false;

/// Exact signed value of the odd halfword of an extended word.
const fn so(v: i128) -> i128 {
    v as i16 as i128
}
const fn uo(v: i128) -> i128 {
    v as u16 as i128
}
/// The doubleword in a register pair. `a` carries the sign.
const fn dw(a: i128, b: i128) -> i128 {
    (a << 32) | (b & 0xFFFF_FFFF)
}

/// The second source operand: register or 5-bit immediate.
fn reg(cpu: &CpuState, v: u32) -> u32 {
    cpu.gpr(v)
}
fn imm(_: &CpuState, v: u32) -> u32 {
    v
}
fn imm2(_: &CpuState, v: u32) -> u32 {
    join16(v as u16, v as u16)
}

/// Forms on the halfwords of rA and rB, giving the even and the odd halfword of rD.
macro_rules! halves {
    ($($name:ident $src:ident $ext:ident $out:ident:
       |$ah:ident, $al:ident, $bh:ident, $bl:ident| $h:expr, $l:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
            let [rd, ra, b, ..] = op.args;
            let (a, b) = (cpu.gpr(ra), $src(cpu, b));
            let x = |v: u16| ext(v.into(), 16, $ext);
            let ($ah, $al, $bh, $bl) = (x(even(a)), x(odd(a)), x(even(b)), x(odd(b)));
            let (h, l) = $out.apply(cpu, $h, $l);
            cpu.set_gpr(rd, join16(h as u16, l as u16));
            Ok(Flow::Next)
        }
    )*};
}

halves! {
    zvaddih imm2 U M16: |ah, al, bh, bl| ah + bh, al + bl;
    zvsubifh imm2 U M16: |ah, al, bh, bl| ah - bh, al - bl;
    zvaddh reg U M16: |ah, al, bh, bl| bh + ah, bl + al;
    zvaddhss reg S S16: |ah, al, bh, bl| bh + ah, bl + al;
    zvaddhus reg U U16: |ah, al, bh, bl| bh + ah, bl + al;
    zvsubfh reg U M16: |ah, al, bh, bl| bh - ah, bl - al;
    zvsubfhss reg S S16: |ah, al, bh, bl| bh - ah, bl - al;
    zvsubfhus reg U U16: |ah, al, bh, bl| bh - ah, bl - al;
    zvaddsubfh reg U M16: |ah, al, bh, bl| bh + ah, bl - al;
    zvaddsubfhss reg S S16: |ah, al, bh, bl| bh + ah, bl - al;
    zvsubfaddh reg U M16: |ah, al, bh, bl| bh - ah, bl + al;
    zvsubfaddhss reg S S16: |ah, al, bh, bl| bh - ah, bl + al;
    zvaddhx reg U M16: |ah, al, bh, bl| bh + al, bl + ah;
    zvaddhxss reg S S16: |ah, al, bh, bl| bh + al, bl + ah;
    zvsubfhx reg U M16: |ah, al, bh, bl| bh - al, bl - ah;
    zvsubfhxss reg S S16: |ah, al, bh, bl| bh - al, bl - ah;
    zvaddsubfhx reg U M16: |ah, al, bh, bl| bh + al, bl - ah;
    zvaddsubfhxss reg S S16: |ah, al, bh, bl| bh + al, bl - ah;
    zvsubfaddhx reg U M16: |ah, al, bh, bl| bh - al, bl + ah;
    zvsubfaddhxss reg S S16: |ah, al, bh, bl| bh - al, bl + ah;
    zvmergehih reg U M16: |ah, _al, bh, _bl| ah, bh;
    zvmergeloh reg U M16: |_ah, al, _bh, bl| al, bl;
    zvmergehiloh reg U M16: |ah, _al, _bh, bl| ah, bl;
    zvmergelohih reg U M16: |_ah, al, bh, _bl| al, bh;
    zvabsh imm S M16: |ah, al, _bh, _bl| ah.abs(), al.abs();
    zvabshs imm S S16: |ah, al, _bh, _bl| ah.abs(), al.abs();
    zvnegh imm S M16: |ah, al, _bh, _bl| -ah, -al;
    zvneghs imm S S16: |ah, al, _bh, _bl| -ah, -al;
    zvnegho imm S M16: |ah, al, _bh, _bl| ah, -al;
    zvneghos imm S S16: |ah, al, _bh, _bl| ah, -al;
    zvsatshuh imm S U16: |ah, al, _bh, _bl| ah, al;
    zvsatuhsh imm U S16: |ah, al, _bh, _bl| ah, al;
    zvcntlsh imm S M16: |ah, al, _bh, _bl| signs16(ah), signs16(al);
    zvcntlzh imm U M16: |ah, al, _bh, _bl| zeros16(ah), zeros16(al);
    // Shift amounts are 5 bits. An exact shift overflows exactly when the manual's masks say so.
    zvslh reg U M16: |ah, al, bh, bl| ah << (bh & 31), al << (bl & 31);
    zvslhi imm2 U M16: |ah, al, bh, bl| ah << (bh & 31), al << (bl & 31);
    zvslhss reg S S16: |ah, al, bh, bl| ah << (bh & 31), al << (bl & 31);
    zvslhiss imm2 S S16: |ah, al, bh, bl| ah << (bh & 31), al << (bl & 31);
    zvslhus reg U U16: |ah, al, bh, bl| ah << (bh & 31), al << (bl & 31);
    zvslhius imm2 U U16: |ah, al, bh, bl| ah << (bh & 31), al << (bl & 31);
    zvsrhs reg S M16: |ah, al, bh, bl| ah >> (bh & 31), al >> (bl & 31);
    zvsrhis imm2 S M16: |ah, al, bh, bl| ah >> (bh & 31), al >> (bl & 31);
    zvsrhu reg U M16: |ah, al, bh, bl| ah >> (bh & 31), al >> (bl & 31);
    zvsrhiu imm2 U M16: |ah, al, bh, bl| ah >> (bh & 31), al >> (bl & 31);
    zvrlh reg U M16: |ah, al, bh, bl| rot16(ah, bh), rot16(al, bl);
    zvrlhi imm2 U M16: |ah, al, bh, bl| rot16(ah, bh), rot16(al, bl);
}

fn signs16(v: i128) -> i128 {
    i128::from(cntls32(v as u32)) - 16
}
fn zeros16(v: i128) -> i128 {
    (v as u16).leading_zeros().into()
}
fn rot16(v: i128, n: i128) -> i128 {
    (v as u16).rotate_left(n as u32 & 15).into()
}

/// Forms that narrow the word in rA to the even halfword of rD, and the word in rB to the odd.
macro_rules! packs {
    ($($name:ident $ext:ident $out:ident: |$v:ident| $e:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
            let [rd, ra, rb, ..] = op.args;
            let f = |r: u32| { let $v = ext(r.into(), 32, $ext); $e };
            let (h, l) = (f(cpu.gpr(ra)), f(cpu.gpr(rb)));
            let (h, l) = $out.apply(cpu, h, l);
            cpu.set_gpr(rd, join16(h as u16, l as u16));
            Ok(Flow::Next)
        }
    )*};
}

packs! {
    zvpkshgwshfrs S S16: |v| round(v, 8) >> 8;
    zvpkswshfrs S S16: |v| round(v, 16) >> 16;
    zvpkswshs S S16: |v| v;
    zvpkswuhs S U16: |v| v;
    zvpkuwuhs U U16: |v| v;
}

/// Forms with a word result. `a` and `b` are the extended words of rA and rB.
macro_rules! words {
    ($($name:ident $src:ident $ext:ident $out:ident: |$a:ident, $b:ident| $e:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
            let [rd, ra, b, ..] = op.args;
            let x = |v: u32| ext(v.into(), 32, $ext);
            let ($a, $b) = (x(cpu.gpr(ra)), x($src(cpu, b)));
            let (v, _) = $out.apply(cpu, $e, 0);
            cpu.set_gpr(rd, v as u32);
            Ok(Flow::Next)
        }
    )*};
}

words! {
    zaddwss reg S S32: |a, b| b + a;
    zaddwus reg U U32: |a, b| b + a;
    zsubfwss reg S S32: |a, b| b - a;
    zsubfwus reg U U32: |a, b| b - a;
    zaddhesw reg S M32: |a, b| (b >> 16) + (a >> 16);
    zaddheuw reg U M32: |a, b| (b >> 16) + (a >> 16);
    zaddhosw reg S M32: |a, b| so(b) + so(a);
    zaddhouw reg U M32: |a, b| uo(b) + uo(a);
    zsubfhesw reg S M32: |a, b| (b >> 16) - (a >> 16);
    zsubfheuw reg U M32: |a, b| (b >> 16) - (a >> 16);
    zsubfhosw reg S M32: |a, b| so(b) - so(a);
    zsubfhouw reg U M32: |a, b| uo(b) - uo(a);
    zabsw imm S M32: |a, _b| a.abs();
    zabsws imm S S32: |a, _b| a.abs();
    znegws imm S S32: |a, _b| -a;
    zcntlsw imm U M32: |a, _b| cntls32(a as u32).into();
    zrndwh imm S M32: |a, _b| round(a, 16);
    zrndwhss imm S S16H: |a, _b| round(a, 16) >> 16;
    zsatswuw imm S U32: |a, _b| a;
    zsatuwsw imm U S32: |a, _b| a;
    zsatswuh imm S U16: |a, _b| a;
    zsatswsh imm S S16: |a, _b| a;
    zsatuwuh imm U U16: |a, _b| a;
    // LSPAPURM Rev. 3, section 1.6.3.72 heads this form zsatuwuh. The opcode table has zsatuwsh.
    zsatuwsh imm U S16: |a, _b| a;
    zsatsdsw reg S S32: |a, b| dw(a, b);
    zsatsduw reg S U32: |a, b| dw(a, b);
    zsatuduw reg U U32: |a, b| dw(a, b);
    zpkswgshfrs reg S S16H: |a, b| round(dw(a, b), 32) >> 32;
    zpkswgswfrs reg S S32: |a, b| round(dw(a, b), 16) >> 16;
    zslwss reg S S32: |a, b| a << (b & 63);
    zslwiss imm S S32: |a, b| a << (b & 63);
    zslwus reg U U32: |a, b| a << (b & 63);
    zslwius imm U U32: |a, b| a << (b & 63);
}

/// Forms with word results in rD and rD+1. `dh` and `dl` are their old values.
macro_rules! pairs {
    ($($name:ident $ext:ident $out:ident:
       |$dh:ident, $dl:ident, $a:ident, $b:ident| $h:expr, $l:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
            let [rd, ra, rb, ..] = op.args;
            let x = |r| ext(cpu.gpr(r).into(), 32, $ext);
            let ($dh, $dl, $a, $b) = (x(rd), x(rd | 1), x(ra), x(rb));
            let (h, l) = $out.apply(cpu, $h, $l);
            set_pair(cpu, rd, join(h as u32, l as u32));
            Ok(Flow::Next)
        }
    )*};
}

pairs! {
    zvaddw U M32: |dh, dl, a, b| dh + a, dl + b;
    zvaddwss S S32: |dh, dl, a, b| dh + a, dl + b;
    zvaddwus U U32: |dh, dl, a, b| dh + a, dl + b;
    zvsubfw U M32: |dh, dl, a, b| dh - a, dl - b;
    zvsubfwss S S32: |dh, dl, a, b| dh - a, dl - b;
    zvsubfwus U U32: |dh, dl, a, b| dh - a, dl - b;
    zvaddsubfw U M32: |dh, dl, a, b| dh + a, dl - b;
    zvaddsubfwss S S32: |dh, dl, a, b| dh + a, dl - b;
    zvsubfaddw U M32: |dh, dl, a, b| dh - a, dl + b;
    zvsubfaddwss S S32: |dh, dl, a, b| dh - a, dl + b;
    zvunpkhgwsf S M32: |_dh, _dl, a, _b| a >> 16 << 8, so(a) << 8;
    zvunpkhsf S M32: |_dh, _dl, a, _b| a >> 16 << 16, so(a) << 16;
    zvunpkhsi S M32: |_dh, _dl, a, _b| a >> 16, so(a);
    zvunpkhui U M32: |_dh, _dl, a, _b| a >> 16, uo(a);
}

/// Forms with a doubleword result in rD:rD+1. `d` is its old value.
macro_rules! doubles {
    ($($name:ident $ext:ident $out:ident: |$d:ident, $a:ident, $b:ident| $e:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
            let [rd, ra, rb, ..] = op.args;
            let x = |r| ext(cpu.gpr(r).into(), 32, $ext);
            let ($d, $a, $b) = (ext(pair(cpu, rd), 64, $ext), x(ra), x(rb));
            let (v, _) = $out.apply(cpu, $e, 0);
            set_pair(cpu, rd, v);
            Ok(Flow::Next)
        }
    )*};
}

doubles! {
    zaddd U M64: |d, a, b| d + dw(a, b);
    zadddss S S64: |d, a, b| d + dw(a, b);
    zadddus U U64: |d, a, b| d + dw(a, b);
    zsubfd U M64: |d, a, b| d - dw(a, b);
    zsubfdss S S64: |d, a, b| d - dw(a, b);
    zsubfdus U U64: |d, a, b| d - dw(a, b);
    zaddwgui U M64: |_d, a, b| b + a;
    zaddwgsi S M64: |_d, a, b| b + a;
    zaddwgsf S M64: |_d, a, b| (b + a) << 16;
    zsubfwgui U M64: |_d, a, b| b - a;
    zsubfwgsi S M64: |_d, a, b| b - a;
    zsubfwgsf S M64: |_d, a, b| (b - a) << 16;
    zunpkwgsf S M64: |_d, a, _b| a << 16;
}

pub(super) fn pair(cpu: &CpuState, r: u32) -> u64 {
    join(cpu.gpr(r), cpu.gpr(r | 1))
}
pub(super) fn set_pair(cpu: &mut CpuState, r: u32, v: u64) {
    cpu.set_gpr(r, hi(v));
    cpu.set_gpr(r | 1, lo(v));
}

macro_rules! compares {
    ($($name:ident $ty:ty: $op:tt;)*) => {$(
        pub fn $name(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
            let [crf, ra, rb, ..] = op.args;
            let (a, b) = (cpu.gpr(ra), cpu.gpr(rb));
            let c = |x: u16, y: u16| (x as $ty) $op (y as $ty);
            cpu.set_cr_field(crf, cr2(c(even(a), even(b)), c(odd(a), odd(b))));
            Ok(Flow::Next)
        }
    )*};
}

compares! {
    zvcmpgthu u16: >;
    zvcmpgths i16: >;
    zvcmplthu u16: <;
    zvcmplths i16: <;
    zvcmpeqh u16: ==;
}

/// Fills both halfwords with the sign-extended immediate.
pub fn zvsplatih(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let [rd, simm, ..] = op.args;
    cpu.set_gpr(rd, join16(simm as u16, simm as u16));
    Ok(Flow::Next)
}
/// Fills both halfwords with the immediate as a fraction.
pub fn zvsplatfih(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let [rd, simm, ..] = op.args;
    let h = (simm << 11) as u16;
    cpu.set_gpr(rd, join16(h, h));
    Ok(Flow::Next)
}

/// Selects halfwords by the two most significant bits of CR.
pub fn zvselh(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let [rd, ra, rb, ..] = op.args;
    let c = cpu.cr_field(0);
    let mask = if c & 8 != 0 { 0xFFFF_0000 } else { 0 } | if c & 4 != 0 { 0xFFFF } else { 0 };
    cpu.set_gpr(rd, cpu.gpr(ra) & mask | cpu.gpr(rb) & !mask);
    Ok(Flow::Next)
}

/// Extracts a word at byte offset 1 to 3 of rA:rB.
pub fn zxtrw(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let [rd, ra, rb, offset, ..] = op.args;
    let v = join(cpu.gpr(ra), cpu.gpr(rb)) << (8 * (offset & 3));
    cpu.set_gpr(rd, hi(v));
    Ok(Flow::Next)
}

/// Bit-reversed increment of the masked bits of an index.
///
/// Assumptions: the number of mask bits is implementation dependent. 16 bits are used here
/// because the operation is defined on the odd halfwords.
pub fn zbrminc(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let [rd, ra, rb, ..] = op.args;
    let (a, mask) = (cpu.gpr(ra), odd(cpu.gpr(rb)));
    let d = brinc16(odd(a), mask);
    cpu.set_gpr(rd, join16(even(a), odd(a) & !mask | d & mask));
    Ok(Flow::Next)
}

/// Steps the circular buffer index in bits 51:63 of `a` by a biased offset.
///
/// `last` is the byte index of the end of the buffer. An index beyond the buffer and an offset
/// longer than the buffer give a boundedly undefined result, so they stop the run.
/// Reference: LSPAPURM Rev. 3, sections 1.4.3.1 and 1.6.3.2
pub(super) fn circular(a: u32, offset: i32) -> Result<u32, Exception> {
    let last = last_index(a);
    let index = (a & 0x1FFF) as i32;
    let step = if offset >= 0 { offset + 1 } else { offset };
    if index > last || step.abs() > last + 1 {
        return Err(Exception::Unsupported {
            what: format!("circular buffer index or offset out of range: {a:#010x}, {step}"),
        });
    }
    let next = (index + step).rem_euclid(last + 1);
    Ok(a & !0x1FFF | next as u32)
}
/// Byte index of the last byte of the buffer described by `a`.
pub(super) fn last_index(a: u32) -> i32 {
    ((a >> 13 & 0x3FF) << 3 | 7) as i32
}

pub fn zcircinc(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let [rd, ra, rb, ..] = op.args;
    let offset = (cpu.gpr(rb) << 18) as i32 >> 18;
    let v = circular(cpu.gpr(ra), offset)?;
    cpu.set_gpr(rd, v);
    Ok(Flow::Next)
}

/// Signed fractional division, truncated toward zero.
pub fn zdivwsf(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> R {
    let [rd, ra, rb, ..] = op.args;
    let (a, b) = (cpu.gpr(ra) as i32, cpu.gpr(rb) as i32);
    let negative = (a < 0) != (b < 0);
    // A quotient of exactly -1 fits, +1 does not.
    let (q, ov) = if b == 0 {
        (
            if negative {
                i128::from(i32::MIN)
            } else {
                i128::from(i32::MAX)
            },
            true,
        )
    } else {
        sat((i128::from(a) << 31) / i128::from(b), 32, true)
    };
    set_ov(cpu, ov);
    cpu.set_gpr(rd, q as u32);
    Ok(Flow::Next)
}
