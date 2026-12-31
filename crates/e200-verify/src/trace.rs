//! Traceability from requirements to implementing files, verifying tests, commits and status.
//!
//! Reference: Req: VFY-001, VFY-003, LOG-004, plans/20261230_215228_e200-sim-parallel-build.md

use crate::record::{Outcome, ProgramRun, Run};
use crate::{Result, repo};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

pub const SRS: &str = "reqs/e200-sim-SRS.md";
pub const STATUS: &str = "reqs/verification-status.toml";
pub const CORRECTIONS: &str = "reqs/trace-corrections.toml";

/// Two or more capital letters, a hyphen and three digits.
pub fn is_id(s: &str) -> bool {
    s.split_once('-').is_some_and(|(group, number)| {
        group.len() >= 2
            && group.bytes().all(|b| b.is_ascii_uppercase())
            && number.len() == 3
            && number.bytes().all(|b| b.is_ascii_digit())
    })
}

/// Reads a list like `CPU-001, CPU-004 to CPU-006 and MEM-001`, up to the first other word.
pub fn id_list(text: &str) -> Vec<String> {
    let mut ids: Vec<String> = vec![];
    let mut range = false;
    for word in text.split_whitespace().flat_map(|w| w.split_inclusive(',')) {
        let id = word.trim_end_matches([',', '.', ':', ';', ')']);
        if is_id(id) {
            if range && let Some(first) = ids.last().cloned() {
                let ((group, a), (_, b)) =
                    (first.split_at(first.len() - 3), id.split_at(id.len() - 3));
                let (a, b) = (a.parse().unwrap_or(0u32), b.parse().unwrap_or(0));
                ids.extend((a + 1..b).map(|n| format!("{group}{n:03}")));
            }
            ids.push(id.to_string());
            range = false;
            if word.ends_with(['.', ':', ';', ')']) {
                break;
            }
        } else if word == "to" {
            range = true;
        } else if word != "and" {
            break;
        }
    }
    ids
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Requirement {
    pub text: String,
    /// Qualification methods: T, I, A, D.
    pub methods: BTreeSet<String>,
}

fn methods(line: &str) -> Option<BTreeSet<String>> {
    let (_, rest) = line.split_once("Qualification:")?;
    let rest = rest.trim_start_matches(['*', ' ']);
    let end = rest.find(['.', ';', ']']).unwrap_or(rest.len());
    Some(rest[..end].split(',').map(|m| m.trim().into()).collect())
}

/// Requirements by id, with duplicate definitions as errors.
pub fn requirements(srs: &str) -> (BTreeMap<String, Requirement>, Vec<String>) {
    let mut all = BTreeMap::new();
    let mut errors = vec![];
    let mut group = BTreeSet::new();
    for line in srs.lines() {
        if line.starts_with('#') {
            group.clear();
        }
        let item = line
            .strip_prefix("- **")
            .and_then(|l| l.split_once("**"))
            .filter(|(id, _)| is_id(id.trim_end_matches(':')));
        let Some((id, text)) = item else {
            if let Some(m) = methods(line) {
                group = m;
            }
            continue;
        };
        let id = id.trim_end_matches(':').to_string();
        let requirement = Requirement {
            text: text.trim_start_matches([' ', ':']).to_string(),
            methods: methods(line).unwrap_or_else(|| group.clone()),
        };
        if all.insert(id.clone(), requirement).is_some() {
            errors.push(format!("{SRS}: {id} is defined twice"));
        }
    }
    (all, errors)
}

/// Requirements that a program verifies when it passes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    pub source: String,
    /// SHA-256 of the source, if it is a file. A result of another content does not count.
    pub sha256: Option<String>,
    /// The check that carries the claim. `None` stands for all of them.
    pub check: Option<String>,
    pub requirements: Vec<String>,
}

impl Claim {
    /// The recorded outcomes that belong to this claim.
    pub fn outcomes(&self, runs: &[ProgramRun]) -> Vec<Outcome> {
        runs.iter()
            .filter(|r| r.source == self.source)
            .filter(|r| self.sha256.is_none() || r.inputs.get(&self.source) == self.sha256.as_ref())
            .flat_map(|r| &r.checks)
            .filter(|c| self.check.as_ref().is_none_or(|n| *n == c.name))
            .map(|c| c.outcome)
            .collect()
    }
}

/// A place in the source that names requirements.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mention {
    pub line: usize,
    pub ids: Vec<String>,
    pub verifies: bool,
    /// The test function that follows, for a comment on one test. `None` covers the file.
    pub test: Option<String>,
}

fn comment(line: &str) -> Option<&str> {
    let line = line.trim_start();
    ["//!", "///", "//", "#", "/*", "*", "<!--"]
        .iter()
        .find_map(|mark| line.strip_prefix(mark))
}

/// Finds the requirement ids in the comments of one file, and in `requirement` keys of TOML.
pub fn mentions(path: &str, text: &str) -> Vec<Mention> {
    let lines: Vec<&str> = text.lines().collect();
    let mut found = vec![];
    for (i, line) in lines.iter().enumerate() {
        if path.ends_with(".toml")
            && let Some((_, rest)) = line.split_once("requirement = \"")
        {
            let list = rest.split('"').next().unwrap_or("");
            found.push(Mention {
                line: i + 1,
                ids: id_list(list),
                verifies: false,
                test: None,
            });
        }
        let Some(body) = comment(line) else { continue };
        let reference = body.trim_start().trim_start_matches("Reference: ");
        let (verifies, list) = if let Some(list) = reference.strip_prefix("Req:") {
            (is_test_file(path), list.to_string())
        } else if let Some((_, list)) = body.split_once("Verifies ") {
            // The list may continue on the next comment lines.
            let more = lines[i + 1..].iter().map_while(|l| comment(l));
            let joined = more.fold(list.to_string(), |all, l| all + " " + l);
            (true, joined)
        } else {
            continue;
        };
        let ids = id_list(&list);
        if ids.is_empty() {
            continue;
        }
        let test = if line.trim_start().starts_with("//!") {
            None
        } else {
            lines[i..].iter().find_map(|l| {
                let (_, rest) = l.split_once("fn ")?;
                comment(l).is_none().then(|| {
                    rest.chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect()
                })
            })
        };
        found.push(Mention {
            line: i + 1,
            ids,
            verifies,
            test,
        });
    }
    found
}

fn is_test_file(path: &str) -> bool {
    path.split('/').any(|p| p == "tests")
}

/// Whether a recorded test belongs to a source file. Integration tests match by their root file,
/// unit tests by the module path that the file name implies. `x_tests.rs` holds the module
/// `x::tests`, which `x.rs` includes with a `path` attribute.
pub fn in_file(source: &str, name: &str, path: &str) -> bool {
    if source == path {
        return true;
    }
    let Some((dir, file)) = source.rsplit_once('/') else {
        return false;
    };
    if file != "lib.rs" && file != "main.rs" {
        return false;
    }
    path.strip_prefix(dir)
        .and_then(|p| p.strip_prefix('/'))
        .and_then(|p| p.strip_suffix(".rs"))
        .map(|p| match p.strip_suffix("_tests") {
            Some(module) => format!("{module}/tests"),
            None => p.strip_suffix("/mod").unwrap_or(p).to_string(),
        })
        .map(|p| p.replace('/', "::") + "::")
        .is_some_and(|module| name.starts_with(&module))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CorrectionFile {
    commit: Vec<Correction>,
}

/// Replaces the `Requirements:` line of one commit whose message is wrong.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Correction {
    id: String,
    requirements: Vec<String>,
    #[serde(rename = "reason")]
    _reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    pub requirements: Vec<String>,
}

/// Commits with their requirement ids, after corrections. A malformed line is an error.
pub fn commits(log: &str, corrections: &str) -> Result<(Vec<Commit>, Vec<String>)> {
    let fixes: CorrectionFile = toml::from_str(corrections)?;
    let mut used = BTreeSet::new();
    let (mut list, mut errors) = (vec![], vec![]);
    for entry in log.split('\0').filter(|e| !e.trim().is_empty()) {
        let (id, body) = entry.trim_start().split_once('\n').unwrap_or((entry, ""));
        if let Some(fix) = fixes.commit.iter().find(|f| f.id == id) {
            used.insert(&fix.id);
            list.push(Commit {
                id: id.into(),
                requirements: fix.requirements.clone(),
            });
            continue;
        }
        let Some(line) = body.lines().find_map(|l| l.strip_prefix("Requirements:")) else {
            continue;
        };
        let mut requirements = vec![];
        for word in line.split(',').map(str::trim) {
            match word {
                "" | "N/A" => {}
                w if is_id(w) => requirements.push(w.to_string()),
                w => errors.push(format!("commit {id}: `{w}` is not a requirement id")),
            }
        }
        list.push(Commit {
            id: id.into(),
            requirements,
        });
    }
    for fix in fixes.commit.iter().filter(|f| !used.contains(&f.id)) {
        errors.push(format!("{CORRECTIONS}: no commit {}", fix.id));
    }
    Ok((list, errors))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Status {
    Passed,
    Failed,
    #[serde(rename = "Not Run")]
    NotRun,
    Inconclusive,
    #[serde(rename = "Not Applicable")]
    NotApplicable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Coverage {
    /// The linked tests and the listed evidence cover the whole requirement.
    Full,
    Partial,
    NotApplicable,
}

/// The reviewed judgment on one requirement.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub coverage: Coverage,
    pub reason: String,
    /// Files that hold the evidence for the methods other than test.
    #[serde(default)]
    pub evidence: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewFile {
    #[serde(rename = "reviewer")]
    _reviewer: String,
    requirement: BTreeMap<String, Review>,
}

pub fn reviews(text: &str) -> Result<BTreeMap<String, Review>> {
    Ok(toml::from_str::<ReviewFile>(text)?.requirement)
}

/// Purpose: Derive a status that never exceeds the evidence.
/// Rationale: A test that exists proves nothing. A test that passed proves only what a review
/// says it covers, and each allocated method needs its own evidence.
/// Reference: Req: VFY-003, QUAL-017, QPV-007, plans/20261230_215228_e200-sim-parallel-build.md
pub fn judge(
    requirement: &Requirement,
    outcomes: &[Outcome],
    review: Option<&Review>,
) -> (Status, String) {
    let reason = review.map(|r| r.reason.clone()).unwrap_or_default();
    let count = |o: Outcome| outcomes.iter().filter(|x| **x == o).count();
    if count(Outcome::Failed) > 0 {
        return (Status::Failed, format!("{} failed", count(Outcome::Failed)));
    }
    let coverage = review.map(|r| r.coverage);
    if coverage == Some(Coverage::NotApplicable) {
        return (Status::NotApplicable, reason);
    }
    let evidence = |m: &String| review.is_some_and(|r| r.evidence.contains_key(m));
    let tested = requirement.methods.contains("T");
    let ran = count(Outcome::Passed) + count(Outcome::Inconclusive) > 0;
    if !ran && !requirement.methods.iter().any(evidence) {
        let why = if outcomes.is_empty() {
            "no recorded test".to_string()
        } else {
            format!("{} tests lacked their inputs", outcomes.len())
        };
        return (Status::NotRun, [reason, why].join(" ").trim().into());
    }
    if count(Outcome::Passed) == 0 && count(Outcome::Inconclusive) > 0 {
        return (Status::Inconclusive, "no run decided it".into());
    }
    if coverage.is_none() {
        return (Status::Inconclusive, "coverage not reviewed".into());
    }
    if coverage == Some(Coverage::Partial) {
        return (Status::Inconclusive, format!("partial: {reason}"));
    }
    if tested && count(Outcome::Passed) == 0 {
        return (Status::Inconclusive, "no test passed".into());
    }
    if count(Outcome::NotRun) > 0 {
        let why = format!("{} tests not run", count(Outcome::NotRun));
        return (Status::Inconclusive, why);
    }
    if count(Outcome::Inconclusive) > 0 {
        let why = format!("{} checks undecided", count(Outcome::Inconclusive));
        return (Status::Inconclusive, why);
    }
    let mut open = requirement
        .methods
        .iter()
        .filter(|m| *m != "T" && !evidence(m));
    match open.next() {
        Some(m) => (Status::Inconclusive, format!("no evidence for method {m}")),
        None => (Status::Passed, reason),
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct TestLink {
    pub file: String,
    pub line: usize,
    pub test: Option<String>,
    pub passed: usize,
    pub failed: usize,
    pub not_run: usize,
    pub inconclusive: usize,
}

impl TestLink {
    fn new(file: &str, line: usize, test: Option<String>, results: &[Outcome]) -> TestLink {
        let count = |o: Outcome| results.iter().filter(|r| **r == o).count();
        TestLink {
            file: file.into(),
            line,
            test,
            passed: count(Outcome::Passed),
            failed: count(Outcome::Failed),
            not_run: count(Outcome::NotRun),
            inconclusive: count(Outcome::Inconclusive),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Row {
    pub id: String,
    pub text: String,
    pub methods: BTreeSet<String>,
    pub status: Status,
    pub reason: String,
    pub implemented_in: BTreeSet<String>,
    pub verified_by: Vec<TestLink>,
    pub commits: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Matrix {
    pub revision: String,
    /// Revision of the recorded test run, if one was given.
    pub test_run: Option<String>,
    pub toolchain: Option<String>,
    pub requirements: Vec<Row>,
}

/// Ids that an earlier version of the SRS defined and this one does not.
fn lost_ids(root: &Path, now: &BTreeMap<String, Requirement>) -> Result<Vec<String>> {
    let versions = repo::output(root, "git", &["log", "--format=%H", "--", SRS])?;
    let mut errors = BTreeSet::new();
    for commit in versions.lines() {
        // A commit that deletes the file has no version to compare.
        let Ok(old) = repo::output(root, "git", &["show", &format!("{commit}:{SRS}")]) else {
            continue;
        };
        for id in requirements(&old).0.into_keys() {
            if !now.contains_key(&id) {
                errors.insert(format!("{SRS}: {id} was removed; mark it retired instead"));
            }
        }
    }
    Ok(errors.into_iter().collect())
}

/// Builds the matrix from the working tree and the claims of programs, and lists every inconsistency found on the way.
pub fn build(root: &Path, run: Option<&Run>, claims: &[Claim]) -> Result<(Matrix, Vec<String>)> {
    let read = |p: &str| {
        std::fs::read_to_string(root.join(p)).map_err(|e| format!("cannot read {p}: {e}"))
    };
    let (known, mut errors) = requirements(&read(SRS)?);
    errors.extend(lost_ids(root, &known)?);

    let mut check = |ids: &[String], place: String| {
        for id in ids.iter().filter(|id| !known.contains_key(*id)) {
            errors.push(format!("{place}: unknown requirement {id}"));
        }
    };
    let mut implemented: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut links: BTreeMap<String, Vec<TestLink>> = BTreeMap::new();
    let mut outcomes: BTreeMap<String, Vec<Outcome>> = BTreeMap::new();
    let extensions = [".rs", ".toml", ".js", ".mjs", ".ts", ".html", ".yml", ".py"];
    for path in repo::files(root)? {
        if path.starts_with("reqs/") || !extensions.iter().any(|e| path.ends_with(e)) {
            continue;
        }
        for m in mentions(&path, &read(&path)?) {
            check(&m.ids, format!("{path}:{}", m.line));
            if !m.verifies {
                for id in m.ids {
                    implemented.entry(id).or_default().insert(path.clone());
                }
                continue;
            }
            let covered = |name: &str| match &m.test {
                Some(test) => name.rsplit("::").next() == Some(test),
                None => true,
            };
            let results: Vec<Outcome> = run
                .iter()
                .flat_map(|r| &r.tests)
                .filter(|t| in_file(&t.source, &t.name, &path) && covered(&t.name))
                .map(|t| t.outcome)
                .collect();
            for id in m.ids {
                outcomes.entry(id.clone()).or_default().extend(&results);
                let link = TestLink::new(&path, m.line, m.test.clone(), &results);
                links.entry(id).or_default().push(link);
            }
        }
    }
    let programs = run.map(|r| r.programs.as_slice()).unwrap_or_default();
    let mut shown: BTreeMap<(String, String), Vec<Outcome>> = BTreeMap::new();
    for c in claims {
        check(&c.requirements, c.source.clone());
        for id in &c.requirements {
            let all = shown.entry((id.clone(), c.source.clone())).or_default();
            all.extend(c.outcomes(programs));
        }
    }
    for ((id, source), results) in shown {
        outcomes.entry(id.clone()).or_default().extend(&results);
        let link = TestLink::new(&source, 0, None, &results);
        links.entry(id).or_default().push(link);
    }

    let log = repo::output(
        root,
        "git",
        &["log", "--no-merges", "-z", "--format=%H%n%B"],
    )?;
    let (history, problems) = commits(&log, &read(CORRECTIONS)?)?;
    let mut changed: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for c in history {
        check(&c.requirements, format!("commit {}", c.id));
        for id in c.requirements {
            changed.entry(id).or_default().push(c.id.clone());
        }
    }
    let reviewed = reviews(&read(STATUS)?)?;
    for id in reviewed.keys() {
        check(std::slice::from_ref(id), STATUS.into());
    }
    errors.extend(problems);
    for (id, review) in &reviewed {
        if review.reason.trim().is_empty() {
            errors.push(format!("{STATUS}: {id} has no reason"));
        }
        for file in review.evidence.values().flatten() {
            if !root.join(file).exists() {
                errors.push(format!("{STATUS}: {id} cites missing file {file}"));
            }
        }
    }

    let rows = known
        .into_iter()
        .map(|(id, r)| {
            let results = outcomes.remove(&id).unwrap_or_default();
            let (status, reason) = judge(&r, &results, reviewed.get(&id));
            Row {
                status,
                reason,
                implemented_in: implemented.remove(&id).unwrap_or_default(),
                verified_by: links.remove(&id).unwrap_or_default(),
                commits: changed.remove(&id).unwrap_or_default(),
                text: r.text,
                methods: r.methods,
                id,
            }
        })
        .collect();
    let matrix = Matrix {
        revision: repo::revision(root)?,
        test_run: run.map(|r| r.revision.clone()),
        toolchain: run.map(|r| r.toolchain.clone()),
        requirements: rows,
    };
    Ok((matrix, errors))
}

fn name(s: Status) -> &'static str {
    match s {
        Status::Passed => "Passed",
        Status::Failed => "Failed",
        Status::NotRun => "Not Run",
        Status::Inconclusive => "Inconclusive",
        Status::NotApplicable => "Not Applicable",
    }
}

/// The matrix as Markdown.
pub fn report(m: &Matrix) -> String {
    let mut out = String::new();
    let mut line = |text: String| {
        // Writing to a String cannot fail.
        let _ = writeln!(out, "{text}");
    };
    line("# Requirement trace\n".into());
    line(format!("Source revision: `{}`  ", m.revision));
    line(match &m.test_run {
        Some(r) => format!(
            "Test run: `{r}`, {}\n",
            m.toolchain.as_deref().unwrap_or("")
        ),
        None => "Test run: none. Every tested requirement is therefore Not Run.\n".into(),
    });
    let mut counts: BTreeMap<Status, usize> = BTreeMap::new();
    for r in &m.requirements {
        *counts.entry(r.status).or_default() += 1;
    }
    line("| Status | Requirements |\n|---|---|".into());
    for (s, n) in counts {
        line(format!("| {} | {n} |", name(s)));
    }
    line("\n| Requirement | Status | Implemented in | Verified by | Reason |".into());
    line("|---|---|---|---|---|".into());
    for r in &m.requirements {
        let tests: Vec<String> = r
            .verified_by
            .iter()
            .map(|t| {
                let test = t.test.as_ref().map(|n| format!(" {n}")).unwrap_or_default();
                let total = t.passed + t.failed + t.not_run + t.inconclusive;
                format!("{}{test} ({}/{total})", t.file, t.passed)
            })
            .collect();
        let files: Vec<&str> = r.implemented_in.iter().map(String::as_str).collect();
        line(format!(
            "| {} | {} | {} | {} | {} |",
            r.id,
            name(r.status),
            files.join("<br>"),
            tests.join("<br>"),
            r.reason.replace('|', "\\|")
        ));
    }
    out
}
