//! Verification and release evidence tools. No other crate depends on this one.
#![forbid(unsafe_code)]

pub mod audit;
pub mod bench;
#[cfg(unix)]
pub mod differential;
#[cfg(not(target_arch = "wasm32"))]
pub mod equivalence;
#[cfg(not(target_arch = "wasm32"))]
pub mod fuzz;
#[cfg(unix)]
pub mod gdb;
pub mod generate;
#[cfg(not(target_arch = "wasm32"))]
pub mod layout;
pub mod manifest;
pub mod notices;
#[cfg(not(target_arch = "wasm32"))]
pub mod programs;
pub mod random;
pub mod record;
pub mod repo;
pub mod trace;
pub mod workload;

/// Every tool reports failures as text for the person who runs it.
pub type Result<T, E = Box<dyn std::error::Error>> = std::result::Result<T, E>;
