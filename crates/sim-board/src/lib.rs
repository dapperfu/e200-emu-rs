//! Package pins, board connectors and board components around an MCU, and the [`Bench`] that
//! simulates them together.
#![forbid(unsafe_code)]

mod assembly;
mod bench;
pub mod definition;
mod hits;
mod network;
mod snapshot;

pub use assembly::{board, board_names};
pub use bench::{Bench, CellFault};
