//! Verifies FW-001, FW-007 and FW-008 with real programs. The expected values were read with
//! powerpc-eabivle-readelf, powerpc-eabivle-addr2line and llvm-symbolizer.
//!
//! The example firmware is a submodule. `E200_FIRMWARE` names another checkout of it.
use e200_debug::{Disassembler, Firmware, render};
use e200_isa::CoreProfile;
use std::path::{Path, PathBuf};

/// `data/inline.c` holds the source and the build commands.
const INLINE: &[u8] = include_bytes!("data/inline.elf");

#[test]
fn inlined_functions_are_reported_innermost_first() {
    let fw = Firmware::parse(INLINE).unwrap();
    let debug = fw.debug_info().unwrap();
    let frames: Vec<_> = debug
        .frames(0x0100_001A)
        .unwrap()
        .into_iter()
        .map(|f| (f.function.unwrap(), f.source.unwrap()))
        .map(|(name, s)| (name, s.file, s.line, s.column))
        .collect();
    let file = "/src/inline.c".to_string();
    let expected = [
        ("square".into(), file.clone(), 9, 7),
        ("squares".into(), file.clone(), 16, 12),
        ("work".into(), file, 21, 12),
    ];
    assert_eq!(frames, expected);
    // Line 9 is inlined twice. Lines 17 to 20 hold no code before line 21.
    let at = |line| debug.addresses("inline.c", line).unwrap();
    let (line, places) = at(9).unwrap();
    assert_eq!(line, 9);
    assert!(places.contains(&0x0100_001A) && places.contains(&0x0100_0020));
    assert_eq!(at(17).unwrap().0, 21);
    assert_eq!(at(1000), None);
    // Only whole path components match.
    assert_eq!(debug.addresses("line.c", 9).unwrap(), None);
    assert!(debug.addresses("src/inline.c", 9).unwrap().is_some());
}

#[test]
fn a_listing_mixes_widths_names_and_lines() {
    let fw = Firmware::parse(INLINE).unwrap();
    let debug = fw.debug_info().unwrap();
    let profile = CoreProfile::by_name("e200z4251n3").unwrap();
    assert!(fw.is_vle(fw.image.entry) && fw.check_profile(profile).is_ok());
    let text = fw.sections.iter().find(|s| s.name == ".text").unwrap();
    let code = &INLINE[text.offset as usize..][..text.size as usize];
    let mut d = Disassembler::new(profile, true);
    (d.firmware, d.debug) = (Some(&fw), Some(&debug));
    let lines = d.list(text.address, code);
    let shape: Vec<_> = lines.iter().map(|l| (l.address & 0xFF, l.size)).collect();
    // Addresses and lengths from powerpc-eabivle-objdump.
    let expected = [
        (0x00, 4),
        (0x04, 4),
        (0x08, 4),
        (0x0C, 4),
        (0x10, 2),
        (0x12, 2),
        (0x14, 2),
        (0x16, 4),
        (0x1A, 4),
        (0x1E, 2),
        (0x20, 4),
        (0x24, 2),
        (0x26, 2),
        (0x28, 4),
        (0x2C, 2),
        (0x2E, 4),
        (0x32, 4),
        (0x36, 4),
        (0x3A, 2),
        (0x3C, 4),
        (0x40, 2),
    ];
    assert_eq!(shape, expected);
    assert_eq!(lines[0].symbol.as_deref(), Some("work"));
    let branch = lines.last().unwrap();
    assert_eq!(branch.text, "se_b 0x100002e");
    assert_eq!(branch.target.as_deref(), Some("_start+0x6"));
    let shown = render(&lines);
    assert!(
        shown.contains("01000028 <_start>:\n; /src/inline.c:"),
        "{shown}"
    );
    assert!(
        shown.contains(" 1000040:  e8f7      se_b 0x100002e <_start+0x6>\n"),
        "{shown}"
    );
    // Undefined words and a cut-off instruction are shown as data.
    let odd: Vec<_> = d.list(0, &[0xFF, 0xFF, 0x18, 0x21, 0x06]);
    let odd: Vec<_> = odd.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(odd, [".short 0xffff", ".byte 0x18, 0x21, 0x06"]);
}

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

/// File, start of its SHA-256, size of `main`, line of 0x0100_2B90 in main.c, and the flash
/// address and the size of the initialized data.
type Known = (&'static str, [u8; 4], u32, u32, u32, usize);
#[rustfmt::skip]
const EXAMPLES: [Known; 8] = [
    ("Blink5", [0xE6, 0x11, 0x7F, 0x91], 232, 400, 0x0100_8034, 0xC0),
    ("Buttons_Pot_CAN_MPC5744P", [0x3C, 0xFD, 0x86, 0x03], 320, 78, 0x0100_5660, 0x8),
    ("ECM1", [0xAA, 0x02, 0x10, 0xB4], 136, 150, 0x0100_8040, 0x14),
    ("ECM2", [0x59, 0x4D, 0x09, 0x35], 136, 136, 0x0100_7F78, 0x18),
    ("Fault_Manager_MPC5744P", [0x1F, 0x5C, 0x03, 0x6C], 240, 438, 0x0100_8980, 0x30),
    ("FreeRTOS_XCP_MPC5744P", [0x2A, 0x7C, 0xDC, 0x0E], 190, 181, 0x0100_7E38, 0x18),
    ("LED_Blink_XCP_MPC5744P", [0x8C, 0x97, 0x62, 0xE6], 158, 208, 0x0100_7E08, 0x60),
    ("Turn_Signal_MPC5744P", [0x2C, 0x90, 0xA0, 0x3F], 240, 431, 0x0100_8880, 0x2C),
];

#[test]
fn example_programs_load_with_symbols_and_lines() {
    let root = std::env::var_os("E200_FIRMWARE").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../firmware"),
        PathBuf::from,
    );
    let mut files = vec![];
    elf_files(&root.join("DEVKIT-MPC5744P-Examples"), &mut files);
    if files.is_empty() {
        eprintln!("not run: no .elf files under {}", root.display());
        return;
    }
    let profile = CoreProfile::by_name("e200z4251n3").unwrap();
    let mut known = 0;
    for path in files {
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        let fw = Firmware::parse(&std::fs::read(&path).unwrap())
            .unwrap_or_else(|e| panic!("{stem}: {e}"));
        assert!(fw.check_profile(profile).is_ok(), "{stem}");
        let Some((_, sha, size, line, data_at, data_len)) = EXAMPLES
            .iter()
            .find(|e| e.0 == stem && fw.image.sha256.starts_with(&e.1))
        else {
            eprintln!("{stem}: loads, but this build has no reference values");
            continue;
        };
        assert_eq!(sha.len(), 4);
        known += 1;
        assert_eq!(fw.image.entry, 0x0100_0000);
        assert_eq!(
            fw.apus
                .iter()
                .map(|a| (a.id, a.revision))
                .collect::<Vec<_>>(),
            [(0x104, 1)]
        );
        // The boot header, and the initialized data at its flash address.
        let first = &fw.image.segments[0];
        assert_eq!((first.address, first.data.len()), (0x00FA_0000, 4));
        let data = fw
            .image
            .segments
            .iter()
            .find(|s| s.address == *data_at)
            .unwrap();
        assert_eq!(data.data.len(), *data_len, "{stem}");
        // The stack is the last segment and only has zeros.
        let stack = fw.image.segments.last().unwrap();
        assert_eq!(
            (stack.address, stack.data.len(), stack.zero_fill),
            (0x5080_0000, 0, 0x1004)
        );

        let main = fw.symbol("main").unwrap();
        assert_eq!((main.address, main.size), (0x0100_2B80, *size), "{stem}");
        assert!(fw.is_vle(main.address) && !fw.is_vle(0x0100_2000));
        assert_eq!(fw.describe(0x0100_2B90).as_deref(), Some("main+0x10"));
        assert_eq!(fw.symbol("_stack_addr").unwrap().address, 0x5080_1000);
        let debug = fw.debug_info().unwrap();
        let frames = debug.frames(0x0100_2B90).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].function.as_deref(), Some("main"));
        let place = frames[0].source.clone().unwrap();
        assert!(place.file.ends_with("/src/main.c"), "{}", place.file);
        assert_eq!(place.line, *line, "{stem}");
        let (found, at) = debug.addresses("src/main.c", *line).unwrap().unwrap();
        assert_eq!(found, *line);
        assert!(at.contains(&0x0100_2B90), "{stem}: {at:X?}");
    }
    eprintln!("compared {known} programs with their reference values");
}
