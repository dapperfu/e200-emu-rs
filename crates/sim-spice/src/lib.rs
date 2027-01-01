//! A SPICE circuit of the LEDs and the potentiometer of a board, solved by `spice-rs`.
//!
//! Purpose: Give currents and settling voltages, which the discrete nets do not have.
//! Rationale: PAD-032 keeps the nets apart from SPICE. So the circuit is a plant model outside of
//! the simulator, and a run without it does not change.
//! Constraints: Only the DEVKIT-MPC5744P has a netlist.
//! Reference: Req: BOARD-010, BOARD-016, plans/20261231_181420_spice-board-circuit.md
#![forbid(unsafe_code)]

mod circuit;
mod edge;
mod netlist;
mod plant;

pub use circuit::{Circuit, PadState};
pub use edge::{Edge, NETLIST as EDGE_NETLIST};
pub use netlist::{Netlist, Waveform, Waves};
pub use plant::{LedCurrent, Plant, Sample};
