//! Recorded test runs: which tests ran on which revision, with which outcome.

use crate::{Result, repo};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Outcome {
    Passed,
    Failed,
    /// Ignored, or the test itself reported that its inputs are missing.
    NotRun,
    /// It ran, but the observations do not decide it.
    Inconclusive,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestResult {
    /// The root source file of the test binary, relative to the repository.
    pub source: String,
    /// The test path inside the binary.
    pub name: String,
    pub outcome: Outcome,
}

/// One question that a program answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub outcome: Outcome,
    /// What was seen, or why there is no answer.
    pub detail: String,
}

impl Check {
    pub fn new(name: &str, outcome: Outcome, detail: impl Into<String>) -> Check {
        Check {
            name: name.into(),
            outcome,
            detail: detail.into(),
        }
    }
}

/// One execution of a program.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramRun {
    /// Path of a scenario or script, or the command of this tool.
    pub source: String,
    /// SHA-256 of the files that decide the result: source, firmware and tool.
    pub inputs: BTreeMap<String, String>,
    pub checks: Vec<Check>,
}

/// One execution of the test suite.
///
/// Reference: Req: VFY-004, VFY-005, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub revision: String,
    pub toolchain: String,
    /// Path of the firmware images the tests used, if any.
    pub firmware: Option<String>,
    pub tests: Vec<TestResult>,
    /// Programs outside `cargo test`. Empty unless they were asked for.
    #[serde(default)]
    pub programs: Vec<ProgramRun>,
}

impl Run {
    pub fn load(path: &Path) -> Result<Run> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("no test run at {}: {e}", path.display()))?;
        Ok(serde_json::from_str(&text)?)
    }
}

/// Reads the output of a test binary run with `--show-output`.
///
/// Purpose: Tell a test that ran from one that only reported missing inputs.
/// Constraints: A test counts as not run when a line of its output contains "not run".
/// Reference: Req: VFY-004, QPV-007, plans/20261230_215228_e200-sim-parallel-build.md
pub fn parse(source: &str, text: &str) -> Vec<TestResult> {
    let mut tests: Vec<TestResult> = vec![];
    let mut section = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("test ")
            && let Some((name, verdict)) = rest.split_once(" ... ")
        {
            let outcome = match verdict.split([' ', ',']).next() {
                Some("ok") => Outcome::Passed,
                Some("ignored") => Outcome::NotRun,
                _ => Outcome::Failed,
            };
            tests.push(TestResult {
                source: source.to_string(),
                name: name.trim_end_matches(" - should panic").to_string(),
                outcome,
            });
        } else if let Some(name) = line
            .strip_prefix("---- ")
            .and_then(|l| l.strip_suffix(" stdout ----"))
        {
            section = Some(name.to_string());
        } else if line.to_lowercase().contains("not run")
            && let Some(name) = &section
            && let Some(t) = tests.iter_mut().find(|t| t.name == *name)
            && t.outcome == Outcome::Passed
        {
            t.outcome = Outcome::NotRun;
        }
    }
    tests
}

/// Builds and runs the tests that `cargo test <args>` selects.
pub fn run(root: &Path, args: &[String]) -> Result<Run> {
    let built = Command::new("cargo")
        .current_dir(root)
        .args(["test", "--no-run", "--message-format=json"])
        .args(args)
        .stderr(std::process::Stdio::inherit())
        .output()?;
    if !built.status.success() {
        return Err("the tests do not build".into());
    }
    let mut run = Run {
        revision: repo::revision(root)?,
        toolchain: repo::output(root, "rustc", &["--version"])?.trim().into(),
        firmware: std::env::var("E200_FIRMWARE").ok(),
        tests: vec![],
        programs: vec![],
    };
    for line in String::from_utf8_lossy(&built.stdout).lines() {
        let message: Value = serde_json::from_str(line)?;
        let (Some(exe), Some(source), Some(manifest)) = (
            message["executable"].as_str(),
            message["target"]["src_path"].as_str(),
            message["manifest_path"].as_str(),
        ) else {
            continue;
        };
        if message["profile"]["test"] != true {
            continue;
        }
        let source = Path::new(source).strip_prefix(root)?.to_string_lossy();
        let dir = Path::new(manifest).parent().unwrap_or(root);
        let out = Command::new(exe)
            .current_dir(dir)
            .env("CARGO_MANIFEST_DIR", dir)
            .arg("--show-output")
            .output()?;
        let mut tests = parse(&source, &String::from_utf8_lossy(&out.stdout));
        let failed = tests.iter().any(|t| t.outcome == Outcome::Failed);
        if !out.status.success() && !failed {
            // The process ended before it could name the test, for example on a stack overflow.
            tests.push(TestResult {
                source: source.to_string(),
                name: "(test process)".into(),
                outcome: Outcome::Failed,
            });
        }
        run.tests.extend(tests);
    }
    if repo::revision(root)? != run.revision {
        return Err("the working tree changed revision during the test run".into());
    }
    Ok(run)
}
