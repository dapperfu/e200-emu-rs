//! Embedded floating point: scalar (efs) and vector (evfs) forms, EFPU version 2 included.
//!
//! Purpose: Bind the arithmetic in `fp` to registers, SPEFSCR and the interrupt rules.
//! Constraints: Only the vector forms need MSR\[SPE\]. A round interrupt (`EfpRound`) is taken
//! after the destination is written: the core must save the address of the next instruction.
//! Reference: e200_references/cores/e200z4_Power_Architecture_Core_Reference_Manual_[e200z4RM].pdf, chapter 6
//! Reference: Req: ISA-027, CPU-015, IMPL-005, plans/20261230_215228_e200-sim-parallel-build.md

use super::fp::{self, Elem, Round};
use super::prim::{hi, join, lo, spefscr as sc};
use super::require_spe;
use crate::{CpuState, Exception, ExecEnv, Flow, Op};
use std::cmp::Ordering;

const LOW: u32 = sc::FG | sc::FX | sc::FINV | sc::FDBZ | sc::FUNF | sc::FOVF;
const HIGH: u32 = sc::FGH | sc::FXH | sc::FINVH | sc::FDBZH | sc::FUNFH | sc::FOVFH;

/// Records the status of one operation and decides on an interrupt.
///
/// `Ok(true)` asks for the truncated results followed by a round interrupt. A data interrupt
/// leaves the destination alone.
/// Reference: e200z4RM Rev. 0, sections 6.2.3 and 6.2.5
fn status(cpu: &mut CpuState, high: &Elem, low: &Elem) -> Result<bool, Exception> {
    let either = |f: fn(&Elem) -> bool| f(high) || f(low);
    let mut s = cpu.spefscr & !(LOW | HIGH);
    let mut data = false;
    for (flag, h, l, sticky, enable) in [
        (
            (|e| e.inv) as fn(&Elem) -> bool,
            sc::FINVH,
            sc::FINV,
            sc::FINVS,
            sc::FINVE,
        ),
        (|e| e.dbz, sc::FDBZH, sc::FDBZ, sc::FDBZS, sc::FDBZE),
        (|e| e.unf, sc::FUNFH, sc::FUNF, sc::FUNFS, sc::FUNFE),
        (|e| e.ovf, sc::FOVFH, sc::FOVF, sc::FOVFS, sc::FOVFE),
    ] {
        if flag(high) {
            s |= h | sticky;
        }
        if flag(low) {
            s |= l | sticky;
        }
        data |= either(flag) && s & enable != 0;
    }
    if data {
        cpu.spefscr = s;
        return Err(Exception::EfpData);
    }
    for (set, bit) in [
        (high.fg, sc::FGH),
        (high.fx, sc::FXH),
        (low.fg, sc::FG),
        (low.fx, sc::FX),
    ] {
        if set {
            s |= bit;
        }
    }
    let inexact = either(Elem::inexact);
    if inexact {
        s |= sc::FINXS;
    }
    cpu.spefscr = s;
    Ok(inexact && s & sc::FINXE != 0)
}

fn mode(cpu: &CpuState) -> Round {
    Round::from_bits(cpu.spefscr & sc::FRMC)
}

fn finish(round: bool) -> Result<Flow, Exception> {
    if round {
        Err(Exception::EfpRound)
    } else {
        Ok(Flow::Next)
    }
}

/// Writes a scalar result. The high half of a 64-bit GPR keeps its value.
fn put(cpu: &mut CpuState, rd: u32, e: Elem) -> Result<Flow, Exception> {
    let round = status(cpu, &Elem::default(), &e)?;
    cpu.set_gpr(rd, if round { e.trunc } else { e.val });
    finish(round)
}

fn put2(cpu: &mut CpuState, rd: u32, h: Elem, l: Elem) -> Result<Flow, Exception> {
    let round = status(cpu, &h, &l)?;
    cpu.set_gpr64(
        rd,
        if round {
            join(h.trunc, l.trunc)
        } else {
            join(h.val, l.val)
        },
    );
    finish(round)
}

/// Scalar and element-wise vector handlers for one operation. `d` is the old destination.
macro_rules! arith {
    ($($efs:ident $evfs:ident: |$a:ident, $b:ident, $d:ident, $m:ident| $e:expr;)*) => {$(
        pub fn $efs(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> Result<Flow, Exception> {
            let [rd, ra, rb, ..] = op.args;
            let ($a, $b, $d, $m) = (cpu.gpr(ra), cpu.gpr(rb), cpu.gpr(rd), mode(cpu));
            put(cpu, rd, $e)
        }
        pub fn $evfs(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> Result<Flow, Exception> {
            require_spe(cpu)?;
            let [rd, ra, rb, ..] = op.args;
            let (a, b, d) = (cpu.gpr64(ra), cpu.gpr64(rb), cpu.gpr64(rd));
            let $m = mode(cpu);
            let f = |$a: u32, $b: u32, $d: u32| $e;
            put2(cpu, rd, f(hi(a), hi(b), hi(d)), f(lo(a), lo(b), lo(d)))
        }
    )*};
}

arith! {
    efsadd evfsadd: |a, b, _d, m| fp::add(a, b, m);
    efssub evfssub: |a, b, _d, m| fp::sub(a, b, m);
    efsmul evfsmul: |a, b, _d, m| fp::mul(a, b, m);
    efsdiv evfsdiv: |a, b, _d, m| fp::div(a, b, m);
    efsmadd evfsmadd: |a, b, d, m| fp::madd(a, b, d, false, false, m);
    efsmsub evfsmsub: |a, b, d, m| fp::madd(a, b, d, true, false, m);
    efsnmadd evfsnmadd: |a, b, d, m| fp::madd(a, b, d, false, true, m);
    efsnmsub evfsnmsub: |a, b, d, m| fp::madd(a, b, d, true, true, m);
    efsmax evfsmax: |a, b, _d, _m| fp::min_max(a, b, true);
    efsmin evfsmin: |a, b, _d, _m| fp::min_max(a, b, false);
}

/// Handlers with one source, which is the second operand field.
macro_rules! unary {
    ($($efs:ident $evfs:ident: |$v:ident, $m:ident| $e:expr;)*) => {$(
        pub fn $efs(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> Result<Flow, Exception> {
            let [rd, rs, ..] = op.args;
            let ($v, $m) = (cpu.gpr(rs), mode(cpu));
            put(cpu, rd, $e)
        }
        pub fn $evfs(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> Result<Flow, Exception> {
            require_spe(cpu)?;
            let [rd, rs, ..] = op.args;
            let (v, $m) = (cpu.gpr64(rs), mode(cpu));
            let f = |$v: u32| $e;
            put2(cpu, rd, f(hi(v)), f(lo(v)))
        }
    )*};
}

unary! {
    efsabs evfsabs: |v, _m| fp::sign_op(v, 0x7FFF_FFFF, 0);
    efsnabs evfsnabs: |v, _m| fp::sign_op(v, 0x7FFF_FFFF, 0x8000_0000);
    efsneg evfsneg: |v, _m| fp::sign_op(v, 0xFFFF_FFFF, 0x8000_0000);
    efssqrt evfssqrt: |v, m| fp::sqrt(v, m);
    efscfui evfscfui: |v, m| fp::from_int(v, false, false, m);
    efscfsi evfscfsi: |v, m| fp::from_int(v, true, false, m);
    efscfuf evfscfuf: |v, m| fp::from_int(v, false, true, m);
    efscfsf evfscfsf: |v, m| fp::from_int(v, true, true, m);
    efsctui evfsctui: |v, m| fp::to_int(v, false, false, m);
    efsctsi evfsctsi: |v, m| fp::to_int(v, true, false, m);
    efsctuf evfsctuf: |v, m| fp::to_int(v, false, true, m);
    efsctsf evfsctsf: |v, m| fp::to_int(v, true, true, m);
    efsctuiz evfsctuiz: |v, _m| fp::to_int(v, false, false, Round::Zero);
    efsctsiz evfsctsiz: |v, _m| fp::to_int(v, true, false, Round::Zero);
    efscfh evfscfh: |v, _m| fp::from_half(v);
    efscth evfscth: |v, m| fp::to_half(v, m);
}

/// CR field of a two-element comparison: high, low, either, both.
/// Reference: e200z4RM Rev. 0, evfscmpeq
pub(super) fn cr2(h: bool, l: bool) -> u32 {
    u32::from(h) << 3 | u32::from(l) << 2 | u32::from(h | l) << 1 | u32::from(h & l)
}

/// Comparison handlers. The `tst` forms never touch SPEFSCR and take no interrupt.
///
/// Assumptions: scalar forms leave three CR bits undefined; they read as zero here.
macro_rules! compare {
    ($($cmp:ident $vcmp:ident $tst:ident $vtst:ident: $ord:expr;)*) => {$(
        pub fn $cmp(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> Result<Flow, Exception> {
            let [_, ra, rb, ..] = op.args;
            check(cpu, u64::from(cpu.gpr(ra)), u64::from(cpu.gpr(rb)))?;
            scalar_compare(cpu, op, $ord)
        }
        pub fn $tst(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> Result<Flow, Exception> {
            scalar_compare(cpu, op, $ord)
        }
        pub fn $vcmp(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> Result<Flow, Exception> {
            require_spe(cpu)?;
            let [_, ra, rb, ..] = op.args;
            check(cpu, cpu.gpr64(ra), cpu.gpr64(rb))?;
            vector_compare(cpu, op, $ord)
        }
        pub fn $vtst(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> Result<Flow, Exception> {
            require_spe(cpu)?;
            vector_compare(cpu, op, $ord)
        }
    )*};
}

compare! {
    efscmpgt evfscmpgt efststgt evfststgt: Ordering::Greater;
    efscmplt evfscmplt efststlt evfststlt: Ordering::Less;
    efscmpeq evfscmpeq efststeq evfststeq: Ordering::Equal;
}

/// Records invalid comparison operands.
fn check(cpu: &mut CpuState, a: u64, b: u64) -> Result<(), Exception> {
    let e = |a, b| Elem {
        inv: fp::compare_invalid(a, b),
        ..Elem::default()
    };
    status(cpu, &e(hi(a), hi(b)), &e(lo(a), lo(b))).map(|_| ())
}
fn scalar_compare(cpu: &mut CpuState, op: &Op, want: Ordering) -> Result<Flow, Exception> {
    let [crf, ra, rb, ..] = op.args;
    let c = fp::compare(cpu.gpr(ra), cpu.gpr(rb)) == want;
    cpu.set_cr_field(crf, u32::from(c) << 2);
    Ok(Flow::Next)
}
fn vector_compare(cpu: &mut CpuState, op: &Op, want: Ordering) -> Result<Flow, Exception> {
    let [crf, ra, rb, ..] = op.args;
    let (a, b) = (cpu.gpr64(ra), cpu.gpr64(rb));
    let c = |a, b| fp::compare(a, b) == want;
    cpu.set_cr_field(crf, cr2(c(hi(a), hi(b)), c(lo(a), lo(b))));
    Ok(Flow::Next)
}

/// Vector handlers that combine elements across lanes. Operands are the high and low elements
/// of rA and rB; the two expressions are the high and the low result.
macro_rules! cross {
    ($($name:ident: |$ah:ident, $al:ident, $bh:ident, $bl:ident, $m:ident| $h:expr, $l:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, _: &mut dyn ExecEnv, op: &Op) -> Result<Flow, Exception> {
            require_spe(cpu)?;
            let [rd, ra, rb, ..] = op.args;
            let (a, b, $m) = (cpu.gpr64(ra), cpu.gpr64(rb), mode(cpu));
            let ($ah, $al, $bh, $bl) = (hi(a), lo(a), hi(b), lo(b));
            put2(cpu, rd, $h, $l)
        }
    )*};
}

cross! {
    evfsaddsub: |ah, al, bh, bl, m| fp::add(ah, bh, m), fp::sub(al, bl, m);
    evfssubadd: |ah, al, bh, bl, m| fp::sub(ah, bh, m), fp::add(al, bl, m);
    evfssum: |ah, al, bh, bl, m| fp::add(ah, al, m), fp::add(bh, bl, m);
    evfsdiff: |ah, al, bh, bl, m| fp::sub(ah, al, m), fp::sub(bh, bl, m);
    evfssumdiff: |ah, al, bh, bl, m| fp::add(ah, al, m), fp::sub(bh, bl, m);
    evfsdiffsum: |ah, al, bh, bl, m| fp::sub(ah, al, m), fp::add(bh, bl, m);
    evfsaddx: |ah, al, bh, bl, m| fp::add(al, bh, m), fp::add(ah, bl, m);
    evfssubx: |ah, al, bh, bl, m| fp::sub(al, bh, m), fp::sub(ah, bl, m);
    evfsaddsubx: |ah, al, bh, bl, m| fp::add(al, bh, m), fp::sub(ah, bl, m);
    evfssubaddx: |ah, al, bh, bl, m| fp::sub(al, bh, m), fp::add(ah, bl, m);
    evfsmulx: |ah, al, bh, bl, m| fp::mul(al, bh, m), fp::mul(ah, bl, m);
    evfsmule: |ah, _al, bh, bl, m| fp::mul(ah, bh, m), fp::mul(ah, bl, m);
    evfsmulo: |_ah, al, bh, bl, m| fp::mul(al, bh, m), fp::mul(al, bl, m);
}

/// Double-precision forms, which e200 cores with a vector unit define but do not implement.
/// Reference: e200z4RM Rev. 0, table 6-15 note 1
pub fn efd(cpu: &mut CpuState, _: &mut dyn ExecEnv, _: &Op) -> Result<Flow, Exception> {
    require_spe(cpu)?;
    Err(Exception::UnimplementedOperation)
}
