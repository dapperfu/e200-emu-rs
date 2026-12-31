//! System peripherals: SIUL2, INTC, clocking, reset, timers, watchdog, flash control and FCCU.
//!
//! A model covers both devices. Its `*Config` holds the differences between the instances.
mod intc;
mod pit;
mod regs;

pub use intc::{Intc, IntcConfig, REQUEST_LATENCY_CLOCKS};
pub use pit::{CLOCK_PIT, CLOCK_RTI, Pit, PitConfig};
