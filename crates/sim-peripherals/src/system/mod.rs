//! System peripherals: SIUL2, INTC, clocking, reset, timers, watchdog, flash control and FCCU.
//!
//! A model covers both devices. Its `*Config` holds the differences between the instances.
pub mod c55fmc;
pub mod cmu;
mod crc;
pub mod fccu;
mod intc;
pub mod mc_cgm;
pub mod mc_me;
pub mod mc_rgm;
pub mod memu;
pub mod oscillators;
mod pit;
pub mod plldig;
pub mod reg_prot;
pub mod register_blocks;
mod regs;
mod sema42;
pub mod siul2;
mod smpu;
mod stm;
mod swt;
pub mod wkpu;
pub mod xbic;

pub use c55fmc::{C55fmc, C55fmcConfig, FlashArray, InterlockResult};
pub use cmu::{Cmu, CmuConfig};
pub use crc::{Crc, CrcConfig};
pub use fccu::{Fccu, FccuConfig, FccuState};
pub use intc::{Intc, IntcConfig, REQUEST_LATENCY_CLOCKS};
pub use mc_cgm::{McCgm, McCgmConfig};
pub use mc_me::{McMe, McMeConfig};
pub use mc_rgm::{McRgm, McRgmConfig};
pub use memu::{Memu, MemuConfig};
pub use oscillators::{Oscillator, OscillatorConfig, RcConfig, RcOscillator};
pub use pit::{CLOCK_PIT, CLOCK_RTI, Pit, PitConfig};
pub use plldig::{PllConfig, PllDig};
pub use reg_prot::Protected;
pub use register_blocks::RegisterBlock;
pub use sema42::Sema42;
pub use siul2::{InputMux, PadConfig, PadUpdate, Siul2, Siul2Config};
pub use smpu::{Smpu, SmpuAccess, SmpuAccessKind, SmpuConfig, SmpuDecision};
pub use stm::{CLOCK_FXOSC, CLOCK_SYSTEM, Stm, StmConfig};
pub use swt::{SINK_STOP_MODE, Swt, SwtConfig, TRIGGER_RESET, TRIGGER_TIMEOUT};
pub use wkpu::{Wkpu, WkpuConfig};
pub use xbic::Xbic;
