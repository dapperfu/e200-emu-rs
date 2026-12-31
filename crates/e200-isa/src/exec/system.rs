//! Special registers, MSR, synchronization, cache, TLB and MPU instructions.
//!
//! Reference: Req: CPU-017, CPU-018, CPU-019, plans/20261230_215228_e200-sim-parallel-build.md
//! Reference: EREF 2.0 Rev. 0, chapter 5; e200z4RM Rev. 0, sections 3.2, 3.3 and 3.6; MPC5744PRM Rev. 6, section 15.9

use super::{base, register_ops};
use crate::{CacheOp, CpuState, Exception, ExecEnv, Flow, Op, SyncOp, TlbOp, msr};

type Outcome = Result<Flow, Exception>;

register_ops! {
    mflr(cpu, [rd]) {
        cpu.set_gpr(rd, cpu.lr);
    }
    mtlr(cpu, [rs]) {
        cpu.lr = cpu.gpr(rs);
    }
    mfctr(cpu, [rd]) {
        cpu.set_gpr(rd, cpu.ctr);
    }
    mtctr(cpu, [rs]) {
        cpu.ctr = cpu.gpr(rs);
    }
    mfmsr(cpu, [rd]) {
        cpu.set_gpr(rd, cpu.msr);
    }
    mtmsr(cpu, [rs]) {
        cpu.msr = cpu.gpr(rs);
    }
    wrtee(cpu, [rs]) {
        cpu.msr = cpu.msr & !msr::EE | cpu.gpr(rs) & msr::EE;
    }
    /// A hint. e200 cores do nothing for it (e200z760RM Rev. 2, section 9.10.3).
    dcba(_cpu, []) {}
    wrteei(cpu, [enable]) {
        cpu.msr = cpu.msr & !msr::EE | if enable != 0 { msr::EE } else { 0 };
    }
}

/// `move_from` reads [rD, number]; `move_to` reads [number, rS].
macro_rules! register_moves {
    ($($from:ident, $read:ident, $to:ident, $write:ident;)*) => {$(
        pub fn $from(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> Outcome {
            let v = env.$read(cpu, op.args[1] as u16)?;
            cpu.set_gpr(op.args[0], v);
            Ok(Flow::Next)
        }
        pub fn $to(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> Outcome {
            let v = cpu.gpr(op.args[1]);
            env.$write(cpu, op.args[0] as u16, v)?;
            Ok(Flow::Next)
        }
    )*};
}

register_moves! {
    mfspr, read_spr, mtspr, write_spr;
    mfdcr, read_dcr, mtdcr, write_dcr;
    mfpmr, read_pmr, mtpmr, write_pmr;
}

macro_rules! requests {
    ($($name:ident = $service:ident($what:expr);)*) => {$(
        pub fn $name(cpu: &mut CpuState, env: &mut dyn ExecEnv, _op: &Op) -> Outcome {
            env.$service(cpu, $what)?;
            Ok(Flow::Next)
        }
    )*};
}

requests! {
    isync = sync(SyncOp::Context);
    msync = sync(SyncOp::Memory);
    tlbre = tlb(TlbOp::Read);
    tlbwe = tlb(TlbOp::Write);
    tlbsync = tlb(TlbOp::Sync);
    mpure = tlb(TlbOp::MpuRead);
    mpuwe = tlb(TlbOp::MpuWrite);
    mpusync = tlb(TlbOp::MpuSync);
}

/// Constraints: z1, z3 and z6 cores ignore MO. On z4 and z7 cores a value above 2 is an illegal
/// instruction. The core knows which it is, so it decides from `mo`.
pub fn mbar(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    let mo = op.args[0] as u8;
    env.sync(cpu, SyncOp::MemoryBarrier { mo })?;
    Ok(Flow::Next)
}

/// Indexed effective address from the first two operands.
fn ea(cpu: &CpuState, op: &Op) -> u32 {
    base(cpu, op.args[0]).wrapping_add(cpu.gpr(op.args[1]))
}

pub fn tlbsx(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    let ea = ea(cpu, op);
    env.tlb(cpu, TlbOp::Search { ea })?;
    Ok(Flow::Next)
}

pub fn tlbivax(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> Outcome {
    let ea = ea(cpu, op);
    env.tlb(cpu, TlbOp::Invalidate { ea })?;
    Ok(Flow::Next)
}

/// Operands are [rA, rB, CT]. Forms that do not set or clear locks ignore CT.
macro_rules! cache_ops {
    ($($name:ident = $what:expr;)*) => {$(
        pub fn $name(cpu: &mut CpuState, env: &mut dyn ExecEnv, op: &Op) -> Outcome {
            let make: fn(u8) -> CacheOp = $what;
            env.cache(cpu, make(op.args[2] as u8), ea(cpu, op))?;
            Ok(Flow::Next)
        }
    )*};
}

cache_ops! {
    dcbi = |_| CacheOp::DataInvalidate;
    dcbf = |_| CacheOp::DataFlush;
    dcbst = |_| CacheOp::DataStore;
    dcbz = |_| CacheOp::DataZero;
    dcbt = |_| CacheOp::DataTouch;
    icbi = |_| CacheOp::InsnInvalidate;
    icbt = |_| CacheOp::InsnTouch;
    dcbtls = |ct| CacheOp::DataLockSet { ct };
    dcblc = |ct| CacheOp::DataLockClear { ct };
    icbtls = |ct| CacheOp::InsnLockSet { ct };
    icblc = |ct| CacheOp::InsnLockClear { ct };
}
