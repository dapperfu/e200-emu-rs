//! The one place where the command line meets the device simulation.

use crate::exit::{Exit, Failure, Result};
use sim_mcu::control::{Fidelity, SimConfig, SimControl};

/// The highest timing fidelity of the device model.
///
/// Reference: Req: MODE-009, MODE-011, plans/20261230_215228_e200-sim-parallel-build.md
pub const FIDELITY: Fidelity = Fidelity::InstructionTimed;

/// Purpose: Refuse clearly instead of showing results that no firmware produced.
/// Reference: Req: ARCH-009, IMPL-018, plans/20261230_215228_e200-sim-parallel-build.md
fn missing() -> Failure {
    Failure {
        exit: Exit::Unavailable,
        message: "this build cannot simulate devices yet: the device model is not connected. \
                  'e200-sim core' runs a program on a core with plain memory"
            .into(),
    }
}

/// `build`, or a stand-in for it in the tests of this crate.
pub type Build = fn(&SimConfig) -> Result<Box<dyn SimControl>>;

/// Whether this build can simulate a device. Commands ask before they open sockets.
pub fn available() -> Result<()> {
    Err(missing())
}

/// Builds the simulation of a device or board. Connect `Bench` of `sim-board` here.
pub fn build(_config: &SimConfig) -> Result<Box<dyn SimControl>> {
    Err(missing())
}
