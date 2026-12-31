//! Host adapters: sockets for the SIL protocol and the GDB stub, CAN bridges, a pace, files.
//!
//! Nothing here is used unless the caller asks for it. Listeners bind to loopback addresses
//! unless `Exposure::AnyAddress` is given. None of them authenticates or encrypts, see
//! `docs/protocol.html`.
//!
//! Purpose: Keep host I/O out of the portable crates.
//! Reference: Req: SEC-004, SEC-005, SEC-006, ENV-005, plans/20261230_215228_e200-sim-parallel-build.md
#![forbid(unsafe_code)]

pub mod broker;
pub mod can;
pub mod files;
mod link;
mod listen;
mod pace;
mod server;
mod stub;

pub use listen::{Exposure, listen_tcp};
pub use pace::WallClock;
pub use server::{Adapter, Event, Serve, Server};
pub use stub::{ByteStub, serve_stub};
