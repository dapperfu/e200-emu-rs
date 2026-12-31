//! Signal processing and floating-point extensions: SPE, SPE2, EFPU and LSP.
//!
//! Assumptions: Data is big-endian, as `ExecEnv` defines it. The element byte order of
//! little-endian pages is not modeled.
//! Reference: Req: IMPL-005, ISA-025, ISA-027, ISA-028, plans/20261230_215228_e200-sim-parallel-build.md

pub mod efpu;
pub mod fp;
pub mod lsp;
pub mod lsp_mem;
pub mod lsp_mul;
pub mod prim;
pub mod spe;
pub mod spe_mem;
pub mod spe_mul;

use crate::{CpuState, Exception, msr};

/// Raises SPE unavailable when MSR\[SPE\] is clear. This precedes every other exception.
/// Reference: e200z4RM Rev. 0, sections 7.2.6.1 and 7.2.7
fn require_spe(cpu: &CpuState) -> Result<(), Exception> {
    if cpu.msr & msr::SPE != 0 {
        Ok(())
    } else {
        Err(Exception::SpeUnavailable)
    }
}
