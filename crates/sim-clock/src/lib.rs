//! Clock sources, multiplexers, dividers, gates and PLLs as data.
//!
//! # Phase rules
//!
//! - A source or PLL starts, and restarts after a rate change, with a full period. Its first
//!   edge comes one period after the change. The unfinished period before it is not counted.
//! - A multiplexer or gate passes the edges of its input. Its output keeps the input's phase, so
//!   opening a gate in the middle of a period yields the next edge of the input.
//! - A divider restarts when its ratio or its input clock changes. Its first edge comes after
//!   `N` further input edges.
//! - A node counts the edges that pass while it runs. The count holds while it is stopped and
//!   never goes back.
//!
//! Changes take effect at once. Start-up time, PLL lock time and progressive clock switching
//! belong to the peripheral that owns the setting, which applies it when the hardware would.
//!
//! Reference: Req: TIME-013, TIME-014, plans/20261230_215228_e200-sim-parallel-build.md
#![forbid(unsafe_code)]

mod tree;

pub use tree::{ClockChange, ClockError, ClockTree, NodeId, NodeKind, RateChange, Setting};
