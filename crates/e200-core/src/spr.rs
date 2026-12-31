use crate::model::Model;
use e200_isa::{CoreProfile, Feature};

const Z0: u8 = 1;
const Z1: u8 = 2;
const Z3: u8 = 4;
const Z6: u8 = 8;
const Z4: u8 = 16;
const Z7: u8 = 32;
const N: u8 = 64;
const ALL: u8 = 127;
const TLB: u8 = Z1 | Z3 | Z6 | Z4 | Z7;
const NEW: u8 = Z4 | Z7 | N;

/// What a register does when software accesses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// Reads back the bits in the mask. Other bits are reserved and read as zero.
    Store(u32),
    /// Fixed value, see `fixed_value`. A write is an illegal instruction.
    ReadOnly,
    /// A read is an illegal instruction.
    WriteOnly,
    /// The function is not modeled. It reads zero and accepts only zero.
    ZeroOnly,
    /// Known to exist, but neither its content nor its function is modeled.
    Unmodeled,
}

#[derive(Debug)]
pub struct SprDef {
    pub num: u16,
    pub name: &'static str,
    models: u8,
    pub rule: Rule,
    needs: Option<Feature>,
}

const fn bits(list: &[u32]) -> u32 {
    let (mut m, mut i) = (0, 0);
    while i < list.len() {
        m |= 0x8000_0000 >> list[i];
        i += 1;
    }
    m
}
const fn row(num: u16, name: &'static str, models: u8, rule: Rule) -> SprDef {
    SprDef {
        num,
        name,
        models,
        rule,
        needs: None,
    }
}
const fn needs(num: u16, name: &'static str, models: u8, rule: Rule, f: Feature) -> SprDef {
    SprDef {
        num,
        name,
        models,
        rule,
        needs: Some(f),
    }
}

use Rule::*;
const RW: Rule = Store(u32::MAX);
/// Families with an NMI bit in MCSR, though only the z0h and the z335 have it.
const MCSR_NMI: u8 = Z0 | Z3;
/// The bits that MCSR has on the cores that clear it by writing ones.
const MCSR_Z4: u32 = bits(&[0, 1, 4, 5, 7, 11, 12, 13, 15, 16, 17, 18, 27, 28, 29]);
const MCSR_Z7: u32 = MCSR_Z4 | bits(&[2, 3, 6, 8, 26]);
const MCSR_57XX: u32 = MCSR_Z4 | bits(&[3, 6, 8, 14, 21, 22, 23, 24, 30]);
const DBCR0_BASE: u32 = bits(&[
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 21, 22, 25, 26, 31,
]);
const IAC5_8: u32 = bits(&[17, 18, 19, 20]);
const COUNTERS: u32 = bits(&[23, 24]);
/// The user, address-space and mode fields of DBCR1 and DBCR5.
const IAC_CONTROL: u32 = 0xFFC0_FFC0;
const LOW_POWER_HID0: u32 = bits(&[0, 8, 9, 10, 14, 15, 17, 18, 19, 20, 21, 22, 23]);

/// Special purpose registers of all core models.
///
/// Purpose: One place for number, access rule and implemented bits. Bit 0x10 of the number
/// makes a register privileged.
/// Constraints: The first row that fits the model and the profile applies.
/// Reference: e200z0CORERM Rev. 0, chapter 2; e200z1CORERM Rev. 0, chapter 2; e200z3CORERM
/// Rev. 2, chapter 2; e200z6RM Rev. 0, chapter 2; e200z4RM Rev. 0, 2.4, 9.4 and 11.3; e200z759n3CRM
/// Rev. 2, 2.4; e200z760RM Rev. 2, 2.4 and 9.4; MPC5744PRM Rev. 6, table 7-2 and 15.7;
/// MPC5748GRM Rev. 7.1, 59.5 and 60.3
/// Reference: Req: CPU-001, CPU-019, plans/20261230_215228_e200-sim-parallel-build.md
#[rustfmt::skip]
static TABLE: &[SprDef] = &[
    row(1, "XER", ALL, Store(0xE000_007F)),
    row(8, "LR", ALL, RW),
    row(9, "CTR", ALL, RW),
    row(22, "DEC", TLB, RW),
    row(26, "SRR0", ALL, RW),
    row(27, "SRR1", ALL, RW),
    row(48, "PID0", ALL, Store(0xFF)),
    row(54, "DECAR", TLB, WriteOnly),
    row(58, "CSRR0", ALL, RW),
    row(59, "CSRR1", ALL, RW),
    row(61, "DEAR", ALL, RW),
    row(62, "ESR", Z0 | Z1, Store(bits(&[4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15, 26, 30, 31]))),
    row(62, "ESR", N, Store(bits(&[4, 5, 6, 7, 8, 14, 24, 26]))),
    row(62, "ESR", TLB, Store(bits(&[4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15, 24, 26, 30, 31]))),
    row(63, "IVPR", Z0 | Z1, Store(0xFFFF_F000)),
    row(63, "IVPR", N, Store(0xFFFF_FF00)),
    row(63, "IVPR", TLB, Store(0xFFFF_0000)),
    row(256, "USPRG0", ALL & !Z0, RW),
    row(260, "SPRG4", TLB, ReadOnly),
    row(261, "SPRG5", TLB, ReadOnly),
    row(262, "SPRG6", TLB, ReadOnly),
    row(263, "SPRG7", TLB, ReadOnly),
    row(268, "TBL", TLB, ReadOnly),
    row(269, "TBU", TLB, ReadOnly),
    row(272, "SPRG0", ALL, RW),
    row(273, "SPRG1", ALL, RW),
    row(274, "SPRG2", ALL & !Z0, RW),
    row(275, "SPRG3", ALL & !Z0, RW),
    row(276, "SPRG4", TLB, RW),
    row(277, "SPRG5", TLB, RW),
    row(278, "SPRG6", TLB, RW),
    row(279, "SPRG7", TLB, RW),
    row(284, "TBL", TLB, WriteOnly),
    row(285, "TBU", TLB, WriteOnly),
    row(286, "PIR", NEW, Store(0xFF)),
    row(286, "PIR", ALL, ReadOnly),
    row(287, "PVR", ALL, ReadOnly),
    row(304, "DBSR", ALL, RW),
    row(308, "DBCR0", N, Store(DBCR0_BASE & !1 | IAC5_8)),
    row(308, "DBCR0", Z4 | Z7, Store(DBCR0_BASE | IAC5_8 | COUNTERS)),
    row(308, "DBCR0", Z0, Store(DBCR0_BASE)),
    row(308, "DBCR0", ALL, Store(DBCR0_BASE | COUNTERS)),
    row(309, "DBCR1", ALL, Store(IAC_CONTROL)),
    row(310, "DBCR2", ALL, RW),
    row(312, "IAC1", ALL, RW),
    row(313, "IAC2", ALL, RW),
    row(314, "IAC3", ALL, RW),
    row(315, "IAC4", ALL, RW),
    row(316, "DAC1", ALL, RW),
    row(317, "DAC2", ALL, RW),
    row(318, "DVC1", Z3 | NEW, RW),
    row(319, "DVC2", Z3 | NEW, RW),
    row(336, "TSR", TLB, RW),
    row(340, "TCR", TLB, RW),
    row(446, "TIR", N, ReadOnly),
    needs(512, "SPEFSCR", N, Store(0xFF3F_FF7F), Feature::EfpuVector),
    needs(512, "SPEFSCR", N, Store(0x003F_FF7F), Feature::EfpuScalar),
    needs(512, "SPEFSCR", TLB, Store(0xFF3F_FF7F), Feature::Spe),
    row(515, "L1CFG0", ALL, ReadOnly),
    row(516, "L1CFG1", NEW, ReadOnly),
    row(517, "NPIDR", N, ZeroOnly),
    row(528, "IVOR32", Z3 | Z6 | Z4 | Z7, Store(0xFFF0)),
    row(529, "IVOR33", Z3 | Z6 | Z4 | Z7, Store(0xFFF0)),
    row(530, "IVOR34", Z3 | Z6 | Z4 | Z7, Store(0xFFF0)),
    row(531, "IVOR35", Z7, Store(0xFFF0)),
    row(560, "CTXCR", Z6, Store(0)),
    row(561, "DBCR3", ALL & !Z0, ZeroOnly),
    row(562, "DBCNT", TLB, RW),
    row(563, "DBCR4", Z3, Store(0x5000_0000)),
    row(563, "DBCR4", Z4 | Z7, Store(0x5000_FF00)),
    row(563, "DBCR4", N, ZeroOnly),
    row(564, "DBCR5", NEW, Store(IAC_CONTROL)),
    row(565, "IAC5", NEW, RW),
    row(566, "IAC6", NEW, RW),
    row(567, "IAC7", NEW, RW),
    row(568, "IAC8", NEW, RW),
    row(569, "DBERC0", Z4 | Z7, ReadOnly),
    row(570, "MCSRR0", NEW, RW),
    row(571, "MCSRR1", NEW, RW),
    // The cores with MCSRR0 clear the bits written as one, status bits included. The older ones
    // store the value. The z6 bits 27 and 28 come from its errata.
    // Reference: e200z4RM Rev. 0, 2.4.7; e200z759n3CRM Rev. 2, 2.4.7; e200z760RM Rev. 2, 2.4.7
    // Reference: MPC5744PRM Rev. 6, 15.8.3; MPC5748GRM Rev. 7.1, 59.5.3 and 62.8.3
    // Reference: e200z0CORERM Rev. 0, 2.3.7; e200z1CORERM Rev. 0, 2.4.7; e200z3CORERM Rev. 2, 2.9.4.3
    // Reference: e200z6RMAD Rev. 0, 2.7.2.3
    row(572, "MCSR", N, Store(MCSR_57XX)),
    row(572, "MCSR", Z7, Store(MCSR_Z7)),
    row(572, "MCSR", Z4, Store(MCSR_Z4)),
    row(572, "MCSR", MCSR_NMI, Store(bits(&[0, 2, 3, 4, 11, 27, 28, 29]))),
    row(572, "MCSR", ALL, Store(bits(&[0, 2, 3, 4, 27, 28, 29]))),
    row(573, "MCAR", NEW, RW),
    row(574, "DSRR0", ALL, RW),
    row(575, "DSRR1", ALL, RW),
    row(576, "DDAM", NEW, ZeroOnly),
    row(592, "DAC3", N, RW),
    row(593, "DAC4", N, RW),
    row(596, "DBCR7", N, ZeroOnly),
    row(597, "DBCR8", N, ZeroOnly),
    row(600, "DDEAR", N, RW),
    row(601, "DVC1U", N, RW),
    row(602, "DVC2U", N, RW),
    row(603, "DBCR6", NEW, ZeroOnly),
    row(604, "SPRG8", Z4 | Z7, RW),
    row(605, "SPRG9", Z4 | Z7, RW),
    row(624, "MAS0", TLB, RW),
    needs(624, "MAS0", N, RW, Feature::Mpu),
    row(625, "MAS1", TLB, RW),
    needs(625, "MAS1", N, RW, Feature::Mpu),
    row(626, "MAS2", TLB, RW),
    needs(626, "MAS2", N, RW, Feature::Mpu),
    row(627, "MAS3", TLB, RW),
    needs(627, "MAS3", N, RW, Feature::Mpu),
    row(628, "MAS4", TLB, RW),
    row(630, "MAS6", TLB, RW),
    row(638, "EDBRAC0", N, ReadOnly),
    row(688, "TLB0CFG", TLB, ReadOnly),
    row(689, "TLB1CFG", TLB, ReadOnly),
    needs(692, "MPU0CFG", N, ReadOnly, Feature::Mpu),
    row(694, "DMEMCFG0", N, ReadOnly),
    row(695, "IMEMCFG0", N, ReadOnly),
    // A line flush or invalidate has no effect here: caches hold no separate copy.
    row(959, "L1FINV1", NEW, RW),
    row(975, "DEVENT", NEW, ZeroOnly),
    row(992, "SIR", N, ReadOnly),
    row(1008, "HID0", Z0 | Z1, Store(LOW_POWER_HID0 | bits(&[6, 7]))),
    row(1008, "HID0", N, Store(bits(&[0, 14, 15, 19, 20, 21, 22, 31]))),
    row(1008, "HID0", Z4 | Z7, Store(LOW_POWER_HID0 | 1)),
    row(1008, "HID0", ALL, Store(LOW_POWER_HID0)),
    row(1009, "HID1", Z3, Store(1)),
    row(1009, "HID1", Z6, Store(0)),
    row(1009, "HID1", N, Store(0x300)),
    row(1009, "HID1", ALL, Store(0xFF00)),
    needs(1010, "L1CSR0", Z6, Store(bits(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 12, 13, 14, 15, 23, 30, 31])), Feature::Dcache),
    row(1010, "L1CSR0", Z4, Store(0xF000_0000)),
    row(1010, "L1CSR0", Z7, Store(bits(&[0, 1, 2, 3, 4, 5, 6, 7, 11, 12, 13, 15, 16, 18, 19, 20, 23, 24, 25, 26, 28, 30, 31]))),
    needs(1010, "L1CSR0", N, Store(bits(&[0, 1, 4, 5, 11, 12, 15, 16, 17, 18, 25, 26, 27, 30, 31])), Feature::Icache),
    row(1011, "L1CSR1", Z4, Store(bits(&[15, 16, 18, 19, 23, 24, 25, 26, 27, 30, 31]))),
    row(1011, "L1CSR1", Z7, Store(bits(&[15, 16, 18, 19, 23, 24, 25, 26, 30, 31]))),
    needs(1011, "L1CSR1", N, Store(bits(&[15, 16, 17, 18, 25, 26, 27, 30, 31])), Feature::Icache),
    row(1012, "MMUCSR0", TLB, Store(2)),
    row(1013, "BUCSR", NEW, Store(bits(&[22, 26, 27, 29, 30, 31]))),
    row(1013, "BUCSR", ALL, Store(bits(&[22, 31]))),
    needs(1014, "MPU0CSR0", N, RW, Feature::Mpu),
    row(1015, "MMUCFG", ALL, ReadOnly),
    row(1016, "L1FINV0", Z6 | Z7 | N, RW),
    row(1023, "SVR", ALL, ReadOnly),
];

/// Bits of a stored register that start an action and read back as zero: cache invalidate,
/// lockout and lock-bit clear, and branch buffer flush. The action is complete at once.
pub fn self_clearing(m: Model, num: u16) -> u32 {
    match (num, m) {
        // Bit 27 is the lockout clear on MPC57xx cores and ICORG on the z4.
        (1010 | 1011, Model::Mpc57xx) => bits(&[27, 30]),
        (1010 | 1011, _) => bits(&[23, 30]),
        (1012, _) => 2,
        (1013, _) => bits(&[22]),
        _ => 0,
    }
}

/// Bits whose function is not modeled. Setting one stops the simulation.
pub fn unmodeled_bits(m: Model, num: u16) -> u32 {
    match num {
        // Cache error injection.
        1010 | 1011 if m != Model::Z6 => bits(&[16]),
        // Debug counters.
        308 => COUNTERS,
        // Linked and data value compares.
        310 => 0x003F_FFFF,
        563 => 0x5000_0000,
        _ => 0,
    }
}

impl SprDef {
    pub fn privileged(&self) -> bool {
        privileged(self.num)
    }
    /// Value after reset. Registers the manuals call unaffected start at zero.
    pub fn reset_value(&self) -> u32 {
        // DBSR[MRR] reports the reset.
        if self.num == 304 { 0x1000_0000 } else { 0 }
    }
}

pub fn privileged(num: u16) -> bool {
    num & 0x10 != 0
}

fn model_bit(m: Model) -> u8 {
    match m {
        Model::Z0 => Z0,
        Model::Z1 => Z1,
        Model::Z3 => Z3,
        Model::Z6 => Z6,
        Model::Z4 => Z4,
        Model::Z7 => Z7,
        Model::Mpc57xx => N,
    }
}

static IVORS: [SprDef; 16] = {
    const NAMES: [&str; 16] = [
        "IVOR0", "IVOR1", "IVOR2", "IVOR3", "IVOR4", "IVOR5", "IVOR6", "IVOR7", "IVOR8", "IVOR9",
        "IVOR10", "IVOR11", "IVOR12", "IVOR13", "IVOR14", "IVOR15",
    ];
    let mut t = [const { row(400, "IVOR0", Z3 | Z6 | Z4 | Z7, Store(0xFFF0)) }; 16];
    let mut i = 1;
    while i < 16 {
        t[i] = row(400 + i as u16, NAMES[i], Z3 | Z6 | Z4 | Z7, Store(0xFFF0));
        i += 1;
    }
    t
};

/// Finds the register a profile implements under a number.
pub fn find(p: &CoreProfile, m: Model, num: u16) -> Option<&'static SprDef> {
    let start = TABLE.partition_point(|d| d.num < num);
    let fits = |d: &&SprDef| {
        d.models & model_bit(m) != 0
            && d.needs.is_none_or(|f| p.has(f))
            // The data value compares of the z3 exist on the e200z335 only.
            && (m != Model::Z3 || !matches!(num, 318 | 319 | 563) || p.tlb_entries == 8)
            && (num != 572 || d.models != MCSR_NMI || matches!(p.name, "e200z0h" | "e200z335"))
            // The z210 has no floating point, protection or cache registers.
            && (p.name != "e200z210n3" || !matches!(num, 959 | 1016))
    };
    if (400..416).contains(&num) {
        return IVORS.get(usize::from(num - 400)).filter(fits);
    }
    TABLE[start..]
        .iter()
        .take_while(|d| d.num == num)
        .find(fits)
}

/// All registers of a profile, for a debugger.
pub fn list(p: &CoreProfile, m: Model) -> impl Iterator<Item = &'static SprDef> + '_ {
    (0..1024).filter_map(move |n| find(p, m, n))
}

/// Value of a read-only register that reports a configuration. `None` when no manual gives it.
///
/// Reference: e200z0CORERM Rev. 0, chapter 2; e200z1CORERM Rev. 0, 6.3; e200z3CORERM Rev. 2, 2.16;
/// e200z6RM Rev. 0, chapter 2; e200z4RM Rev. 0, 2.4 and 10.5; e200z759n3CRM Rev. 2, 2.4;
/// e200z760RM Rev. 2, 10.5; MPC5744PRM Rev. 6, 15.7 and 15.9; MPC5748GRM Rev. 7.1, 62.7
/// Reference: Req: CPU-001, plans/20261230_215228_e200-sim-parallel-build.md
pub fn fixed_value(p: &CoreProfile, m: Model, num: u16, l1csr1: u32) -> Option<u32> {
    let doc_57 = matches!(p.name, "e200z4251n3" | "e200z4204n3");
    match (num, m) {
        // No external debugger owns any resource.
        (569 | 638, _) => Some(0),
        (287, _) => p.pvr,
        (515, Model::Z0 | Model::Z1 | Model::Z3) => Some(0),
        (515, Model::Z6) if p.dcache_bytes == 8192 => Some(0x6858_0808),
        (515, Model::Z6) => Some(0x6858_3820),
        (515, Model::Z4) => Some(0x8000_0000),
        (515, Model::Z7) => Some(0x2858_1810),
        (515, Model::Mpc57xx) if doc_57 => Some(0x2868_0804),
        // The associativity follows L1CSR1[ICORG].
        (516, Model::Z4) if l1csr1 & 0x10 != 0 => Some(0x0858_1804),
        (516, Model::Z4) => Some(0x0858_0804),
        (516, Model::Z7) => Some(0x0858_1810),
        (516, Model::Mpc57xx) if doc_57 => Some(0x0868_0808),
        (688, _) => Some(0),
        (689, _) => match (m, p.tlb_entries) {
            (Model::Z1 | Model::Z3, 8) => Some(0x081B_C008),
            (Model::Z3, 16) => Some(0x1019_C010),
            (Model::Z6, 32) => Some(0x2019_C020),
            (Model::Z4, 16) => Some(0x100B_E010),
            (Model::Z7, 32) => Some(0x200B_E020),
            (Model::Z7, 64) => Some(0x400B_E040),
            _ => None,
        },
        (692, _) if p.mpu_entries == 24 => Some(0x800B_A0A2),
        (1015, Model::Z0) => Some(0x0000_0003),
        (1015, Model::Z1 | Model::Z3 | Model::Z6) => Some(0x0000_09C4),
        (1015, Model::Z4 | Model::Z7) => Some(0x0040_09C4),
        (1015, Model::Mpc57xx) if p.has(Feature::Mpu) => Some(0x0040_01D3),
        _ => None,
    }
}

/// Registers of the z0 that the core reports as an unimplemented operation.
///
/// Reference: e200z0CORERM Rev. 0, table 3-3
pub fn z0_unimplemented(num: u16) -> bool {
    matches!(num, 22 | 54 | 256 | 259..=263 | 268 | 269 | 274..=279 | 284 | 285 | 336 | 340 | 400..=415)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `find` searches by number, so the order matters.
    #[test]
    fn table_is_sorted() {
        assert!(TABLE.is_sorted_by_key(|d| d.num));
    }
}
