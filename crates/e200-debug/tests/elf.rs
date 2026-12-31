//! Verifies FW-002, FW-003 and FW-006 with files built in memory, and QUAL-012 with damaged ones.
use e200_debug::{Disassembler, Firmware};
use e200_isa::CoreProfile;
use proptest::prelude::*;

/// Fields of one program header: type, offset, virtual, physical, file size, memory size, flags.
type Ph = [u32; 7];

fn half(file: &mut [u8], at: usize, v: u16) {
    file[at..at + 2].copy_from_slice(&v.to_be_bytes());
}
fn word(file: &mut [u8], at: usize, v: u32) {
    file[at..at + 4].copy_from_slice(&v.to_be_bytes());
}

const DATA: u32 = 0x200;

/// A file with program headers after the ELF header and the bytes 0, 1, 2 ... 255 at `DATA`.
fn elf(headers: &[Ph]) -> Vec<u8> {
    let mut f = vec![0; DATA as usize];
    f.extend(0..=255u8);
    f[..7].copy_from_slice(b"\x7FELF\x01\x02\x01");
    half(&mut f, 16, 2);
    half(&mut f, 18, 20);
    word(&mut f, 20, 1);
    word(&mut f, 24, 0x0100_0000);
    word(&mut f, 28, 52);
    half(&mut f, 40, 52);
    half(&mut f, 42, 32);
    half(&mut f, 44, headers.len() as u16);
    half(&mut f, 46, 40);
    for (i, h) in headers.iter().enumerate() {
        for (j, v) in h.iter().enumerate() {
            word(&mut f, 52 + i * 32 + j * 4, *v);
        }
    }
    f
}

const CODE: Ph = [1, DATA, 0x0100_0000, 0x0100_0000, 16, 16, 5];

/// Fields of one section header: name, type, flags, address, offset, size, link, entry size.
fn with_sections(mut f: Vec<u8>, sections: &[(&str, [u32; 7])], names: &str) -> Vec<u8> {
    let strings = f.len() as u32;
    let table = format!("\0.shstrtab\0{names}\0");
    f.extend(table.as_bytes());
    while !f.len().is_multiple_of(4) {
        f.push(0);
    }
    let at = f.len();
    f.resize(at + 40 * (sections.len() + 2), 0);
    word(&mut f, 32, at as u32);
    half(&mut f, 48, sections.len() as u16 + 2);
    half(&mut f, 50, 1);
    let own = ("shstrtab", [3, 0, 0, strings, table.len() as u32, 0, 0]);
    for (i, (name, s)) in std::iter::once(&own).chain(sections).enumerate() {
        let h = at + 40 * (i + 1);
        word(&mut f, h, table.find(name).expect("a listed name") as u32);
        let places = [4, 8, 12, 16, 20, 24, 36];
        for (p, v) in places.iter().zip(s) {
            word(&mut f, h + p, *v);
        }
    }
    f
}

fn rejects(file: &[u8], reason: &str) {
    match Firmware::parse(file) {
        Ok(_) => panic!("accepted a file that should fail with '{reason}'"),
        Err(e) => assert!(e.to_string().contains(reason), "'{e}' lacks '{reason}'"),
    }
}

#[test]
fn a_minimal_file_loads() {
    let fw = Firmware::parse(&elf(&[CODE])).unwrap();
    assert_eq!(fw.image.entry, 0x0100_0000);
    assert_eq!(fw.image.segments.len(), 1);
    let s = &fw.image.segments[0];
    assert_eq!((s.address, s.zero_fill), (0x0100_0000, 0));
    assert_eq!(s.data, (0..16).collect::<Vec<u8>>());
    assert!(fw.symbols().is_empty() && fw.apus.is_empty() && !fw.has_debug_info());
    assert!(!fw.is_vle(0x0100_0000));
    let debug = fw.debug_info().unwrap();
    assert_eq!(debug.line(0x0100_0000).unwrap(), None);
    assert_eq!(debug.frames(0x0100_0000).unwrap(), []);
    assert_eq!(debug.addresses("main.c", 1).unwrap(), None);
}

#[test]
fn header_fields_are_checked() {
    rejects(b"", "magic");
    rejects(b"MZ", "magic");
    rejects(&elf(&[CODE])[..40], "needs 52 bytes");
    let changed = |at: usize, v: u8| {
        let mut f = elf(&[CODE]);
        f[at] = v;
        f
    };
    rejects(&changed(4, 2), "64-bit");
    rejects(&changed(4, 7), "class 7");
    rejects(&changed(5, 1), "little-endian");
    rejects(&changed(6, 0), "version");
    rejects(&changed(23, 2), "version");
    rejects(&changed(17, 1), "relocatable");
    rejects(&changed(17, 3), "shared object");
    rejects(&changed(17, 9), "type 9");
    rejects(&changed(19, 40), "machine 40");
    rejects(&changed(39, 1), "flags 0x00000001");
    rejects(&changed(43, 56), "56 bytes");
    rejects(&changed(45, 0), "no program headers");
    // EF_PPC_EMB is the only flag that e200 linkers set.
    assert_eq!(Firmware::parse(&changed(36, 0x80)).unwrap().flags, 1 << 31);
}

#[test]
fn segment_ranges_are_checked() {
    let with = |i: usize, v: u32| {
        let mut h = CODE;
        h[i] = v;
        elf(&[h])
    };
    rejects(&with(0, 4), "no loadable segments");
    rejects(&with(0, 2), "dynamically linked");
    rejects(
        &with(1, 0x2F8),
        "segment 0 (offset 0x2F8, 16 bytes) is outside the file",
    );
    rejects(&with(1, u32::MAX), "outside the file");
    rejects(&with(4, 17), "17 bytes in the file and only 16");
    rejects(&with(5, 0x1000_0001), "the limit is 268435456");
    // The last byte of the address space is usable, the one after it is not.
    let top = |address| elf(&[[1, DATA, address, address, 16, 16, 4]]);
    assert!(Firmware::parse(&top(0xFFFF_FFF0)).is_ok());
    rejects(&top(0xFFFF_FFF1), "end of the address space");
    rejects(&with(2, 0xFFFF_FFF1), "end of the address space");
    let mut f = elf(&[CODE]);
    half(&mut f, 44, 100);
    rejects(&f, "program header table");
}

#[test]
fn overlaps_are_rejected_by_physical_address() {
    let at = |v, p, len| [1, DATA, v, p, len, len, 4];
    // Adjacent segments are fine, one shared byte is not. The order in the file does not matter.
    assert!(Firmware::parse(&elf(&[at(0x110, 0x110, 16), at(0x100, 0x100, 16)])).is_ok());
    rejects(
        &elf(&[at(0x10F, 0x10F, 16), at(0x100, 0x100, 16)]),
        "segments 1 and 0 overlap at 0x0000010F",
    );
    rejects(
        &elf(&[at(0x4000_0000, 0x100, 16), CODE, at(0x100, 0x100, 16)]),
        "overlap",
    );
    // A zero tail takes part in the check.
    rejects(
        &elf(&[[1, DATA, 0x100, 0x100, 0, 0x11, 6], at(0x110, 0x110, 16)]),
        "segments 0 and 1 overlap",
    );
}

#[test]
fn zero_tails_follow_the_running_program() {
    // Initialized data in flash at 0x1000, used in RAM at 0x4000_0000 with 24 more zero bytes.
    let data = [1, DATA + 4, 0x4000_0000, 0x1000, 8, 32, 6];
    let after = [1, DATA, 0x1008, 0x1008, 8, 12, 4];
    let fw = Firmware::parse(&elf(&[data, after])).unwrap();
    let got: Vec<_> = fw
        .image
        .segments
        .iter()
        .map(|s| (s.address, s.data.clone(), s.zero_fill))
        .collect();
    let expected = [
        (0x1000, vec![4, 5, 6, 7, 8, 9, 10, 11], 0),
        (0x4000_0008, vec![], 24),
        (0x1008, vec![0, 1, 2, 3, 4, 5, 6, 7], 4),
    ];
    assert_eq!(got, expected);
}

#[test]
fn sections_and_target_metadata_are_checked() {
    let vle = 0x1000_0000;
    let text = |flags| (".text", [1, 6 | flags, 0x0100_0000, DATA, 16, 0, 0]);
    let parse = |s: &[_]| Firmware::parse(&with_sections(elf(&[CODE]), s, ".text"));
    let z4 = CoreProfile::by_name("e200z4251n3").unwrap();
    let z6 = CoreProfile::by_name("e200z6").unwrap();
    let fw = parse(&[text(vle)]).unwrap();
    assert!(fw.is_vle(0x0100_0000) && fw.is_vle(0x0100_000F) && !fw.is_vle(0x0100_0010));
    assert!(fw.check_profile(z4).is_ok());
    assert!(!parse(&[text(0)]).unwrap().is_vle(0x0100_0000));
    // The segment flag alone is enough.
    let mut h = CODE;
    h[6] |= vle;
    assert!(Firmware::parse(&elf(&[h])).unwrap().is_vle(0x0100_0000));

    let mut outside = text(0);
    outside.1[3] = 0x10_0000;
    let e = parse(&[outside]).unwrap_err().to_string();
    assert!(
        e.contains("section 2 '.text'") && e.contains("outside the file"),
        "{e}"
    );

    // APU 0x0100 is SPE, which the MPC5744P core lacks and the e200z6 has.
    let note = |words: &[u32]| {
        let mut f = elf(&[CODE]);
        for (i, w) in words.iter().enumerate() {
            word(&mut f, DATA as usize + 32 + 4 * i, *w);
        }
        let size = 4 * words.len() as u32;
        let name = ".PPC.EMB.apuinfo";
        Firmware::parse(&with_sections(
            f,
            &[(name, [7, 0, 0, DATA + 32, size, 0, 0])],
            name,
        ))
    };
    let (a, b) = (0x4150_5569, 0x6E66_6F00);
    let fw = note(&[8, 8, 2, a, b, 0x0100_0001, 0x0040_0002]).unwrap();
    let apus: Vec<_> = fw.apus.iter().map(|a| (a.id, a.revision)).collect();
    assert_eq!(apus, [(0x100, 1), (0x40, 2)]);
    assert!(fw.check_profile(z6).is_ok());
    let e = fw.check_profile(z4).unwrap_err().to_string();
    assert!(e.contains("SPE") && e.contains("e200z4251n3"), "{e}");
    for bad in [
        &[8, 8, 2, a, b, 1][..],
        &[8, 4, 1, a, b, 1],
        &[8, u32::MAX, 2, a, b],
        &[8],
    ] {
        assert!(note(bad).unwrap_err().to_string().contains("malformed"));
    }
}

#[test]
fn symbols_are_found_by_name_and_address() {
    let mut f = elf(&[CODE]);
    let strings = f.len() as u32;
    f.extend(b"\0outer\0inner\0label\0SIZE\0");
    let table = f.len() as u32;
    // Name, value, size, binding and type, section.
    let symbols: [(u32, u32, u32, u32, u16); 6] = [
        (0, 0, 0, 0, 0),
        (1, 0x0100_0000, 8, 0x12, 2),
        (7, 0x0100_0002, 2, 0x02, 2),
        (13, 0x0100_000A, 0, 0x00, 2),
        // A linker constant, and a reference to nothing.
        (19, 0x0100_0009, 0, 0x10, 0xFFF1),
        (13, 0x0100_0001, 0, 0x10, 0),
    ];
    for (name, value, size, info, section) in symbols {
        for v in [name, value, size, info << 24 | u32::from(section)] {
            f.extend(v.to_be_bytes());
        }
    }
    let make = |entry| {
        let list = [
            (".text", [1, 6, 0x0100_0000, DATA, 16, 0, 0]),
            (".symtab", [2, 0, 0, table, 96, 4, entry]),
            (".strtab", [3, 0, 0, strings, 24, 0, 0]),
        ];
        Firmware::parse(&with_sections(f.clone(), &list, ".text\0.symtab\0.strtab"))
    };
    let fw = make(16).unwrap();
    let at = |a: u32| fw.describe(0x0100_0000 + a);
    assert_eq!(at(0).as_deref(), Some("outer"));
    assert_eq!(at(2).as_deref(), Some("inner"));
    assert_eq!(at(3).as_deref(), Some("inner+0x1"));
    // Past the end of `inner`, back in the function around it.
    assert_eq!(at(4).as_deref(), Some("outer+0x4"));
    assert_eq!(at(9), None);
    assert_eq!(at(15).as_deref(), Some("label+0x5"));
    assert_eq!(at(16), None);
    assert_eq!(
        fw.symbol("SIZE").map(|s| (s.address, s.absolute)),
        Some((0x0100_0009, true))
    );
    assert_eq!(fw.symbol("label").map(|s| s.address), Some(0x0100_000A));
    assert_eq!(fw.symbol("lab"), None);
    assert!(make(24).unwrap_err().to_string().contains("24 bytes"));
}

fn exercise(file: &[u8]) {
    let Ok(fw) = Firmware::parse(file) else {
        return;
    };
    let total: u64 = fw
        .image
        .segments
        .iter()
        .map(|s| u64::from(s.zero_fill))
        .sum();
    assert!(total <= e200_debug::MAX_MEMORY);
    let debug = fw.debug_info().ok();
    let mut list = Disassembler::new(CoreProfile::by_name("e200z4251n3").unwrap(), true);
    (list.firmware, list.debug) = (Some(&fw), debug.as_ref());
    list.list(0x0100_0000, &file[..file.len().min(64)]);
    if let Some(d) = &debug {
        for a in [0, 0x0100_0000, 0x0100_001A, u32::MAX] {
            let _ = d.frames(a);
        }
        let _ = d.addresses("inline.c", 9);
    }
}

proptest! {
    #[test]
    fn random_bytes_do_not_panic(bytes in proptest::collection::vec(any::<u8>(), 0..512)) {
        exercise(&bytes);
        let mut f = elf(&[CODE]);
        for (to, from) in f[16..].iter_mut().zip(&bytes) {
            *to = *from;
        }
        exercise(&f);
    }

    /// Damages a real program anywhere, including its symbols and its debug information.
    #[test]
    fn damaged_programs_do_not_panic(
        changes in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..12),
        keep in any::<prop::sample::Index>(),
        cut in any::<bool>(),
    ) {
        let mut f = include_bytes!("data/inline.elf").to_vec();
        for (at, v) in changes {
            let at = at.index(f.len());
            f[at] = v;
        }
        if cut {
            f.truncate(keep.index(f.len()));
        }
        exercise(&f);
    }
}
