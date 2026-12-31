//! The pin view of a board or a bare package.
//!
//! Reference: Req: WEB-008, WEB-010, PAD-004, plans/20261230_215228_e200-sim-parallel-build.md

use crate::backend::{BOARDS, packages};
use serde::Serialize;
use sim_board::definition::{Active, Board, Color, PACKAGE_PREFIX, Package, Pin, package};
use sim_mcu::control::{Control, ControlError};
use sim_mcu::definition::{DefinitionError, Device};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize)]
pub struct PinView {
    pub number: String,
    /// The name without the device prefix, such as `J3-17`.
    pub endpoint: String,
    pub signal: String,
    pub kind: &'static str,
    pub drivable: bool,
    /// The jumper that disconnects this pin as delivered.
    pub open_jumper: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Group {
    pub name: String,
    pub note: Option<String>,
    pub pins: Vec<PinView>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Led {
    pub name: String,
    pub pad: String,
    pub color: &'static str,
    pub active_high: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Switch {
    pub name: String,
    pub pad: String,
    pub active_high: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Potentiometer {
    pub name: String,
    pub pad: String,
    pub low_mv: u32,
    pub high_mv: u32,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct BoardView {
    pub name: String,
    pub device: String,
    pub package: String,
    pub groups: Vec<Group>,
    pub leds: Vec<Led>,
    pub switches: Vec<Switch>,
    pub potentiometers: Vec<Potentiometer>,
    /// Name, default setting and note.
    pub jumpers: Vec<(String, String, String)>,
    /// What the definition does not cover.
    pub missing: Vec<String>,
}

fn definition(errors: Vec<DefinitionError>) -> ControlError {
    let text: Vec<String> = errors
        .iter()
        .map(|e| format!("{}: {}: {}", e.file, e.entry, e.message))
        .collect();
    ControlError::Invalid {
        message: text.join("\n"),
    }
}

pub fn board(name: &str) -> Control<Board> {
    let Some((_, load)) = BOARDS.iter().find(|(n, _)| *n == name) else {
        return Err(ControlError::UnknownName { name: name.into() });
    };
    load().map_err(definition)
}

/// The silicon revision that a package definition describes.
pub fn revision(package_name: &str) -> Control<String> {
    match package(package_name) {
        Some(Ok((device, _))) => Ok(device.silicon.revision),
        Some(Err(e)) => Err(definition(e)),
        None => Err(ControlError::UnknownName {
            name: package_name.into(),
        }),
    }
}

/// Orders `2` before `10` and `A2` before `A10`.
fn pin_order(number: &str) -> (String, u32) {
    let digits = number.trim_start_matches(|c: char| !c.is_ascii_digit());
    let row = &number[..number.len() - digits.len()];
    (row.to_owned(), digits.parse().unwrap_or(0))
}

fn group(
    name: &str,
    note: Option<String>,
    pins: &BTreeMap<String, Pin>,
    device: &Device,
    open: impl Fn(&str) -> Option<String>,
) -> Group {
    let mut pins: Vec<PinView> = pins
        .iter()
        .map(|(number, pin)| PinView {
            number: number.clone(),
            endpoint: format!("{name}-{number}"),
            signal: pin.signal().to_owned(),
            kind: match pin {
                Pin::Pad(_) => "pad",
                Pin::Dedicated(_) => "dedicated",
                Pin::Supply(_) => "supply",
                Pin::Ground(_) => "ground",
                Pin::Reserved(_) => "reserved",
                Pin::Unconnected(_) => "unconnected",
            },
            drivable: match pin {
                Pin::Pad(_) => true,
                Pin::Dedicated(n) => device.dedicated(n).is_some_and(|d| d.drivable),
                _ => false,
            },
            open_jumper: open(number),
        })
        .collect();
    pins.sort_by_cached_key(|p| pin_order(&p.number));
    Group {
        name: name.to_owned(),
        note,
        pins,
    }
}

fn package_group(package: &Package, device: &Device) -> Group {
    let note = Some(format!("Package pins, {}", package.file.body));
    group(PACKAGE_PREFIX, note, &package.file.pin, device, |_| None)
}

impl BoardView {
    pub fn of_board(name: &str) -> Control<Self> {
        let b = board(name)?;
        let mut groups: Vec<Group> = b
            .file
            .connector
            .iter()
            .map(|c| {
                group(&c.name, c.note.clone(), &c.pin, &b.device, |n| {
                    c.open.get(n).cloned()
                })
            })
            .collect();
        groups.push(package_group(&b.package, &b.device));
        let f = &b.file;
        Ok(BoardView {
            name: name.to_owned(),
            device: f.device.clone(),
            package: f.package.clone(),
            groups,
            leds: f
                .led
                .iter()
                .map(|l| Led {
                    name: l.name.clone(),
                    pad: l.pad.clone(),
                    color: match l.color {
                        Color::Red => "red",
                        Color::Green => "green",
                        Color::Blue => "blue",
                        Color::Orange => "orange",
                    },
                    active_high: l.active == Active::High,
                })
                .collect(),
            switches: f
                .switch
                .iter()
                .map(|s| Switch {
                    name: s.name.clone(),
                    pad: s.pad.clone(),
                    active_high: s.active == Active::High,
                })
                .collect(),
            potentiometers: f
                .potentiometer
                .iter()
                .map(|p| Potentiometer {
                    name: p.name.clone(),
                    pad: p.pad.clone(),
                    low_mv: p.low_mv,
                    high_mv: p.high_mv,
                })
                .collect(),
            jumpers: f
                .jumper
                .iter()
                .map(|j| (j.name.clone(), j.default.join(", "), j.note.clone()))
                .collect(),
            missing: f.missing.clone(),
        })
    }

    pub fn of_package(name: &str) -> Control<Self> {
        let Some(loaded) = package(name) else {
            return Err(ControlError::UnknownName { name: name.into() });
        };
        let (device, package) = loaded.map_err(definition)?;
        Ok(BoardView {
            name: name.to_owned(),
            device: device.name().to_owned(),
            package: name.to_owned(),
            groups: vec![package_group(&package, &device)],
            missing: package.file.missing.clone(),
            ..Self::default()
        })
    }
}

/// The boards and packages a user can select.
pub fn targets() -> (Vec<&'static str>, Vec<&'static str>) {
    (BOARDS.iter().map(|b| b.0).collect(), packages().to_vec())
}
