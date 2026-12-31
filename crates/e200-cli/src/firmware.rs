//! Reads an ELF file, and the commands that show what is in it.

use crate::args::{Args, Command, address, opt, wrong};
use crate::exit::{Exit, Outcome, Result, config};
use crate::select;
use e200_debug::{Disassembler, Firmware, MAX_FILE, render};
use e200_isa::CoreProfile;
use serde_json::{Value, json};
use std::fmt::Write;
use std::path::Path;

/// Section type of data that takes no space in the file.
const SHT_NOBITS: u32 = 8;

/// Reference: Req: FW-001, SEC-002, plans/20261230_215228_e200-sim-parallel-build.md
pub fn read(path: &str) -> Result<(Vec<u8>, Firmware)> {
    let bytes = sim_native::files::read(Path::new(path), MAX_FILE as u64).map_err(config)?;
    let firmware = Firmware::parse(&bytes).map_err(|e| config(format!("{path}: {e}")))?;
    Ok((bytes, firmware))
}

pub fn check(path: &str, firmware: &Firmware, profile: &CoreProfile) -> Result<()> {
    let checked = firmware.check_profile(profile);
    checked.map_err(|e| config(format!("{path}: {e}")))
}

pub fn sha256(firmware: &Firmware) -> String {
    let bytes = firmware.image.sha256.iter();
    bytes.map(|b| format!("{b:02x}")).collect()
}

/// The core profile named by --profile, or the boot core of --device.
fn profile(args: &Args) -> Result<Option<&'static CoreProfile>> {
    match (args.get("profile"), args.get("device")) {
        (Some(_), Some(_)) => Err(config("--profile and --device exclude each other")),
        (Some(p), None) => select::profile(p).map(Some),
        (None, Some(d)) => select::boot_profile(&select::device(d)?).map(Some),
        (None, None) => Ok(None),
    }
}

pub const INSPECT: Command = Command {
    name: "inspect",
    operands: ("FILE", 1, 1),
    about: "Show the identity, segments and symbols of an ELF file.",
    notes: "With --profile or --device, a program that the core cannot run gives exit status 2.",
    options: &[&[
        opt(
            "profile",
            "NAME",
            "Check the program against this core profile.",
        ),
        opt(
            "device",
            "NAME",
            "Check the program against the boot core of this device.",
        ),
        opt("sections", "", "List the sections."),
        opt("symbols", "", "List the symbols."),
        opt("json", "", "Print JSON, with sections and symbols."),
    ]],
};

/// Reference: Req: FW-001, FW-002, FW-007, plans/20261230_215228_e200-sim-parallel-build.md
pub fn inspect(args: &Args) -> Result<Outcome> {
    let path = &args.operands[0];
    let (_, fw) = read(path)?;
    let profile = profile(args)?;
    let problem = profile.and_then(|p| fw.check_profile(p).err());
    let text = if args.flag("json") {
        let checked = profile.map(|p| {
            json!({
                "profile": p.name,
                "runs": problem.is_none(),
                "problem": problem.as_ref().map(ToString::to_string),
            })
        });
        pretty(&inspect_json(path, &fw, checked))
    } else {
        inspect_text(args, path, &fw, profile)
    };
    Ok(Outcome {
        text,
        exit: match problem {
            None => Exit::Success,
            Some(_) => Exit::Configuration,
        },
        note: problem.map(|e| format!("{path}: {e}")),
    })
}

fn list<T>(items: &[T], show: impl Fn(&T) -> Value) -> Vec<Value> {
    items.iter().map(show).collect()
}

fn inspect_json(path: &str, fw: &Firmware, check: Option<Value>) -> Value {
    json!({
        "format": "e200-sim-inspect",
        "schema": 1,
        "path": path,
        "sha256": sha256(fw),
        "entry": fw.image.entry,
        "entry_symbol": fw.describe(fw.image.entry),
        "entry_is_vle": fw.is_vle(fw.image.entry),
        "flags": fw.flags,
        "debug_info": fw.has_debug_info(),
        "segments": list(&fw.segments, |s| json!({
            "index": s.index,
            "virtual_address": s.virtual_address,
            "physical_address": s.physical_address,
            "file_size": s.file_size,
            "memory_size": s.memory_size,
            "flags": s.flags,
        })),
        "sections": list(&fw.sections, |s| json!({
            "name": s.name,
            "address": s.address,
            "size": s.size,
            "code": s.is_code(),
            "vle": s.is_vle(),
        })),
        "symbols": list(fw.symbols(), |s| json!({
            "name": s.name,
            "address": s.address,
            "size": s.size,
            "kind": format!("{:?}", s.kind).to_lowercase(),
            "global": s.global,
            "absolute": s.absolute,
        })),
        "apus": list(&fw.apus, |a| json!({"id": a.id, "revision": a.revision})),
        "notes": fw.notes,
        "check": check,
    })
}

fn inspect_text(args: &Args, path: &str, fw: &Firmware, profile: Option<&CoreProfile>) -> String {
    let entry = fw.image.entry;
    let name = fw
        .describe(entry)
        .map_or(String::new(), |n| format!(" <{n}>"));
    let mode = if fw.is_vle(entry) { "VLE" } else { "Book E" };
    let debug = if fw.has_debug_info() { "yes" } else { "no" };
    let mut out = format!("file      {path}\nsha256    {}\n", sha256(fw));
    let _ = writeln!(out, "entry     0x{entry:08x}{name}, {mode}");
    let _ = writeln!(out, "debug     {debug}\nsymbols   {}", fw.symbols().len());
    if let Some(p) = profile
        && fw.check_profile(p).is_ok()
    {
        let _ = writeln!(out, "profile   {}: no missing facility found", p.name);
    }
    for n in &fw.notes {
        let _ = writeln!(out, "note      {n}");
    }
    out += "\nsegment  virtual     physical    file size   memory size  flags\n";
    for s in &fw.segments {
        let flag = |bit, c| if s.flags & bit != 0 { c } else { '-' };
        let _ = writeln!(
            out,
            "{:<7}  0x{:08x}  0x{:08x}  0x{:08x}  0x{:08x}   {}{}{}",
            s.index,
            s.virtual_address,
            s.physical_address,
            s.file_size,
            s.memory_size,
            flag(4, 'r'),
            flag(2, 'w'),
            flag(1, 'x'),
        );
    }
    if args.flag("sections") {
        out += "\naddress     size        section\n";
        for s in fw.sections.iter().filter(|s| !s.name.is_empty()) {
            let _ = writeln!(out, "0x{:08x}  0x{:08x}  {}", s.address, s.size, s.name);
        }
    }
    if args.flag("symbols") {
        out += "\naddress     size        symbol\n";
        for s in fw.symbols() {
            let _ = writeln!(out, "0x{:08x}  0x{:08x}  {}", s.address, s.size, s.name);
        }
    }
    out
}

pub const DISASM: Command = Command {
    name: "disasm",
    operands: ("FILE", 1, 1),
    about: "Disassemble the code sections of an ELF file, with symbols and source lines.",
    notes: "ADDR is a number or a symbol. Each section is decoded as VLE or Book E, as it is marked.",
    options: &[&[
        opt(
            "profile",
            "NAME",
            "Core profile that decides which instructions exist.",
        ),
        opt(
            "device",
            "NAME",
            "Use the boot core of this device as the profile.",
        ),
        opt(
            "start",
            "ADDR",
            "First address. Default: the start of each code section.",
        ),
        opt(
            "end",
            "ADDR",
            "End address, not included. Default: the end of the symbol or section.",
        ),
        opt("json", "", "Print JSON."),
    ]],
};

/// Reference: Req: FW-008, FW-014, plans/20261230_215228_e200-sim-parallel-build.md
pub fn disasm(args: &Args) -> Result<Outcome> {
    let path = &args.operands[0];
    let (bytes, fw) = read(path)?;
    let profile =
        profile(args)?.ok_or_else(|| config("choose the core with --profile or --device"))?;
    let place = |name: &str| {
        let Some(text) = args.get(name) else {
            return Ok(None);
        };
        match (address(text), fw.symbol(text)) {
            (Some(a), _) => Ok(Some((a, 0))),
            (None, Some(s)) => Ok(Some((s.address, s.size))),
            (None, None) => Err(wrong(name, text, "an address or a symbol of the file")),
        }
    };
    let start = place("start")?;
    let end = match (place("end")?, start) {
        (Some((a, _)), _) => Some(a),
        (None, Some((a, size))) if size > 0 => Some(a.saturating_add(size)),
        _ => None,
    };
    let debug = fw
        .debug_info()
        .map_err(|e| config(format!("{path}: {e}")))?;
    let mut lines = vec![];
    let code = |s: &&e200_debug::Section| s.is_code() && s.kind != SHT_NOBITS && s.size > 0;
    for s in fw.sections.iter().filter(code) {
        // Without an end, a start address means the rest of its own section.
        if start.is_some_and(|(a, _)| end.is_none() && !s.contains(a)) {
            continue;
        }
        let last = s.address.saturating_add(s.size);
        let from = start.map_or(s.address, |(a, _)| a.max(s.address));
        let to = end.map_or(last, |e| e.min(last));
        let at = |a: u32| {
            a.checked_sub(s.address)
                .map(|n| n as usize + s.offset as usize)
        };
        let range = at(from).zip(at(to)).filter(|(a, b)| a < b);
        let Some(code) = range.and_then(|(a, b)| bytes.get(a..b)) else {
            continue;
        };
        let mut d = Disassembler::new(profile, s.is_vle());
        (d.firmware, d.debug) = (Some(&fw), Some(&debug));
        lines.extend(d.list(from, code));
    }
    if lines.is_empty() {
        return Err(config(format!("{path}: no code in this range")));
    }
    if !args.flag("json") {
        return Ok(render(&lines).trim_start_matches('\n').to_owned().into());
    }
    let lines = list(&lines, |l| {
        json!({
            "address": l.address,
            "word": l.word,
            "size": l.size,
            "text": l.text,
            "symbol": l.symbol,
            "target": l.target,
            "source": l.source.as_ref().map(|s| json!({"file": s.file, "line": s.line})),
        })
    });
    Ok(pretty(&json!({
        "format": "e200-sim-disasm",
        "schema": 1,
        "path": path,
        "sha256": sha256(&fw),
        "profile": profile.name,
        "lines": lines,
    }))
    .into())
}

pub fn pretty(v: &Value) -> String {
    format!("{v:#}\n")
}
