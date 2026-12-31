//! Reusable peripheral models. A model knows its registers and ports. It does not know its
//! base address, the device it is in, or the core that runs the firmware.
#![forbid(unsafe_code)]

mod contract;

pub mod comms;
pub mod motor;
pub mod system;

pub use contract::{
    Capability, CapabilityStatus, ClockInput, Ctx, DmaLine, Effect, IrqLine, Peripheral, Port,
    ResetKind, StateError, Token,
};
