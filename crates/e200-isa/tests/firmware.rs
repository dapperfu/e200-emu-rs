//! Verifies ISA-023, ISA-024 against the example firmware in the submodules.
//!
//! The submodules are optional. `E200_FIRMWARE` names another checkout of them.
use e200_isa::{CoreProfile, Decoder, Feature, INSNS};
use std::path::{Path, PathBuf};

fn elf_files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            elf_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "elf") {
            found.push(path);
        }
    }
}

/// Name, address and content of each VLE code section of a big-endian ELF32 file.
fn code_sections(elf: &[u8]) -> Vec<(String, u32, &[u8])> {
    const ALLOC_EXEC: u32 = 0x6;
    const PPC_VLE: u32 = 0x1000_0000;
    let half = |at: usize| usize::from(u16::from_be_bytes([elf[at], elf[at + 1]]));
    let word = |at: usize| u32::from_be_bytes(elf[at..at + 4].try_into().unwrap());
    let (table, size, count) = (word(0x20) as usize, half(0x2E), half(0x30));
    let names = word(table + half(0x32) * size + 0x10) as usize;
    (0..count)
        .map(|i| table + i * size)
        .filter(|h| {
            word(h + 4) == 1 && word(h + 8) & (ALLOC_EXEC | PPC_VLE) == ALLOC_EXEC | PPC_VLE
        })
        .map(|h| {
            let name = &elf[names + word(h) as usize..];
            let end = name.iter().position(|b| *b == 0).unwrap();
            let (offset, len) = (word(h + 0x10) as usize, word(h + 0x14) as usize);
            (
                String::from_utf8_lossy(&name[..end]).into_owned(),
                word(h + 0xC),
                &elf[offset..offset + len],
            )
        })
        .collect()
}

#[test]
fn firmware_code_decodes() {
    let root = std::env::var_os("E200_FIRMWARE").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../firmware"),
        PathBuf::from,
    );
    let mut files = vec![];
    elf_files(&root, &mut files);
    if files.is_empty() {
        eprintln!("skipped: no .elf files under {}", root.display());
        return;
    }
    files.sort();
    let decoder = Decoder::new(CoreProfile::by_name("e200z4251n3").unwrap(), true);
    let has_efpu = INSNS
        .iter()
        .any(|d| d.requires.contains(&Feature::EfpuScalar));
    let (mut count, mut wrong) = (0, vec![]);
    for file in &files {
        let elf = std::fs::read(file).unwrap();
        assert_eq!(&elf[..6], b"\x7FELF\x01\x02", "{}", file.display());
        for (name, address, code) in code_sections(&elf) {
            let mut at = 0;
            // Zero halfwords pad functions to 4 bytes, behind code that never falls through.
            let mut padding_allowed = true;
            while let Some(first) = code.get(at..at + 2) {
                let first = u16::from_be_bytes([first[0], first[1]]);
                let length = Decoder::vle_length(first) as usize;
                let Some(bytes) = code.get(at..at + length) else {
                    break;
                };
                let w = bytes.iter().fold(0, |w, b| w << 8 | u32::from(*b));
                let pc = address + at as u32;
                count += 1;
                let got = decoder.decode(w, pc).map(|op| op.def.mnemonic);
                let ends = [
                    "se_b", "e_b", "se_blr", "se_bctr", "se_rfi", "se_rfci", "se_rfmci",
                ];
                let fine = match got {
                    Ok("se_illegal") => padding_allowed,
                    Ok(_) if w == 0x4400 => true, // se_nop pads as well.
                    Ok(m) => {
                        padding_allowed = ends.contains(&m);
                        true
                    }
                    // Primary opcode 4 belongs to the EFPU inventory, which may be absent.
                    Err(_) => w >> 26 == 4 && !has_efpu,
                };
                if !fine {
                    let file = file.file_name().unwrap().display();
                    wrong.push(format!("{file} {name} {pc:08x} {w:x} {got:?}"));
                }
                at += length;
            }
        }
    }
    eprintln!("{count} instructions in {} files", files.len());
    assert!(count > 0, "no VLE code sections");
    assert!(
        wrong.is_empty(),
        "{} bad: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(40)]
    );
}
