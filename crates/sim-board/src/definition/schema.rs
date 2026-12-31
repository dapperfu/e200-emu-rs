//! The file formats of package and board definitions, version 1. See `docs/definitions.html`.

use serde::Deserialize;
use std::collections::BTreeMap;

/// What a package pin or a connector pin carries. The text is the name of the signal.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Pin {
    /// A silicon pad with an MSCR.
    Pad(String),
    /// A dedicated signal of the device, such as the reset input.
    Dedicated(String),
    Supply(String),
    Ground(String),
    /// Must stay open.
    Reserved(String),
    /// No connection inside.
    Unconnected(String),
}

impl Pin {
    pub fn signal(&self) -> &str {
        match self {
            Self::Pad(s)
            | Self::Dedicated(s)
            | Self::Supply(s)
            | Self::Ground(s)
            | Self::Reserved(s)
            | Self::Unconnected(s) => s,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageFile {
    pub schema: u32,
    pub name: String,
    pub device: String,
    pub body: String,
    /// Number of pins, to detect a missing one.
    pub pins: usize,
    pub source: String,
    #[serde(default)]
    pub missing: Vec<String>,
    /// Pads of the silicon that have no pin in this package.
    pub unbonded: Vec<String>,
    pub pin: BTreeMap<String, Pin>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardFile {
    pub schema: u32,
    pub name: String,
    pub revision: String,
    pub device: String,
    pub package: String,
    pub source: BTreeMap<String, String>,
    #[serde(default)]
    pub missing: Vec<String>,
    #[serde(default)]
    pub jumper: Vec<Jumper>,
    #[serde(default)]
    pub connector: Vec<Connector>,
    #[serde(default)]
    pub led: Vec<Led>,
    #[serde(default)]
    pub switch: Vec<Switch>,
    #[serde(default)]
    pub potentiometer: Vec<Potentiometer>,
    #[serde(default)]
    pub crystal: Vec<Crystal>,
    #[serde(default)]
    pub can: Vec<Link>,
    #[serde(default)]
    pub lin: Vec<Link>,
    #[serde(default)]
    pub uart: Vec<Link>,
    /// Other parts that connect to pads: Ethernet PHY, FlexRay, USB, SD card.
    #[serde(default)]
    pub part: Vec<Part>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Jumper {
    pub name: String,
    /// Pins that are bridged as delivered. Empty when the jumper is open.
    #[serde(default)]
    pub default: Vec<String>,
    pub note: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connector {
    pub name: String,
    pub pin: BTreeMap<String, Pin>,
    /// Pins that the default jumper setting disconnects from the MCU, with the jumper.
    #[serde(default)]
    pub open: BTreeMap<String, String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Active {
    Low,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Color {
    Red,
    Green,
    Blue,
    Orange,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Led {
    pub name: String,
    /// Reference designator on the schematic.
    pub designator: String,
    pub pad: String,
    pub color: Color,
    /// Pad level that lights the LED.
    pub active: Active,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Switch {
    pub name: String,
    pub pad: String,
    /// Pad level while the switch is pressed.
    pub active: Active,
    /// Resistor that sets the level while the switch is open.
    pub pull: sim_mcu::definition::Pull,
    pub pull_ohms: u32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Potentiometer {
    pub name: String,
    pub pad: String,
    pub module: String,
    pub channel: u16,
    pub ohms: u32,
    /// Wiper voltage at the two ends, with default jumpers.
    pub low_mv: u32,
    pub high_mv: u32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Crystal {
    pub name: String,
    pub hz: u32,
    /// Clock source of the device.
    pub clock: String,
}

/// A two-wire serial connection between a controller and a transceiver or a host.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub name: String,
    pub part: String,
    pub module: String,
    pub tx: String,
    pub rx: String,
    /// Connector on the bus side.
    #[serde(default)]
    pub connector: Option<String>,
    /// Bus termination with default jumpers. Absent when none is fitted.
    #[serde(default)]
    pub termination_ohms: Option<u32>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub name: String,
    pub part: String,
    pub module: String,
    /// Signal of the part to pad.
    pub pin: BTreeMap<String, String>,
    #[serde(default)]
    pub note: Option<String>,
}
