//! Instruction semantics. Inventory entries name a function here, relative to this module.
//!
//! A handler reads its operands from `op.args` in the order of the entry's `fields`. Forms that
//! differ only in where an operand comes from share a handler, so an operand that a form fixes
//! (`record`, a second source register) is a constant field in the inventory.

use crate::{CpuState, Exception, ExecEnv, Flow, Op, msr};

pub mod control;
pub mod ext;
pub mod integer;
pub mod logic;
pub mod memory;
pub mod system;

/// Defines handlers that touch only `CpuState` and continue with the next instruction.
macro_rules! register_ops {
    ($($(#[$m:meta])* $name:ident($cpu:ident, [$($arg:ident),*]) $body:block)*) => {$(
        $(#[$m])*
        pub fn $name(
            $cpu: &mut CpuState,
            _env: &mut dyn ExecEnv,
            op: &Op,
        ) -> Result<Flow, Exception> {
            let [$($arg,)* ..] = op.args;
            $body
            Ok(Flow::Next)
        }
    )*};
}
pub(crate) use register_ops;

/// The base of an effective address: register 0 means the value zero.
pub(crate) fn base(cpu: &CpuState, ra: u32) -> u32 {
    if ra == 0 { 0 } else { cpu.gpr(ra) }
}

impl Op {
    /// Runs the instruction. A privileged form in user mode has no other effect than the
    /// exception.
    ///
    /// Reference: Req: CPU-008, ISA-029, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn execute(&self, cpu: &mut CpuState, env: &mut dyn ExecEnv) -> Result<Flow, Exception> {
        if self.def.privileged && cpu.msr & msr::PR != 0 {
            return Err(Exception::Privileged);
        }
        match self.def.handler {
            Some(handler) => handler(cpu, env, self),
            None => Err(Exception::Unsupported {
                what: format!("instruction {}", self.def.id),
            }),
        }
    }
}
