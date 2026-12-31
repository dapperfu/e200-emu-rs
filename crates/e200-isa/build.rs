//! Turns `definitions/isa/*.toml` and `definitions/cores/*.toml` into decoder tables.
//!
//! Purpose: Keep the inventory as the only source of the decoder.
//! Reference: Req: ISA-005, ISA-001, IMPL-012, plans/20261230_215228_e200-sim-parallel-build.md

use serde::Deserialize;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::{env, fs};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IsaFile {
    #[serde(default)]
    defaults: Defaults,
    #[serde(default)]
    insn: Vec<Insn>,
}

/// Values for entries of the same file that leave a key out.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Defaults {
    width: Option<u8>,
    modes: Option<Vec<String>>,
    requires: Option<Vec<String>>,
    timing: Option<String>,
    requirement: Option<String>,
    reference: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Insn {
    id: String,
    /// Defaults to the id after its group prefix.
    mnemonic: Option<String>,
    /// Optional mnemonic endings, as `text=bit`. Every combination becomes its own form.
    #[serde(default)]
    suffixes: Vec<String>,
    width: Option<u8>,
    modes: Option<Vec<String>>,
    mask: u32,
    value: u32,
    #[serde(default)]
    reserved: u32,
    #[serde(default)]
    fields: Vec<String>,
    #[serde(default)]
    syntax: String,
    requires: Option<Vec<String>>,
    #[serde(default)]
    privileged: bool,
    #[serde(default)]
    priority: i16,
    handler: Option<String>,
    timing: Option<String>,
    requirement: Option<String>,
    reference: Option<String>,
    #[serde(default)]
    constraints: String,
}

/// Expands `suffixes` into (mnemonic ending, bits that are set, all suffix bits).
fn variants(suffixes: &[String], at: &str) -> Vec<(String, u32, u32)> {
    let parsed: Vec<(&str, u32)> = suffixes
        .iter()
        .map(|s| {
            s.split_once("=0x")
                .and_then(|(t, b)| Some((t, u32::from_str_radix(b, 16).ok()?)))
                .unwrap_or_else(|| panic!("{at}: bad suffix '{s}'"))
        })
        .collect();
    let all = parsed.iter().fold(0, |a, (_, b)| a | b);
    (0..1u32 << parsed.len())
        .map(|n| {
            let mut v = (String::new(), 0, all);
            for (i, (text, bit)) in parsed.iter().enumerate() {
                if n >> i & 1 == 1 {
                    v.0.push_str(text);
                    v.1 |= bit;
                }
            }
            v
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Core {
    name: String,
    family: String,
    gpr_bits: u8,
    features: Vec<String>,
    pvr: Option<u32>,
    #[serde(default)]
    mpu_entries: u8,
    #[serde(default)]
    tlb_entries: u8,
    #[serde(default)]
    icache_bytes: u32,
    #[serde(default)]
    dcache_bytes: u32,
    issue_width: u8,
    reference: String,
    #[serde(default)]
    notes: String,
}

fn pascal(s: &str) -> String {
    s.split(['_', '-'])
        .map(|p| {
            let mut c = p.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        })
        .collect()
}

/// Parses `name=ranges:kind[<<shift][+bias]`, or `name=#value` for an operand that the form
/// fixes. Ranges use manual (big-endian) bit numbers.
fn field(spec: &str, width: u8, at: &str) -> String {
    let bad = || -> ! { panic!("{at}: bad field spec '{spec}'") };
    let Some((name, rest)) = spec.split_once('=') else {
        bad()
    };
    if let Some(n) = rest.strip_prefix('#') {
        let n: u32 = n.parse().unwrap_or_else(|_| bad());
        return format!(
            "FieldDef {{ name: {name:?}, parts: &[], kind: FieldKind::Unsigned, shift: 0, bias: {n} }}"
        );
    }
    let Some((ranges, kind)) = rest.split_once(':') else {
        bad()
    };
    let (kind, bias) = match kind.split_once('+') {
        Some((k, b)) => (k, b.parse::<u32>().unwrap_or_else(|_| bad())),
        None => (kind, 0),
    };
    let (kind, shift) = match kind.split_once("<<") {
        Some((k, s)) => (k, s.parse::<u8>().unwrap_or_else(|_| bad())),
        None => (kind, 0),
    };
    let kind = match kind {
        "u" => "Unsigned",
        "s" => "Signed",
        "r4" => "Gpr4",
        "ar4" => "AltGpr4",
        "sci8" => "Sci8",
        _ => bad(),
    };
    let mut parts = String::new();
    for r in ranges.split('|') {
        let (a, b) = r.split_once("..").unwrap_or((r, r));
        let (a, b): (u8, u8) = match (a.parse(), b.parse()) {
            (Ok(a), Ok(b)) if a <= b && b < width => (a, b),
            _ => bad(),
        };
        let _ = write!(parts, "({}, {}),", width - 1 - b, b - a + 1);
    }
    format!(
        "FieldDef {{ name: {name:?}, parts: &[{parts}], kind: FieldKind::{kind}, shift: {shift}, bias: {bias} }}"
    )
}

fn toml_files(dir: &Path) -> Vec<PathBuf> {
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut v: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.expect("directory entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    v.sort();
    for p in &v {
        println!("cargo:rerun-if-changed={}", p.display());
    }
    v
}

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("manifest dir"))
        .join("../../definitions");
    let mut out = String::from("pub static INSNS: &[InsnDef] = &[\n");
    let mut ids = std::collections::BTreeSet::new();
    for path in toml_files(&root.join("isa")) {
        let text = fs::read_to_string(&path).expect("read inventory");
        let file: IsaFile =
            toml::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let base = file.defaults;
        for i in file.insn {
            let at = format!("{}: {}", path.display(), i.id);
            let width = i.width.or(base.width).unwrap_or(0);
            let modes = i.modes.or(base.modes.clone()).unwrap_or_default();
            let requires = i.requires.or(base.requires.clone()).unwrap_or_default();
            let timing = i.timing.or(base.timing.clone()).unwrap_or_default();
            let requirement = i.requirement.or(base.requirement.clone());
            let requirement = requirement.unwrap_or_default();
            let reference = i.reference.or(base.reference.clone()).unwrap_or_default();
            assert!(width == 16 || width == 32, "{at}: width must be 16 or 32");
            assert!(
                !modes.is_empty() && !requirement.is_empty() && !reference.is_empty(),
                "{at}: modes, requirement and reference are required"
            );
            let (mut vle, mut booke) = (false, false);
            for m in &modes {
                match m.as_str() {
                    "vle" => vle = true,
                    "booke" => booke = true,
                    _ => panic!("{at}: unknown mode {m}"),
                }
            }
            let fields: Vec<_> = i.fields.iter().map(|f| field(f, width, &at)).collect();
            assert!(fields.len() <= 8, "{at}: more than 8 fields");
            let req: Vec<_> = requires
                .iter()
                .map(|f| format!("Feature::{}", pascal(f)))
                .collect();
            let handler = i
                .handler
                .map_or("None".into(), |h| format!("Some(crate::exec::{h})"));
            let mnemonic = i.mnemonic.unwrap_or_else(|| {
                i.id.split_once('.')
                    .map_or(i.id.clone(), |(_, m)| m.to_string())
            });
            for (ending, set, all) in variants(&i.suffixes, &at) {
                let id = format!("{}{ending}", i.id);
                let (mask, value) = (i.mask | all, i.value | set);
                assert!(ids.insert(id.clone()), "{at}: duplicate id");
                assert_eq!(value & !mask, 0, "{at}: value has bits outside mask");
                assert_eq!(i.reserved & mask, 0, "{at}: reserved bits overlap the mask");
                assert!(
                    width == 32 || (mask | i.reserved) <= 0xFFFF,
                    "{at}: mask exceeds 16 bits"
                );
                let _ = writeln!(
                    out,
                    "InsnDef {{ id: {id:?}, mnemonic: {:?}, width: {width}, vle: {vle}, booke: {booke}, mask: {mask:#x}, value: {value:#x}, reserved: {:#x}, fields: &[{}], syntax: {:?}, requires: &[{}], privileged: {}, priority: {}, handler: {handler}, timing: {timing:?}, requirement: {requirement:?}, reference: {reference:?}, constraints: {:?} }},",
                    format!("{mnemonic}{ending}"),
                    i.reserved,
                    fields.join(","),
                    i.syntax,
                    req.join(","),
                    i.privileged,
                    i.priority,
                    i.constraints
                );
            }
        }
    }
    out.push_str("];\npub static PROFILES: &[CoreProfile] = &[\n");
    for path in toml_files(&root.join("cores")) {
        let text = fs::read_to_string(&path).expect("read core profile");
        let c: Core = toml::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert!(
            c.gpr_bits == 32 || c.gpr_bits == 64,
            "{}: gpr_bits",
            path.display()
        );
        let feats: Vec<_> = c
            .features
            .iter()
            .map(|f| format!("Feature::{}", pascal(f)))
            .collect();
        let _ = writeln!(
            out,
            "CoreProfile {{ name: {:?}, family: {:?}, gpr_bits: {}, features: &[{}], pvr: {:?}, mpu_entries: {}, tlb_entries: {}, icache_bytes: {}, dcache_bytes: {}, issue_width: {}, reference: {:?}, notes: {:?} }},",
            c.name,
            c.family,
            c.gpr_bits,
            feats.join(","),
            c.pvr,
            c.mpu_entries,
            c.tlb_entries,
            c.icache_bytes,
            c.dcache_bytes,
            c.issue_width,
            c.reference,
            c.notes
        );
    }
    out.push_str("];\n");
    let dest = PathBuf::from(env::var("OUT_DIR").expect("out dir")).join("tables.rs");
    fs::write(dest, out).expect("write tables");
}
