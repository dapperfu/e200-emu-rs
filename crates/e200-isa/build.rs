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
    insn: Vec<Insn>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Insn {
    id: String,
    mnemonic: String,
    width: u8,
    modes: Vec<String>,
    mask: u32,
    value: u32,
    #[serde(default)]
    reserved: u32,
    #[serde(default)]
    fields: Vec<String>,
    #[serde(default)]
    syntax: String,
    #[serde(default)]
    requires: Vec<String>,
    #[serde(default)]
    privileged: bool,
    #[serde(default)]
    priority: i16,
    handler: Option<String>,
    #[serde(default)]
    timing: String,
    requirement: String,
    reference: String,
    #[serde(default)]
    constraints: String,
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

/// Parses `name=ranges:kind[<<shift][+bias]`. Ranges use manual (big-endian) bit numbers.
fn field(spec: &str, width: u8, at: &str) -> String {
    let bad = || -> ! { panic!("{at}: bad field spec '{spec}'") };
    let Some((name, rest)) = spec.split_once('=') else {
        bad()
    };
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
        for i in file.insn {
            let at = format!("{}: {}", path.display(), i.id);
            assert!(ids.insert(i.id.clone()), "{at}: duplicate id");
            assert!(
                i.width == 16 || i.width == 32,
                "{at}: width must be 16 or 32"
            );
            assert_eq!(i.value & !i.mask, 0, "{at}: value has bits outside mask");
            assert_eq!(
                i.reserved & i.mask,
                0,
                "{at}: reserved bits overlap the mask"
            );
            assert!(
                i.width == 32 || (i.mask | i.reserved) <= 0xFFFF,
                "{at}: mask exceeds 16 bits"
            );
            assert!(
                !i.modes.is_empty() && !i.requirement.is_empty() && !i.reference.is_empty(),
                "{at}: modes, requirement and reference are required"
            );
            let (mut vle, mut booke) = (false, false);
            for m in &i.modes {
                match m.as_str() {
                    "vle" => vle = true,
                    "booke" => booke = true,
                    _ => panic!("{at}: unknown mode {m}"),
                }
            }
            let fields: Vec<_> = i.fields.iter().map(|f| field(f, i.width, &at)).collect();
            assert!(fields.len() <= 8, "{at}: more than 8 fields");
            let req: Vec<_> = i
                .requires
                .iter()
                .map(|f| format!("Feature::{}", pascal(f)))
                .collect();
            let handler = i
                .handler
                .map_or("None".into(), |h| format!("Some(crate::exec::{h})"));
            let _ = writeln!(
                out,
                "InsnDef {{ id: {:?}, mnemonic: {:?}, width: {}, vle: {vle}, booke: {booke}, mask: {:#x}, value: {:#x}, reserved: {:#x}, fields: &[{}], syntax: {:?}, requires: &[{}], privileged: {}, priority: {}, handler: {handler}, timing: {:?}, requirement: {:?}, reference: {:?}, constraints: {:?} }},",
                i.id,
                i.mnemonic,
                i.width,
                i.mask,
                i.value,
                i.reserved,
                fields.join(","),
                i.syntax,
                req.join(","),
                i.privileged,
                i.priority,
                i.timing,
                i.requirement,
                i.reference,
                i.constraints
            );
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
