//! The commands that list what can be simulated and how far the models go.

use crate::args::{Args, Command, opt};
use crate::exit::{Outcome, Result, config};
use crate::firmware::pretty;
use crate::{engine, select};
use e200_core::Model;
use e200_isa::{CoreProfile, PROFILES, coverage};
use serde_json::{Value, json};
use sim_board::definition::{Endpoint, PACKAGES};
use sim_mcu::control::{DeviceConfig, Fidelity, Limits, SimConfig};
use sim_mcu::definition::Device;
use std::collections::BTreeSet;
use std::fmt::Write;

const JSON: crate::args::Opt = opt("json", "", "Print JSON.");

pub const DEVICES: Command = Command {
    name: "devices",
    operands: ("", 0, 0),
    about: "List the defined devices with their revision, cores and packages.",
    notes: "",
    options: &[&[JSON]],
};

/// Reference: Req: CLI-008, CFG-001, plans/20261230_215228_e200-sim-parallel-build.md
pub fn devices(args: &Args) -> Result<Outcome> {
    let mut text = String::new();
    let mut all = vec![];
    for d in select::devices()? {
        let cores = &d.silicon.core;
        let prefix = format!("{}-", d.name());
        let packages: Vec<_> = PACKAGES.iter().filter(|p| p.starts_with(&prefix)).collect();
        let _ = writeln!(text, "{}, revision {}", d.name(), d.silicon.revision);
        for c in cores {
            let note = match c.lockstep_of {
                Some(n) => format!(", lockstep of core {n}"),
                None => String::new(),
            };
            let _ = writeln!(text, "  core {} {} {}{note}", c.id, c.name, c.profile);
        }
        for p in &packages {
            let _ = writeln!(text, "  package {p}");
        }
        all.push(json!({
            "name": d.name(),
            "revision": d.silicon.revision,
            "cores": cores.iter().map(|c| json!({
                "id": c.id,
                "name": c.name,
                "profile": c.profile,
                "boot": c.boot,
                "lockstep_of": c.lockstep_of,
            })).collect::<Vec<_>>(),
            "packages": packages,
        }));
    }
    Ok(show(args, text, "e200-sim-devices", "devices", json!(all)))
}

fn show(args: &Args, text: String, format: &str, key: &str, value: Value) -> Outcome {
    match args.flag("json") {
        true => pretty(&json!({"format": format, "schema": 1, key: value})).into(),
        false => text.into(),
    }
}

pub const BOARDS: Command = Command {
    name: "boards",
    operands: ("[NAME]", 0, 1),
    about: "List the defined boards, or the pins and jumpers of one board.",
    notes: "In scenarios and in the SIL protocol, a pin is written as INSTANCE.PIN, as in dut.LED_RED.",
    options: &[&[JSON]],
};

/// Reference: Req: CLI-008, CFG-001, USER-002, plans/20261230_215228_e200-sim-parallel-build.md
pub fn boards(args: &Args) -> Result<Outcome> {
    let Some(name) = args.operands.first() else {
        let mut text = String::new();
        let mut all = vec![];
        for b in select::boards()? {
            let (name, f) = (select::board_name(&b), &b.file);
            let _ = writeln!(text, "{name}, {} in {}", f.device, f.package);
            all.push(json!({"name": name, "device": f.device, "package": f.package}));
        }
        return Ok(show(args, text, "e200-sim-boards", "boards", json!(all)));
    };
    let b = select::board(name)?;
    let mut text = format!(
        "{}, {} in {}\n",
        select::board_name(&b),
        b.file.device,
        b.file.package
    );
    let mut jumpers = vec![];
    for j in &b.file.jumper {
        let joined = if j.default.is_empty() {
            "open".into()
        } else {
            j.default.join(" ")
        };
        let _ = writeln!(text, "jumper {:<12} {joined}. {}", j.name, j.note);
        jumpers.push(json!({"name": j.name, "default": j.default, "note": j.note}));
    }
    let mut pins = vec![];
    for alias in b.endpoint_names() {
        let signal = match b.resolve(&alias) {
            Ok(Endpoint::Pad(p)) => p.name.clone(),
            Ok(Endpoint::Dedicated(d)) => d.name.clone(),
            Ok(Endpoint::Fixed(p)) => p.signal().to_owned(),
            Err(e) => return Err(config(e)),
        };
        let blocked = b.drivable(&alias).err().map(|e| e.to_string());
        let jumper = b.open_jumper(&alias);
        let note = match (&blocked, jumper) {
            (Some(e), _) => format!("  {e}"),
            (None, Some(j)) => format!("  disconnected by jumper {j} as delivered"),
            _ => String::new(),
        };
        let _ = writeln!(text, "pin {alias:<12} {signal}{note}");
        pins.push(json!({
            "name": alias,
            "signal": signal,
            "drivable": blocked.is_none(),
            "disconnected_by": jumper,
        }));
    }
    for m in &b.file.missing {
        let _ = writeln!(text, "not described: {m}");
    }
    let board = json!({
        "name": select::board_name(&b),
        "device": b.file.device,
        "package": b.file.package,
        "jumpers": jumpers,
        "pins": pins,
        "not_described": b.file.missing,
    });
    Ok(show(args, text, "e200-sim-board", "board", board))
}

pub const CAPABILITIES: Command = Command {
    name: "capabilities",
    operands: ("", 0, 0),
    about: "Show what is modeled, what is not, and what was never compared with hardware.",
    notes: "supported    verified against a reference in a qualification run\n\
            unverified   modeled from the manuals, without such evidence\n\
            partial      modeled in part, see the note. Also not verified\n\
            unsupported  not modeled. Using it stops the simulation\n\
            not applicable  has no meaning in a simulation",
    options: &[&[
        opt("device", "NAME", "Show the blocks of a device."),
        opt(
            "profile",
            "NAME",
            "Show the instruction groups of a core profile.",
        ),
        JSON,
    ]],
};

struct Row {
    feature: String,
    status: &'static str,
    note: String,
}

fn row(feature: impl Into<String>, supported: bool, note: impl Into<String>) -> Row {
    Row {
        feature: feature.into(),
        status: if supported {
            "unverified"
        } else {
            "unsupported"
        },
        note: note.into(),
    }
}

/// Purpose: Answer what a result of this build can be used for, before it is used.
/// Constraints: No qualification evidence is part of this build, so nothing is called supported.
/// Reference: Req: CLI-008, ARCH-009, ISA-006, MCU-032, MODE-009, SAFE-010, SAFE-011, plans/20261230_215228_e200-sim-parallel-build.md
pub fn capabilities(args: &Args) -> Result<Outcome> {
    let rows = match (args.get("device"), args.get("profile")) {
        (Some(_), Some(_)) => return Err(config("--device and --profile exclude each other")),
        (Some(d), None) => device_rows(&select::device(d)?)?,
        (None, Some(p)) => profile_rows(select::profile(p)?),
        (None, None) => overview()?,
    };
    let mut text = String::new();
    for r in &rows {
        let _ = write!(text, "{:<14}  {}", r.status, r.feature);
        text += &if r.note.is_empty() {
            "\n".into()
        } else {
            format!(": {}\n", r.note)
        };
    }
    let list: Vec<_> = rows
        .iter()
        .map(|r| json!({"feature": r.feature, "status": r.status, "note": r.note}))
        .collect();
    Ok(show(
        args,
        text,
        "e200-sim-capabilities",
        "capabilities",
        json!(list),
    ))
}

fn overview() -> Result<Vec<Row>> {
    let mut rows = vec![
        row(
            "functional timing",
            true,
            "nominal costs without meaning on hardware",
        ),
        row(
            "instruction-timed timing",
            true,
            "latencies from core manuals",
        ),
        row("cycle-accurate timing", false, ""),
    ];
    for d in select::devices()? {
        let missing = d.unmodeled().count();
        let blocks = d.silicon.peripheral.len();
        let note = format!(
            "{missing} of {blocks} blocks have no model. See --device {}",
            d.name()
        );
        rows.push(row(format!("device {}", d.name()), true, note));
    }
    for p in PROFILES {
        let counts = totals(p);
        let note = format!(
            "{} instruction forms run, {} stop the simulation",
            counts.0, counts.1
        );
        rows.push(row(
            format!("core {}", p.name),
            Model::of(p).is_some(),
            note,
        ));
    }
    Ok(rows)
}

/// Forms of a profile that run, and forms that do not.
fn totals(p: &CoreProfile) -> (usize, usize) {
    let r = coverage::report(p, &BTreeSet::new());
    let sum = |(a, b), c: &coverage::Counts| (a + c.implemented + c.verified, b + c.unsupported);
    r.groups.values().fold((0, 0), sum)
}

/// The device model itself says what it covers.
fn device_rows(d: &Device) -> Result<Vec<Row>> {
    let cores = d.silicon.core.iter().map(|c| {
        let known = CoreProfile::by_name(&c.profile).is_some_and(|p| Model::of(p).is_some());
        let note = c
            .lockstep_of
            .map(|n| format!("lockstep checker of core {n}, --lockstep on simulates it"));
        row(
            format!("core {} {}", c.id, c.profile),
            known,
            note.unwrap_or_default(),
        )
    });
    let config = SimConfig {
        devices: vec![DeviceConfig {
            name: select::DEVICE.into(),
            device: d.name().into(),
            revision: d.silicon.revision.clone(),
            package: None,
            board: None,
            jumpers: vec![],
            watchdog: true,
            crystals: vec![],
            environment: vec![],
            lockstep: Default::default(),
        }],
        fidelity: Fidelity::Functional,
        strict: true,
        allow_unmodeled: vec![],
        limits: Limits::default(),
    };
    let described = engine::build(&config)?.describe().capabilities;
    let prefix = format!("{}.", select::DEVICE);
    let blocks = described.into_iter().map(|(feature, status, note)| Row {
        feature: feature.strip_prefix(&prefix).unwrap_or(&feature).into(),
        status: match status.as_str() {
            "modeled" => "unverified",
            "partial" => "partial",
            "not-applicable" => "not applicable",
            _ => "unsupported",
        },
        note,
    });
    let gaps = d.silicon.missing.iter().chain(&d.pads.missing);
    let gaps = gaps.map(|m| row("reference", false, m));
    Ok(cores.chain(blocks).chain(gaps).collect())
}

fn profile_rows(p: &CoreProfile) -> Vec<Row> {
    let r = coverage::report(p, &BTreeSet::new());
    let groups = r
        .groups
        .iter()
        .filter(|(_, c)| c.implemented + c.unsupported > 0);
    let mut rows: Vec<_> = groups
        .map(|(name, c)| {
            let note = format!("{} forms run, {} do not", c.implemented, c.unsupported);
            row(format!("group {name}"), c.implemented > 0, note)
        })
        .collect();
    rows.extend(
        r.unsupported
            .iter()
            .map(|id| row(format!("form {id}"), false, "")),
    );
    if !p.notes.is_empty() {
        rows.push(row("profile", true, p.notes));
    }
    rows
}
