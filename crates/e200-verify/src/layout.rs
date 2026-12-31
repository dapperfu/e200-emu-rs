//! The layout of the types that a snapshot stores, taken from their source text.

use crate::{Result, programs};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The crates whose types can be part of a snapshot.
const CRATES: [&str; 9] = [
    "e200-core",
    "e200-isa",
    "e200-memory",
    "sim-board",
    "sim-kernel",
    "sim-mcu",
    "sim-nets",
    "sim-pads",
    "sim-peripherals",
];
const SNAPSHOT: &str = "crates/sim-board/src/snapshot.rs";
/// The recorded layout, relative to the repository.
pub const RECORD: &str = "reqs/snapshot-layout.txt";

/// Splits Rust source into tokens without comments. Spacing and line breaks have no effect.
fn tokens(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let word = |i: usize| {
        bytes
            .get(i)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
    };
    let find = |from: usize, end: &str| text[from..].find(end).map_or(text.len(), |n| from + n);
    let mut out = vec![];
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        let start = i;
        if rest.starts_with(b"//") {
            i = find(i, "\n");
            continue;
        } else if rest.starts_with(b"/*") {
            i = (find(i, "*/") + 2).min(bytes.len());
            continue;
        } else if rest[0] == b'"' {
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1 + usize::from(bytes[i] == b'\\');
            }
            i += 1;
        } else if rest[0] == b'\'' && rest.get(1) == Some(&b'\\') {
            i = find(i + 3, "'") + 1;
        } else if rest[0] == b'\'' && rest.get(2) == Some(&b'\'') {
            i += 3;
        } else if word(i) {
            while word(i) {
                i += 1;
            }
        } else {
            i += 1;
            while !text.is_char_boundary(i) {
                i += 1;
            }
        }
        i = i.min(bytes.len());
        if !text[start..i].trim().is_empty() {
            out.push(&text[start..i]);
        }
    }
    out
}

/// End of the item that starts at `from`: a `;`, or the brace that closes its body.
fn item_end(t: &[&str], from: usize) -> usize {
    let mut depth = 0;
    for (i, token) in t.iter().enumerate().skip(from) {
        match *token {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            ";" if depth == 0 => return i + 1,
            _ => {}
        }
        if depth == 0 && *token == "}" {
            return i + 1;
        }
    }
    t.len()
}

/// The part from `[` to the closing `]` of an attribute.
fn attribute<'a, 'b>(t: &'b [&'a str], hash: usize) -> &'b [&'a str] {
    let mut depth = 0;
    for (i, token) in t.iter().enumerate().skip(hash + 1) {
        match *token {
            "[" => depth += 1,
            "]" => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return &t[hash + 1..=i];
        }
    }
    &t[hash + 1..]
}

/// The tokens that decide how serde stores an item. Visibility, other attributes and a comma
/// before a closing bracket do not.
fn normal(t: &[&str]) -> String {
    let mut out: Vec<&str> = vec![];
    let mut i = 0;
    while i < t.len() {
        if t[i] == "#" && t.get(i + 1) == Some(&"[") {
            let a = attribute(t, i);
            if matches!(a.get(1), Some(&("serde" | "cfg"))) {
                out.push("#");
                out.extend(a);
            }
            i += 1 + a.len();
        } else if t[i] == "pub" {
            i += 1;
            if t.get(i) == Some(&"(") && matches!(t.get(i + 1), Some(&("crate" | "super"))) {
                i += 3;
            }
        } else {
            if matches!(t[i], "}" | ")" | "]") && out.last() == Some(&",") {
                out.pop();
            }
            out.push(t[i]);
            i += 1;
        }
    }
    out.join(" ")
}

/// Definitions of one crate.
#[derive(Default)]
struct Types {
    /// Stored types and hand-written serde code, by file and name.
    stored: BTreeMap<String, Vec<String>>,
    /// Constants, aliases and modules that a stored type can name.
    helpers: BTreeMap<String, BTreeSet<String>>,
}

impl Types {
    fn read(&mut self, file: &str, text: &str) {
        let text = text.split("#[cfg(test)]\nmod ").next().unwrap_or_default();
        let t = tokens(text);
        let mut derived = false;
        let mut start = 0;
        let mut i = 0;
        while i < t.len() {
            let next = |n: usize| t.get(i + n).copied().unwrap_or_default();
            match t[i] {
                "#" if next(1) == "[" => {
                    let a = attribute(&t, i);
                    if !derived {
                        start = i;
                    }
                    derived |= a.get(1) == Some(&"derive")
                        && a.contains(&"Serialize")
                        && a.contains(&"Deserialize");
                    i += 1 + a.len();
                    continue;
                }
                "pub" => {
                    i += 1;
                    if t.get(i) == Some(&"(") {
                        i += 3;
                    }
                    continue;
                }
                "struct" | "enum" if derived => {
                    let end = item_end(&t, i);
                    let all = self
                        .stored
                        .entry(format!("{file} {}", next(1)))
                        .or_default();
                    all.push(normal(&t[start..end]));
                    i = end;
                }
                "const" | "type" | "mod" if !next(2).is_empty() => {
                    let end = item_end(&t, i);
                    // Only an attribute such as `with = "text"` names a module. A field can have
                    // the same name.
                    let name = match t[i] {
                        "mod" => format!("\"{}\"", next(1)),
                        _ => next(1).into(),
                    };
                    let all = self.helpers.entry(name).or_default();
                    all.insert(normal(&t[i..end]));
                    // A module has items of its own.
                    i = if t[i] == "mod" { i + 1 } else { end };
                }
                "impl" => {
                    let body = t[i..].iter().position(|x| *x == "{").unwrap_or(0) + i;
                    let head = &t[i..body];
                    let of = head.iter().position(|x| *x == "for");
                    if let Some(of) = of
                        && head[..of]
                            .iter()
                            .any(|x| matches!(*x, "Serialize" | "Deserialize"))
                    {
                        let name = head.get(of + 1).copied().unwrap_or_default();
                        let end = item_end(&t, i);
                        let all = self.stored.entry(format!("{file} {name}")).or_default();
                        all.push(normal(&t[i..end]));
                    }
                    i = body + 1;
                }
                _ => i += 1,
            }
            derived = false;
        }
    }

    /// Adds the definitions that `text` names, and those that they name.
    fn close(&self, text: &str, seen: &mut BTreeSet<String>) {
        for name in text.split(' ') {
            if let Some(all) = self.helpers.get(name)
                && !seen.contains(name)
            {
                seen.insert(name.into());
                all.iter().for_each(|h| self.close(h, seen));
            }
        }
    }

    /// Name and hash of each stored type.
    fn hashes(&self) -> impl Iterator<Item = (&str, String)> {
        self.stored.iter().flat_map(move |(name, all)| {
            all.iter().map(move |text| {
                let mut used = BTreeSet::new();
                self.close(text, &mut used);
                let helpers = used.iter().flat_map(|u| &self.helpers[u]);
                let whole: Vec<&str> = std::iter::once(text).chain(helpers).map(|s| &**s).collect();
                (name.as_str(), programs::hash(whole.join("\n").as_bytes()))
            })
        })
    }
}

/// Lines `file type hash` for the sources of one crate, which are pairs of file and text.
///
/// Purpose: Show a change in the fields, variants, types, array lengths or serde attributes.
/// Constraints: It includes types that implement both serde traits but are in no snapshot. The
/// value of a constant counts only when a type names the constant.
pub fn lines<'a>(sources: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<String> {
    let mut types = Types::default();
    for (file, text) in sources {
        types.read(file, text);
    }
    let line = |(t, hash): (&str, String)| format!("{t} {}", &hash[..16]);
    let mut all: Vec<String> = types.hashes().map(line).collect();
    all.sort();
    all
}

fn sources(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            sources(root, &path, out)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            let name = path.strip_prefix(root)?.to_string_lossy().into_owned();
            out.insert(name, std::fs::read_to_string(&path)?);
        }
    }
    Ok(())
}

/// The present layout, with the snapshot version in the first line.
pub fn current(root: &Path) -> Result<String> {
    let text = std::fs::read_to_string(root.join(SNAPSHOT))?;
    let version = text
        .lines()
        .find_map(|l| l.strip_prefix("const VERSION: u32 = ")?.strip_suffix(';'))
        .ok_or("the snapshot version was not found")?;
    let mut out = vec![format!("version {version}")];
    for name in CRATES {
        let mut files = BTreeMap::new();
        sources(
            root,
            &root.join("crates").join(name).join("src"),
            &mut files,
        )?;
        out.extend(lines(files.iter().map(|(f, t)| (f.as_str(), t.as_str()))));
    }
    Ok(out.join("\n") + "\n")
}

/// What differs between a recorded layout and the present one, and what to do about it.
///
/// Reference: Req: SNAP-005, plans/20261230_215228_e200-sim-parallel-build.md
pub fn compare(recorded: &str, present: &str) -> std::result::Result<(), String> {
    if recorded == present {
        return Ok(());
    }
    let version = |s: &str| s.lines().next().unwrap_or_default().to_string();
    let split = |s: &str| -> BTreeSet<String> { s.lines().skip(1).map(String::from).collect() };
    let (old, new) = (split(recorded), split(present));
    let short = |l: &String| l.rsplit_once(' ').map_or(l.clone(), |(n, _)| n.to_string());
    let names: BTreeSet<String> = old.symmetric_difference(&new).map(short).collect();
    let names = names.into_iter().collect::<Vec<_>>().join(", ");
    Err(if version(recorded) == version(present) {
        format!(
            "stored types changed, but the snapshot version did not: {names}. Raise VERSION in \
             {SNAPSHOT}, then run `e200-verify layout --write`. A type that only moved, or \
             that no snapshot contains, needs only the second step"
        )
    } else {
        format!("the snapshot version changed. Run `e200-verify layout --write` ({names})")
    })
}
