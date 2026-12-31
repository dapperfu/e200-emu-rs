//! Evidence from programs outside `cargo test`: scenarios with real firmware, the closed control
//! loop, and the comparisons with WebAssembly and QEMU.
//!
//! Purpose: Give each result the same standing as a recorded test, with the files that led to it.
//! Constraints: Without its inputs a program is Not Run. What it did not decide is Inconclusive.
//! Reference: Req: VFY-003, VFY-005, ACC-012, plans/20261230_215228_e200-sim-parallel-build.md

use crate::record::{Check, Outcome, ProgramRun};
use crate::trace::Claim;
use crate::{Result, repo};
use serde_json::Value;
use sim_scenario::{Plan, Scenario};
use sim_trace::{hex, sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

pub const LOOP: &str = "tools/firmware/pwm_adc_loop.py";
const LOOP_ELF: &str = "target/firmware/elf/pwm-adc-loop.elf";
/// The check that a report names what it was made with.
pub const RECORD: &str = "(record)";
pub const EQUIVALENCE: &str = "e200-verify equivalence";
pub const DIFFERENTIAL: &str = "e200-verify differential";

pub fn hash(bytes: &[u8]) -> String {
    hex(&sha256(bytes))
}

pub fn digest(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(hash(&bytes))
}

fn plan(path: &Path) -> Result<Plan> {
    let text = std::fs::read_to_string(path)?;
    let scenario = Scenario::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    scenario.plan().map_err(|errors| {
        let lines: Vec<_> = errors.iter().map(ToString::to_string).collect();
        format!("{}: {}", path.display(), lines.join("; ")).into()
    })
}

/// The scenario files, relative to the root.
fn scenarios(root: &Path) -> Result<Vec<String>> {
    let files = repo::files(root)?;
    let mine = |f: &String| f.starts_with("scenarios/") && f.ends_with(".yaml");
    Ok(files.into_iter().filter(mine).collect())
}

/// What each program can show. The scenarios name their requirements themselves.
pub fn claims(root: &Path) -> Result<Vec<Claim>> {
    let mut all = vec![];
    for source in scenarios(root)? {
        let hash = digest(&root.join(&source))?;
        for a in plan(&root.join(&source))?.assertions {
            all.push(Claim {
                source: source.clone(),
                sha256: Some(hash.clone()),
                check: Some(a.id),
                requirements: a.requirements,
            });
        }
    }
    for source in scenarios(root)? {
        all.push(Claim {
            sha256: Some(digest(&root.join(&source))?),
            source,
            check: Some(RECORD.into()),
            requirements: vec!["ACC-012".into()],
        });
    }
    // The comparison with WebAssembly runs the simulator, not the bindings of `sim-wasm`. So it
    // says nothing about API-003.
    let fixed: [(&str, Option<&str>, &[&str]); 4] = [
        (LOOP, None, &["ACC-010", "BOARD-010"]),
        (
            EQUIVALENCE,
            None,
            &["QPV-002", "QUAL-004", "VFY-009", "ENV-002"],
        ),
        (EQUIVALENCE, Some("Blink5"), &["TIME-020"]),
        (DIFFERENTIAL, None, &["QUAL-013"]),
    ];
    for (source, check, ids) in fixed {
        all.push(Claim {
            source: source.into(),
            sha256: (source == LOOP)
                .then(|| digest(&root.join(LOOP)))
                .transpose()?,
            check: check.map(String::from),
            requirements: ids.iter().map(ToString::to_string).collect(),
        });
    }
    Ok(all)
}

/// Reads the JSON report of `e200-sim test`.
///
/// Rationale: A run that ended early, or that is no evidence, cannot make an assertion Passed.
pub fn scenario_checks(report: &Value) -> Vec<Check> {
    let complete = report["completion"]["verdict"] == "pass";
    let counts = complete && report["evidence"]["qualifying"] == true;
    let mut checks: Vec<Check> = report["assertions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| {
            let outcome = match a["verdict"].as_str() {
                Some("pass") if counts => Outcome::Passed,
                Some("pass" | "inconclusive") => Outcome::Inconclusive,
                _ => Outcome::Failed,
            };
            let text = |key: &str| a[key].as_str().unwrap_or("").to_string();
            Check::new(&text("id"), outcome, text("observed"))
        })
        .collect();
    if !counts {
        let reason = report["completion"]["reason"].as_str().unwrap_or("");
        let detail = match complete {
            true => "the run does not qualify".to_string(),
            false => reason.to_string(),
        };
        checks.push(Check::new("(run)", Outcome::Inconclusive, detail));
    }
    checks
}

/// Whether a report identifies its scenario, firmware, board revision, fidelity and limits.
///
/// Purpose: Compare the hashes in the report with those of the files that were given to the tool.
/// Reference: Req: ACC-012, plans/20261230_215228_e200-sim-parallel-build.md
pub fn record_check(report: &Value, scenario: &str, firmware: &[String]) -> Check {
    let e = &report["evidence"];
    let texts = |list: &Value, key: &str| -> Vec<String> {
        let items = list.as_array().into_iter().flatten();
        items
            .map(|x| x[key].as_str().unwrap_or("").to_string())
            .collect()
    };
    let boards = texts(&e["devices"], "board");
    let named = |list: &[String]| !list.is_empty() && list.iter().all(|x| !x.is_empty());
    let missing: Vec<&str> = [
        ("scenario", e["scenario_sha256"] == scenario),
        (
            "firmware",
            texts(&e["firmware"], "sha256") == firmware && !firmware.is_empty(),
        ),
        (
            "board revision",
            named(&boards) && boards.iter().all(|b| b.contains("-rev-")),
        ),
        ("fidelity", e["fidelity"].is_string()),
        (
            "tolerances",
            named(&texts(&report["assertions"], "expected")),
        ),
    ]
    .iter()
    .filter(|(_, good)| !good)
    .map(|(what, _)| *what)
    .collect();
    match missing.as_slice() {
        [] => Check::new(RECORD, Outcome::Passed, boards.join(", ")),
        _ => Check::new(
            RECORD,
            Outcome::Failed,
            format!("wrong or absent: {}", missing.join(", ")),
        ),
    }
}

/// Reads the lines `pass  NAME: SEEN` and `FAIL  NAME: SEEN` of the control loop.
pub fn loop_checks(text: &str, success: bool) -> Vec<Check> {
    let mut checks: Vec<Check> = text
        .lines()
        .filter_map(|l| {
            let (verdict, rest) = l.split_once("  ")?;
            let outcome = match verdict {
                "pass" => Outcome::Passed,
                "FAIL" => Outcome::Failed,
                _ => return None,
            };
            let (name, seen) = rest.split_once(": ").unwrap_or((rest, ""));
            Some(Check::new(name, outcome, seen))
        })
        .collect();
    let failed = checks.iter().any(|c| c.outcome == Outcome::Failed);
    if checks.is_empty() || success == failed {
        let detail = "the exit status and the output do not agree";
        checks.push(Check::new("(run)", Outcome::Failed, detail));
    }
    checks
}

/// The programs under test and the folder in which they run.
struct Site<'a> {
    root: &'a Path,
    /// Firmware paths are relative to this folder.
    folder: PathBuf,
    tool: PathBuf,
    tool_hash: String,
}

impl Site<'_> {
    /// Runs one scenario file, or says which firmware is missing.
    fn scenario(&self, source: &str) -> Result<ProgramRun> {
        let path = self.root.join(source);
        let plan = plan(&path)?;
        let all = |outcome: Outcome, detail: &str| -> Vec<Check> {
            let ids = plan.assertions.iter();
            ids.map(|a| Check::new(&a.id, outcome, detail)).collect()
        };
        let mut run = self.begin(source)?;
        let mut hashes = vec![];
        for (_, file, _) in &plan.firmware {
            let elf = self.folder.join(&file.path);
            if !elf.exists() {
                run.checks = all(Outcome::NotRun, &format!("{} is missing", file.path));
                return Ok(run);
            }
            let hash = digest(&elf)?;
            run.inputs.insert(file.path.clone(), hash.clone());
            hashes.push(hash);
        }
        let out = Command::new(&self.tool)
            .current_dir(&self.folder)
            .arg("test")
            .arg(&path)
            .arg("--json")
            .output()?;
        let report: Option<Value> = serde_json::from_slice(&out.stdout).ok();
        run.checks = match report {
            _ if out.status.code() == Some(5) => all(Outcome::NotRun, "not available on this host"),
            Some(report) => {
                let mut checks = scenario_checks(&report);
                checks.push(record_check(&report, &run.inputs[source], &hashes));
                checks
            }
            None => {
                let text = String::from_utf8_lossy(&out.stderr);
                all(Outcome::Failed, text.lines().next().unwrap_or("no report"))
            }
        };
        Ok(run)
    }

    fn control_loop(&self) -> Result<ProgramRun> {
        let mut run = self.begin(LOOP)?;
        let elf = self.folder.join(LOOP_ELF);
        let missing = |what: &str| vec![Check::new("(run)", Outcome::NotRun, what)];
        if !elf.exists() {
            run.checks = missing(&format!("{LOOP_ELF} is missing"));
            return Ok(run);
        }
        run.inputs.insert(LOOP_ELF.into(), digest(&elf)?);
        let mut python = Command::new("python3");
        python.arg(self.root.join(LOOP)).arg(&self.tool).arg(&elf);
        run.checks = match python.output() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => missing("python3 is missing"),
            out => {
                let out = out?;
                loop_checks(&String::from_utf8_lossy(&out.stdout), out.status.success())
            }
        };
        Ok(run)
    }

    fn begin(&self, source: &str) -> Result<ProgramRun> {
        let hash = digest(&self.root.join(source))?;
        let tool = ("e200-sim".to_string(), self.tool_hash.clone());
        Ok(ProgramRun {
            source: source.into(),
            inputs: BTreeMap::from([(source.to_string(), hash), tool]),
            checks: vec![],
        })
    }
}

/// The folder for the runs. With `E200_FIRMWARE`, `firmware` is that folder.
#[cfg(unix)]
fn folder(root: &Path) -> Result<PathBuf> {
    let Some(firmware) = std::env::var_os("E200_FIRMWARE") else {
        return Ok(root.to_path_buf());
    };
    let folder = root.join("target/verify/programs");
    std::fs::create_dir_all(&folder)?;
    let links = [
        ("firmware", std::path::absolute(firmware)?),
        ("target", root.join("target")),
    ];
    for (name, to) in links {
        let link = folder.join(name);
        if link.is_symlink() {
            std::fs::remove_file(&link)?;
        }
        std::os::unix::fs::symlink(to, link)?;
    }
    Ok(folder)
}

#[cfg(not(unix))]
fn folder(root: &Path) -> Result<PathBuf> {
    Ok(root.to_path_buf())
}

/// Purpose: Run every scenario file and the control loop with a tool built from this revision.
/// Rationale: The runs are independent, and two of them take most of the time.
/// Reference: Req: ACC-012, VFY-005, plans/20261230_215228_e200-sim-parallel-build.md
pub fn acceptance(root: &Path) -> Result<Vec<ProgramRun>> {
    let args = [
        "build",
        "--release",
        "--locked",
        "--quiet",
        "-p",
        "e200-cli",
    ];
    repo::output(root, "cargo", &args)?;
    let name = format!("e200-sim{}", std::env::consts::EXE_SUFFIX);
    let tool = root.join("target/release").join(name);
    let site = Site {
        root,
        folder: folder(root)?,
        tool_hash: digest(&tool)?,
        tool,
    };
    run_all(&site, &scenarios(root)?)
}

fn run_all(site: &Site, sources: &[String]) -> Result<Vec<ProgramRun>> {
    const THREADS: usize = 4;
    let next = AtomicUsize::new(0);
    let done = Mutex::new(vec![]);
    std::thread::scope(|s| {
        for _ in 0..THREADS {
            s.spawn(|| {
                // The index after the last scenario stands for the control loop.
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let run = match sources.get(i) {
                        Some(source) => site.scenario(source),
                        None if i == sources.len() => site.control_loop(),
                        None => break,
                    };
                    let run = run.map_err(|e| e.to_string());
                    done.lock().expect("no thread panics here").push((i, run));
                }
            });
        }
    });
    let mut done = done.into_inner().expect("no thread panics here");
    done.sort_by_key(|(i, _)| *i);
    done.into_iter()
        .map(|(_, r)| r.map_err(Into::into))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies QPV-007: a scenario without its firmware is Not Run.
    #[test]
    fn missing_firmware_is_never_passed() {
        let root = repo::root();
        let site = Site {
            root: &root,
            folder: root.join("no such folder"),
            tool: root.join("no such tool"),
            tool_hash: String::new(),
        };
        let runs = run_all(&site, &scenarios(&root).unwrap()).unwrap();
        assert!(runs.len() > 20);
        for r in runs {
            assert!(!r.checks.is_empty(), "{}", r.source);
            let idle = |c: &Check| c.outcome == Outcome::NotRun && c.detail.contains("missing");
            assert!(r.checks.iter().all(idle), "{}", r.source);
        }
    }
}
