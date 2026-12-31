//! Exports the workloads of `e200-verify` to a WebAssembly host.
//!
//! Reference: Req: QUAL-004, VFY-009, plans/20261230_215228_e200-sim-parallel-build.md

use e200_verify::{bench, workload};
use std::sync::Mutex;

/// Runs one case and returns the address and the length of its record in the linear memory, as
/// `address << 32 | length`. The record stays allocated.
// SAFETY: the name is unique in this module, which links no other code that exports symbols.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn run(case: u32, seed: u32, steps: u32) -> u64 {
    give(workload::run(case, seed, steps))
}

/// Allocates `length` bytes for the host to fill and returns the address. They stay allocated.
// SAFETY: as for `run`.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn alloc(length: u32) -> u32 {
    let mut input = INPUT.lock().unwrap_or_else(|e| e.into_inner());
    *input = vec![0; length as usize];
    input.as_ptr() as usize as u32
}

/// Runs the firmware file that the host wrote to the bytes of `alloc`. Returns as `run`.
// SAFETY: as for `run`.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn bench(micros: u32) -> u64 {
    let input = INPUT.lock().unwrap_or_else(|e| e.into_inner());
    give(bench::run(&input, micros))
}

static INPUT: Mutex<Vec<u8>> = Mutex::new(vec![]);

fn give(record: Result<String, String>) -> u64 {
    let record = record.unwrap_or_else(|e| format!("error: {e}\n"));
    let bytes: &'static [u8] = Box::leak(record.into_bytes().into_boxed_slice());
    (bytes.as_ptr() as usize as u64) << 32 | bytes.len() as u64
}
