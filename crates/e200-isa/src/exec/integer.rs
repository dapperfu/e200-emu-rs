//! Integer arithmetic.

use crate::{CpuState, Exception, ExecEnv, Flow, Op};

/// Reference: Req: CPU-009, ISA-023, plans/20261230_215228_e200-sim-parallel-build.md
/// Reference: e200_references/instructions/Variable-Length Encoding Programming Environments Manual [VLEPEM].pdf, se_add
pub fn se_add(cpu: &mut CpuState, _env: &mut dyn ExecEnv, op: &Op) -> Result<Flow, Exception> {
    let [rx, ry, ..] = op.args;
    cpu.set_gpr(rx, cpu.gpr(rx).wrapping_add(cpu.gpr(ry)));
    Ok(Flow::Next)
}
