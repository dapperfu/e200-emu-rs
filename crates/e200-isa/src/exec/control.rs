//! Branches, condition register logic, traps, interrupt returns and wait.
//!
//! Reference: Req: CPU-009, CPU-014, CPU-020, CPU-025, CPU-026, plans/20261230_215228_e200-sim-parallel-build.md
//! Reference: EREF 2.0 Rev. 0, chapter 5; VLEPEM Rev. 0, chapter 3

use super::register_ops;
use crate::{CpuState, Exception, ExecEnv, Flow, Op, msr, xer};

type Outcome = Result<Flow, Exception>;

/// Links when asked to, then goes to `target` if the branch is taken. Callers read a target
/// that comes from LR before this overwrites LR.
fn go(cpu: &mut CpuState, op: &Op, taken: bool, target: u32, link: u32) -> Outcome {
    if link != 0 {
        cpu.lr = op.next_pc();
    }
    Ok(if taken {
        Flow::Branch(target)
    } else {
        Flow::Next
    })
}

/// Decrements CTR if BO says so, and evaluates the branch condition. The `z` and `y` bits of BO
/// have no effect.
fn condition(cpu: &mut CpuState, bo: u32, bi: u32) -> bool {
    let counts = bo & 0b00100 == 0;
    if counts {
        cpu.ctr = cpu.ctr.wrapping_sub(1);
    }
    let ctr_ok = !counts || (cpu.ctr == 0) == (bo & 0b00010 != 0);
    let cond_ok = bo & 0b10000 != 0 || cpu.cr_bit(bi) == (bo & 0b01000 != 0);
    ctr_ok && cond_ok
}

pub fn b(cpu: &mut CpuState, _env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    let [disp, absolute, link, ..] = op.args;
    let from = if absolute != 0 { 0 } else { op.pc };
    go(cpu, op, true, from.wrapping_add(disp), link)
}

pub fn bc(cpu: &mut CpuState, _env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    let [bo, bi, disp, absolute, link, ..] = op.args;
    let from = if absolute != 0 { 0 } else { op.pc };
    let taken = condition(cpu, bo, bi);
    go(cpu, op, taken, from.wrapping_add(disp), link)
}

/// VLE conditional branches. BO16 and BO32 select four of the Book E conditions: bit clear,
/// bit set, CTR nonzero after the decrement, CTR zero after the decrement.
pub fn bc_vle(cpu: &mut CpuState, _env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    let [bo, bi, disp, link, ..] = op.args;
    let bo = match bo & 3 {
        0 => 0b00100,
        1 => 0b01100,
        2 => 0b10000,
        _ => 0b10010,
    };
    let taken = condition(cpu, bo, bi);
    go(cpu, op, taken, op.pc.wrapping_add(disp), link)
}

/// The low bit of LR and CTR is not part of the target. Bit 62 is, on cores with VLE.
pub fn bclr(cpu: &mut CpuState, _env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    let [bo, bi, link, ..] = op.args;
    let target = cpu.lr & !1;
    let taken = condition(cpu, bo, bi);
    go(cpu, op, taken, target, link)
}

/// Forms that also decrement CTR are invalid in Book E. The core manuals define them: the target
/// is the CTR value from before the decrement.
pub fn bcctr(cpu: &mut CpuState, _env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    let [bo, bi, link, ..] = op.args;
    let target = cpu.ctr & !1;
    let taken = condition(cpu, bo, bi);
    go(cpu, op, taken, target, link)
}

fn cr_logic(cpu: &mut CpuState, op: &Op, f: fn(bool, bool) -> bool) -> Outcome {
    let [bt, ba, bb, ..] = op.args;
    let v = f(cpu.cr_bit(ba), cpu.cr_bit(bb));
    cpu.set_cr_bit(bt, v);
    Ok(Flow::Next)
}

macro_rules! cr_ops {
    ($($name:ident = $f:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, _env: &mut dyn ExecEnv, op: &Op) -> Outcome {
            cr_logic(cpu, op, $f)
        }
    )*};
}

cr_ops! {
    crand = |a, b| a & b;
    crandc = |a, b| a & !b;
    creqv = |a, b| a == b;
    crnand = |a, b| !(a & b);
    crnor = |a, b| !(a | b);
    cror = |a, b| a | b;
    crorc = |a, b| a | !b;
    crxor = |a, b| a ^ b;
}

register_ops! {
    mcrf(cpu, [bf, bfa]) {
        cpu.set_cr_field(bf, cpu.cr_field(bfa));
    }
    mcrxr(cpu, [bf]) {
        cpu.set_cr_field(bf, cpu.xer >> 28);
        cpu.xer &= !(xer::SO | xer::OV | xer::CA | 1 << 28);
    }
    mfcr(cpu, [rd]) {
        cpu.set_gpr(rd, cpu.cr);
    }
    mtcrf(cpu, [fxm, rs]) {
        for field in (0..8).filter(|f| fxm & (0x80 >> f) != 0) {
            cpu.set_cr_field(field, cpu.gpr(rs) >> (28 - 4 * field));
        }
    }
}

fn trap(to: u32, a: u32, b: u32) -> Outcome {
    let (sa, sb) = (a as i32, b as i32);
    let hit = to & 16 != 0 && sa < sb
        || to & 8 != 0 && sa > sb
        || to & 4 != 0 && a == b
        || to & 2 != 0 && a < b
        || to & 1 != 0 && a > b;
    if hit {
        Err(Exception::Trap)
    } else {
        Ok(Flow::Next)
    }
}

pub fn tw(cpu: &mut CpuState, _env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    let [to, ra, rb, ..] = op.args;
    trap(to, cpu.gpr(ra), cpu.gpr(rb))
}

pub fn twi(cpu: &mut CpuState, _env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    let [to, ra, imm, ..] = op.args;
    trap(to, cpu.gpr(ra), imm)
}

/// The core saves the address after the instruction, which is `op.next_pc()`.
pub fn sc(_cpu: &mut CpuState, _env: &mut dyn ExecEnv, _op: &Op) -> Outcome {
    Err(Exception::SystemCall)
}

pub fn illegal(_cpu: &mut CpuState, _env: &mut dyn ExecEnv, _op: &Op) -> Outcome {
    Err(Exception::Illegal)
}

/// Defined instructions that the core manuals list as unimplemented.
pub fn unimplemented(_cpu: &mut CpuState, _env: &mut dyn ExecEnv, _op: &Op) -> Outcome {
    Err(Exception::UnimplementedOperation)
}

/// Classic floating point. No e200 core has the unit, so only the exception depends on MSR[FP].
/// Reference: Req: ISA-029, CPU-025, plans/20261230_215228_e200-sim-parallel-build.md
/// Reference: e200z4RM Rev. 0, sections 3.1 and 5.7.7
pub fn floating_point(cpu: &mut CpuState, _env: &mut dyn ExecEnv, _op: &Op) -> Outcome {
    Err(if cpu.msr & msr::FP == 0 {
        Exception::FpUnavailable
    } else {
        Exception::UnimplementedOperation
    })
}

pub fn wait(_cpu: &mut CpuState, _env: &mut dyn ExecEnv, _op: &Op) -> Outcome {
    Ok(Flow::Wait)
}

fn interrupt_return(cpu: &mut CpuState, saved: [u32; 2]) -> Outcome {
    cpu.msr = saved[1];
    Ok(Flow::Return(saved[0] & !1))
}

pub fn rfi(cpu: &mut CpuState, _env: &mut dyn ExecEnv, _op: &Op) -> Outcome {
    interrupt_return(cpu, cpu.srr)
}

pub fn rfci(cpu: &mut CpuState, _env: &mut dyn ExecEnv, _op: &Op) -> Outcome {
    interrupt_return(cpu, cpu.csrr)
}

pub fn rfdi(cpu: &mut CpuState, _env: &mut dyn ExecEnv, _op: &Op) -> Outcome {
    interrupt_return(cpu, cpu.dsrr)
}

pub fn rfmci(cpu: &mut CpuState, _env: &mut dyn ExecEnv, _op: &Op) -> Outcome {
    interrupt_return(cpu, cpu.mcsrr)
}
