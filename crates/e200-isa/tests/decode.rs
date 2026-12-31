//! Verifies ISA-005, ISA-007, CPU-006, CPU-007.
mod common;

use e200_isa::{CoreProfile, CpuState, DecodeError, Decoder, INSNS, PROFILES, disassemble};

#[test]
fn se_add_maps_four_bit_registers() {
    let d = Decoder::new(CoreProfile::by_name("e200z4251n3").unwrap(), true);
    // se_add r31, r3: opcode 0x04, RY=3, RX=15.
    let op = d.decode(0x043F, 0x100).unwrap();
    assert_eq!(
        (op.def.mnemonic, &op.args[..3], op.next_pc()),
        ("se_add", &[31, 31, 3][..], 0x102)
    );
}

#[test]
fn unmatched_words_are_illegal() {
    let d = Decoder::new(CoreProfile::by_name("e200z4251n3").unwrap(), true);
    // VLEPEM Table B-3 assigns nothing between se_slw (42) and se_or (44), and no
    // extended opcode 1 under primary opcode 31.
    let illegal = |word, width| DecodeError::Illegal { word, width };
    assert_eq!(d.decode(0x4300, 0).unwrap_err(), illegal(0x4300, 16));
    assert_eq!(
        d.decode(0x7C00_0002, 0).unwrap_err(),
        illegal(0x7C00_0002, 32)
    );
}

/// Two forms that one core can see in one mode must not match the same word at equal priority.
#[test]
fn no_ambiguous_forms_on_any_profile() {
    let mut clashes = vec![];
    for p in PROFILES.iter().chain([common::everything()]) {
        for vle in [false, true] {
            let live: Vec<_> = INSNS
                .iter()
                .filter(|d| {
                    (if vle { d.vle } else { d.booke }) && d.requires.iter().all(|f| p.has(*f))
                })
                .collect();
            for (i, a) in live.iter().enumerate() {
                for b in &live[i + 1..] {
                    let both = a.mask & b.mask;
                    if a.width == b.width
                        && a.priority == b.priority
                        && a.value & both == b.value & both
                    {
                        clashes.push(format!("{} vle={vle}: {} / {}", p.name, a.id, b.id));
                    }
                }
            }
        }
    }
    assert!(clashes.is_empty(), "{clashes:#?}");
}

/// Reserved bits are either checked or listed as ignored, so no form silently accepts others.
/// Verifies ISA-003.
#[test]
fn every_bit_of_a_base_form_is_accounted_for() {
    for d in INSNS.iter().filter(|d| common::is_base(d)) {
        let mut known = d.mask | d.reserved;
        for (lsb, width) in d.fields.iter().flat_map(|f| f.parts) {
            known |= (u32::MAX >> (32 - width)) << lsb;
        }
        assert_eq!(known, u32::MAX >> (32 - d.width), "{}", d.id);
    }
}

/// The lookup tables pick the form that a search through the whole inventory picks.
#[test]
fn tables_agree_with_a_linear_search() {
    let mut random = common::Random(0x2545_F491);
    let mut profiles: Vec<&CoreProfile> = PROFILES.iter().collect();
    profiles.push(common::everything());
    for p in profiles {
        for vle in [false, true] {
            let live: Vec<_> = INSNS
                .iter()
                .filter(|d| if vle { d.vle } else { d.booke })
                .filter(|d| d.requires.iter().all(|f| p.has(*f)))
                .collect();
            let decoder = Decoder::new(p, vle);
            for i in 0..60_000usize {
                // Half of the words are near a real form.
                let near = live[i % live.len()];
                let mut word = random.next();
                let halfword = if i % 2 == 0 {
                    word = near.value | word & !near.mask;
                    near.width == 16
                } else {
                    vle && Decoder::vle_length((word >> 16) as u16) == 2
                };
                if halfword {
                    word &= 0xFFFF;
                }
                let expected = live
                    .iter()
                    .filter(|d| (d.width == 16) == halfword && word & d.mask == d.value)
                    .max_by_key(|d| d.priority)
                    .map(|d| d.id);
                let got = match decoder.decode(word, 0) {
                    Ok(op) => Some(op.def.id),
                    Err(DecodeError::Unimplemented { id, .. }) => Some(id),
                    Err(DecodeError::Illegal { .. }) => None,
                };
                assert_eq!(got, expected, "{} vle={vle} {word:08x}", p.name);
            }
        }
    }
}

/// Verifies ISA-029: no guest word panics the decoder, the disassembler or a handler.
#[test]
fn arbitrary_words_do_not_panic() {
    let mut random = common::Random(0x9E37_79B9);
    let everything = common::everything();
    let decoders = [false, true].map(|vle| Decoder::new(everything, vle));
    let mut cpu = CpuState::default();
    let mut env = common::Env::default();
    let mut decoded = 0;
    for i in 0..2_000_000usize {
        let near = &INSNS[i % INSNS.len()];
        let word = match i % 3 {
            0 => random.next(),
            1 => near.value | random.next() & !near.mask & (u32::MAX >> (32 - near.width)),
            _ => random.next() & 0xFFFF,
        };
        cpu.set_gpr(random.next() % 32, random.next());
        cpu.msr = random.next();
        for d in &decoders {
            if let Ok(op) = d.decode(word, random.next()) {
                decoded += 1;
                assert!(!disassemble(&op).contains('?'), "{}", op.def.id);
                let _ = op.execute(&mut cpu, &mut env);
            }
        }
    }
    assert!(decoded > 1_000_000);
}
