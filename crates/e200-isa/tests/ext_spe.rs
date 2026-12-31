//! SPE 1.1 semantics. Verifies ISA-025, CPU-013, IMPL-006.
//!
//! Expected values are worked by hand from e200z4RM Rev. 0, section 7.7.
mod ext_support;
use e200_isa::exec::ext::prim::spefscr as sc;
use e200_isa::*;
use ext_support::*;

const OV_HIGH: u32 = sc::OVH | sc::SOVH;
const OV_LOW: u32 = sc::OV | sc::SOV;

/// Runs a form with r4 = a, r5 = b and the given accumulator. rD is r3.
fn exec(mnemonic: &str, fields: &[u32], acc: u64, a: u64, b: u64) -> CpuState {
    let mut c = state(&[(3, 0xDDDD_DDDD_DDDD_DDDD), (4, a), (5, b)]);
    c.acc = acc;
    let w = encode(&format!("spe.{mnemonic}"), fields);
    run(&SPE_CORE, &mut c, &mut Ram::new(), w).unwrap();
    c
}
/// Result without accumulator or overflow side effects.
fn plain(mnemonic: &str, a: u64, b: u64) -> u64 {
    let c = exec(mnemonic, &[3, 4, 5], 9, a, b);
    assert_eq!((c.acc, c.spefscr), (9, 0), "{mnemonic}");
    c.gpr64(3)
}
fn plain1(mnemonic: &str, a: u64) -> u64 {
    exec(mnemonic, &[3, 4], 9, a, 0).gpr64(3)
}

#[test]
fn elementwise_arithmetic_and_logic() {
    let (a, b) = (0xFFFF_FFFF_0000_00F0, 0x0000_0001_0000_000F);
    for (m, v) in [
        ("evaddw", 0x0000_0000_0000_00FF),
        ("evsubfw", 0x0000_0002_FFFF_FF1F),
        ("evand", 0x0000_0001_0000_0000),
        ("evandc", 0xFFFF_FFFE_0000_00F0),
        ("evxor", 0xFFFF_FFFE_0000_00FF),
        ("evor", 0xFFFF_FFFF_0000_00FF),
        ("evnor", 0x0000_0000_FFFF_FF00),
        ("eveqv", 0x0000_0001_FFFF_FF00),
        ("evorc", 0xFFFF_FFFF_FFFF_FFF0),
        ("evnand", 0xFFFF_FFFE_FFFF_FFFF),
        ("evmergehi", 0xFFFF_FFFF_0000_0001),
        ("evmergelo", 0x0000_00F0_0000_000F),
        ("evmergehilo", 0xFFFF_FFFF_0000_000F),
        ("evmergelohi", 0x0000_00F0_0000_0001),
    ] {
        assert_eq!(plain(m, a, b), v, "{m}");
    }
    for (m, a, v) in [
        ("evabs", 0x8000_0000_FFFF_FFFF, 0x8000_0000_0000_0001),
        ("evneg", 0x8000_0000_0000_0001, 0x8000_0000_FFFF_FFFF),
        ("evextsb", 0x0000_0080_FFFF_FF7F, 0xFFFF_FF80_0000_007F),
        ("evextsh", 0x0000_8000_FFFF_7FFF, 0xFFFF_8000_0000_7FFF),
        ("evrndw", 0x0000_8000_0001_7FFF, 0x0001_0000_0001_0000),
        ("evcntlzw", 0x0000_0000_0000_8000, 0x0000_0020_0000_0010),
        ("evcntlsw", 0xFFFF_0000_0000_0000, 0x0000_0010_0000_0020),
    ] {
        assert_eq!(plain1(m, a), v, "{m}");
    }
}

#[test]
fn shifts_and_immediates() {
    let a = 0x8000_0001_8000_0001;
    for (m, b, v) in [
        ("evslw", 0x0000_001F_0000_0020, 0x8000_0000_0000_0000),
        ("evsrwu", 0x0000_001F_0000_0020, 0x0000_0001_0000_0000),
        ("evsrws", 0x0000_001F_0000_003F, 0xFFFF_FFFF_FFFF_FFFF),
        // The shift reads six bits, the rotate five.
        ("evslw", 0x0000_0040_0000_0041, 0x8000_0001_0000_0002),
        ("evrlw", 0x0000_0001_0000_0020, 0x0000_0003_8000_0001),
    ] {
        assert_eq!(plain(m, a, b), v, "{m} {b:#x}");
    }
    let imm = |m: &str, n| exec(m, &[3, 4, n], 0, a, 0).gpr64(3);
    assert_eq!(imm("evslwi", 4), 0x0000_0010_0000_0010);
    assert_eq!(imm("evsrwiu", 31), 0x0000_0001_0000_0001);
    assert_eq!(imm("evsrwis", 31), 0xFFFF_FFFF_FFFF_FFFF);
    assert_eq!(imm("evrlwi", 1), 0x0000_0003_0000_0003);
    let imm_b = |m: &str| exec(m, &[3, 31, 5], 0, 0, 0x0000_0000_FFFF_FFFF).gpr64(3);
    assert_eq!(imm_b("evaddiw"), 0x0000_001F_0000_001E);
    assert_eq!(imm_b("evsubifw"), 0xFFFF_FFE1_FFFF_FFE0);
    assert_eq!(
        exec("evsplati", &[3, 0x1E], 0, 0, 0).gpr64(3),
        0xFFFF_FFFE_FFFF_FFFE
    );
    assert_eq!(
        exec("evsplatfi", &[3, 0x11], 0, 0, 0).gpr64(3),
        0x8800_0000_8800_0000
    );
}

#[test]
fn compares_and_select() {
    let cmp = |m: &str, a, b| exec(m, &[6, 4, 5], 0, a, b).cr_field(6);
    let (a, b) = (0x8000_0000_0000_0005, 0x0000_0001_0000_0005);
    // high || low || either || both
    assert_eq!(cmp("evcmpgtu", a, b), 0b1010);
    assert_eq!(cmp("evcmpgts", a, b), 0);
    assert_eq!(cmp("evcmplts", a, b), 0b1010);
    assert_eq!(cmp("evcmpltu", a, b), 0);
    assert_eq!(cmp("evcmpeq", a, b), 0b0110);
    assert_eq!(cmp("evcmpeq", a, a), 0b1111);
    for (cr, v) in [
        (0x8, 0x1_0000_0004),
        (0x4, 0x3_0000_0002),
        (0xC, 0x1_0000_0002),
    ] {
        let mut c = state(&[(4, 0x1_0000_0002), (5, 0x3_0000_0004)]);
        c.set_cr_field(5, cr);
        let w = encode("spe.evsel", &[3, 4, 5, 5]);
        run(&SPE_CORE, &mut c, &mut Ram::new(), w).unwrap();
        assert_eq!(c.gpr64(3), v);
    }
}

#[test]
fn brinc_clears_bits_outside_the_mask_and_needs_no_msr_spe() {
    let mut c = CpuState::default();
    c.set_gpr64(3, 0x7777_7777_0000_0000);
    c.set_gpr(4, 0xABCD_FFF0);
    c.set_gpr(5, 0x0000_000E);
    let w = encode("spe.brinc", &[3, 4, 5]);
    assert_eq!(run(&SPE_CORE, &mut c, &mut Ram::new(), w), Ok(Flow::Next));
    assert_eq!(c.gpr64(3), 0x7777_7777_ABCD_0008);
}

/// Verifies QUAL-003.
#[test]
fn division_limits() {
    let c = exec(
        "evdivws",
        &[3, 4, 5],
        9,
        0x8000_0000_FFFF_FFF9,
        0xFFFF_FFFF_0000_0002,
    );
    assert_eq!(
        (c.gpr64(3), c.spefscr, c.acc),
        (0x7FFF_FFFF_FFFF_FFFD, OV_HIGH, 9)
    );
    let c = exec("evdivws", &[3, 4, 5], 9, 0xFFFF_FFFF_0000_0000, 0);
    assert_eq!(
        (c.gpr64(3), c.spefscr),
        (0x8000_0000_7FFF_FFFF, OV_HIGH | OV_LOW)
    );
    let c = exec(
        "evdivwu",
        &[3, 4, 5],
        9,
        0x8000_0000_0000_0007,
        0xFFFF_FFFF_0000_0000,
    );
    assert_eq!((c.gpr64(3), c.spefscr), (0x0000_0000_FFFF_FFFF, OV_LOW));
}

/// Verifies CPU-002.
#[test]
fn accumulator_add_and_subtract() {
    let (acc, a) = (0x7FFF_FFFF_0000_0001, 0x0000_0001_0000_0002);
    for (m, v, flags) in [
        ("evaddumiaaw", 0x8000_0000_0000_0003, 0),
        ("evaddsmiaaw", 0x8000_0000_0000_0003, 0),
        ("evaddusiaaw", 0x8000_0000_0000_0003, 0),
        ("evaddssiaaw", 0x7FFF_FFFF_0000_0003, OV_HIGH),
        ("evsubfumiaaw", 0x7FFF_FFFE_FFFF_FFFF, 0),
        ("evsubfsmiaaw", 0x7FFF_FFFE_FFFF_FFFF, 0),
        ("evsubfusiaaw", 0x7FFF_FFFE_0000_0000, OV_LOW),
        ("evsubfssiaaw", 0x7FFF_FFFE_FFFF_FFFF, 0),
        ("evmra", a, 0),
    ] {
        let c = exec(m, &[3, 4], acc, a, 0);
        assert_eq!((c.gpr64(3), c.acc, c.spefscr), (v, v, flags), "{m}");
    }
}

/// Verifies QUAL-003.
#[test]
fn multiply_boundaries() {
    let m1 = 0x8000_0000_8000_0000; // -1.0 in each word and each even halfword
    for (m, acc, v, flags, writes_acc) in [
        (
            "evmhessf",
            0,
            0x7FFF_FFFF_7FFF_FFFF,
            OV_HIGH | OV_LOW,
            false,
        ),
        (
            "evmhessfa",
            0,
            0x7FFF_FFFF_7FFF_FFFF,
            OV_HIGH | OV_LOW,
            true,
        ),
        ("evmhesmf", 0, m1, 0, false),
        ("evmheumi", 0, 0x4000_0000_4000_0000, 0, false),
        ("evmhossf", 0, 0, 0, false),
        // The product saturates, so OV is set although the sum fits.
        (
            "evmhessfaaw",
            0,
            0x7FFF_FFFF_7FFF_FFFF,
            OV_HIGH | OV_LOW,
            true,
        ),
        (
            "evmhessfanw",
            0,
            0x8000_0001_8000_0001,
            OV_HIGH | OV_LOW,
            true,
        ),
        (
            "evmhessiaaw",
            0x4000_0000_3FFF_FFFF,
            0x7FFF_FFFF_7FFF_FFFF,
            OV_HIGH,
            true,
        ),
        ("evmheusianw", 0x4000_0000_3FFF_FFFF, 0, OV_LOW, true),
        ("evmheumianw", 0, 0xC000_0000_C000_0000, 0, true),
        // Guarded forms keep +1.0 and use the low element only.
        ("evmhegsmfaa", 1, 0x8000_0001, 0, true),
        ("evmhegumian", 0, 0xFFFF_FFFF_C000_0000, 0, true),
        (
            "evmwhssf",
            0,
            0x7FFF_FFFF_7FFF_FFFF,
            OV_HIGH | OV_LOW,
            false,
        ),
        ("evmwhsmf", 0, m1, 0, false),
        ("evmwhumia", 0, 0x4000_0000_4000_0000, 0, true),
        ("evmwlumi", 0, 0, 0, false),
        ("evmwssf", 0, 0x7FFF_FFFF_FFFF_FFFF, OV_LOW, false),
        ("evmwsmf", 0, 0x8000_0000_0000_0000, 0, false),
        ("evmwsmi", 0, 0x4000_0000_0000_0000, 0, false),
        ("evmwssfaa", 1, 0x7FFF_FFFF_FFFF_FFFF, OV_LOW, true),
        ("evmwssfan", 1 << 63, 1 << 63, OV_LOW, true),
        ("evmwumian", 0, 0xC000_0000_0000_0000, 0, true),
    ] {
        let c = exec(m, &[3, 4, 5], acc, m1, m1);
        assert_eq!(format!("{:016x}", c.gpr64(3)), format!("{v:016x}"), "{m}");
        assert_eq!(
            (c.acc, c.spefscr),
            (if writes_acc { v } else { acc }, flags),
            "{m}"
        );
    }
    // Low halves of word products: -1 * 2 in the high element, 3 * 0x80000000 in the low one.
    let c = exec(
        "evmwlssiaaw",
        &[3, 4, 5],
        0x8000_0001_8000_0000,
        0xFFFF_FFFF_0000_0003,
        0x2_8000_0000,
    );
    assert_eq!(
        (c.gpr64(3), c.spefscr),
        (0x8000_0000_8000_0000, OV_HIGH | OV_LOW)
    );
}

/// Computes a multiply from its name alone: rD, whether ACC is written, and the overflow bits
/// (high, low) of the saturating forms.
fn by_name(m: &str, acc: u64, a: u64, b: u64) -> (u64, bool, Option<(bool, bool)>) {
    let s = m.strip_prefix("evm").unwrap();
    let word = s.starts_with('w');
    let s = &s[1..];
    let mut take = {
        let mut s = s;
        move |options: &[&'static str]| {
            let hit = options
                .iter()
                .find(|o| s.starts_with(**o))
                .copied()
                .unwrap_or("");
            s = &s[hit.len()..];
            hit
        }
    };
    let part = take(if word {
        &["h", "l"]
    } else {
        &["eg", "og", "e", "o"]
    });
    let ty = take(&["umi", "usi", "smi", "ssi", "smf", "ssf"]);
    let acc_kind = take(&["aa", "an", "a"]);
    let (unsigned, saturates, frac) = (ty.starts_with('u'), &ty[1..2] == "s", ty.ends_with('f'));
    let extend = |v: u64, bits: u32| {
        let v = i128::from(v & (u64::MAX >> (64 - bits)));
        if !unsigned && v >> (bits - 1) != 0 {
            v - (1 << bits)
        } else {
            v
        }
    };
    let clamp = |v: i128, bits: u32| {
        let (min, max) = if unsigned {
            (0, (1 << bits) - 1)
        } else {
            (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
        };
        (v.clamp(min, max), v < min || v > max)
    };
    let mul = |shift: u32, bits: u32| {
        extend(a >> shift, bits) * extend(b >> shift, bits) * if frac { 2 } else { 1 }
    };
    // Element list: (shift of the element, width, exact product).
    let elements = match (word, part) {
        (false, "eg") => vec![(0, 64, mul(16, 16))],
        (false, "og") => vec![(0, 64, mul(0, 16))],
        (false, "e") => vec![(32, 32, mul(48, 16)), (0, 32, mul(16, 16))],
        (false, _) => vec![(32, 32, mul(32, 16)), (0, 32, mul(0, 16))],
        (true, "h") => vec![(32, 32, mul(32, 32) >> 32), (0, 32, mul(0, 32) >> 32)],
        (true, "l") => {
            let low = |p: i128| extend(p as u64, 32);
            vec![(32, 32, low(mul(32, 32))), (0, 32, low(mul(0, 32)))]
        }
        _ => vec![(0, 64, mul(0, 32))],
    };
    let (mut out, mut flags) = (0u64, vec![]);
    for (shift, bits, p) in elements {
        let (p, over) = if saturates && frac {
            clamp(p, bits)
        } else {
            (p, false)
        };
        let old = extend(acc >> shift, bits);
        let v = match acc_kind {
            "aa" => old + p,
            "an" => old - p,
            _ => p,
        };
        let (v, over2) = if saturates {
            clamp(v, bits)
        } else {
            (v, false)
        };
        flags.push(over || over2);
        out |= (v as u64 & (u64::MAX >> (64 - bits))) << shift;
    }
    let high = flags.len() == 2 && flags[0];
    (
        out,
        !acc_kind.is_empty(),
        saturates.then_some((high, *flags.last().unwrap())),
    )
}

/// Every multiply does what its name says. The model reads only the name.
#[test]
fn multiplies_match_their_names() {
    let mut r = Rng(20);
    let mut n = 0;
    for d in INSNS
        .iter()
        .filter(|d| d.timing == "spe_mul" && d.handler.is_some())
    {
        for _ in 0..500 {
            let (acc, a, b) = (r.lanes(), r.lanes(), r.lanes());
            let c = exec(d.mnemonic, &[3, 4, 5], acc, a, b);
            let (v, writes, ov) = by_name(d.mnemonic, acc, a, b);
            let context = format!("{} acc={acc:016x} {a:016x} {b:016x}", d.mnemonic);
            assert_eq!(
                format!("{:016x}", c.gpr64(3)),
                format!("{v:016x}"),
                "{context}"
            );
            assert_eq!(c.acc, if writes { v } else { acc }, "{context}");
            let (h, l) = ov.unwrap_or_default();
            let flags = if h { OV_HIGH } else { 0 } | if l { OV_LOW } else { 0 };
            assert_eq!(c.spefscr, flags, "{context}");
        }
        n += 1;
    }
    // Halfword 16, accumulating 24, guarded 12, word high 8, low 10, full 16.
    assert_eq!(n, 86);
}

/// Verifies CPU-002.
#[test]
fn overflow_bits_are_sticky_per_element() {
    let mut c = state(&[(4, 0x0000_0001_0000_0000)]);
    c.acc = 0x7FFF_FFFF_0000_0000;
    let step = |c: &mut CpuState, m: &str| {
        run(
            &SPE_CORE,
            c,
            &mut Ram::new(),
            encode(&format!("spe.{m}"), &[3, 4]),
        )
        .unwrap();
        c.spefscr
    };
    assert_eq!(step(&mut c, "evaddssiaaw"), OV_HIGH);
    // Modulo forms leave the bits. A saturating form without overflow clears OVH and keeps SOVH.
    assert_eq!(step(&mut c, "evaddumiaaw"), OV_HIGH);
    assert_eq!(step(&mut c, "evaddssiaaw"), sc::SOVH);
}

/// The upper element depends on the upper operand elements only, and the lower on the lower.
#[test]
fn elements_are_independent() {
    let mut r = Rng(21);
    let mut n = 0;
    for d in INSNS
        .iter()
        .filter(|d| d.id.starts_with("spe.") && d.handler.is_some())
    {
        let names: Vec<_> = d.fields.iter().map(|f| f.name).collect();
        let m = d.mnemonic;
        let crossing = m.starts_with("evmerge")
            || m == "brinc"
            || m.starts_with("evmheg")
            || m.starts_with("evmhog")
            || m.starts_with("evmws")
            || m.starts_with("evmwu");
        if crossing || !d.timing.starts_with("spe_") || names != ["rd", "ra", "rb"] {
            continue;
        }
        if ["spe_load", "spe_store"].contains(&d.timing) {
            continue;
        }
        for _ in 0..200 {
            let [acc, a, b] = [r.lanes(), r.lanes(), r.lanes()];
            let [acc2, a2, b2] = [r.lanes(), r.lanes(), r.lanes()];
            let v = exec(m, &[3, 4, 5], acc, a, b).gpr64(3);
            for keep in [0xFFFF_FFFF_0000_0000, 0x0000_0000_FFFF_FFFF] {
                let mix = |x: u64, y: u64| x & keep | y & !keep;
                let w = exec(m, &[3, 4, 5], mix(acc, acc2), mix(a, a2), mix(b, b2)).gpr64(3);
                assert_eq!(w & keep, v & keep, "{m}");
            }
            // Swapping all operands swaps the result.
            let s = exec(
                m,
                &[3, 4, 5],
                acc.rotate_left(32),
                a.rotate_left(32),
                b.rotate_left(32),
            );
            assert_eq!(s.gpr64(3), v.rotate_left(32), "{m}");
        }
        n += 1;
    }
    assert!(n > 60, "{n}");
}

#[test]
fn loads_place_and_extend_their_elements() {
    for (m, scale, v) in [
        ("evldd", 8, 0x9011_9213_1415_1617u64),
        ("evldw", 8, 0x9011_9213_1415_1617),
        ("evldh", 8, 0x9011_9213_1415_1617),
        ("evlhhesplat", 2, 0x9011_0000_9011_0000),
        ("evlhhousplat", 2, 0x0000_9011_0000_9011),
        ("evlhhossplat", 2, 0xFFFF_9011_FFFF_9011),
        ("evlwhe", 4, 0x9011_0000_9213_0000),
        ("evlwhou", 4, 0x0000_9011_0000_9213),
        ("evlwhos", 4, 0xFFFF_9011_FFFF_9213),
        ("evlwhsplat", 4, 0x9011_9011_9213_9213),
        ("evlwwsplat", 4, 0x9011_9213_9011_9213),
    ] {
        for (suffix, third) in [("", 16 / scale), ("x", 5)] {
            let mut c = state(&[(4, BASE.into()), (5, 16)]);
            let mut ram = Ram::new();
            (ram.bytes[16], ram.bytes[18]) = (0x90, 0x92);
            let w = encode(&format!("spe.{m}{suffix}"), &[3, 4, third]);
            run(&SPE_CORE, &mut c, &mut ram, w).unwrap();
            assert_eq!(c.gpr64(3), v, "{m}{suffix}");
            assert_eq!(ram.log, [(BASE + 16, scale, false)], "{m}{suffix}");
        }
    }
}

#[test]
fn stores_pick_their_elements() {
    for (m, bytes) in [
        (
            "evstdd",
            &[0x11u8, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88][..],
        ),
        ("evstdw", &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]),
        ("evstdh", &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]),
        ("evstwhe", &[0x11, 0x22, 0x55, 0x66]),
        ("evstwho", &[0x33, 0x44, 0x77, 0x88]),
        ("evstwwe", &[0x11, 0x22, 0x33, 0x44]),
        ("evstwwo", &[0x55, 0x66, 0x77, 0x88]),
    ] {
        let n = bytes.len();
        for (suffix, third) in [("", 1), ("x", 5)] {
            let mut c = state(&[(3, 0x1122_3344_5566_7788), (4, BASE.into()), (5, n as u64)]);
            let mut ram = Ram::new();
            let w = encode(&format!("spe.{m}{suffix}"), &[3, 4, third]);
            run(&SPE_CORE, &mut c, &mut ram, w).unwrap();
            assert_eq!(&ram.bytes[n..2 * n], bytes, "{m}{suffix}");
            assert_eq!(ram.bytes[2 * n], 2 * n as u8, "{m}{suffix} wrote too much");
        }
    }
}

#[test]
fn unavailable_precedes_alignment_and_faults_keep_registers() {
    let load = encode("spe.evlddx", &[3, 4, 5]);
    let store = encode("spe.evstdhx", &[3, 4, 5]);
    for (word, is_store) in [(load, false), (store, true)] {
        let mut c = state(&[(3, 7), (4, BASE.into()), (5, 2)]);
        c.msr = 0;
        let mut ram = Ram::new();
        assert_eq!(
            run(&SPE_CORE, &mut c, &mut ram, word),
            Err(Exception::SpeUnavailable)
        );
        c.msr = msr::SPE;
        let want = Exception::Alignment {
            ea: BASE + 2,
            store: is_store,
        };
        assert_eq!(run(&SPE_CORE, &mut c, &mut ram, word), Err(want));
        assert_eq!(ram.log, []);
        // Word alignment is enough for a doubleword.
        c.set_gpr(5, 4);
        assert_eq!(run(&SPE_CORE, &mut c, &mut ram, word), Ok(Flow::Next));
        c.set_gpr64(3, 7);
        c.set_gpr(5, 0x4000);
        assert!(run(&SPE_CORE, &mut c, &mut ram, word).is_err());
        assert_eq!(c.gpr64(3), 7);
    }
}

#[test]
fn every_form_but_brinc_needs_msr_spe() {
    let mut n = 0;
    for d in INSNS
        .iter()
        .filter(|d| d.id.starts_with("spe.") && d.handler.is_some())
    {
        let mut c = CpuState::default();
        c.acc = 5;
        let before = c.clone();
        let w = encode(d.id, &[2, 4, 4, 1][..d.fields.len()]);
        let r = run(&SPE_CORE, &mut c, &mut Ram::new(), w);
        if d.mnemonic == "brinc" {
            assert_eq!(r, Ok(Flow::Next));
        } else {
            assert_eq!((r, c), (Err(Exception::SpeUnavailable), before), "{}", d.id);
        }
        n += 1;
    }
    assert_eq!(n, 173);
}

/// No manual describes these two entries of the opcode tables, so they stop the run.
#[test]
fn undescribed_forms_stop_as_unimplemented() {
    for id in ["spe.evmwhusiaaw", "spe.evmwhusianw"] {
        let word = encode(id, &[3, 4, 5]);
        let r = Decoder::new(&SPE_CORE, true).decode(word, 0).unwrap_err();
        assert_eq!(r, DecodeError::Unimplemented { id, word });
    }
}
