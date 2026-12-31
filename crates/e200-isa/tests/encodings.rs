//! Verifies ISA-005, ISA-006, ISA-022, ISA-023, ISA-024, CPU-006.
mod common;

use e200_isa::{Decoder, coverage, disassemble};

const PC: u32 = 0x1000_0000;

fn decoders() -> [Decoder; 2] {
    [false, true].map(|vle| Decoder::new(common::everything(), vle))
}

fn rows(data: &str) -> impl Iterator<Item = Vec<&str>> {
    data.lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split('\t').collect())
}

fn hex(s: &str) -> u32 {
    u32::from_str_radix(s, 16).unwrap()
}

/// Turns the assembler's `.+8` into the absolute target that the disassembler prints.
fn resolve(text: &str) -> String {
    match text.rsplit_once('.') {
        Some((head, offset)) if offset.starts_with(['+', '-']) => {
            let target = PC.wrapping_add(offset.parse::<i32>().unwrap() as u32);
            format!("{head}0x{target:x}")
        }
        _ => text.to_string(),
    }
}

/// Absolute branches print their target in hexadecimal.
fn same(printed: &str, source: &str) -> bool {
    printed == source
        || printed
            .rsplit_once("0x")
            .is_some_and(|(head, t)| format!("{head}{}", hex(t) as i32) == source)
}

/// Decoding a word from GNU as gives the source text back.
#[test]
fn gnu_assembler_words_decode_to_their_source() {
    let [booke, vle] = decoders();
    let mut wrong = vec![];
    let mut count = 0;
    for r in rows(include_str!("data/gnu_as.txt")) {
        let d = if r[0] == "vle" { &vle } else { &booke };
        let got = d
            .decode(hex(r[2]), PC)
            .map(|op| (op.def.id, op.def.width as usize / 4, disassemble(&op)));
        count += 1;
        let ok = matches!(&got, Ok((id, digits, text))
            if *id == r[1] && *digits == r[2].len() && same(text, &resolve(r[3])));
        if !ok {
            wrong.push(format!("{r:?}: {got:?}"));
        }
    }
    assert!(count > 1500);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Forms GNU as does not know, encoded by hand from the bit layouts in EREF 2.0 Rev. 0,
/// section 5.4 and Table B-4, and the e200z4RM Rev. 0, sections 3.11.1 and 3.14.
/// Verifies ISA-021.
#[test]
fn hand_encoded_words() {
    let [booke, vle] = decoders();
    for (word, text) in [
        (0x7C64_2868, "lbarx r3, r4, r5"),
        (0x7C64_28E8, "lharx r3, r4, r5"),
        (0x7C64_2D6D, "stbcx. r3, r4, r5"),
        (0x7C64_2DAD, "sthcx. r3, r4, r5"),
        (0x7C24_2A2C, "dcbt 1, r4, r5"),
        (0x7C24_29EC, "dcbtst 1, r4, r5"),
    ] {
        for d in [&booke, &vle] {
            assert_eq!(disassemble(&d.decode(word, 0).unwrap()), text);
        }
    }
    assert_eq!(disassemble(&vle.decode(0x000F, 0).unwrap()), "se_dnh");
    assert_eq!(
        disassemble(&vle.decode(0x7C22_18C2, 0).unwrap()),
        "e_dnh 1, 67"
    );
    assert_eq!(
        disassemble(&booke.decode(0x4C22_198C, 0).unwrap()),
        "dnh 1, 67"
    );
}

/// Every row of the VLE opcode map is decoded, or belongs to a category no e200 core has.
/// Verifies ISA-001, ISA-021.
#[test]
fn vle_opcode_map_is_complete() {
    let [_, vle] = decoders();
    let mut wrong = vec![];
    for r in rows(include_str!("data/vlepem_table_b3.txt")) {
        let (word, category, mnemonic) = (hex(r[0]), r[1], r[2]);
        if category.starts_with("SP") || coverage::outside_e200(category, mnemonic).is_some() {
            continue; // SPE forms have their own inventory and tests.
        }
        let expected = match mnemonic {
            "sync" => "msync", // Power ISA name for the same opcode.
            m => m,
        };
        let got = vle
            .decode(word, 0)
            .map(|op| (op.def.mnemonic, op.def.width));
        let width = if r[0].len() == 4 { 16 } else { 32 };
        if got != Ok((expected, width)) {
            wrong.push(format!("{r:?}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
