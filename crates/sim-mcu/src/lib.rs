//! Device composition of cores, memories, buses and peripherals.
#![forbid(unsafe_code)]

mod boot;
pub mod control;
mod core_faults;
mod count;
pub mod definition;
mod factory;
pub mod fake;
mod flash_port;
mod layout;
mod lockstep;
mod mcu;
mod pair;
mod registers;
mod repeat;
mod system;
mod unit;
pub mod wiring;
mod words;

pub use boot::BootInfo;
pub use factory::Surroundings;
pub use layout::{DEAD, Layout, SignalKey, constant, port_signal};
pub use mcu::{Mcu, McuOptions, Observer, Pause, Saved, Silent};
pub use system::{Outgoing, PadSetting, System, Touch};
