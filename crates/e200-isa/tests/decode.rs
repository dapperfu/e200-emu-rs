//! Verifies ISA-005, ISA-007, CPU-006, CPU-007.
use e200_isa::{CoreProfile, DecodeError, Decoder, INSNS, PROFILES};

#[test]
fn se_add_maps_four_bit_registers() {
    let d = Decoder::new(CoreProfile::by_name("e200z4251n3").unwrap(), true);
    // se_add r31, r3: opcode 0x04, RY=3, RX=15.
    let op = d.decode(0x043F, 0x100).unwrap();
    assert_eq!(
        (op.def.mnemonic, op.args[0], op.args[1], op.next_pc()),
        ("se_add", 31, 3, 0x102)
    );
}

#[test]
fn unmatched_words_are_illegal() {
    let d = Decoder::new(CoreProfile::by_name("e200z4251n3").unwrap(), true);
    // se_illegal is all zeros.
    assert_eq!(
        d.decode(0, 0).unwrap_err(),
        DecodeError::Illegal { word: 0, width: 16 }
    );
}

/// Two forms that one core can see in one mode must not match the same word at equal priority.
#[test]
fn no_ambiguous_forms_on_any_profile() {
    let mut clashes = vec![];
    for p in PROFILES {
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
