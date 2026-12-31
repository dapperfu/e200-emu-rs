//! Verification and release evidence tools. No other crate depends on this one.
#![forbid(unsafe_code)]

pub mod audit;
pub mod differential;
pub mod gdb;
pub mod random;
pub mod record;
pub mod repo;
pub mod trace;

/// Every tool reports failures as text for the person who runs it.
pub type Result<T, E = Box<dyn std::error::Error>> = std::result::Result<T, E>;
