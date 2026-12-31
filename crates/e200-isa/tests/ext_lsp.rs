//! LSP semantics. Verifies ISA-028, CPU-013, IMPL-006.
//!
//! Expected values are worked by hand from LSPAPURM Rev. 3, sections 1.6.3 to 1.6.5.
mod ext_support;
use e200_isa::exec::ext::prim::spefscr as sc;
use e200_isa::exec::ext::prim::{self, Ty};
use e200_isa::*;
use ext_support::*;

/// A CPU with r4 = d, r5 = d2, r6 = a, r7 = b. MSR[SPE] stays clear: LSP does not need it.
fn cpu(d: u32, d2: u32, a: u32, b: u32) -> CpuState {
    let mut c = CpuState::default();
    for (r, v) in [(4, d), (5, d2), (6, a), (7, b)] {
        c.set_gpr(r, v);
    }
    c
}
fn exec(c: &mut CpuState, mnemonic: &str, fields: &[u32]) {
    let w = encode(&format!("lsp.{mnemonic}"), fields);
    run(&LSP_CORE, c, &mut Ram::new(), w).unwrap();
}
fn pair(c: &CpuState) -> u64 {
    u64::from(c.gpr(4)) << 32 | u64::from(c.gpr(5))
}
/// rD, and whether OV and SOV were set.
fn word(mnemonic: &str, d: u32, a: u32, b: u32) -> (u32, bool) {
    let mut c = cpu(d, 0, a, b);
    exec(&mut c, mnemonic, &[4, 6, 7]);
    let ov = c.spefscr != 0;
    assert_eq!(c.spefscr, if ov { sc::OV | sc::SOV } else { 0 });
    (c.gpr(4), ov)
}
fn double(mnemonic: &str, d: u64, a: u32, b: u32) -> (u64, bool) {
    let mut c = cpu((d >> 32) as u32, d as u32, a, b);
    exec(&mut c, mnemonic, &[4, 6, 7]);
    (pair(&c), c.spefscr & sc::OV != 0)
}
/// Forms with rA and other fields in place of rB.
fn with(mnemonic: &str, a: u32, fields: &[u32]) -> (u64, bool) {
    let mut c = cpu(0, 0, a, 0);
    exec(&mut c, mnemonic, fields);
    (pair(&c), c.spefscr & sc::OV != 0)
}
fn unary(mnemonic: &str, a: u32) -> (u32, bool) {
    let (v, ov) = with(mnemonic, a, &[4, 6]);
    ((v >> 32) as u32, ov)
}
fn imm(mnemonic: &str, a: u32, uimm: u32) -> (u32, bool) {
    let (v, ov) = with(mnemonic, a, &[4, 6, uimm]);
    ((v >> 32) as u32, ov)
}

/// Verifies QUAL-003.
#[test]
fn primitives_at_their_boundaries() {
    assert_eq!(prim::mul16(0x8000, 0x8000, Ty::Sf), 0x8000_0000);
    assert_eq!(prim::mul16(0x8000, 0x8000, Ty::Ui), 0x4000_0000);
    assert_eq!(prim::mul16(0xFFFF, 0xFFFF, Ty::Sui), -0xFFFF);
    assert_eq!(prim::mul32(0x8000_0000, 0x8000_0000, Ty::Sf), 1 << 63);
    assert_eq!(
        prim::mul32(0xFFFF_FFFF, 0xFFFF_FFFF, Ty::Ui),
        0xFFFF_FFFE_0000_0001
    );
    assert_eq!(prim::sat(0x8000, 16, true), (0x7FFF, true));
    assert_eq!(prim::sat(-0x8000, 16, true), (-0x8000, false));
    assert_eq!(prim::sat(-1, 16, false), (0, true));
    assert_eq!(
        prim::sat(u64::MAX.into(), 64, false),
        (u64::MAX.into(), false)
    );
    assert_eq!(prim::ext(0x1_8000, 16, true), -0x8000);
    assert_eq!(prim::ext(0x1_8000, 16, false), 0x8000);
    assert_eq!(prim::round(0x7FFF, 16), 0);
    assert_eq!(prim::round(0x8000, 16), 0x1_0000);
    assert_eq!(prim::round(-0x8000, 16), 0);
    assert_eq!(prim::cntls32(0), 32);
    assert_eq!(prim::cntls32(0xFFFF_0000), 16);
    // Table 13: 8 halfwords have mask 0x000E. The index order is bit-reversed.
    let mut i = 0u16;
    let mut seen = vec![];
    for _ in 0..8 {
        seen.push(i);
        i = prim::brinc16(i, 0xE) & 0xE;
    }
    assert_eq!((seen, i), (vec![0, 8, 4, 12, 2, 10, 6, 14], 0));
}

#[test]
fn halfword_add_and_subtract() {
    // rA = (0x7000, 0x0001), rB = (0x2000, 0x8000)
    let (a, b) = (0x7000_0001, 0x2000_8000);
    for (m, v, ov) in [
        ("zvaddh", 0x9000_8001, false),
        ("zvaddhss", 0x7FFF_8001, true),
        ("zvaddhus", 0x9000_8001, false),
        ("zvsubfh", 0xB000_7FFF, false),
        ("zvsubfhss", 0xB000_8000, true),
        ("zvsubfhus", 0x0000_7FFF, true),
        ("zvaddsubfh", 0x9000_7FFF, false),
        ("zvaddsubfhss", 0x7FFF_8000, true),
        ("zvsubfaddh", 0xB000_8001, false),
        ("zvaddhx", 0x2001_F000, false),
        ("zvsubfhx", 0x1FFF_1000, false),
        ("zvsubfhxss", 0x1FFF_8000, true),
        ("zvaddsubfhx", 0x2001_1000, false),
        ("zvsubfaddhx", 0x1FFF_F000, false),
        ("zaddhesw", 0x0000_9000, false),
        ("zaddhosw", 0xFFFF_8001, false),
        ("zaddhouw", 0x0000_8001, false),
        ("zsubfhesw", 0xFFFF_B000, false),
        ("zsubfhosw", 0xFFFF_7FFF, false),
        ("zsubfhouw", 0x0000_7FFF, false),
    ] {
        assert_eq!(word(m, 0, a, b), (v, ov), "{m}");
    }
    assert_eq!(imm("zvaddih", 0xFFFF_0001, 31), (0x001E_0020, false));
    assert_eq!(imm("zvsubifh", 0x0000_0020, 31), (0xFFE1_0001, false));
}

#[test]
fn word_and_doubleword_add_and_subtract() {
    assert_eq!(word("zaddwss", 0, 0x7FFF_FFFF, 1), (0x7FFF_FFFF, true));
    assert_eq!(word("zaddwus", 0, 0xFFFF_FFFF, 1), (0xFFFF_FFFF, true));
    assert_eq!(word("zsubfwss", 0, 1, 0x8000_0000), (0x8000_0000, true));
    assert_eq!(word("zsubfwus", 0, 2, 1), (0, true));
    let d = 0x7FFF_FFFF_FFFF_FFFF;
    assert_eq!(double("zaddd", d, 0, 1), (0x8000_0000_0000_0000, false));
    assert_eq!(double("zadddss", d, 0, 1), (d, true));
    assert_eq!(double("zadddus", u64::MAX, 0, 1), (u64::MAX, true));
    assert_eq!(double("zsubfdus", 0, 0, 1), (0, true));
    assert_eq!(double("zsubfdss", 1 << 63, 0, 1), (1 << 63, true));
    // The operand is one 64-bit value: a borrow crosses the registers.
    assert_eq!(double("zsubfd", 1 << 32, 0, 1), (0xFFFF_FFFF, false));
    // The vector forms keep the words apart.
    assert_eq!(double("zvsubfw", 1 << 32, 0, 1), (0x1_FFFF_FFFF, false));
    assert_eq!(double("zvaddwss", d, 1, 1), (0x7FFF_FFFF_0000_0000, true));
    let v = double("zvsubfaddwss", 0x8000_0000_0000_0005, 1, 1);
    assert_eq!(v, (0x8000_0000_0000_0006, true));
    assert_eq!(
        double("zvaddsubfw", 0x5_0000_0005, 1, 1),
        (0x6_0000_0004, false)
    );
    assert_eq!(
        double("zaddwgui", 0, 0xFFFF_FFFF, 2),
        (0x1_0000_0001, false)
    );
    assert_eq!(double("zaddwgsi", 0, 0xFFFF_FFFF, 0), (u64::MAX, false));
    assert_eq!(double("zsubfwgsf", 0, 1, 0), (0xFFFF_FFFF_FFFF_0000, false));
}

#[test]
fn shifts_and_saturation() {
    // Amount 16 clears a halfword; signed right shifts leave the sign.
    assert_eq!(
        word("zvslh", 0, 0x1234_0001, 0x0010_000F),
        (0x0000_8000, false)
    );
    assert_eq!(
        word("zvsrhs", 0, 0x8000_8000, 0x0010_000F),
        (0xFFFF_FFFF, false)
    );
    assert_eq!(
        word("zvsrhu", 0, 0x8000_8000, 0x0010_000F),
        (0x0000_0001, false)
    );
    assert_eq!(
        word("zvrlh", 0, 0x8001_8001, 0x0001_0011),
        (0x0003_0003, false)
    );
    // -1 << 15 is 0x8000 and fits. 1 << 15 does not.
    assert_eq!(
        word("zvslhss", 0, 0xFFFF_0001, 0x000F_000F),
        (0x8000_7FFF, true)
    );
    assert_eq!(
        word("zvslhss", 0, 0xFFFF_0000, 0x000F_001F),
        (0x8000_0000, false)
    );
    assert_eq!(
        word("zvslhus", 0, 0x0001_0000, 0x0010_0010),
        (0xFFFF_0000, true)
    );
    assert_eq!(imm("zvslhiss", 0x4000_C000, 1), (0x7FFF_8000, true));
    assert_eq!(word("zslwss", 0, 1, 63), (0x7FFF_FFFF, true));
    assert_eq!(word("zslwss", 0, 0, 63), (0, false));
    assert_eq!(word("zslwus", 0, 1, 31), (0x8000_0000, false));
    assert_eq!(imm("zslwius", 2, 31), (0xFFFF_FFFF, true));
}

#[test]
fn packs_round_and_saturate() {
    // 9.23 inputs: 0x007FFF7F is the last value that rounds to 0x7FFF.
    assert_eq!(
        word("zvpkshgwshfrs", 0, 0x007F_FF7F, 0xFF7F_FF80),
        (0x7FFF_8000, false)
    );
    assert_eq!(
        word("zvpkshgwshfrs", 0, 0x007F_FF80, 0),
        (0x7FFF_0000, true)
    );
    assert_eq!(
        word("zvpkshgwshfrs", 0, 0xFF7F_FF7F, 0),
        (0x8000_0000, true)
    );
    assert_eq!(
        word("zpkswgshfrs", 0, 0x0000_7FFF, 0x7FFF_FFFF),
        (0x7FFF_0000, false)
    );
    assert_eq!(
        word("zpkswgshfrs", 0, 0x0000_7FFF, 0x8000_0000),
        (0x7FFF_0000, true)
    );
    assert_eq!(
        word("zpkswgswfrs", 0, 0x0000_7FFF, 0xFFFF_7FFF),
        (0x7FFF_FFFF, false)
    );
    assert_eq!(
        word("zpkswgswfrs", 0, 0xFFFF_7FFF, 0xFFFF_7FFF),
        (0x8000_0000, true)
    );
    assert_eq!(
        word("zvpkswshfrs", 0, 0x7FFF_7FFF, 0x7FFF_8000),
        (0x7FFF_7FFF, true)
    );
    assert_eq!(
        word("zvpkswshs", 0, 0xFFFF_8000, 0x8000),
        (0x8000_7FFF, true)
    );
    assert_eq!(
        word("zvpkswuhs", 0, 0xFFFF_FFFF, 0xFFFF),
        (0x0000_FFFF, true)
    );
    assert_eq!(word("zvpkuwuhs", 0, 0xFFFF_FFFF, 5), (0xFFFF_0005, true));
}

#[test]
fn one_operand_forms() {
    for (m, a, v, ov) in [
        ("zvabsh", 0x8000_FFFF, 0x8000_0001, false),
        ("zvabshs", 0x8000_FFFF, 0x7FFF_0001, true),
        ("zabsw", 0x8000_0000, 0x8000_0000, false),
        ("zabsws", 0x8000_0000, 0x7FFF_FFFF, true),
        ("zvnegh", 0x8000_0001, 0x8000_FFFF, false),
        ("zvneghs", 0x8000_0001, 0x7FFF_FFFF, true),
        ("zvnegho", 0x8000_0001, 0x8000_FFFF, false),
        ("zvneghos", 0x8000_0001, 0x8000_FFFF, false),
        ("zvneghos", 0x0000_8000, 0x0000_7FFF, true),
        ("znegws", 0x8000_0000, 0x7FFF_FFFF, true),
        ("zcntlsw", 0xFFF0_0000, 12, false),
        ("zcntlsw", 0, 32, false),
        ("zvcntlsh", 0xFFFF_4000, 0x0010_0001, false),
        ("zvcntlzh", 0x0000_8000, 0x0010_0000, false),
        ("zrndwh", 0x7FFF_8000, 0x8000_0000, false),
        ("zrndwhss", 0x7FFF_8000, 0x7FFF_0000, true),
        ("zrndwhss", 0x8000_7FFF, 0x8000_0000, false),
        ("zvsatshuh", 0xFFFF_7FFF, 0x0000_7FFF, true),
        ("zvsatuhsh", 0xFFFF_7FFF, 0x7FFF_7FFF, true),
        ("zsatswsh", 0xFFFF_0000, 0xFFFF_8000, true),
        ("zsatswuh", 0xFFFF_0000, 0, true),
        ("zsatswuw", 0x8000_0000, 0, true),
        ("zsatuwsw", 0x8000_0000, 0x7FFF_FFFF, true),
        ("zsatuwsh", 0x0000_8000, 0x0000_7FFF, true),
        ("zsatuwuh", 0x0001_0000, 0x0000_FFFF, true),
    ] {
        assert_eq!(unary(m, a), (v, ov), "{m} {a:#x}");
    }
    assert_eq!(word("zsatsdsw", 0, 0, 0x8000_0000), (0x7FFF_FFFF, true));
    assert_eq!(
        word("zsatsdsw", 0, 0xFFFF_FFFF, 0x8000_0000),
        (0x8000_0000, false)
    );
    assert_eq!(word("zsatsduw", 0, 0xFFFF_FFFF, 5), (0, true));
    assert_eq!(word("zsatuduw", 0, 1, 5), (0xFFFF_FFFF, true));
    for (m, a, v) in [
        ("zvunpkhgwsf", 0x8000_7FFF, 0xFF80_0000_007F_FF00),
        ("zvunpkhsf", 0x8000_7FFF, 0x8000_0000_7FFF_0000),
        ("zvunpkhsi", 0x8000_7FFF, 0xFFFF_8000_0000_7FFF),
        ("zvunpkhui", 0x8000_7FFF, 0x0000_8000_0000_7FFF),
        ("zunpkwgsf", 0x8765_4321, 0xFFFF_8765_4321_0000),
    ] {
        assert_eq!(with(m, a, &[4, 6]), (v, false), "{m}");
    }
}

#[test]
fn moves_and_compares() {
    let (a, b) = (0x1111_2222, 0x3333_4444);
    for (m, v) in [
        ("zvmergehih", 0x1111_3333),
        ("zvmergeloh", 0x2222_4444),
        ("zvmergehiloh", 0x1111_4444),
        ("zvmergelohih", 0x2222_3333),
        ("zxtrw_1", 0x1122_2233),
        ("zxtrw_2", 0x2222_3333),
        ("zxtrw_3", 0x2233_3344),
    ] {
        assert_eq!(word(m, 0, a, b), (v, false), "{m}");
    }
    for (cr, v) in [(0x8, 0x1111_4444), (0x4, 0x3333_2222), (0xC, a), (0x3, b)] {
        let mut c = cpu(0, 0, a, b);
        c.set_cr_field(0, cr);
        exec(&mut c, "zvselh", &[4, 6, 7]);
        assert_eq!(c.gpr(4), v);
    }
    assert_eq!(with("zvsplatih", 0, &[4, 0x1F]).0 >> 32, 0xFFFF_FFFF);
    assert_eq!(with("zvsplatfih", 0, &[4, 0x11]).0 >> 32, 0x8800_8800);
    let cmp = |m: &str, a, b| {
        let mut c = cpu(0, 0, a, b);
        exec(&mut c, m, &[3, 6, 7]);
        c.cr_field(3)
    };
    // high || low || either || both
    assert_eq!(cmp("zvcmpgths", 0x0001_0001, 0x8000_0001), 0b1010);
    assert_eq!(cmp("zvcmpgthu", 0x0001_0001, 0x8000_0000), 0b0110);
    assert_eq!(cmp("zvcmplths", 0x8000_8000, 0), 0b1111);
    assert_eq!(cmp("zvcmplthu", 0x8000_8000, 0), 0);
    assert_eq!(cmp("zvcmpeqh", 5, 5), 0b1111);
}

#[test]
fn fractional_division() {
    for (a, b, v, ov) in [
        // 2/3 truncates toward zero for both signs.
        (0x4000_0000, 0x6000_0000, 0x5555_5555, false),
        (0xC000_0000, 0x6000_0000, 0xAAAA_AAAB, false),
        (5, 5, 0x7FFF_FFFF, true),
        (5, 0xFFFF_FFFB, 0x8000_0000, false),
        (0x8000_0000, 1, 0x8000_0000, true),
        (0x8000_0000, 0, 0x8000_0000, true),
        (0, 0, 0x7FFF_FFFF, true),
    ] {
        assert_eq!(word("zdivwsf", 0, a, b), (v, ov), "{a:#x} / {b:#x}");
    }
}

#[test]
fn index_updates() {
    // Mask 0x000E: only three bits change. Unlike brinc, the rest of rA stays.
    assert_eq!(word("zbrminc", 0, 0xABCD_FFF0, 0x0000_000E).0, 0xABCD_FFF8);
    // Length field 1: 16 bytes. The control bits above the index stay.
    let ra = |i: u32| 0x8000_2000 | i;
    for (index, offset, next) in [(4, 7, 12), (12, 7, 4), (8, 7, 0), (4, -8, 12), (15, 0, 0)] {
        let v = word("zcircinc", 0, ra(index), offset as u32).0;
        assert_eq!(v, ra(next), "{index} {offset}");
    }
    // An index outside the buffer is boundedly undefined.
    let mut c = cpu(0, 0, ra(16), 0);
    let r = run(
        &LSP_CORE,
        &mut c,
        &mut Ram::new(),
        encode("lsp.zcircinc", &[4, 6, 7]),
    );
    assert!(matches!(r, Err(Exception::Unsupported { .. })), "{r:?}");
}

#[test]
fn multiply_boundaries() {
    let m1 = 0x8000_8000; // -1.0 in both halves
    for (m, d, v, ov) in [
        ("zmhesf", 0, 0x7FFF_FFFF, false),
        ("zmhesfr", 0, 0x7FFF_0000, false),
        ("zmhesfaas", 0, 0x7FFF_FFFF, false),
        ("zmhesfaas", 1, 0x7FFF_FFFF, true),
        ("zmhesfraas", 0, 0x7FFF_0000, true),
        ("zmhesfans", 0, 0x8000_0001, false),
        ("zmhegwsmf", 0, 0x0080_0000, false),
        ("zmhegwsmfan", 0, 0xFF80_0000, false),
        ("zvmhsfh", 0, 0x7FFF_7FFF, false),
        ("zvmhsfrh", 0, 0x7FFF_7FFF, false),
        // High: 1/32768 + 0x7FFFFFFF overflows. Low: -1/32768 + 0x7FFFFFFF is 0x7FFEFFFF.
        ("zvmhsfaahs", 0x0001_FFFF, 0x7FFF_7FFE, true),
        ("zvmhuih", 0, 0, false),
        ("zvmhuihs", 0, 0xFFFF_FFFF, true),
        ("zvmhsihs", 0, 0x7FFF_7FFF, true),
        ("zvdotphasfs", 0, 0x7FFF_FFFF, true),
        ("zvdotphssfs", 0, 0, false),
        ("zvdotphgwasmf", 0, 0x0100_0000, false),
        ("zvdotphaui", 0, 0x8000_0000, false),
        ("zvdotphasis", 0, 0x7FFF_FFFF, true),
        ("zvdotphauis", 0, 0x8000_0000, false),
    ] {
        assert_eq!(word(m, d, m1, m1), (v, ov), "{m}");
    }
    let w1 = 0x8000_0000; // -1.0
    assert_eq!(word("zmwsf", 0, w1, w1), (0x7FFF_FFFF, false));
    assert_eq!(word("zmwsfaas", 1, w1, w1), (0x7FFF_FFFF, true));
    assert_eq!(word("zmwluis", 0, 0x1_0000, 0x1_0000), (0xFFFF_FFFF, true));
    assert_eq!(word("zmwluians", 1, 1, 2), (0, true));
    assert_eq!(word("zmwlsis", 0, 0xFFFF_FFFF, w1), (0x7FFF_FFFF, true));
    let (a, b) = (0x0005_0002, 0x0007_0003);
    for (m, d, a, b, v, ov) in [
        ("zmwgsmf", 0, w1, w1, 0x0000_8000_0000_0000, false),
        ("zmhegsmf", 0, m1, m1, 0x8000_0000, false),
        ("zmwguiaas", u64::MAX, 1, 1, u64::MAX, true),
        ("zmwguian", 0, 1, 1, u64::MAX, false),
        (
            "zvmhulsi",
            0,
            0xFFFF_0002,
            0xFFFF_0003,
            0x1_0000_0006,
            false,
        ),
        ("zvmhllui", 0, a, b, 0xE_0000_0006, false),
        ("zvmhuuui", 0, a, b, 0x23_0000_000F, false),
        ("zvmhxlui", 0, a, b, 0x6_0000_000F, false),
        // anp subtracts the high product and adds the low one.
        ("zvmhuluianp", 0x64_0000_0064, a, b, 0x41_0000_006A, false),
    ] {
        assert_eq!(double(m, d, a, b), (v, ov), "{m}");
    }
}

/// Reads a mnemonic from left to right.
struct Name<'a>(&'a str);
impl Name<'_> {
    fn take(&mut self, options: &[&'static str]) -> &'static str {
        let hit = options.iter().find(|o| self.0.starts_with(**o));
        let hit = hit.copied().unwrap_or("");
        self.0 = &self.0[hit.len()..];
        hit
    }
}

/// Shape of a result: elements as (shift within rD:rD+1, width), and how products fit in.
struct Shape {
    elements: Vec<(u32, u32)>,
    /// Low product bits that a guarded fraction drops.
    drop: u32,
    /// Zeros below the old value of a fractional accumulation. The result loses these bits.
    align: u32,
}

/// Computes a multiply from its name alone. Returns rD:rD+1, and the overflow if it is reported.
fn by_name(m: &str, d: u64, a: u32, b: u32) -> (u64, Option<bool>) {
    let mut n = Name(m);
    let family = n.take(&["zmh", "zvmh", "zvdotph", "zmw"]);
    let select = n.take(match family {
        "zmh" => &["eo", "e", "o"],
        "zvmh" => &["ul", "ll", "uu", "xl"],
        "zvdotph" => &["x"],
        _ => &[],
    });
    let guard = n.take(if family == "zmw" {
        &["g", "l"]
    } else {
        &["gw", "g"]
    });
    let sum = n.take(if family == "zvdotph" {
        &["a", "s"]
    } else {
        &[]
    });
    let ty = n.take(&["sui", "smf", "sf", "si", "ui"]);
    let r = n.take(&["r"]) == "r";
    let acc = n.take(&["aa", "anp", "an"]);
    let half = n.take(&["h"]) == "h";
    let s = n.take(&["s"]) == "s";
    assert_eq!(n.0, "", "{m} not understood");
    let frac = ty.ends_with('f');

    let mul = |x: u32, y: u32, bits: u32| {
        let signed = |v: u32| i128::from((v << (32 - bits)) as i32 >> (32 - bits));
        let p = match ty {
            "ui" => i128::from(x) * i128::from(y),
            "sui" => signed(x) * i128::from(y),
            "si" => signed(x) * signed(y),
            _ => signed(x) * signed(y) * 2,
        };
        if ty == "sf" {
            p.min((1 << (2 * bits - 1)) - 1)
        } else {
            p
        }
    };
    let (ah, al, bh, bl) = (a >> 16, a & 0xFFFF, b >> 16, b & 0xFFFF);
    let p = |x, y| mul(x, y, 16);
    let products = match (family, select) {
        ("zmh", "e") => vec![p(ah, bh)],
        ("zmh", "eo") => vec![p(ah, bl)],
        ("zmh", _) => vec![p(al, bl)],
        ("zvmh", "ul" | "") => vec![p(ah, bh), p(al, bl)],
        ("zvmh", "ll") => vec![p(al, bh), p(al, bl)],
        ("zvmh", "uu") => vec![p(ah, bh), p(ah, bl)],
        ("zvmh", _) => vec![p(al, bl), p(ah, bl)],
        ("zvdotph", x) => {
            let (ah, al) = if x == "x" { (al, ah) } else { (ah, al) };
            let l = p(al, bl);
            vec![p(ah, bh) + if sum == "a" { l } else { -l }]
        }
        _ => vec![mul(a, b, 32)],
    };
    let shape = |elements: &[(u32, u32)], drop, align| Shape {
        elements: elements.to_vec(),
        drop,
        align,
    };
    let shape = match (family, guard) {
        ("zvmh", "gw") => shape(&[(32, 32), (0, 32)], 8, 0),
        (_, "gw") => shape(&[(32, 32)], 8, 0),
        ("zmw", "g") if frac => shape(&[(0, 64)], 16, 0),
        (_, "g") => shape(&[(0, 64)], 0, 0),
        ("zmw", "") => shape(&[(32, 32)], 0, 32),
        _ if half => shape(&[(48, 16), (32, 16)], 0, if frac { 16 } else { 0 }),
        ("zvmh", _) => shape(&[(32, 32), (0, 32)], 0, 0),
        _ => shape(&[(32, 32)], 0, 0),
    };
    let half_up = |v: i128, bits: u32| v + if r && bits > 0 { 1 << (bits - 1) } else { 0 };
    let saturates = s || ty == "sf";
    let (mut out, mut ov) = (d, false);
    for (i, ((shift, bits), p)) in shape.elements.iter().zip(products).enumerate() {
        let mask = u64::MAX >> (64 - bits);
        let mut old = i128::from(d >> shift & mask);
        if ty != "ui" && old >> (bits - 1) != 0 {
            old -= 1 << bits;
        }
        let old = old << shape.align;
        let p = half_up(p, shape.drop).div_euclid(1 << shape.drop);
        let mut v = match acc {
            "" => p,
            "an" => old - p,
            "anp" if i == 0 => old - p,
            _ => old + p,
        };
        if saturates {
            // A rounded word keeps only its upper half.
            let cut = if shape.align > 0 {
                shape.align
            } else if r {
                16
            } else {
                0
            };
            let width = shape.align + bits - cut;
            v = half_up(v, cut).div_euclid(1 << cut);
            let max = if ty == "ui" {
                (1 << width) - 1
            } else {
                (1 << (width - 1)) - 1
            };
            let min = if ty == "ui" { 0 } else { -max - 1 };
            ov |= v < min || v > max;
            v = v.clamp(min, max) << (cut - shape.align);
        }
        out = out & !(mask << shift) | (v as u64 & mask) << shift;
    }
    let silent = ty == "sf" && acc.is_empty() && family != "zvdotph";
    (out, (saturates && !silent).then_some(ov))
}

/// Every multiply does what its name says, for boundary and random operands. The model reads
/// only the name, so this also ties the opcode fields to the mnemonics.
#[test]
fn multiplies_match_their_names() {
    let mut r = Rng(10);
    let mut n = 0;
    for d in INSNS.iter().filter(|d| d.timing == "lsp_mul") {
        for _ in 0..300 {
            let (old, ab) = (r.lanes(), r.lanes());
            let (a, b) = ((ab >> 32) as u32, ab as u32);
            let mut c = cpu((old >> 32) as u32, old as u32, a, b);
            c.spefscr = sc::SOV | sc::FINXE;
            exec(&mut c, d.mnemonic, &[4, 6, 7]);
            let (want, ov) = by_name(d.mnemonic, old, a, b);
            let context = format!("{} {old:016x} {a:08x} {b:08x}", d.mnemonic);
            assert_eq!(
                format!("{:016x}", pair(&c)),
                format!("{want:016x}"),
                "{context}"
            );
            let flag = if ov == Some(true) { sc::OV } else { 0 };
            assert_eq!(c.spefscr, sc::SOV | sc::FINXE | flag, "{context}");
        }
        n += 1;
    }
    assert!(n > 400, "{n}");
}

/// Saturating forms clear OV when they do not saturate, keep SOV, and modulo forms touch neither.
#[test]
fn overflow_bits_are_sticky() {
    let mut c = cpu(0, 0, 0x7FFF_FFFF, 1);
    let f = &[4, 6, 7];
    exec(&mut c, "zaddwss", f);
    assert_eq!(c.spefscr, sc::OV | sc::SOV);
    exec(&mut c, "zvaddh", f);
    assert_eq!(c.spefscr, sc::OV | sc::SOV);
    c.set_gpr(6, 0);
    exec(&mut c, "zaddwss", f);
    assert_eq!(c.spefscr, sc::SOV);
}

/// The two halfword lanes of a vector form do not influence each other.
#[test]
fn halfword_lanes_are_independent() {
    let mut r = Rng(11);
    for (m, symmetric) in [
        ("zvaddh", true),
        ("zvaddhss", true),
        ("zvaddhus", true),
        ("zvsubfh", true),
        ("zvsubfhss", true),
        ("zvsubfhus", true),
        ("zvaddsubfh", false),
        ("zvaddsubfhss", false),
        ("zvsubfaddh", false),
        ("zvsubfaddhss", false),
        ("zvslh", true),
        ("zvslhss", true),
        ("zvslhus", true),
        ("zvsrhs", true),
        ("zvsrhu", true),
        ("zvrlh", true),
    ] {
        for _ in 0..300 {
            let (x, y) = (r.lanes(), r.lanes());
            let v = word(m, 0, (x >> 32) as u32, x as u32).0;
            // Replace the low lanes only, then the high lanes only.
            for keep in [0xFFFF_0000u32, 0x0000_FFFF] {
                let mix = |s| (x >> s) as u32 & keep | (y >> s) as u32 & !keep;
                assert_eq!(word(m, 0, mix(32), mix(0)).0 & keep, v & keep, "{m}");
            }
            if symmetric {
                let swap = |s| ((x >> s) as u32).rotate_left(16);
                assert_eq!(word(m, 0, swap(32), swap(0)).0, v.rotate_left(16), "{m}");
            }
        }
    }
}

/// A saturating result is the modulo result, or a range limit when OV is set.
/// Verifies QUAL-003.
#[test]
fn saturating_forms_agree_with_modulo_forms() {
    let mut r = Rng(12);
    for (m, s, limits) in [
        ("zvaddh", "zvaddhss", [0x7FFF, 0x8000]),
        ("zvaddh", "zvaddhus", [0, 0xFFFF]),
        ("zvsubfh", "zvsubfhss", [0x7FFF, 0x8000]),
        ("zvsubfh", "zvsubfhus", [0, 0xFFFF]),
        ("zvslh", "zvslhss", [0x7FFF, 0x8000]),
        ("zvslh", "zvslhus", [0, 0xFFFF]),
    ] {
        for _ in 0..1000 {
            let x = r.lanes();
            let (a, b) = ((x >> 32) as u32, x as u32);
            let (v, (w, ov)) = (word(m, 0, a, b).0, word(s, 0, a, b));
            assert!(ov || v == w, "{s} {a:08x} {b:08x}");
            for sh in [0, 16] {
                let (v, w) = (v >> sh & 0xFFFF, w >> sh & 0xFFFF);
                assert!(v == w || limits.contains(&w), "{s} {a:08x} {b:08x}");
            }
        }
    }
}

const RA: u32 = 6;
fn mem(id: &str, c: &mut CpuState, ram: &mut Ram, third: u32) -> Result<Flow, Exception> {
    let w = encode(&format!("lsp.{id}"), &[4, RA, third]);
    run(&LSP_CORE, c, ram, w)
}

#[test]
fn loads_place_and_extend_their_elements() {
    let old = 0xAAAA_AAAA;
    for (m, scale, d, d2) in [
        ("zldd", 8, 0x9011_1213, 0x1415_1617),
        ("zldw", 8, 0x9011_1213, 0x1415_1617),
        ("zldh", 8, 0x9011_1213, 0x1415_1617),
        ("zlwgsfd", 4, 0xFFFF_9011, 0x1213_0000),
        ("zlwwosd", 4, 0xFFFF_FFFF, 0x9011_1213),
        ("zlwhsplatwd", 4, 0x9011_1213, 0x9011_1213),
        ("zlwhsplatd", 4, 0x9011_9011, 0x1213_1213),
        ("zlwhgwsfd", 4, 0xFF90_1100, 0x0012_1300),
        ("zlwhed", 4, 0x9011_0000, 0x1213_0000),
        ("zlwhosd", 4, 0xFFFF_9011, 0x0000_1213),
        ("zlwhoud", 4, 0x0000_9011, 0x0000_1213),
        ("zlwh", 4, 0x9011_1213, old),
        ("zlww", 4, 0x9011_1213, old),
        ("zlhgwsf", 2, 0xFF90_1100, old),
        ("zlhhsplat", 2, 0x9011_9011, old),
        ("zlhhe", 2, 0x9011_0000, old),
        ("zlhhos", 2, 0xFFFF_9011, old),
        ("zlhhou", 2, 0x0000_9011, old),
    ] {
        for (suffix, a, third, b, new_a) in [
            ("", BASE, 16 / scale, 0, BASE),
            ("x", 16, 7, BASE, 16),
            ("u", BASE, 16 / scale, 0, BASE + 16),
            // 64-byte circular buffer, offset field 0 (one byte), index 16.
            ("mx", 0x8000_E010, 7, BASE, 0x8000_E011),
        ] {
            let mut c = cpu(old, old, a, b);
            let mut ram = Ram::new();
            ram.bytes[16] = 0x90; // A negative first byte shows sign extension.
            assert_eq!(
                mem(&format!("{m}{suffix}"), &mut c, &mut ram, third),
                Ok(Flow::Next)
            );
            assert_eq!(
                (c.gpr(4), c.gpr(5), c.gpr(RA)),
                (d, d2, new_a),
                "{m}{suffix}"
            );
            assert_eq!(ram.log, [(BASE + 16, scale, false)], "{m}{suffix}");
        }
    }
}

#[test]
fn stores_pick_their_elements() {
    for (m, bytes) in [
        (
            "zstdd",
            &[0x11u8, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88][..],
        ),
        ("zstdw", &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]),
        ("zstdh", &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]),
        ("zstwhed", &[0x11, 0x22, 0x55, 0x66]),
        ("zstwhod", &[0x33, 0x44, 0x77, 0x88]),
        ("zstwh", &[0x11, 0x22, 0x33, 0x44]),
        ("zstww", &[0x11, 0x22, 0x33, 0x44]),
        ("zsthe", &[0x11, 0x22]),
        ("zstho", &[0x33, 0x44]),
    ] {
        let mut c = cpu(0x1122_3344, 0x5566_7788, BASE, 0);
        let mut ram = Ram::new();
        let n = bytes.len();
        mem(&format!("{m}u"), &mut c, &mut ram, 1).unwrap();
        assert_eq!(&ram.bytes[n..2 * n], bytes, "{m}");
        assert_eq!(ram.bytes[2 * n], 2 * n as u8, "{m} wrote too much");
        assert_eq!(c.gpr(RA), BASE + n as u32);
    }
}

#[test]
fn circular_accesses_wrap_inside_the_buffer() {
    // 16-byte buffer, offset field 7 (eight bytes), index 12: bytes 12 to 15, then 0 to 3.
    let ra = 0x8000_0000 | 7 << 23 | 1 << 13 | 12;
    let mut c = cpu(0, 0, ra, BASE);
    let mut ram = Ram::new();
    mem("zlddmx", &mut c, &mut ram, 7).unwrap();
    assert_eq!(pair(&c), 0x0C0D_0E0F_0001_0203);
    assert_eq!(c.gpr(RA), ra & !0x1FFF | 4);
    let mut c = cpu(0x1122_3344, 0, ra | 3, BASE);
    mem("zstwwmx", &mut c, &mut ram, 7).unwrap();
    assert_eq!(
        (ram.bytes[15], &ram.bytes[..4]),
        (0x11, &[0x22, 0x33, 0x44, 3][..])
    );
    // Offset field -8 from index 4 wraps to 12.
    let ra = 0x8000_0000 | 0x38 << 23 | 1 << 13 | 4;
    let mut c = cpu(0, 0, ra, BASE);
    mem("zlwwmx", &mut c, &mut ram, 7).unwrap();
    assert_eq!(c.gpr(RA) & 0x1FFF, 12);
}

#[test]
fn illegal_and_faulting_accesses_change_nothing() {
    let ra = 0x8000_E000;
    let alignment = |store| Exception::Alignment {
        ea: BASE + 4,
        store,
    };
    for (id, a, b, third, want) in [
        ("zlddu", BASE, 0, 0, Exception::Illegal), // UIMM 0
        ("zlddmx", 0x2000_0000, BASE, 7, Exception::Illegal), // mode is not 0b100
        ("zlddmx", ra, BASE + 4, 7, alignment(false)),
        ("zstddmx", ra, BASE + 4, 7, alignment(true)),
        (
            "zlddu",
            0,
            0,
            1,
            Exception::MachineCheck {
                ea: Some(8),
                store: false,
            },
        ),
    ] {
        let mut c = cpu(1, 2, a, b);
        let before = c.clone();
        assert_eq!(mem(id, &mut c, &mut Ram::new(), third), Err(want), "{id}");
        assert_eq!(c, before, "{id}");
    }
    // Field rA = 0 reads as zero without update, and is illegal with it.
    let mut c = cpu(1, 2, 0, 0);
    c.set_gpr(0, BASE);
    let mut ram = Ram::new();
    let r = run(&LSP_CORE, &mut c, &mut ram, encode("lsp.zlddu", &[4, 0, 1]));
    assert_eq!((r, ram.log.len()), (Err(Exception::Illegal), 0));
    let r = run(&LSP_CORE, &mut c, &mut ram, encode("lsp.zldd", &[4, 0, 1]));
    assert_eq!((r.is_err(), ram.log), (true, vec![(8, 8, false)]));
}
