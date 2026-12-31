//! SPE 1.1 loads and stores. One handler serves the immediate and the indexed form.
//!
//! Constraints: The doubleword forms need word alignment. Alignment of the others is left to the
//! core, like that of ordinary loads and stores.
//! Reference: e200_references/cores/e200z4_Power_Architecture_Core_Reference_Manual_[e200z4RM].pdf, sections 7.2.6.2 and 7.7
//! Reference: Req: ISA-025, CPU-013, IMPL-005, plans/20261230_215228_e200-sim-parallel-build.md

use super::prim::*;
use super::require_spe;
use crate::{CpuState, Exception, ExecEnv, Flow, Op};
use e200_memory::Width;

type R = Result<Flow, Exception>;

/// Instruction bit 31 selects the immediate form.
fn address(cpu: &CpuState, op: &Op, width: Width, store: bool) -> Result<u32, Exception> {
    require_spe(cpu)?;
    let [_, ra, b, ..] = op.args;
    let base = if ra == 0 { 0 } else { cpu.gpr(ra) };
    let ea = base.wrapping_add(if op.word & 1 != 0 { b } else { cpu.gpr(b) });
    if width.bytes() == 8 && ea & 3 != 0 {
        return Err(Exception::Alignment { ea, store });
    }
    Ok(ea)
}

/// Loads. `v` is the right-aligned memory data, and the result is the 64-bit register.
macro_rules! loads {
    ($($name:ident $w:ident: |$v:ident| $e:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> R {
            let ea = address(cpu, op, Width::$w, false)?;
            let $v = env.load(cpu, ea, Width::$w)?;
            cpu.set_gpr64(op.args[0], $e);
            Ok(Flow::Next)
        }
    )*};
}

fn both(v: u32) -> u64 {
    join(v, v)
}
/// One result element from each halfword of a word.
fn split(v: u64, f: impl Fn(u16) -> u32) -> u64 {
    join(f(even(lo(v))), f(odd(lo(v))))
}
fn sign(h: u16) -> u32 {
    h as i16 as u32
}

loads! {
    evldd Double: |v| v;
    evldw Double: |v| v;
    evldh Double: |v| v;
    evlhhesplat Half: |v| both(lo(v) << 16);
    evlhhousplat Half: |v| both(lo(v));
    evlhhossplat Half: |v| both(sign(v as u16));
    evlwhe Word: |v| split(v, |h| u32::from(h) << 16);
    evlwhou Word: |v| split(v, u32::from);
    evlwhos Word: |v| split(v, sign);
    evlwhsplat Word: |v| split(v, |h| join16(h, h));
    evlwwsplat Word: |v| both(lo(v));
}

/// Stores of (parts of) the 64-bit register `s`.
macro_rules! stores {
    ($($name:ident $w:ident: |$s:ident| $e:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> R {
            let ea = address(cpu, op, Width::$w, true)?;
            let $s = cpu.gpr64(op.args[0]);
            env.store(cpu, ea, Width::$w, u64::from($e))?;
            Ok(Flow::Next)
        }
    )*};
}

stores! {
    evstdd Double: |s| s;
    evstdw Double: |s| s;
    evstdh Double: |s| s;
    evstwhe Word: |s| join16(even(hi(s)), even(lo(s)));
    evstwho Word: |s| join16(odd(hi(s)), odd(lo(s)));
    evstwwe Word: |s| hi(s);
    evstwwo Word: |s| lo(s);
}
