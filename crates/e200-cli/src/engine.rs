//! The one place where the command line meets the device simulation.

use crate::exit::{Result, config};
use sim_board::Bench;
use sim_mcu::control::{Fidelity, SimConfig, SimControl};

/// The highest timing fidelity of the device model.
///
/// Reference: Req: MODE-009, MODE-011, plans/20261230_215228_e200-sim-parallel-build.md
pub const FIDELITY: Fidelity = Fidelity::InstructionTimed;

/// `build`, or a stand-in for it in the tests of this crate.
pub type Build = fn(&SimConfig) -> Result<Box<dyn SimControl>>;

/// Builds the simulation of a device or board.
///
/// Reference: Req: INT-009, MODE-002, plans/20261230_215228_e200-sim-parallel-build.md
pub fn build(settings: &SimConfig) -> Result<Box<dyn SimControl>> {
    let bench = Bench::new(settings.clone()).map_err(config)?;
    Ok(Box::new(bench))
}
