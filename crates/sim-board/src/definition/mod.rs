//! Reads and validates package and board definitions, and resolves board names to pads.
//!
//! Purpose: Keep silicon, package and board apart, and give scenarios one way to name a pin.
//! Reference: Req: BOARD-001, BOARD-002, PAD-003, PAD-004, PAD-031, plans/20261230_215228_e200-sim-parallel-build.md

mod builtin;
mod schema;
mod validate;

pub use builtin::{
    PACKAGES, devkit_mpc5744p, devkit_mpc5748g_rev_b, devkit_mpc5748g_rev_d, package,
};
pub use schema::*;

use sim_mcu::definition::{Dedicated, DefinitionError, Device, Pad, Text, parse};
use std::fmt;

/// Prefix of a package pin in an alias, for example `MCU-73`.
pub const PACKAGE_PREFIX: &str = "MCU";

/// A package that has been checked against its device.
#[derive(Clone, Debug)]
pub struct Package {
    pub file: PackageFile,
}

impl Package {
    pub fn load(text: Text<'_>, device: &Device) -> Result<Self, Vec<DefinitionError>> {
        let file: PackageFile = parse(text)?;
        let errors = validate::package(&file, device, text.file);
        if errors.is_empty() {
            Ok(Self { file })
        } else {
            Err(errors)
        }
    }

    pub fn pin(&self, number: &str) -> Option<&Pin> {
        self.file.pin.get(number)
    }

    /// The pin that carries a pad. `None` for an unbonded pad.
    pub fn pin_of_pad(&self, pad: &str) -> Option<&str> {
        let found = self
            .file
            .pin
            .iter()
            .find(|(_, p)| matches!(p, Pin::Pad(n) if n == pad));
        found.map(|(number, _)| number.as_str())
    }
}

/// What a board name stands for.
#[derive(Clone, Copy, Debug)]
pub enum Endpoint<'a> {
    Pad(&'a Pad),
    Dedicated(&'a Dedicated),
    /// A pin without a drivable signal: supply, ground, reserved or unconnected.
    Fixed(&'a Pin),
}

/// Why a name does not lead to a signal that a test may drive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AliasError {
    Unknown(String),
    /// The pad exists in silicon and has no pin in this package.
    Unbonded(String),
    NotDrivable {
        alias: String,
        reason: String,
    },
}

impl fmt::Display for AliasError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(a) => write!(f, "`{a}` is not a pad, pin or component of this board"),
            Self::Unbonded(a) => write!(f, "pad `{a}` has no pin in this package"),
            Self::NotDrivable { alias, reason } => {
                write!(f, "`{alias}` cannot be driven: {reason}")
            }
        }
    }
}

impl std::error::Error for AliasError {}

/// A board with its package and device, all checked against each other.
#[derive(Clone, Debug)]
pub struct Board {
    pub device: Device,
    pub package: Package,
    pub file: BoardFile,
}

impl Board {
    /// Name with the revision, such as `DEVKIT-MPC5744P-rev-E1`.
    pub fn full_name(&self) -> String {
        format!("{}-rev-{}", self.file.name, self.file.revision)
    }
    pub fn load(
        board: Text<'_>,
        package: Text<'_>,
        device: Device,
    ) -> Result<Self, Vec<DefinitionError>> {
        let package = Package::load(package, &device)?;
        let file: BoardFile = parse(board)?;
        let errors = validate::board(&file, &package, &device, board.file);
        if errors.is_empty() {
            Ok(Self {
                device,
                package,
                file,
            })
        } else {
            Err(errors)
        }
    }

    pub fn connector(&self, name: &str) -> Option<&Connector> {
        self.file.connector.iter().find(|c| c.name == name)
    }

    /// Resolve a name. Accepted forms:
    /// - a pad: `PA0`, `PA[0]`;
    /// - a package pin: `MCU-73`;
    /// - a connector pin: `J3-17`;
    /// - a component with one pad: `LED_RED`, `SW1`, `RV1`;
    /// - a dedicated signal: `RESET_B`.
    ///
    /// A connector pin that a default jumper setting disconnects still resolves.
    /// [`Board::open_jumper`] reports the jumper.
    ///
    /// Reference: Req: PAD-004, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn resolve(&self, alias: &str) -> Result<Endpoint<'_>, AliasError> {
        if let Some(pin) = self.split(alias) {
            return self.endpoint(pin, alias);
        }
        let name = self.component(alias).unwrap_or(alias);
        if let Some(pad) = self.device.pad(name) {
            return match self.package.pin_of_pad(&pad.name) {
                Some(_) => Ok(Endpoint::Pad(pad)),
                None => Err(AliasError::Unbonded(pad.name.clone())),
            };
        }
        let known = self.device.dedicated(name).map(Endpoint::Dedicated);
        known.ok_or_else(|| AliasError::Unknown(alias.to_owned()))
    }

    /// Resolve a name for an external driver.
    ///
    /// Purpose: Refuse a stimulus on a pin that no external signal may drive.
    /// Reference: Req: PAD-031, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn drivable(&self, alias: &str) -> Result<Endpoint<'_>, AliasError> {
        let reason = match self.resolve(alias)? {
            Endpoint::Fixed(Pin::Supply(n)) => format!("it is the supply {n}"),
            Endpoint::Fixed(Pin::Ground(n)) => format!("it is the ground {n}"),
            Endpoint::Fixed(Pin::Reserved(n)) => format!("it is reserved ({n})"),
            Endpoint::Fixed(_) => "it is not connected".to_owned(),
            Endpoint::Dedicated(d) if !d.drivable => format!("it is the {}", d.role),
            ok => return Ok(ok),
        };
        Err(AliasError::NotDrivable {
            alias: alias.to_owned(),
            reason,
        })
    }

    /// The jumper that disconnects a connector pin from the MCU as delivered.
    pub fn open_jumper(&self, alias: &str) -> Option<&str> {
        let (connector, pin) = alias.split_once('-')?;
        self.connector(connector)?.open.get(pin).map(String::as_str)
    }

    /// Every name that leads to a pad or a dedicated signal, in a fixed order.
    pub fn endpoint_names(&self) -> Vec<String> {
        let bonded = |n: &&Pad| self.package.pin_of_pad(&n.name).is_some();
        let mut names: Vec<String> = self
            .device
            .pads
            .pad
            .iter()
            .filter(bonded)
            .map(|p| p.name.clone())
            .collect();
        for c in &self.file.connector {
            let live = c
                .pin
                .iter()
                .filter(|(_, p)| matches!(p, Pin::Pad(_) | Pin::Dedicated(_)));
            names.extend(live.map(|(number, _)| format!("{}-{number}", c.name)));
        }
        names.extend(self.components().map(|(name, _)| name.to_owned()));
        names
    }

    fn split(&self, alias: &str) -> Option<&Pin> {
        let (prefix, pin) = alias.split_once('-')?;
        if prefix == PACKAGE_PREFIX {
            return self.package.pin(pin);
        }
        self.connector(prefix)?.pin.get(pin)
    }

    fn endpoint<'a>(&'a self, pin: &'a Pin, alias: &str) -> Result<Endpoint<'a>, AliasError> {
        let found = match pin {
            Pin::Pad(n) => self.device.pad(n).map(Endpoint::Pad),
            Pin::Dedicated(n) => self.device.dedicated(n).map(Endpoint::Dedicated),
            _ => Some(Endpoint::Fixed(pin)),
        };
        found.ok_or_else(|| AliasError::Unknown(alias.to_owned()))
    }

    fn component(&self, name: &str) -> Option<&str> {
        self.components()
            .find(|(n, _)| *n == name)
            .map(|(_, pad)| pad)
    }

    /// Components that stand for one pad.
    fn components(&self) -> impl Iterator<Item = (&str, &str)> {
        let f = &self.file;
        let led = f.led.iter().map(|x| (x.name.as_str(), x.pad.as_str()));
        let switch = f.switch.iter().map(|x| (x.name.as_str(), x.pad.as_str()));
        let pot = f
            .potentiometer
            .iter()
            .map(|x| (x.name.as_str(), x.pad.as_str()));
        led.chain(switch).chain(pot)
    }
}
