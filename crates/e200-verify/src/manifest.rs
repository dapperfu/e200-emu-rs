//! The capability manifest of a release.
//!
//! Purpose: Say for two devices what is modeled, partial, missing or open.
//! Rationale: The states come from `e200-sim capabilities --json`, which asks the device models,
//! the instruction inventory and the definitions. So the manifest and the program cannot disagree.
//! Reference: Req: LOG-001, MCU-032, DATA-007, QUAL-016, QUAL-017, plans/20261230_215228_e200-sim-parallel-build.md

use crate::{Result, bench, repo};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

pub const DEVICES: [&str; 2] = ["MPC5744P", "MPC5748G"];
pub const QUESTIONS: &str = "reqs/open-questions.toml";

/// States that `e200-sim capabilities` documents.
const STATES: [&str; 5] = [
    "supported",
    "unverified",
    "partial",
    "unsupported",
    "not applicable",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capability {
    pub feature: String,
    pub status: String,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub profile: String,
    pub feature: String,
    /// What the model does.
    pub choice: String,
    pub question: String,
    pub reference: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Questions {
    question: Vec<Question>,
}

/// What a program executed. This shows use, not correct results.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exercised {
    pub firmware: String,
    pub sha256: String,
    pub device: String,
    pub time_ps: String,
    pub forms: Vec<String>,
    /// Accessed registers as `block+offset`.
    pub registers: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub revision: String,
    pub toolchain: String,
    pub devices: BTreeMap<String, Vec<Capability>>,
    /// The core profiles of these devices.
    pub profiles: BTreeMap<String, Vec<Capability>>,
    pub questions: Vec<Question>,
    pub exercised: Vec<Exercised>,
}

/// Reads the reply of `e200-sim capabilities --json`.
pub fn capabilities(text: &str) -> Result<Vec<Capability>> {
    let reply: Value = serde_json::from_str(text)?;
    if reply["format"] != "e200-sim-capabilities" || reply["schema"] != 1 {
        return Err("not a capability list of schema 1".into());
    }
    let list: Vec<Capability> = serde_json::from_value(reply["capabilities"].clone())?;
    if list.is_empty() {
        return Err("the capability list is empty".into());
    }
    match list.iter().find(|c| !STATES.contains(&c.status.as_str())) {
        Some(c) => Err(format!("{}: unknown state {}", c.feature, c.status).into()),
        None => Ok(list),
    }
}

pub fn questions(text: &str) -> Result<Vec<Question>> {
    let list = toml::from_str::<Questions>(text)?.question;
    match list
        .iter()
        .find(|q| e200_isa::CoreProfile::by_name(&q.profile).is_none())
    {
        Some(q) => Err(format!("{QUESTIONS}: unknown profile {}", q.profile).into()),
        None => Ok(list),
    }
}

/// Reads the report of `e200-sim run --json`.
pub fn exercised(text: &str) -> Result<Exercised> {
    let r: Value = serde_json::from_str(text)?;
    if r["format"] != "e200-sim-run" || r["schema"] != 1 || r["outcome"] != "completed" {
        return Err(format!("the firmware run did not complete: {}", r["message"]).into());
    }
    let string = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let register = |v: &Value| {
        let block = string(&v["peripheral"]);
        let offset = v["offset"].as_u64().unwrap_or(0);
        format!("{}+{offset:#x}", block.trim_start_matches("dut."))
    };
    Ok(Exercised {
        firmware: bench::BLINK5.into(),
        sha256: string(&r["firmware"]["sha256"]),
        device: string(&r["configuration"]["devices"][0]["device"]),
        time_ps: string(&r["time_ps"]),
        forms: list(&r["coverage"]["instructions"])
            .iter()
            .map(|v| string(&v["form"]))
            .collect(),
        registers: list(&r["coverage"]["registers"])
            .iter()
            .map(register)
            .collect(),
    })
}

/// Asks the program about both devices and their cores.
pub fn build(root: &Path) -> Result<Manifest> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    repo::output(
        root,
        &cargo,
        &["build", "-q", "--release", "-p", "e200-cli"],
    )?;
    let program = root.join("target/release/e200-sim");
    let program = program.to_string_lossy();
    let ask = |option: &str, name: &str| {
        let args = ["capabilities", option, name, "--json"];
        capabilities(&repo::output(root, &program, &args)?)
    };
    let mut m = Manifest {
        revision: repo::revision(root)?,
        toolchain: repo::output(root, "rustc", &["--version"])?.trim().into(),
        devices: BTreeMap::new(),
        profiles: BTreeMap::new(),
        questions: questions(&std::fs::read_to_string(root.join(QUESTIONS))?)?,
        exercised: vec![],
    };
    for d in DEVICES {
        let list = ask("--device", d)?;
        // Core lines read `core NUMBER PROFILE`.
        for c in &list {
            if let ["core", _, p] = *c.feature.split(' ').collect::<Vec<_>>() {
                m.profiles.insert(p.into(), ask("--profile", p)?);
            }
        }
        m.devices.insert(d.into(), list);
    }
    if m.profiles.is_empty() {
        return Err("no device names a core".into());
    }
    let dir = std::env::var_os("E200_FIRMWARE").map_or(root.join("firmware"), Into::into);
    let blink5 = dir.join(bench::BLINK5);
    if blink5.is_file() {
        let file = blink5.to_string_lossy();
        let board = "DEVKIT-MPC5744P";
        let args = ["run", &file, "--board", board, "--time", "100ms", "--json"];
        m.exercised
            .push(exercised(&repo::output(root, &program, &args)?)?);
    }
    Ok(m)
}

fn table(out: &mut String, list: &[Capability]) {
    for s in STATES {
        let of: Vec<_> = list.iter().filter(|c| c.status == s).collect();
        if of.is_empty() {
            continue;
        }
        *out += &format!("\n### {} ({})\n\n", s, of.len());
        for c in of {
            let note = if c.note.is_empty() { "" } else { ": " };
            *out += &format!("- {}{note}{}\n", c.feature, c.note);
        }
    }
}

/// The manifest for people.
pub fn report(m: &Manifest) -> String {
    let mut out = format!(
        "# Capability manifest\n\nRevision {}, {}.\n\n\
         `supported` needs evidence from a qualification run. `unverified` and `partial` parts \
         follow the manuals and were never compared with hardware.\n",
        m.revision, m.toolchain
    );
    for (d, list) in &m.devices {
        out += &format!("\n## Device {d}\n");
        table(&mut out, list);
    }
    for (p, list) in &m.profiles {
        out += &format!("\n## Core {p}\n");
        table(&mut out, list);
    }
    out += "\n## Open questions\n\n";
    for q in &m.questions {
        out += &format!(
            "- {}, {}: unverified. {} {} [{}]\n",
            q.profile, q.feature, q.choice, q.question, q.reference
        );
    }
    out += "\n## Exercised by firmware\n\nThis shows what a program used, not that the results are correct.\n\n";
    if m.exercised.is_empty() {
        out += "Not run: the firmware is missing.\n";
    }
    for e in &m.exercised {
        out += &format!(
            "- {} on {} for {} ps, SHA-256 {}: {} instruction forms, {} registers\n",
            e.firmware,
            e.device,
            e.time_ps,
            e.sha256,
            e.forms.len(),
            e.registers.len()
        );
    }
    out
}
