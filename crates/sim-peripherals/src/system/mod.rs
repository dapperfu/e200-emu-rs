//! System peripherals: SIUL2, INTC, clocking, reset, timers, watchdog, flash control and FCCU.
//!
//! A model covers both devices. Its `*Config` holds the differences between the instances.
mod intc;
mod pit;
mod regs;
mod stm;
mod swt;

pub use intc::{Intc, IntcConfig, REQUEST_LATENCY_CLOCKS};
pub use pit::{CLOCK_PIT, CLOCK_RTI, Pit, PitConfig};
pub use stm::{CLOCK_FXOSC, CLOCK_SYSTEM, Stm, StmConfig};
pub use swt::{SINK_STOP_MODE, Swt, SwtConfig, TRIGGER_RESET, TRIGGER_TIMEOUT};
