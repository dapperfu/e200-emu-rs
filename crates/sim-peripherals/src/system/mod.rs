//! System peripherals: SIUL2, INTC, clocking, reset, timers, watchdog, flash control and FCCU.
//!
//! A model covers both devices. Its `*Config` holds the differences between the instances.
mod intc;
pub mod mc_cgm;
pub mod mc_me;
pub mod mc_rgm;
pub mod oscillators;
mod pit;
pub mod plldig;
mod regs;
pub mod siul2;
mod stm;
mod swt;

pub use intc::{Intc, IntcConfig, REQUEST_LATENCY_CLOCKS};
pub use mc_cgm::{McCgm, McCgmConfig};
pub use mc_me::{McMe, McMeConfig};
pub use mc_rgm::{McRgm, McRgmConfig};
pub use oscillators::{Oscillator, OscillatorConfig, RcConfig, RcOscillator};
pub use pit::{CLOCK_PIT, CLOCK_RTI, Pit, PitConfig};
pub use plldig::{PllConfig, PllDig};
pub use siul2::{InputMux, PadConfig, PadUpdate, Siul2, Siul2Config};
pub use stm::{CLOCK_FXOSC, CLOCK_SYSTEM, Stm, StmConfig};
pub use swt::{SINK_STOP_MODE, Swt, SwtConfig, TRIGGER_RESET, TRIGGER_TIMEOUT};
