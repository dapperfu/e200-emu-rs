//! Exports the workloads of `e200-verify` to a WebAssembly host.
//!
//! Reference: Req: QUAL-004, VFY-009, plans/20261230_215228_e200-sim-parallel-build.md

use e200_verify::workload;

/// Runs one case and returns the address and the length of its record in the linear memory, as
/// `address << 32 | length`. The record stays allocated.
// SAFETY: the name is unique in this module, which links no other code that exports symbols.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn run(case: u32, seed: u32, steps: u32) -> u64 {
    let record = workload::run(case, seed, steps).unwrap_or_else(|e| format!("error: {e}\n"));
    let bytes: &'static [u8] = Box::leak(record.into_bytes().into_boxed_slice());
    (bytes.as_ptr() as usize as u64) << 32 | bytes.len() as u64
}
