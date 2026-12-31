//! Embedded floating point. Verifies ISA-027, CPU-015, IMPL-006.
//!
//! Expected values are worked by hand from e200z4RM Rev. 0, tables 6-2 to 6-12, except where a
//! test compares against host arithmetic on inputs for which both must agree.
mod ext_support;
use e200_isa::exec::ext::fp::{self, Elem, Round};
use e200_isa::exec::ext::prim::spefscr as sc;
use e200_isa::*;
use ext_support::*;

const ONE: u32 = 0x3F80_0000;
const TWO: u32 = 0x4000_0000;
const NEG: u32 = 0x8000_0000;
const INF: u32 = 0x7F80_0000;
const NAN: u32 = 0x7FC0_0000;
const DENORM: u32 = 0x0000_0001;
const MIN: u32 = 0x0080_0000;
const PMAX: u32 = 0x7F7F_FFFF;
const NMAX: u32 = 0xFF7F_FFFF;
const MODES: [Round; 4] = [Round::Nearest, Round::Zero, Round::Up, Round::Down];
use Round::*;

fn flags(e: Elem) -> String {
    let mut s = String::new();
    for (f, c) in [
        (e.inv, 'I'),
        (e.dbz, 'Z'),
        (e.unf, 'U'),
        (e.ovf, 'O'),
        (e.fg, 'g'),
        (e.fx, 'x'),
    ] {
        if f {
            s.push(c);
        }
    }
    s
}
#[track_caller]
fn is(e: Elem, val: u32, f: &str) {
    assert_eq!(
        (format!("{:08x}", e.val), flags(e)),
        (format!("{val:08x}"), f.to_string())
    );
}

/// Verifies CPU-012.
#[test]
fn add_rounds_and_reports_guard_and_sticky() {
    is(fp::add(ONE, ONE, Nearest), TWO, "");
    // 1 + 2^-24 is a tie: the even neighbor is 1.
    is(fp::add(ONE, 0x3380_0000, Nearest), ONE, "g");
    is(fp::add(ONE, 0x3380_0000, Up), ONE + 1, "g");
    is(fp::add(ONE, 0x3380_0000, Down), ONE, "g");
    // 1 + 3 * 2^-25 is above the tie.
    is(fp::add(ONE, 0x33C0_0000, Nearest), ONE + 1, "gx");
    // The operand is far below the last bit.
    is(fp::add(ONE, MIN, Up), ONE + 1, "x");
    is(fp::sub(ONE, MIN, Zero), ONE - 1, "gx");
    is(fp::sub(ONE, MIN, Nearest), ONE, "gx");
    is(fp::add(ONE | NEG, MIN | NEG, Down), (ONE | NEG) + 1, "x");
}

/// Verifies CPU-012.
#[test]
fn add_zero_signs() {
    is(fp::add(0, NEG, Nearest), 0, "");
    is(fp::add(0, NEG, Down), NEG, "");
    is(fp::add(NEG, NEG, Up), NEG, "");
    is(fp::sub(ONE, ONE, Nearest), 0, "");
    is(fp::sub(ONE, ONE, Down), NEG, "");
}

/// Verifies CPU-012.
#[test]
fn special_operands_saturate_instead_of_propagating() {
    is(fp::add(INF, NAN | NEG, Nearest), PMAX, "I");
    is(fp::add(ONE, NAN | NEG, Nearest), NMAX, "I");
    is(fp::sub(ONE, INF, Nearest), NMAX, "I");
    is(fp::add(ONE, DENORM, Nearest), ONE, "I");
    is(fp::mul(INF, NEG, Nearest), NEG, "I");
    is(fp::mul(INF, ONE | NEG, Nearest), NMAX, "I");
    is(fp::mul(DENORM, ONE, Nearest), 0, "I");
    is(fp::div(ONE, INF, Nearest), 0, "I");
    is(fp::div(ONE | NEG, 0, Nearest), NMAX, "Z");
    is(fp::div(0, 0, Nearest), PMAX, "I");
    is(fp::div(ONE, DENORM, Nearest), PMAX, "I");
    is(fp::div(DENORM, ONE, Nearest), 0, "I");
}

/// Verifies CPU-012.
#[test]
fn overflow_and_underflow_never_leave_the_normal_range() {
    for m in MODES {
        is(fp::add(PMAX, PMAX, m), PMAX, "O");
        is(fp::mul(NMAX, TWO, m), NMAX, "O");
        is(fp::mul(MIN, 0x3F00_0000, m), 0, "U");
        is(fp::mul(MIN | NEG, 0x3F00_0000, m), NEG, "U");
        // MIN - 1.5 * MIN: the sign of an underflowed sum depends on the mode only.
        is(
            fp::sub(MIN, 0x00C0_0000, m),
            if m == Down { NEG } else { 0 },
            "U",
        );
    }
    // Half a unit above the largest number overflows only when it rounds up.
    is(fp::add(PMAX, 0x7300_0000, Nearest), PMAX, "O");
    is(fp::add(PMAX, 0x7300_0000, Zero), PMAX, "g");
}

/// A product just below the smallest normal number underflows only if it does not round up.
/// Verifies CPU-012.
#[test]
fn underflow_is_detected_after_rounding() {
    // (1 + 2^-23) * (1 - 2^-23) * 2^-126 = (1 - 2^-46) * 2^-126.
    is(fp::mul(MIN + 1, ONE - 2, Nearest), MIN, "gx");
    is(fp::mul(MIN + 1, ONE - 2, Up), MIN, "gx");
    is(fp::mul(MIN + 1, ONE - 2, Zero), 0, "U");
    // (1 - 2^-24) * 2^-126 has 24 significant bits, so nothing rounds it up.
    is(fp::mul(MIN, ONE - 1, Up), 0, "U");
}

/// Verifies CPU-012.
#[test]
fn division_and_square_root() {
    is(fp::div(ONE, 0x4040_0000, Nearest), 0x3EAA_AAAB, "gx");
    is(fp::div(ONE, 0x4040_0000, Zero), 0x3EAA_AAAA, "gx");
    is(fp::sqrt(TWO, Nearest), 0x3FB5_04F3, "x");
    is(fp::sqrt(0x4080_0000, Nearest), TWO, "");
    is(fp::sqrt(MIN, Nearest), 0x2000_0000, "");
    is(fp::sqrt(NEG, Nearest), NEG, "");
    is(fp::sqrt(NEG | DENORM, Nearest), NEG, "I");
    is(fp::sqrt(ONE | NEG, Nearest), NEG, "I");
    is(fp::sqrt(INF, Nearest), PMAX, "I");
    is(fp::sqrt(NAN | NEG, Nearest), NEG, "I");
}

#[test]
fn fused_forms_round_once_and_then_negate() {
    // (1 + 2^-23)^2 - (1 + 2^-22) = 2^-46, lost by a separately rounded product.
    let a = ONE + 1;
    is(
        fp::madd(a, a, ONE + 2, true, false, Nearest),
        0x2880_0000,
        "",
    );
    is(
        fp::madd(a, a, ONE + 2, true, true, Nearest),
        0xA880_0000,
        "",
    );
    is(fp::madd(ONE, ONE, ONE, false, true, Nearest), TWO | NEG, "");
    // Table 6-3 notes 1 and 3: signs of zero results.
    is(fp::madd(0, ONE, NEG, false, false, Nearest), 0, "");
    is(fp::madd(0, ONE, NEG, false, false, Down), NEG, "");
    is(fp::madd(0, ONE, NEG, false, true, Nearest), NEG, "");
    is(fp::madd(0, ONE, NEG, false, true, Down), 0, "");
}

/// Verifies CPU-012.
#[test]
fn fused_forms_with_special_operands() {
    // A zero factor wins over NaN. Then an invalid product wins over the addend.
    is(fp::madd(0, NAN, TWO, false, false, Nearest), TWO, "I");
    is(
        fp::madd(INF, ONE | NEG, NAN, false, false, Nearest),
        NMAX,
        "I",
    );
    is(fp::madd(INF, ONE, NAN, false, true, Nearest), NMAX, "I");
    is(fp::madd(ONE, ONE, INF, true, false, Nearest), NMAX, "I");
    is(fp::madd(ONE, ONE, INF, true, true, Nearest), PMAX, "I");
    is(fp::madd(ONE, ONE, DENORM, false, false, Nearest), ONE, "I");
    is(
        fp::madd(PMAX, TWO, DENORM, false, false, Nearest),
        PMAX,
        "IO",
    );
}

#[test]
fn min_max_table() {
    is(fp::min_max(0, NEG, true), 0, "");
    is(fp::min_max(0, NEG, false), NEG, "");
    is(fp::min_max(NAN, ONE, true), ONE, "I");
    is(fp::min_max(ONE, NAN | NEG, false), ONE, "I");
    is(fp::min_max(NAN, NAN | NEG, true), PMAX, "I");
    is(fp::min_max(INF, ONE, true), PMAX, "I");
    is(fp::min_max(INF, ONE, false), ONE, "I");
    is(fp::min_max(ONE, DENORM, false), 0, "I");
    is(fp::min_max(ONE | NEG, TWO | NEG, true), ONE | NEG, "");
}

/// Verifies CPU-012.
#[test]
fn conversions_to_integers() {
    let half = 0x3F00_0000;
    is(fp::to_int(half, true, false, Nearest), 0, "g");
    is(fp::to_int(0x3FC0_0000, true, false, Nearest), 2, "g");
    is(
        fp::to_int(0xBFC0_0000, true, false, Down),
        -2i32 as u32,
        "g",
    );
    is(
        fp::to_int(0xBFC0_0000, true, false, Zero),
        -1i32 as u32,
        "g",
    );
    is(fp::to_int(MIN, true, false, Up), 1, "x");
    is(fp::to_int(0xCF00_0000, true, false, Nearest), NEG, "");
    is(
        fp::to_int(0x4F00_0000, true, false, Nearest),
        0x7FFF_FFFF,
        "I",
    );
    is(fp::to_int(0xCF00_0001, true, false, Nearest), NEG, "I");
    is(
        fp::to_int(0x4F7F_FFFF, false, false, Nearest),
        0xFFFF_FF00,
        "",
    );
    is(
        fp::to_int(0x4F80_0000, false, false, Nearest),
        0xFFFF_FFFF,
        "I",
    );
    is(fp::to_int(0xBFC0_0000, false, false, Nearest), 0, "");
    is(fp::to_int(INF | NEG, true, false, Nearest), NEG, "I");
    is(fp::to_int(INF | NEG, false, false, Nearest), 0, "I");
    is(fp::to_int(NAN, true, false, Nearest), 0, "I");
    is(fp::to_int(DENORM, true, false, Up), 0, "I");
    // Fractions: 0.5 is 0x40000000 signed and 0x80000000 unsigned. -1.0 is representable.
    is(fp::to_int(half, true, true, Nearest), 0x4000_0000, "");
    is(fp::to_int(half, false, true, Nearest), NEG, "");
    is(fp::to_int(ONE | NEG, true, true, Nearest), NEG, "");
    is(fp::to_int(ONE, true, true, Nearest), 0x7FFF_FFFF, "I");
    is(fp::to_int(ONE, false, true, Nearest), 0xFFFF_FFFF, "I");
}

#[test]
fn conversions_from_integers() {
    is(fp::from_int(0, true, false, Down), 0, "");
    is(
        fp::from_int(-1i32 as u32, true, false, Nearest),
        ONE | NEG,
        "",
    );
    is(fp::from_int(NEG, true, false, Nearest), 0xCF00_0000, "");
    is(
        fp::from_int(0xFFFF_FFFF, false, false, Nearest),
        0x4F80_0000,
        "gx",
    );
    is(
        fp::from_int(0xFFFF_FFFF, false, false, Zero),
        0x4F7F_FFFF,
        "gx",
    );
    is(
        fp::from_int(0x0100_0001, true, false, Nearest),
        0x4B80_0000,
        "g",
    );
    is(fp::from_int(NEG, true, true, Nearest), ONE | NEG, "");
    is(fp::from_int(NEG, false, true, Nearest), 0x3F00_0000, "");
    is(fp::from_int(1, true, true, Nearest), 0x3000_0000, "");
}

/// Verifies CPU-012.
#[test]
fn half_precision() {
    is(fp::from_half(0x3C00), ONE, "");
    is(fp::from_half(0x0400), 0x3880_0000, "");
    is(fp::from_half(0x8001), NEG, "I");
    is(fp::from_half(0xFC00), NMAX, "I");
    is(fp::to_half(ONE, Nearest), 0x3C00, "");
    is(fp::to_half(0x3F80_1000, Nearest), 0x3C00, "g");
    is(fp::to_half(0x3F80_3000, Nearest), 0x3C02, "g");
    is(fp::to_half(0x477F_E000, Nearest), 0x7BFF, "");
    is(fp::to_half(0x477F_F000, Nearest), 0x7BFF, "O");
    is(fp::to_half(0x477F_F000, Zero), 0x7BFF, "g");
    is(fp::to_half(0xB800_0000, Nearest), 0x8000, "U");
    // 2^-14 * (1 - 2^-12) is a tie that rounds up to the smallest normal half.
    is(fp::to_half(0x387F_F000, Nearest), 0x0400, "g");
    is(fp::to_half(0x387F_F000, Zero), 0, "U");
    is(fp::to_half(NAN | NEG, Nearest), 0xFBFF, "I");
    for h in 0..=0xFFFFu32 {
        if (1..31).contains(&(h >> 10 & 31)) {
            is(fp::to_half(fp::from_half(h).val, Down), h, "");
        }
    }
}

/// For normal inputs and results, rounding to nearest is IEEE 754 rounding.
/// Verifies CPU-012.
#[test]
fn nearest_agrees_with_host_arithmetic_on_normal_numbers() {
    let mut r = Rng(1);
    let normal = |v: f32| v.is_normal();
    let mut n = 0;
    for _ in 0..200_000 {
        let v = r.raw();
        // Exponents near each other, so that sums cancel and round often.
        let near = |x: u64| f32::from_bits(x as u32 & 0x87FF_FFFF | 0x3800_0000);
        let (a, b, d) = (near(v), near(v >> 32), near(r.raw()));
        let (x, y, z) = (a.to_bits(), b.to_bits(), d.to_bits());
        for (host, ours) in [
            (a + b, fp::add(x, y, Nearest)),
            (a - b, fp::sub(x, y, Nearest)),
            (a * b, fp::mul(x, y, Nearest)),
            (a / b, fp::div(x, y, Nearest)),
            (a.abs().sqrt(), fp::sqrt(x & !NEG, Nearest)),
            (a.mul_add(b, d), fp::madd(x, y, z, false, false, Nearest)),
            (a.mul_add(b, -d), fp::madd(x, y, z, true, false, Nearest)),
        ] {
            if normal(host) {
                assert_eq!(host.to_bits(), ours.val, "{a:e} {b:e} {d:e}");
                n += 1;
            }
        }
        let i = v as i32;
        assert_eq!(
            (i as f32).to_bits(),
            fp::from_int(i as u32, true, false, Nearest).val
        );
        assert_eq!(
            (i as u32 as f32).to_bits(),
            fp::from_int(i as u32, false, false, Nearest).val
        );
        let f = f32::from_bits(v as u32);
        if normal(f) {
            assert_eq!(f as i32 as u32, fp::to_int(v as u32, true, false, Zero).val);
            assert_eq!(f as u32, fp::to_int(v as u32, false, false, Zero).val);
        }
    }
    assert!(n > 1_000_000);
}

/// The directed modes bracket the exact result, and `trunc` is the round-to-zero result.
/// Verifies CPU-012.
#[test]
fn directed_modes_are_consistent() {
    let mut r = Rng(2);
    for _ in 0..100_000 {
        let (v, w) = (r.raw(), r.raw() as u32);
        let (a, b) = (v as u32, (v >> 32) as u32);
        for f in [
            |a, b, _, m| fp::add(a, b, m),
            |a, b, _, m| fp::mul(a, b, m),
            |a, b, _, m| fp::div(a, b, m),
            |a, b, d, m| fp::madd(a, b, d, false, false, m),
        ] as [fn(u32, u32, u32, Round) -> Elem; 4]
        {
            let [n, z, u, d] = MODES.map(|m| f(a, b, w, m));
            for e in [n, z, u, d] {
                let x = e.val >> 23 & 0xFF;
                assert!(
                    x != 0xFF && (x != 0 || e.val & 0x7F_FFFF == 0),
                    "never special"
                );
            }
            if [n, z, u, d]
                .iter()
                .any(|e| e.inv || e.dbz || e.unf || e.ovf)
            {
                continue;
            }
            assert!(n.val == u.val || n.val == d.val);
            assert_eq!(z.val, if z.val & NEG != 0 { u.val } else { d.val });
            assert_eq!(n.trunc, z.val);
            assert_eq!(
                u.val != d.val,
                n.inexact() || z.val & !NEG == 0 && n.val != d.val
            );
        }
    }
}

fn scalar(cpu: &mut CpuState, id: &str, a: u32, b: u32) -> Result<Flow, Exception> {
    cpu.set_gpr(4, a);
    cpu.set_gpr(5, b);
    run(&LSP_CORE, cpu, &mut Ram::new(), encode(id, &[3, 4, 5]))
}

/// Verifies CPU-002.
#[test]
fn scalar_status_bits_are_sticky_and_clear_the_high_element() {
    let mut c = CpuState::default();
    c.spefscr = sc::FINVH | sc::FGH | sc::FXH | sc::FOVFH | sc::FUNFH | sc::FDBZH | sc::OV;
    // MSR[SPE] is clear: scalar forms do not need it.
    assert_eq!(scalar(&mut c, "efpu.efsdiv", ONE, 0), Ok(Flow::Next));
    assert_eq!((c.gpr(3), c.spefscr), (PMAX, sc::FDBZ | sc::FDBZS | sc::OV));
    scalar(&mut c, "efpu.efsadd", INF, 0).unwrap();
    assert_eq!(c.spefscr, sc::FINV | sc::FINVS | sc::FDBZS | sc::OV);
    scalar(&mut c, "efpu.efsadd", ONE, 0x33C0_0000).unwrap();
    assert_eq!(
        c.spefscr,
        sc::FG | sc::FX | sc::FINXS | sc::FINVS | sc::FDBZS | sc::OV
    );
    scalar(&mut c, "efpu.efsmul", PMAX, PMAX).unwrap();
    assert_eq!(
        c.spefscr & (sc::FOVF | sc::FOVFS | sc::FG),
        sc::FOVF | sc::FOVFS
    );
}

#[test]
fn scalar_result_keeps_the_high_half() {
    let mut c = state(&[(3, 0x1234_5678_0000_0000), (4, ONE.into()), (5, ONE.into())]);
    run(
        &SPE_CORE,
        &mut c,
        &mut Ram::new(),
        encode("efpu.efsadd", &[3, 4, 5]),
    )
    .unwrap();
    assert_eq!(c.gpr64(3), 0x1234_5678_4000_0000);
}

#[test]
fn enabled_data_exceptions_keep_the_destination() {
    for (enable, id, a, b, set) in [
        (sc::FINVE, "efpu.efsadd", NAN, ONE, sc::FINV | sc::FINVS),
        (sc::FDBZE, "efpu.efsdiv", ONE, 0, sc::FDBZ | sc::FDBZS),
        (sc::FOVFE, "efpu.efsmul", PMAX, TWO, sc::FOVF | sc::FOVFS),
        (sc::FUNFE, "efpu.efsmul", MIN, MIN, sc::FUNF | sc::FUNFS),
    ] {
        let mut c = CpuState::default();
        c.set_gpr(3, 0xDEAD_BEEF);
        c.spefscr = enable | sc::FINXE;
        assert_eq!(scalar(&mut c, id, a, b), Err(Exception::EfpData), "{id}");
        assert_eq!(
            (c.gpr(3), c.spefscr),
            (0xDEAD_BEEF, enable | sc::FINXE | set),
            "{id}"
        );
    }
}

/// Verifies CPU-012.
#[test]
fn round_exception_delivers_the_truncated_result() {
    let mut c = CpuState::default();
    c.spefscr = sc::FINXE | 2;
    assert_eq!(
        scalar(&mut c, "efpu.efsadd", ONE, 0x33C0_0000),
        Err(Exception::EfpRound)
    );
    assert_eq!(c.gpr(3), ONE);
    assert_eq!(c.spefscr, sc::FINXE | 2 | sc::FG | sc::FX | sc::FINXS);
    // An exact result takes no interrupt. A disabled overflow does.
    assert_eq!(scalar(&mut c, "efpu.efsadd", ONE, ONE), Ok(Flow::Next));
    assert_eq!(
        scalar(&mut c, "efpu.efsadd", PMAX, PMAX),
        Err(Exception::EfpRound)
    );
}

#[test]
fn comparisons_set_one_defined_bit() {
    let mut c = CpuState::default();
    c.cr = 0xFFFF_FFFF;
    let mut cmp = |id, a, b| {
        c.set_gpr(4, a);
        c.set_gpr(5, b);
        c.spefscr = sc::FG | sc::FINXS;
        run(&LSP_CORE, &mut c, &mut Ram::new(), encode(id, &[2, 4, 5])).unwrap();
        (c.cr_field(2), c.spefscr)
    };
    assert_eq!(cmp("efpu.efscmpgt", ONE, NEG | TWO), (4, sc::FINXS));
    assert_eq!(cmp("efpu.efscmplt", NEG | ONE, NEG | TWO), (0, sc::FINXS));
    assert_eq!(cmp("efpu.efscmpeq", 0, NEG), (4, sc::FINXS));
    assert_eq!(
        cmp("efpu.efscmpgt", NAN, INF),
        (4, sc::FINXS | sc::FINV | sc::FINVS)
    );
    // The test forms leave SPEFSCR alone.
    assert_eq!(cmp("efpu.efststgt", NAN, INF), (4, sc::FG | sc::FINXS));
}

#[test]
fn an_invalid_comparison_with_finve_keeps_cr() {
    let mut c = CpuState::default();
    c.cr = 0x1234_5678;
    c.spefscr = sc::FINVE;
    c.set_gpr(4, NAN);
    let r = run(
        &LSP_CORE,
        &mut c,
        &mut Ram::new(),
        encode("efpu.efscmpeq", &[0, 4, 4]),
    );
    assert_eq!((r, c.cr), (Err(Exception::EfpData), 0x1234_5678));
}

#[test]
fn vector_forms_need_msr_spe() {
    let mut n = 0;
    for d in INSNS
        .iter()
        .filter(|d| d.id.starts_with("efpu.") && d.handler.is_some())
    {
        let mut c = CpuState::default();
        let core = if d.id.ends_with("_eb689") {
            &EB689_CORE
        } else {
            &SPE_CORE
        };
        let r = run(
            core,
            &mut c,
            &mut Ram::new(),
            encode(d.id, &[2, 4, 4][..d.fields.len()]),
        );
        let scalar = d.mnemonic.starts_with("efs") && d.mnemonic != "efscfd";
        assert_eq!(r == Err(Exception::SpeUnavailable), !scalar, "{}", d.id);
        n += 1;
    }
    assert_eq!(n, 110);
    // With MSR[SPE] set, the double-precision forms are unimplemented operations.
    let r = run(
        &SPE_CORE,
        &mut state(&[]),
        &mut Ram::new(),
        encode("efpu.efdadd", &[3, 4, 5]),
    );
    assert_eq!(r, Err(Exception::UnimplementedOperation));
}

fn vector(id: &str, a: (u32, u32), b: (u32, u32)) -> (u32, u32) {
    let j = |(h, l): (u32, u32)| u64::from(h) << 32 | u64::from(l);
    let mut c = state(&[(4, j(a)), (5, j(b))]);
    run(&SPE_CORE, &mut c, &mut Ram::new(), encode(id, &[3, 4, 5])).unwrap();
    let r = c.gpr64(3);
    ((r >> 32) as u32, r as u32)
}

/// With rA = (8, 4) and rB = (2, 1) every sum, difference and product is distinct.
#[test]
fn cross_lane_forms_pick_the_documented_elements() {
    let i = |v: i32| (v as f32).to_bits();
    for (id, h, l) in [
        ("addsub", 10, 3),
        ("subadd", 6, 5),
        ("sum", 12, 3),
        ("diff", 4, 1),
        ("sumdiff", 12, 1),
        ("diffsum", 4, 3),
        ("addx", 6, 9),
        ("subx", 2, 7),
        ("addsubx", 6, 7),
        ("subaddx", 2, 9),
        ("mulx", 8, 8),
        ("mule", 16, 8),
        ("mulo", 8, 4),
    ] {
        let got = vector(&format!("efpu.evfs{id}"), (i(8), i(4)), (i(2), i(1)));
        assert_eq!(got, (i(h), i(l)), "{id}");
    }
}

/// Verifies CPU-002.
#[test]
fn vector_elements_have_their_own_status() {
    let mut c = state(&[(4, u64::from(INF) << 32 | u64::from(ONE)), (5, 0x33C0_0000)]);
    let w = encode("efpu.evfsadd", &[3, 4, 5]);
    run(&SPE_CORE, &mut c, &mut Ram::new(), w).unwrap();
    assert_eq!(c.gpr64(3), u64::from(PMAX) << 32 | u64::from(ONE + 1));
    assert_eq!(
        c.spefscr,
        sc::FINVH | sc::FINVS | sc::FG | sc::FX | sc::FINXS
    );
    // A data exception in one element holds back both and clears guard and sticky.
    c.spefscr = sc::FINVE;
    c.set_gpr64(3, 7);
    assert_eq!(
        run(&SPE_CORE, &mut c, &mut Ram::new(), w),
        Err(Exception::EfpData)
    );
    assert_eq!(
        (c.gpr64(3), c.spefscr),
        (7, sc::FINVE | sc::FINVH | sc::FINVS)
    );
}

/// The low element of a vector form is the scalar form, and the high element is independent.
#[test]
fn vector_lanes_match_the_scalar_form() {
    let mut r = Rng(3);
    for d in INSNS
        .iter()
        .filter(|d| d.id.starts_with("efpu.efs") && !d.id.ends_with("_eb689"))
    {
        let v = format!("efpu.ev{}", &d.id["efpu.e".len()..]);
        if d.fields[0].name != "rd" || d.mnemonic == "efscfd" {
            continue;
        }
        for _ in 0..200 {
            let (a, b, old) = (r.raw(), r.raw(), r.raw());
            let f = &[3, 4, 5][..d.fields.len()];
            let one = |id: &str, sh: u32| {
                let mut c = state(&[(3, old >> sh), (4, a >> sh), (5, b >> sh)]);
                run(&SPE_CORE, &mut c, &mut Ram::new(), encode(id, f)).unwrap();
                c
            };
            let (hi, lo, both) = (one(d.id, 32), one(d.id, 0), one(&v, 0));
            assert_eq!(
                both.gpr64(3),
                u64::from(hi.gpr(3)) << 32 | u64::from(lo.gpr(3)),
                "{v}"
            );
            let low = sc::FG | sc::FX | sc::FINV | sc::FDBZ | sc::FUNF | sc::FOVF;
            assert_eq!(both.spefscr & low, lo.spefscr & low, "{v}");
            assert_eq!(both.spefscr >> 16 & low, hi.spefscr & low, "{v}");
        }
    }
}
