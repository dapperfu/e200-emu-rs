//! Prints what the loader knows about a firmware file, for comparison with other tools.
//!
//! `inspect <file.elf> lines` prints every code address with its function and source line.
//! `inspect <file.elf> list [core]` prints a disassembly of all code sections.
use e200_debug::{Disassembler, Firmware, render};
use e200_isa::CoreProfile;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    let (Some(path), Some(what)) = (args.get(1), args.get(2)) else {
        return Err("usage: inspect <file.elf> lines|list [core]".into());
    };
    let file = std::fs::read(path)?;
    let firmware = Firmware::parse(&file)?;
    let debug = firmware.debug_info()?;
    let core = args.get(3).map_or("e200z4251n3", String::as_str);
    let profile = CoreProfile::by_name(core).ok_or("unknown core")?;
    for s in firmware.sections.iter().filter(|s| s.is_code()) {
        if what == "list" {
            let mut d = Disassembler::new(profile, s.is_vle());
            (d.firmware, d.debug) = (Some(&firmware), Some(&debug));
            let at = s.offset as usize;
            print!(
                "{}",
                render(&d.list(s.address, &file[at..at + s.size as usize]))
            );
            continue;
        }
        for address in (s.address..s.address + s.size).step_by(2) {
            for f in debug.frames(address)? {
                let name = f.function.unwrap_or("??".into());
                let place = f.source.unwrap_or_default();
                println!("0x{address:x} {name} {}:{}", place.file, place.line);
            }
        }
    }
    Ok(())
}
