//! The e200 core: registers, exceptions, timers, protection and execution.
#![forbid(unsafe_code)]

mod cache;
mod core;
mod debug;
mod env;
mod flat;
mod interrupt;
mod model;
pub mod spr;
mod system;
mod timer;
mod timing;

pub use crate::core::{
    Autovector, Core, CoreConfig, CoreError, InterruptAck, ResetKind, ResetRequest, RunState,
    StepResult, Stop, StopReason, Taken,
};
pub use debug::{Debugger, Watchpoint};
pub use flat::FlatRam;
pub use interrupt::{Class, Interrupt};
pub use model::Model;
pub use system::mcsr;
pub use timing::{Fidelity, TimingMode};
