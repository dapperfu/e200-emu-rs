//! Lists every dependency with its license and its `unsafe` code, and checks the portable crates.
//!
//! Purpose: Keep the reviewed list of dependencies equal to what the build uses.
//! Rationale: Safe project code does not prove that a dependency is safe (IMPL-003).
//! Reference: Req: IMPL-003, plans/20261230_215228_e200-sim-parallel-build.md

use crate::Result;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

pub const DOCUMENT: &str = "docs/dependencies.html";
/// The part of the document between these lines is written by the tool.
const BEGIN: &str = "<!-- e200-verify audit: begin -->";
const END: &str = "<!-- e200-verify audit: end -->";
/// Reviewed crates for portable code are the tables before this text.
const NATIVE: &str = "<code>sim-native</code> is not portable";
/// The start of a table row, up to the name of its crate.
const ROW: &str = "<tr><th scope=\"row\"><code>";
/// The crate outside the main workspace that is released too.
pub const SPICE: &str = "crates/sim-spice";
/// Workspace crates that use the operating system. All others must stay portable.
pub const NATIVE_CRATES: &[&str] = &["e200-cli", "e200-verify", "sim-native", "sim-spice"];

#[derive(Debug, Deserialize)]
pub struct Metadata {
    pub packages: Vec<Package>,
    pub workspace_members: Vec<String>,
    pub resolve: Resolve,
}

#[derive(Debug, Deserialize)]
pub struct Package {
    pub id: String,
    pub name: String,
    pub version: String,
    pub license: Option<String>,
    pub license_file: Option<String>,
    /// The registry or repository, or `None` for a crate of this workspace.
    pub source: Option<String>,
    pub manifest_path: String,
}

#[derive(Debug, Deserialize)]
pub struct Resolve {
    pub nodes: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Node {
    pub id: String,
    pub deps: Vec<Dep>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Dep {
    pub pkg: String,
    pub dep_kinds: Vec<DepKind>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct DepKind {
    /// `None` for a normal dependency, else `dev` or `build`.
    pub kind: Option<String>,
}

pub fn metadata(root: &Path) -> Result<Metadata> {
    metadata_for(root, &[])
}

/// Purpose: Join the main workspace with the optional crate `sim-spice`, which is its own.
/// Constraints: It needs access to the source of spice-rs.
/// Reference: Req: BOARD-018, IMPL-003, plans/20261231_190216_optional-spice.md
pub fn metadata_with_spice(root: &Path, options: &[&str]) -> Result<Metadata> {
    let mut meta = metadata_for(root, options)?;
    let other = metadata_for(&root.join(SPICE), options)?;
    for p in other.packages {
        if !meta.packages.iter().any(|q| q.id == p.id) {
            meta.packages.push(p);
        }
    }
    for n in other.resolve.nodes {
        // The same crate can have other features there, and so more dependencies.
        match meta.resolve.nodes.iter_mut().find(|m| m.id == n.id) {
            Some(m) => {
                let new = n.deps.into_iter().filter(|d| !m.deps.contains(d));
                let new: Vec<Dep> = new.collect();
                m.deps.extend(new);
            }
            None => meta.resolve.nodes.push(n),
        }
    }
    meta.workspace_members.extend(other.workspace_members);
    Ok(meta)
}

/// Metadata with more options, such as `--filter-platform`.
pub fn metadata_for(root: &Path, options: &[&str]) -> Result<Metadata> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--locked"])
        .args(options)
        .current_dir(root)
        .output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
    }
    Ok(serde_json::from_slice(&out.stdout)?)
}

/// Purpose: Count the keyword `unsafe` in Rust source outside comments, strings and attributes.
/// Rationale: Comments and `forbid(unsafe_code)` would otherwise count.
pub fn unsafe_uses(source: &str) -> usize {
    let b = source.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let (mut i, mut found) = (0, 0);
    while i < b.len() {
        let rest = &b[i..];
        if rest.starts_with(b"//") {
            i += rest.iter().position(|c| *c == b'\n').unwrap_or(rest.len());
        } else if rest.starts_with(b"/*") {
            let mut depth = 0;
            while i < b.len() {
                if b[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else if b[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
        } else if let Some(len) = raw_string(rest) {
            i += len;
        } else if b[i] == b'"' {
            i += 1;
            while i < b.len() && b[i] != b'"' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
        } else if rest.starts_with(b"'\"'") || rest.starts_with(b"'\\") {
            // A character that is a quote or an escape. Lifetimes have neither.
            i += 3;
        } else if word(b[i]) {
            let len = rest.iter().take_while(|c| word(**c)).count();
            found += usize::from(&rest[..len] == b"unsafe");
            i += len;
        } else {
            i += 1;
        }
    }
    found
}

/// Length of a raw string at the start of `b`.
fn raw_string(b: &[u8]) -> Option<usize> {
    let start = match b {
        [b'r', b'"' | b'#', ..] => 1,
        [b'b' | b'c', b'r', b'"' | b'#', ..] => 2,
        _ => return None,
    };
    let hashes = b[start..].iter().take_while(|c| **c == b'#').count();
    let body = start + hashes;
    if b.get(body) != Some(&b'"') {
        return None;
    }
    let end: Vec<u8> = std::iter::once(b'"')
        .chain(std::iter::repeat_n(b'#', hashes))
        .collect();
    let at = b[body + 1..].windows(end.len()).position(|w| w == end)?;
    Some(body + 1 + at + end.len())
}

fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() {
            rust_files(&p, out)?;
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
    Ok(())
}

/// One row of the inventory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub version: String,
    pub license: String,
    /// Uses of `unsafe` in `src`, or `None` without the source.
    pub unsafe_uses: Option<usize>,
    /// Workspace crates that need it in a normal build, directly or not.
    pub used_by: BTreeSet<String>,
    /// Whether only tests or build scripts need it.
    pub development: bool,
}

/// Packages that `from` reaches. `all` includes test and build dependencies of `from` itself.
pub fn reach<'a>(meta: &'a Metadata, from: &'a str, all: bool) -> BTreeSet<&'a str> {
    let nodes: BTreeMap<&str, &Node> = meta
        .resolve
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n))
        .collect();
    let mut seen = BTreeSet::new();
    let mut open = vec![from];
    while let Some(id) = open.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = nodes.get(id) else { continue };
        for d in &node.deps {
            let normal = d.dep_kinds.iter().any(|k| k.kind.is_none());
            let build = d
                .dep_kinds
                .iter()
                .any(|k| k.kind.as_deref() == Some("build"));
            if normal || all && (build || id == from) {
                open.push(&d.pkg);
            }
        }
    }
    seen
}

pub fn inventory(meta: &Metadata) -> Result<Vec<Row>> {
    let name = |id: &str| {
        let p = meta.packages.iter().find(|p| p.id == id);
        p.map_or(String::new(), |p| p.name.clone())
    };
    let normal: Vec<(String, BTreeSet<&str>)> = meta
        .workspace_members
        .iter()
        .map(|m| (name(m), reach(meta, m, false)))
        .collect();
    let any: Vec<(String, BTreeSet<&str>)> = meta
        .workspace_members
        .iter()
        .map(|m| (name(m), reach(meta, m, true)))
        .collect();
    let users = |sets: &[(String, BTreeSet<&str>)], id: &str| -> BTreeSet<String> {
        let has = sets.iter().filter(|(_, s)| s.contains(id));
        has.map(|(n, _)| n.clone()).collect()
    };
    let mut rows = vec![];
    for p in &meta.packages {
        if meta.workspace_members.contains(&p.id) {
            continue;
        }
        let dir = Path::new(&p.manifest_path).parent().ok_or("no folder")?;
        let mut files = vec![];
        rust_files(&dir.join("src"), &mut files)?;
        let mut uses = 0;
        for f in &files {
            uses += unsafe_uses(&String::from_utf8_lossy(&std::fs::read(f)?));
        }
        let direct = users(&normal, &p.id);
        rows.push(Row {
            name: p.name.clone(),
            version: p.version.clone(),
            license: p
                .license
                .clone()
                .or(p.license_file.as_ref().map(|f| format!("file {f}")))
                .unwrap_or_else(|| "none stated".into()),
            unsafe_uses: (!files.is_empty()).then_some(uses),
            development: direct.is_empty(),
            used_by: if direct.is_empty() {
                users(&any, &p.id)
            } else {
                direct
            },
        });
    }
    rows.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    Ok(rows)
}

/// Text from a foreign manifest, as HTML.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The generated part of the document.
pub fn table(rows: &[Row]) -> String {
    let mut t = String::from(
        "<div class=\"scroll\"><table>\n<thead>\n<tr><th scope=\"col\">Crate</th>\
         <th scope=\"col\">Version</th><th scope=\"col\">License</th>\
         <th scope=\"col\"><code>unsafe</code> in <code>src</code></th>\
         <th scope=\"col\">Used by</th></tr>\n</thead>\n<tbody>\n",
    );
    for r in rows {
        let uses = r
            .unsafe_uses
            .map_or("source missing".into(), |n| n.to_string());
        let users: Vec<&str> = r.used_by.iter().map(String::as_str).collect();
        let kind = if r.development {
            "tests or build of "
        } else {
            ""
        };
        t += &format!(
            "{ROW}{}</code></th><td>{}</td><td>{}</td><td>{uses}</td><td>{kind}{}</td></tr>\n",
            r.name,
            r.version,
            escaped(&r.license),
            users.join(", ")
        );
    }
    t + "</tbody>\n</table></div>\n"
}

/// The document with its generated part replaced, or added at the end.
pub fn updated(document: &str, rows: &[Row]) -> String {
    let part = format!("{BEGIN}\n{}{END}", table(rows));
    match (document.find(BEGIN), document.find(END)) {
        (Some(a), Some(b)) if a < b => {
            format!("{}{part}{}", &document[..a], &document[b + END.len()..])
        }
        _ => format!("{}\n\n{part}\n", document.trim_end()),
    }
}

/// Crates in the first column of the tables for portable crates.
pub fn reviewed(document: &str) -> BTreeSet<String> {
    let end = document.find(NATIVE).unwrap_or(document.len());
    let row = |l: &str| {
        let name = l.strip_prefix(ROW)?.split('<').next()?;
        Some(name.to_string())
    };
    document[..end].lines().filter_map(row).collect()
}

/// Whether the generated part differs from the packages in Cargo.lock.
pub fn stale(document: &str, rows: &[Row]) -> bool {
    updated(document, rows) != document
}

/// Unreviewed dependencies of the portable crates, and crates without the `unsafe` lint.
pub fn problems(root: &Path, meta: &Metadata, document: &str) -> Result<Vec<String>> {
    let mut wrong = vec![];
    let reviewed = reviewed(document);
    for p in &meta.packages {
        if !meta.workspace_members.contains(&p.id) {
            continue;
        }
        let dir = Path::new(&p.manifest_path).parent().ok_or("no folder")?;
        for file in ["src/lib.rs", "src/main.rs"] {
            let path = dir.join(file);
            if path.is_file()
                && !std::fs::read_to_string(&path)?.contains("#![forbid(unsafe_code)]")
            {
                let shown = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .display()
                    .to_string();
                wrong.push(format!("{shown} has no #![forbid(unsafe_code)]"));
            }
        }
        if NATIVE_CRATES.contains(&p.name.as_str()) {
            continue;
        }
        let Some(node) = meta.resolve.nodes.iter().find(|n| n.id == p.id) else {
            continue;
        };
        for d in &node.deps {
            if !d.dep_kinds.iter().any(|k| k.kind.is_none()) {
                continue;
            }
            let Some(q) = meta.packages.iter().find(|q| q.id == d.pkg) else {
                continue;
            };
            if meta.workspace_members.contains(&q.id) {
                if NATIVE_CRATES.contains(&q.name.as_str()) {
                    wrong.push(format!("{} is portable but uses {}", p.name, q.name));
                }
            } else if !reviewed.contains(&q.name) {
                wrong.push(format!("{} uses {}, which is not reviewed", p.name, q.name));
            }
        }
    }
    Ok(wrong)
}
