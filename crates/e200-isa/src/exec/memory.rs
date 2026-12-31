//! Loads, stores, multiples and reservations.
//!
//! Reference: Req: CPU-009, CPU-015, CPU-016, CPU-022, plans/20261230_215228_e200-sim-parallel-build.md
//! Reference: EREF 2.0 Rev. 0, chapter 5; VLEPEM Rev. 0, chapter 3; e200z4RM Rev. 0, sections 3.6, 3.14, 3.15 and 3.17

use super::base;
use crate::{CpuState, Exception, ExecEnv, Flow, Op, xer};
use e200_memory::Width;

type Outcome = Result<Flow, Exception>;

/// Displacement form. Register 0 as the base means zero.
fn ea_d(cpu: &CpuState, op: &Op) -> u32 {
    base(cpu, op.args[1]).wrapping_add(op.args[2])
}
/// Indexed form. Register 0 as the base means zero.
fn ea_x(cpu: &CpuState, op: &Op) -> u32 {
    base(cpu, op.args[1]).wrapping_add(cpu.gpr(op.args[2]))
}
/// 16-bit form. Register 0 is an ordinary base.
fn ea_s(cpu: &CpuState, op: &Op) -> u32 {
    cpu.gpr(op.args[1]).wrapping_add(op.args[2])
}

fn zero(v: u32) -> u32 {
    v
}
fn sign(v: u32) -> u32 {
    v as i16 as u32
}
fn swap_half(v: u32) -> u32 {
    u32::from((v as u16).swap_bytes())
}

/// Purpose: Load one register, and the base register for update forms.
/// Constraints: The architecture calls an update form with rA = 0 or rA = rD invalid. e200 cores
/// run it: rA = 0 still updates register 0, and with rA = rD the loaded data remains.
fn load(
    cpu: &mut CpuState,
    env: &mut dyn ExecEnv,
    op: &Op,
    ea: u32,
    width: Width,
    convert: fn(u32) -> u32,
) -> Outcome {
    let [rd, ra, _, update, ..] = op.args;
    let v = env.load(cpu, ea, width)? as u32;
    if update != 0 {
        cpu.set_gpr(ra, ea);
    }
    cpu.set_gpr(rd, convert(v));
    Ok(Flow::Next)
}

fn store(
    cpu: &mut CpuState,
    env: &mut dyn ExecEnv,
    op: &Op,
    ea: u32,
    width: Width,
    convert: fn(u32) -> u32,
) -> Outcome {
    let [rs, ra, _, update, ..] = op.args;
    let v = u64::from(convert(cpu.gpr(rs))) & width.mask();
    env.store(cpu, ea, width, v)?;
    if update != 0 {
        cpu.set_gpr(ra, ea);
    }
    Ok(Flow::Next)
}

macro_rules! accesses {
    ($($name:ident = $dir:ident, $ea:ident, $width:ident, $convert:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> Outcome {
            let ea = $ea(cpu, op);
            $dir(cpu, env, op, ea, Width::$width, $convert)
        }
    )*};
}

accesses! {
    lbz = load, ea_d, Byte, zero;
    lbzx = load, ea_x, Byte, zero;
    se_lbz = load, ea_s, Byte, zero;
    lhz = load, ea_d, Half, zero;
    lhzx = load, ea_x, Half, zero;
    se_lhz = load, ea_s, Half, zero;
    lha = load, ea_d, Half, sign;
    lhax = load, ea_x, Half, sign;
    lwz = load, ea_d, Word, zero;
    lwzx = load, ea_x, Word, zero;
    se_lwz = load, ea_s, Word, zero;
    lhbrx = load, ea_x, Half, swap_half;
    lwbrx = load, ea_x, Word, u32::swap_bytes;
    stb = store, ea_d, Byte, zero;
    stbx = store, ea_x, Byte, zero;
    se_stb = store, ea_s, Byte, zero;
    sth = store, ea_d, Half, zero;
    sthx = store, ea_x, Half, zero;
    se_sth = store, ea_s, Half, zero;
    stw = store, ea_d, Word, zero;
    stwx = store, ea_x, Word, zero;
    se_stw = store, ea_s, Word, zero;
    sthbrx = store, ea_x, Half, swap_half;
    stwbrx = store, ea_x, Word, u32::swap_bytes;
}

fn aligned(ea: u32, width: Width, store: bool) -> Result<(), Exception> {
    if ea.is_multiple_of(width.bytes()) {
        Ok(())
    } else {
        Err(Exception::Alignment { ea, store })
    }
}

fn load_reserve(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op, width: Width) -> Outcome {
    let ea = ea_x(cpu, op);
    aligned(ea, width, false)?;
    let v = env.load_reserve(cpu, ea, width)? as u32;
    cpu.set_gpr(op.args[0], v);
    Ok(Flow::Next)
}

/// Without a reservation the store takes no exception, so the core checks the alignment after it
/// checked the reservation.
fn store_conditional(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op, width: Width) -> Outcome {
    let ea = ea_x(cpu, op);
    let v = u64::from(cpu.gpr(op.args[0])) & width.mask();
    let done = env.store_conditional(cpu, ea, width, v)?;
    let so = u32::from(cpu.xer & xer::SO != 0);
    cpu.set_cr_field(0, u32::from(done) << 1 | so);
    Ok(Flow::Next)
}

macro_rules! reservations {
    ($($name:ident = $f:ident, $width:ident;)*) => {$(
        pub fn $name(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> Outcome {
            $f(cpu, env, op, Width::$width)
        }
    )*};
}

reservations! {
    lbarx = load_reserve, Byte;
    lharx = load_reserve, Half;
    lwarx = load_reserve, Word;
    stbcx = store_conditional, Byte;
    sthcx = store_conditional, Half;
    stwcx = store_conditional, Word;
}

/// A register that a multiple can transfer.
#[derive(Clone, Copy)]
enum Reg {
    Gpr(u32),
    Cr,
    Lr,
    Ctr,
    Xer,
    Srr(usize),
    Csrr(usize),
    Dsrr(usize),
    Mcsrr(usize),
}

impl Reg {
    fn read(self, cpu: &CpuState) -> u32 {
        match self {
            Reg::Gpr(r) => cpu.gpr(r),
            Reg::Cr => cpu.cr,
            Reg::Lr => cpu.lr,
            Reg::Ctr => cpu.ctr,
            Reg::Xer => cpu.xer,
            Reg::Srr(n) => cpu.srr[n],
            Reg::Csrr(n) => cpu.csrr[n],
            Reg::Dsrr(n) => cpu.dsrr[n],
            Reg::Mcsrr(n) => cpu.mcsrr[n],
        }
    }
    fn write(self, cpu: &mut CpuState, v: u32) {
        match self {
            Reg::Gpr(r) => cpu.set_gpr(r, v),
            Reg::Cr => cpu.cr = v,
            Reg::Lr => cpu.lr = v,
            Reg::Ctr => cpu.ctr = v,
            // SO, OV, CA and the byte count. The other bits read as zero.
            Reg::Xer => cpu.xer = v & 0xE000_007F,
            Reg::Srr(n) => cpu.srr[n] = v,
            Reg::Csrr(n) => cpu.csrr[n] = v,
            Reg::Dsrr(n) => cpu.dsrr[n] = v,
            Reg::Mcsrr(n) => cpu.mcsrr[n] = v,
        }
    }
}

/// Purpose: Transfer consecutive words, one register at a time.
/// Rationale: An access that fails leaves the earlier registers or words changed. The
/// instruction then restarts from the beginning, with the base register as it is by then.
/// Constraints: The operand must be word-aligned, unlike that of a single load.
/// Reference: Req: CPU-022, plans/20261230_215228_e200-sim-parallel-build.md
fn multiple(
    cpu: &mut CpuState,
    env: &mut dyn ExecEnv,
    ea: u32,
    store: bool,
    registers: impl IntoIterator<Item = Reg>,
) -> Outcome {
    aligned(ea, Width::Word, store)?;
    let mut ea = ea;
    for r in registers {
        if store {
            env.store(cpu, ea, Width::Word, u64::from(r.read(cpu)))?;
        } else {
            let v = env.load(cpu, ea, Width::Word)? as u32;
            r.write(cpu, v);
        }
        ea = ea.wrapping_add(4);
    }
    Ok(Flow::Next)
}

pub fn lmw(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    multiple(
        cpu,
        env,
        ea_d(cpu, op),
        false,
        (op.args[0]..32).map(Reg::Gpr),
    )
}

pub fn stmw(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    multiple(
        cpu,
        env,
        ea_d(cpu, op),
        true,
        (op.args[0]..32).map(Reg::Gpr),
    )
}

fn volatile(
    cpu: &mut CpuState,
    env: &mut dyn ExecEnv,
    op: &Op,
    registers: impl IntoIterator<Item = Reg>,
) -> Outcome {
    let [store, ..] = op.args;
    multiple(cpu, env, ea_d(cpu, op), store != 0, registers)
}

/// The volatile GPRs of the EABI: r0 and r3 to r12.
pub fn volatile_gpr(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    let registers = std::iter::once(0).chain(3..=12).map(Reg::Gpr);
    volatile(cpu, env, op, registers)
}

pub fn volatile_spr(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    volatile(cpu, env, op, [Reg::Cr, Reg::Lr, Reg::Ctr, Reg::Xer])
}

pub fn volatile_srr(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    volatile(cpu, env, op, [0, 1].map(Reg::Srr))
}

pub fn volatile_csrr(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    volatile(cpu, env, op, [0, 1].map(Reg::Csrr))
}

pub fn volatile_dsrr(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    volatile(cpu, env, op, [0, 1].map(Reg::Dsrr))
}

pub fn volatile_mcsrr(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    volatile(cpu, env, op, [0, 1].map(Reg::Mcsrr))
}
