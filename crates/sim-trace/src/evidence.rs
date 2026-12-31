use serde::{Deserialize, Serialize};

/// One value of the effective configuration, addressed by its path in the scenario.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    pub path: String,
    pub value: String,
    /// True when the scenario did not give the value and a default was applied.
    pub default: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirmwareRecord {
    pub device: String,
    pub path: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRecord {
    pub name: String,
    pub device: String,
    pub revision: String,
    pub package: Option<String>,
    pub board: Option<String>,
}

/// What ran, on what, and how far the result can be trusted. It carries no host time, so
/// equal runs give equal records.
///
/// Reference: Req: FILE-005, CFG-008, MODE-013, SAFE-010, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    pub simulator: String,
    pub simulator_version: String,
    pub scenario: String,
    pub scenario_sha256: String,
    pub devices: Vec<DeviceRecord>,
    pub firmware: Vec<FirmwareRecord>,
    pub fidelity: String,
    pub strict: bool,
    /// False once a debugger changed guest state or something without a model was used.
    pub qualifying: bool,
    /// The effective configuration, in path order.
    pub settings: Vec<Setting>,
    /// What this evidence does not show.
    pub limitations: Vec<String>,
}
