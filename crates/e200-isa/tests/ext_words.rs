//! Encoding cross-checks against two assemblers. Verifies ISA-025, ISA-027, ISA-028, ISA-007.
mod ext_support;
use e200_isa::*;
use ext_support::*;

fn numbers(s: &str) -> Vec<u32> {
    s.split([' ', ',', '(', ')'])
        .filter_map(|t| t.parse::<i32>().ok())
        .map(|v| v as u32)
        .collect()
}

/// Each assembled word decodes to the form named in its source text, with the same operands.
#[test]
fn assembler_words_decode_to_their_source() {
    let mut n = 0;
    for line in include_str!("ext_words.txt")
        .lines()
        .filter(|l| !l.starts_with('#'))
    {
        let (word, text) = line.split_once(": ").unwrap();
        let word = u32::from_str_radix(word, 16).unwrap();
        let (mnemonic, operands) = text.split_once(' ').unwrap();
        let core = if mnemonic.starts_with('z') {
            &LSP_CORE
        } else {
            &SPE_CORE
        };
        let hits: Vec<_> = INSNS
            .iter()
            .filter(|d| {
                d.vle
                    && d.width == 32
                    && d.requires.iter().all(|f| core.has(*f))
                    && word & d.mask == d.value
            })
            .collect();
        assert_eq!(hits.len(), 1, "{line}");
        let d = hits[0];
        assert_eq!(d.mnemonic, mnemonic, "{line}");
        // The order of the operands in the text is the order of the names in the syntax.
        let unscaled = d.syntax.contains('(') && !operands.contains('(');
        let mut got: Vec<_> = d
            .syntax
            .split('{')
            .skip(1)
            .map(|p| {
                let name = p.split('}').next().unwrap();
                let f = d.fields.iter().find(|f| f.name == name).unwrap();
                f.extract(word) >> if unscaled { f.shift } else { 0 }
            })
            .collect();
        if unscaled {
            got.swap(1, 2);
        }
        assert_eq!(got, numbers(operands), "{line}");
        n += 1;
    }
    assert_eq!(n, 928);
}

/// The shipped profiles do not cover SPE, so the test profiles repeat the ambiguity check. Book E
/// and VLE encodings never share a mode.
#[test]
fn no_ambiguous_forms_on_extension_profiles() {
    for core in ALL {
        for vle in [false, true] {
            let live: Vec<_> = INSNS
                .iter()
                .filter(|d| if vle { d.vle } else { d.booke })
                .filter(|d| d.requires.iter().all(|f| core.has(*f)))
                .collect();
            for (i, a) in live.iter().enumerate() {
                for b in &live[i + 1..] {
                    let both = a.mask & b.mask;
                    assert!(
                        a.width != b.width
                            || a.priority != b.priority
                            || a.value & both != b.value & both,
                        "{} vle={vle}: {} / {}",
                        core.name,
                        a.id,
                        b.id
                    );
                }
            }
        }
    }
}

/// Every form keeps its operand fields clear of the bits that select it.
/// Verifies ISA-003.
#[test]
fn operand_fields_do_not_overlap_opcode_bits() {
    let ours = ["lsp.", "spe.", "efpu."];
    for d in INSNS
        .iter()
        .filter(|d| ours.iter().any(|p| d.id.starts_with(p)))
    {
        let mut used = 0u32;
        for &(sh, len) in d.fields.iter().flat_map(|f| f.parts) {
            let bits = ((1 << len) - 1) << sh;
            assert_eq!(used & bits, 0, "{}", d.id);
            used |= bits;
        }
        // The mask may pin operand bits to exclude illegal operands, and only to zero.
        let pinned = used & d.mask;
        let named = d.id.starts_with("lsp.zxtrw");
        assert!(named || d.value & pinned == 0, "{}", d.id);
        assert_eq!(used | d.mask, u32::MAX, "{}: bits nobody reads", d.id);
    }
}

#[test]
fn nonzero_reserved_fields_and_odd_pairs_are_illegal() {
    let illegal = |core, w| {
        matches!(
            Decoder::new(core, true).decode(w, 0),
            Err(DecodeError::Illegal { .. })
        )
    };
    // evabs has a reserved rB field, evcmpeq reserves bits 9 and 10.
    assert!(illegal(&SPE_CORE, encode("spe.evabs", &[3, 4]) | 1 << 11));
    assert!(illegal(
        &SPE_CORE,
        encode("spe.evcmpeq", &[1, 4, 5]) | 1 << 21
    ));
    // zaddd needs an even rD. zvslhi takes shifts up to 15.
    assert!(illegal(&LSP_CORE, encode("lsp.zaddd", &[3, 4, 5])));
    assert!(illegal(&LSP_CORE, encode("lsp.zvslhi", &[3, 4, 16])));
}

/// ISA-026: SPE2 opcodes are not in the manuals, so SPE2 words stop the run.
#[test]
fn spe2_words_stop_as_unimplemented() {
    // evabsb r3,r4 as GNU as emits it with -mspe2.
    let w = 0x1064_1208;
    assert_eq!(
        Decoder::new(&SPE2_CORE, true).decode(w, 0).unwrap_err(),
        DecodeError::Unimplemented {
            id: "spe2.undocumented",
            word: w
        }
    );
}

/// Any operand fields and any register state give a result or an exception, never a panic, and
/// a failed form other than a round interrupt leaves the registers alone.
#[test]
fn random_operands_never_panic() {
    let mut r = Rng(30);
    let ours = ["lsp.", "spe.", "efpu."];
    for d in INSNS
        .iter()
        .filter(|d| ours.iter().any(|p| d.id.starts_with(p)))
    {
        let core = ALL
            .iter()
            .find(|c| d.requires.iter().all(|f| c.has(*f)))
            .unwrap();
        for _ in 0..200 {
            let word = d.value | r.raw() as u32 & !d.mask;
            let mut c = CpuState::default();
            for g in 0..32 {
                // Half of the registers point into the test memory.
                let v = r.lanes();
                c.set_gpr64(
                    g,
                    if v & 2 != 0 {
                        u64::from(BASE) + v % 64
                    } else {
                        v
                    },
                );
            }
            c.acc = r.lanes();
            c.spefscr = r.raw() as u32;
            c.cr = r.raw() as u32;
            c.msr = if r.raw() & 7 == 0 { 0 } else { msr::SPE };
            let before = c.clone();
            if d.handler.is_none() {
                continue;
            }
            match run(core, &mut c, &mut Ram::new(), word) {
                Ok(_) | Err(Exception::EfpRound) => {}
                Err(_) => {
                    c.spefscr = before.spefscr;
                    assert_eq!(c, before, "{} {word:08x}", d.id);
                }
            }
        }
    }
}
