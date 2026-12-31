//! LSP loads and stores. One handler serves the four addressing variants of a form.
//!
//! Purpose: Move halfwords, words and doublewords between memory and register pairs.
//! Assumptions: Data that does not wrap in a circular buffer is one bus access of its full size.
//! Whether a misaligned address is allowed is implementation dependent, so the core decides.
//! Constraints: Registers change only after the access succeeded.
//! Reference: e200_references, Lightweight Signal Processing APU reference manual (LSPAPURM) Rev. 3, sections 1.4 and 1.6.4
//! Reference: Req: ISA-028, CPU-013, IMPL-005, plans/20261230_215228_e200-sim-parallel-build.md

use super::lsp::{circular, last_index, pair, set_pair};
use super::prim::{even, hi, join, join16, lo, odd};
use crate::{CpuState, Exception, ExecEnv, Flow, Op};
use e200_memory::Width;

type R = Result<Flow, Exception>;

/// Where an instruction accesses memory and what it leaves in rA.
struct Access {
    ea: u32,
    /// Bytes before the access returns to this start address.
    wrap: Option<(u32, u32)>,
    new_ra: Option<u32>,
}

/// Instruction bit 31 selects the immediate form, bit 25 update (immediate) or modify (indexed).
fn address(cpu: &CpuState, op: &Op, size: u32, store: bool) -> Result<Access, Exception> {
    let [_, ra, b, ..] = op.args;
    let immediate = op.word & 1 != 0;
    let writes_ra = op.word & 1 << 6 != 0;
    let base = if ra == 0 { 0 } else { cpu.gpr(ra) };
    if !writes_ra {
        let b = if immediate { b } else { cpu.gpr(b) };
        return Ok(Access {
            ea: base.wrapping_add(b),
            wrap: None,
            new_ra: None,
        });
    }
    if immediate {
        if ra == 0 || b == 0 {
            return Err(Exception::Illegal);
        }
        let ea = base.wrapping_add(b);
        return Ok(Access {
            ea,
            wrap: None,
            new_ra: Some(ea),
        });
    }
    // Circular addressing is the only defined mode. rB is the start of the buffer.
    if ra == 0 || base >> 29 != 0b100 {
        return Err(Exception::Illegal);
    }
    let start = cpu.gpr(b);
    let index = base & 0x1FFF;
    let ea = start.wrapping_add(index);
    if start & 7 != 0 {
        return Err(Exception::Alignment { ea, store });
    }
    let new_ra = circular(base, (base << 3) as i32 >> 26)?;
    let left = last_index(base) as u32 + 1 - index;
    Ok(Access {
        ea,
        wrap: (left < size).then_some((left, start)),
        new_ra: Some(new_ra),
    })
}

/// Addresses of the pieces of an access that wraps. Pieces are halfwords if the index is even.
fn pieces(ea: u32, size: u32, left: u32, start: u32) -> (Width, impl Iterator<Item = u32>) {
    let (w, n) = if ea & 1 == 0 {
        (Width::Half, 2)
    } else {
        (Width::Byte, 1)
    };
    let at = move |i: u32| {
        if i < left {
            ea.wrapping_add(i)
        } else {
            start.wrapping_add(i - left)
        }
    };
    (w, (0..size).step_by(n).map(at))
}

fn load(
    cpu: &mut CpuState,
    env: &mut dyn ExecEnv,
    op: &Op,
    w: Width,
) -> Result<(u64, Option<u32>), Exception> {
    let a = address(cpu, op, w.bytes(), false)?;
    let Some((left, start)) = a.wrap else {
        return Ok((env.load(cpu, a.ea, w)?, a.new_ra));
    };
    let (piece, addresses) = pieces(a.ea, w.bytes(), left, start);
    let mut v = 0;
    for ea in addresses {
        v = v << (8 * piece.bytes()) | env.load(cpu, ea, piece)?;
    }
    Ok((v, a.new_ra))
}

fn store(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op, w: Width, v: u64) -> R {
    let a = address(cpu, op, w.bytes(), true)?;
    if let Some((left, start)) = a.wrap {
        let (piece, addresses) = pieces(a.ea, w.bytes(), left, start);
        let mut shift = 8 * w.bytes();
        for ea in addresses {
            shift -= 8 * piece.bytes();
            env.store(
                cpu,
                ea,
                piece,
                v >> shift & (u64::MAX >> (64 - 8 * piece.bytes())),
            )?;
        }
    } else {
        env.store(cpu, a.ea, w, v)?;
    }
    finish(cpu, op, a.new_ra)
}

/// Writes the base register last. It wins if rD names the same register.
fn finish(cpu: &mut CpuState, op: &Op, new_ra: Option<u32>) -> R {
    if let Some(v) = new_ra {
        cpu.set_gpr(op.args[1], v);
    }
    Ok(Flow::Next)
}

/// Loads into rD (`one`) or rD:rD+1 (`two`). `v` is the right-aligned memory data.
macro_rules! loads {
    ($($name:ident $w:ident $regs:ident: |$v:ident| $e:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> R {
            let (v, new_ra) = load(cpu, env, op, Width::$w)?;
            let $v = $regs::arg(v);
            $regs::put(cpu, op.args[0], $e);
            finish(cpu, op, new_ra)
        }
    )*};
}
mod one {
    use super::*;
    pub fn arg(v: u64) -> u32 {
        v as u32
    }
    pub fn put(cpu: &mut CpuState, rd: u32, v: u32) {
        cpu.set_gpr(rd, v);
    }
}
mod two {
    use super::*;
    pub fn arg(v: u64) -> u64 {
        v
    }
    pub fn put(cpu: &mut CpuState, rd: u32, v: u64) {
        set_pair(cpu, rd, v);
    }
}

/// Splits a word of two halfwords into two registers.
fn split(v: u64, f: impl Fn(u16) -> u32) -> u64 {
    join(f(even(lo(v))), f(odd(lo(v))))
}
/// Halfword as a 9.23 fraction.
fn guarded(h: u16) -> u32 {
    sign(h) << 8
}
fn sign(h: u16) -> u32 {
    h as i16 as u32
}

loads! {
    zlhhe Half one: |v| v << 16;
    zlhhos Half one: |v| sign(v as u16);
    zlhhou Half one: |v| v;
    zlhgwsf Half one: |v| guarded(v as u16);
    zlhhsplat Half one: |v| join16(v as u16, v as u16);
    zlwh Word one: |v| v;
    zlww Word one: |v| v;
    zlwgsfd Word two: |v| ((v as i32 as i64) << 16) as u64;
    zlwwosd Word two: |v| v as i32 as u64;
    zlwhed Word two: |v| split(v, |h| u32::from(h) << 16);
    zlwhosd Word two: |v| split(v, sign);
    zlwhoud Word two: |v| split(v, u32::from);
    zlwhgwsfd Word two: |v| split(v, guarded);
    zlwhsplatd Word two: |v| split(v, |h| join16(h, h));
    zlwhsplatwd Word two: |v| join(v as u32, v as u32);
    zldd Double two: |v| v;
    zldw Double two: |v| v;
    zldh Double two: |v| v;
}

/// Stores from rS or rS:rS+1. `s` is the pair.
macro_rules! stores {
    ($($name:ident $w:ident: |$s:ident| $e:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> R {
            let $s = pair(cpu, op.args[0]);
            store(cpu, env, op, Width::$w, u64::from($e))
        }
    )*};
}

stores! {
    zstdd Double: |s| s;
    zstdw Double: |s| s;
    zstdh Double: |s| s;
    zstwhed Word: |s| join16(even(hi(s)), even(lo(s)));
    zstwhod Word: |s| join16(odd(hi(s)), odd(lo(s)));
}

/// Stores from the single register rS.
macro_rules! word_stores {
    ($($name:ident $w:ident: |$s:ident| $e:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> R {
            let $s = cpu.gpr(op.args[0]);
            store(cpu, env, op, Width::$w, u64::from($e))
        }
    )*};
}

word_stores! {
    zsthe Half: |s| even(s);
    zstho Half: |s| odd(s);
    zstwh Word: |s| s;
    zstww Word: |s| s;
}
