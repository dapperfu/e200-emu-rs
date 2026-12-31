//! The device definitions that ship with the crate.

use super::{DefinitionError, Device, Text};

macro_rules! device {
    ($name:literal) => {
        Device::load(
            Text {
                file: concat!("definitions/devices/", $name, ".toml"),
                text: include_str!(concat!("../../../../definitions/devices/", $name, ".toml")),
            },
            Text {
                file: concat!("definitions/devices/", $name, "-pads.toml"),
                text: include_str!(concat!(
                    "../../../../definitions/devices/",
                    $name,
                    "-pads.toml"
                )),
            },
        )
    };
}

/// MPC5744P Rev 2.
///
/// Reference: Req: MCU-004, MCU-005, plans/20261230_215228_e200-sim-parallel-build.md
pub fn mpc5744p() -> Result<Device, Vec<DefinitionError>> {
    device!("mpc5744p")
}

/// MPC5748G.
///
/// Reference: Req: MCU-006, plans/20261230_215228_e200-sim-parallel-build.md
pub fn mpc5748g() -> Result<Device, Vec<DefinitionError>> {
    device!("mpc5748g")
}
