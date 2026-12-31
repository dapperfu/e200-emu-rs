//! The SIL protocol: JSON Lines requests and replies over any `SimControl`. No I/O here.
//!
//! A transport feeds bytes to a `Framer`, lines to a `Session`, and calls `Session::poll`
//! until it has a reply. `docs/protocol.html` describes the messages.
//!
//! Purpose: One protocol engine for sockets, the browser and tests.
//! Reference: Req: SIL-001, plans/20261230_215228_e200-sim-parallel-build.md
#![forbid(unsafe_code)]

mod error;
mod frame;
pub mod ops;
#[cfg(test)]
mod schema;
mod session;
mod target;
pub mod wire;

pub use error::{ErrorCode, Failure};
pub use frame::{Framer, Line};
pub use ops::OPERATIONS;
pub use session::{Disconnect, Loader, Options, QueueFull, Session, busy_line};
pub use target::{Builder, Configurable, Fixed, Target};

/// The protocol version this crate speaks (SIL-018).
pub const VERSION: u32 = 1;
