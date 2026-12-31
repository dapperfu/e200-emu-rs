//! Reads and validates the machine-readable device definitions in `definitions/devices`.
//!
//! The text comes from the caller or from `include_str!`, so no file access is needed.
//!
//! Purpose: Give the MCU builder one checked source of addresses, routes and pads.
//! Reference: Req: MCU-001, MCU-002, MCU-003, PAD-002, plans/20261230_215228_e200-sim-parallel-build.md

mod builtin;
mod schema;
mod validate;

pub use builtin::{mpc5744p, mpc5748g};
pub use schema::*;

use std::fmt;

/// One problem in a definition file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefinitionError {
    pub file: String,
    /// The table and name of the entry, for example `peripheral PIT_0`.
    pub entry: String,
    pub message: String,
}

impl fmt::Display for DefinitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}: {}", self.file, self.entry, self.message)
    }
}

impl std::error::Error for DefinitionError {}

/// A named definition text.
#[derive(Clone, Copy, Debug)]
pub struct Text<'a> {
    pub file: &'a str,
    pub text: &'a str,
}

/// Parse one file. The error carries the line that the TOML parser reports.
pub fn parse<T: serde::de::DeserializeOwned>(source: Text<'_>) -> Result<T, Vec<DefinitionError>> {
    toml::from_str(source.text).map_err(|e| {
        let line = e.span().map_or(0, |s| {
            source
                .text
                .bytes()
                .take(s.start)
                .filter(|b| *b == b'\n')
                .count()
                + 1
        });
        vec![DefinitionError {
            file: source.file.to_owned(),
            entry: format!("line {line}"),
            message: e.message().to_owned(),
        }]
    })
}

/// A validated device: silicon only, without package or board.
#[derive(Clone, Debug)]
pub struct Device {
    pub silicon: DeviceFile,
    pub pads: PadFile,
}

impl Device {
    /// Parse and validate a device file and its pad file. All problems are returned.
    pub fn load(device: Text<'_>, pads: Text<'_>) -> Result<Self, Vec<DefinitionError>> {
        let this = Self {
            silicon: parse(device)?,
            pads: parse(pads)?,
        };
        let errors = validate::device(&this, device.file, pads.file);
        if errors.is_empty() {
            Ok(this)
        } else {
            Err(errors)
        }
    }

    pub fn name(&self) -> &str {
        &self.silicon.name
    }

    /// A pad by port name. `PA0`, `PA[0]` and `A[0]` are the same pad. `A0` is refused,
    /// because boards use such short names for connectors: `J1` is not `PJ1`.
    pub fn pad(&self, name: &str) -> Option<&Pad> {
        let plain: String = name.chars().filter(|c| !matches!(c, '[' | ']')).collect();
        let short = name.contains('[');
        self.pads.pad.iter().find(|p| {
            p.name == plain || (short && p.name.strip_prefix('P') == Some(plain.as_str()))
        })
    }

    pub fn pad_by_mscr(&self, mscr: u16) -> Option<&Pad> {
        self.pads.pad.iter().find(|p| p.mscr == mscr)
    }

    pub fn input(&self, imcr: u16) -> Option<&InputMux> {
        self.pads.input.iter().find(|i| i.imcr == imcr)
    }

    pub fn peripheral(&self, name: &str) -> Option<&Peripheral> {
        self.silicon.peripheral.iter().find(|p| p.name == name)
    }

    /// The block that decodes an address.
    pub fn peripheral_at(&self, address: u32) -> Option<&Peripheral> {
        self.silicon
            .peripheral
            .iter()
            .find(|p| p.start().is_some_and(|s| address.wrapping_sub(s) < p.size))
    }

    pub fn memory_at(&self, address: u32) -> Option<&Memory> {
        self.silicon
            .memory
            .iter()
            .find(|m| address.wrapping_sub(m.base) < m.size)
    }

    /// Purpose: Check whether a doubleword can have wrong bits.
    /// Constraints: Two wrong bits in the data memory of a core are refused, because the core
    /// model has no syndrome bits for them.
    /// Reference: Req: MEM-012, CFG-007, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn check_cells(&self, address: u32, wrong_bits: u8) -> Result<(), String> {
        if !matches!(wrong_bits, 1 | 2) {
            return Err(format!(
                "{wrong_bits} wrong bits: the ECC defines the result of 1 or 2 in a doubleword"
            ));
        }
        match self.memory_at(address).map(|m| m.kind) {
            Some(MemoryKind::LocalData) if wrong_bits == 2 => Err(format!(
                "an uncorrectable error in the core data memory at 0x{address:08X} is not modeled"
            )),
            None | Some(MemoryKind::BootCode) => Err(self.no_cells(address)),
            Some(_) => Ok(()),
        }
    }
    pub(crate) fn no_cells(&self, address: u32) -> String {
        format!("no memory with ECC at 0x{address:08X} on {}", self.name())
    }

    pub fn dedicated(&self, name: &str) -> Option<&Dedicated> {
        self.silicon.dedicated.iter().find(|d| d.name == name)
    }

    /// Purpose: Check the frequency of a crystal against the range in the definition.
    /// Reference: Req: CFG-002, CFG-007, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn check_crystal(&self, clock: &str, hz: u32) -> Result<(), String> {
        let known = || self.silicon.clock.source.iter();
        let range = known().find(|s| s.name == clock).and_then(|s| s.crystal_hz);
        let Some([low, high]) = range else {
            let names = known().filter(|s| s.crystal_hz.is_some());
            let names: Vec<&str> = names.map(|s| s.name.as_str()).collect();
            return Err(format!(
                "the {} has no crystal oscillator '{clock}', only {}",
                self.name(),
                names.join(", ")
            ));
        };
        if (low..=high).contains(&hz) {
            return Ok(());
        }
        Err(format!(
            "{hz} Hz is outside the range of {clock}, {low} Hz to {high} Hz"
        ))
    }

    /// Purpose: Check a value around the device against the range in the definition.
    /// Reference: Req: CFG-002, CFG-007, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn check_environment(&self, name: &str, uv: i64) -> Result<(), String> {
        let known = &self.silicon.environment;
        let Some(e) = known.iter().find(|e| e.name == name) else {
            let names: Vec<&str> = known.iter().map(|e| e.name.as_str()).collect();
            return Err(format!(
                "no model of the {} uses a configured '{name}', only {}",
                self.name(),
                names.join(", ")
            ));
        };
        let [low, high] = e.range_uv;
        if (low..=high).contains(&uv) {
            return Ok(());
        }
        Err(format!(
            "{uv} uV is outside the range of {name}, {low} uV to {high} uV"
        ))
    }

    /// Blocks that have no model. Input for the capability manifest.
    ///
    /// Reference: Req: MCU-032, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn unmodeled(&self) -> impl Iterator<Item = &Peripheral> {
        self.silicon
            .peripheral
            .iter()
            .filter(|p| p.model == "unmodeled")
    }
}
