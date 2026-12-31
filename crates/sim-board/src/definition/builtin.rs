//! The packages and boards that ship with the crate.

use super::{Board, Package};
use sim_mcu::definition::{DefinitionError, Device, Text, mpc5744p, mpc5748g};

macro_rules! text {
    ($path:literal) => {
        Text {
            file: concat!("definitions/", $path),
            text: include_str!(concat!("../../../../definitions/", $path)),
        }
    };
}

const LQFP144: Text<'_> = text!("packages/mpc5744p-lqfp144.toml");
const MAPBGA257: Text<'_> = text!("packages/mpc5744p-mapbga257.toml");
const LQFP176: Text<'_> = text!("packages/mpc5748g-lqfp176.toml");
const MAPBGA256: Text<'_> = text!("packages/mpc5748g-mapbga256.toml");
const MAPBGA324: Text<'_> = text!("packages/mpc5748g-mapbga324.toml");

/// Names of the packages that ship with the crate.
pub const PACKAGES: [&str; 5] = [
    "MPC5744P-LQFP144",
    "MPC5744P-MAPBGA257",
    "MPC5748G-LQFP176",
    "MPC5748G-MAPBGA256",
    "MPC5748G-MAPBGA324",
];

/// A built-in package with its device. `None` for a name that is not in [`PACKAGES`].
///
/// Reference: Req: BOARD-001, plans/20261230_215228_e200-sim-parallel-build.md
pub fn package(name: &str) -> Option<Result<(Device, Package), Vec<DefinitionError>>> {
    let (device, text): (fn() -> _, _) = match name {
        "MPC5744P-LQFP144" => (mpc5744p, LQFP144),
        "MPC5744P-MAPBGA257" => (mpc5744p, MAPBGA257),
        "MPC5748G-LQFP176" => (mpc5748g, LQFP176),
        "MPC5748G-MAPBGA256" => (mpc5748g, MAPBGA256),
        "MPC5748G-MAPBGA324" => (mpc5748g, MAPBGA324),
        _ => return None,
    };
    Some(device().and_then(|d| Package::load(text, &d).map(|p| (d, p))))
}

/// DEVKIT-MPC5744P Rev E1.
///
/// Reference: Req: BOARD-003, plans/20261230_215228_e200-sim-parallel-build.md
pub fn devkit_mpc5744p() -> Result<Board, Vec<DefinitionError>> {
    Board::load(
        text!("boards/devkit-mpc5744p-rev-e1.toml"),
        LQFP144,
        mpc5744p()?,
    )
}

/// DEVKIT-MPC5748G Rev B.
///
/// Reference: Req: BOARD-004, plans/20261230_215228_e200-sim-parallel-build.md
pub fn devkit_mpc5748g_rev_b() -> Result<Board, Vec<DefinitionError>> {
    Board::load(
        text!("boards/devkit-mpc5748g-rev-b.toml"),
        LQFP176,
        mpc5748g()?,
    )
}

/// DEVKIT-MPC5748G Rev D.
///
/// Reference: Req: BOARD-004, plans/20261230_215228_e200-sim-parallel-build.md
pub fn devkit_mpc5748g_rev_d() -> Result<Board, Vec<DefinitionError>> {
    Board::load(
        text!("boards/devkit-mpc5748g-rev-d.toml"),
        LQFP176,
        mpc5748g()?,
    )
}
