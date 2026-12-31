//! Collects the license texts that have to go along with the released programs.
//!
//! Purpose: Give every package the notices of the crates that are linked into its programs.
//! Rationale: MIT, BSD and Apache-2.0 ask for them with a binary. A generated file cannot be stale.
//! Reference: Req: PKG-010, plans/20261231_183701_bundle-e200-spice.md

use crate::Result;
use crate::audit::{self, Metadata, Package};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const NOTICES: &str = "THIRD-PARTY-NOTICES.txt";
pub const RUST_NOTICES: &str = "RUST-LIBRARY-NOTICES.html";
/// Workspace crates whose programs are in the packages.
pub const PROGRAMS: &[&str] = &["e200-cli", "sim-spice"];
/// Texts that a crate needs but does not contain.
const ADDED: &[(&str, &str)] = &[
    ("sparse-rs", "packaging/licenses/LGPL-2.1.txt"),
    ("sparse-rs", "packaging/licenses/Sparse-1.3.txt"),
];
const NAMES: &[&str] = &[
    "license",
    "licence",
    "copying",
    "copyright",
    "notice",
    "unlicense",
];
const RULE: &str =
    "================================================================================";

fn output(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program).args(args).output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
    }
    Ok(String::from_utf8(out.stdout)?)
}

/// The system that this build runs on.
pub fn host() -> Result<String> {
    let version = output("rustc", &["-vV"])?;
    let host = version.lines().find_map(|l| l.strip_prefix("host: "));
    Ok(host.ok_or("rustc does not name its host")?.to_owned())
}

fn license_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut found = vec![];
    for e in std::fs::read_dir(dir)? {
        let path = e?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let name = name.to_lowercase();
        // Source code can have such a name too.
        if path.is_file() && !name.ends_with(".rs") && NAMES.iter().any(|n| name.starts_with(n)) {
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

/// Purpose: Find the license files of a crate, or those of the repository it comes from.
/// Rationale: A crate from Git can leave its texts at the root of the repository.
fn texts(root: &Path, p: &Package) -> Result<Vec<PathBuf>> {
    let dir = Path::new(&p.manifest_path).parent().ok_or("no folder")?;
    let git = p.source.as_ref().is_some_and(|s| s.starts_with("git+"));
    let mut found = vec![];
    for d in dir.ancestors() {
        found = license_files(d)?;
        // Nothing above the root of the crate or of its repository belongs to it.
        if !found.is_empty() || !git || d.join(".git").exists() {
            break;
        }
    }
    if found.is_empty() {
        return Err(format!("{} {} has no license text", p.name, p.version).into());
    }
    let added = ADDED.iter().filter(|(name, _)| *name == p.name);
    found.extend(added.map(|(_, file)| root.join(file)));
    Ok(found)
}

/// Where the exact source of a crate is.
fn source(p: &Package) -> String {
    let source = p.source.as_deref().unwrap_or_default();
    match source.strip_prefix("git+").and_then(|s| s.split_once('#')) {
        Some((url, commit)) => {
            let url = url.split('?').next().unwrap_or(url);
            format!("{url} at commit {commit}")
        }
        None => format!("https://crates.io/crates/{}/{}", p.name, p.version),
    }
}

/// Foreign crates that a normal build links into the programs.
pub fn linked(meta: &Metadata) -> Result<Vec<&Package>> {
    let mut ids = BTreeSet::new();
    for name in PROGRAMS {
        let member = |p: &&Package| p.name == *name && meta.workspace_members.contains(&p.id);
        let p = meta.packages.iter().find(member);
        let p = p.ok_or_else(|| format!("the workspace has no crate {name}"))?;
        ids.extend(audit::reach(meta, &p.id, false));
    }
    let foreign =
        |p: &&Package| ids.contains(p.id.as_str()) && !meta.workspace_members.contains(&p.id);
    let mut found: Vec<&Package> = meta.packages.iter().filter(foreign).collect();
    found.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    Ok(found)
}

/// The list of crates, then every text once with the crates that it belongs to.
pub fn notices(root: &Path, meta: &Metadata) -> Result<String> {
    let mut out = format!(
        "Third-party notices of e200-sim and e200-spice\n\n\
         The programs contain the crates below. Their license texts follow. The notices of the\n\
         Rust standard library are in {RUST_NOTICES}.\n\n"
    );
    let mut users: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for p in linked(meta)? {
        let license = p.license.as_deref().unwrap_or("see its text");
        let name = format!("{} {}", p.name, p.version);
        out += &format!(
            "{name}\n    License: {license}\n    Source: {}\n",
            source(p)
        );
        for file in texts(root, p)? {
            let text = String::from_utf8_lossy(&std::fs::read(&file)?).replace("\r\n", "\n");
            let text = text.trim_matches('\n').to_owned();
            users.entry(text).or_default().insert(name.clone());
        }
    }
    let mut blocks: Vec<(Vec<String>, String)> = users
        .into_iter()
        .map(|(text, names)| (names.into_iter().collect(), text))
        .collect();
    blocks.sort();
    for (names, text) in blocks {
        out += &format!("\n{RULE}\n{}\n{RULE}\n\n{text}\n", names.join(", "));
    }
    Ok(out)
}

/// The notices that the Rust toolchain has for its standard library.
pub fn rust_notices() -> Result<PathBuf> {
    let sysroot = output("rustc", &["--print", "sysroot"])?;
    let path = Path::new(sysroot.trim()).join("share/doc/rust/COPYRIGHT-library.html");
    if !path.is_file() {
        return Err(format!("the Rust toolchain has no {}", path.display()).into());
    }
    Ok(path)
}
