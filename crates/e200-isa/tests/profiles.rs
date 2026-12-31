//! Verifies ISA-018: the facilities of the profiles, from the tables of the manuals and not from the
//! profile files.
use e200_isa::{CoreProfile, Feature, PROFILES};

/// AN4802 Rev. 0, tables 3 and 5: name, bits of a GPR, issue width, signal processing, floating
/// point, MPU entries, data cache and instruction cache in KB.
type Row = (
    &'static str,
    u8,
    u8,
    &'static str,
    &'static str,
    u8,
    u32,
    u32,
);
#[rustfmt::skip]
const MPC57XX: [Row; 17] = [
    ("e200z210n3",   32, 1, "",     "",        0,  0,  0),
    ("e200z215An3",  32, 1, "",     "scalar",  0,  0,  0),
    ("e200z225n3",   32, 1, "LSP",  "scalar",  8,  0,  0),
    ("e200z225Bn3",  32, 1, "LSP",  "scalar",  8,  0,  0),
    ("e200z410n3",   32, 1, "",     "scalar", 24,  4,  8),
    ("e200z410Dn3",  32, 1, "",     "scalar", 24,  2,  4),
    ("e200z420n3",   32, 2, "",     "scalar", 24,  4,  8),
    ("e200z4201n3",  32, 2, "",     "scalar", 24,  4,  8),
    ("e200z4204n3",  32, 2, "",     "scalar",  0,  4,  8),
    ("e200z425n3",   32, 2, "LSP",  "scalar", 24,  0,  8),
    ("e200z425Bn3",  32, 2, "LSP",  "scalar", 24,  0,  8),
    ("e200z4251n3",  32, 2, "LSP",  "scalar", 24,  4,  8),
    ("e200z710n3",   32, 1, "",     "scalar", 24,  4, 16),
    ("e200z720n3",   32, 2, "",     "scalar", 24,  4, 16),
    ("e200z7260n3",  64, 2, "SPE2", "vector", 24, 16, 16),
    // Its MMU takes the place of the MPU. It is the one core here with Book E, see below.
    ("e200z759n3",   64, 2, "SPE",  "vector",  0, 16, 16),
    // MPC5744PRM Rev. 6, 14.1: the e200z4251n3 without caches and local memories.
    ("e200z424",     32, 2, "LSP",  "scalar", 24,  0,  0),
];

/// Saturation in table 3, for the cores whose devices all agree.
const SATURATION: [(&str, bool); 8] = [
    ("e200z210n3", false),
    ("e200z225n3", false),
    ("e200z225Bn3", true),
    ("e200z410n3", true),
    ("e200z410Dn3", true),
    ("e200z4251n3", false),
    ("e200z710n3", true),
    ("e200z720n3", false),
];

/// Name, bits of a GPR, Book E, SPE and TLB entries, from the overview of each core manual:
/// e200z0CORERM Rev. 0, e200z1CORERM Rev. 0, e200z3CORERM Rev. 2, e200z4RM Rev. 0, e200z6RM Rev. 0,
/// e200z759n3CRM Rev. 2 and e200z760RM Rev. 2.
const WITH_MANUAL: [(&str, u8, bool, bool, u8); 9] = [
    ("e200z0", 32, false, false, 0),
    ("e200z0h", 32, false, false, 0),
    ("e200z1", 32, true, false, 8),
    ("e200z3", 64, true, true, 16),
    ("e200z335", 64, true, true, 8),
    ("e200z6", 64, true, true, 32),
    ("e200z446n3", 64, true, true, 16),
    ("e200z759n3", 64, true, true, 32),
    ("e200z760n3", 64, true, true, 64),
];

fn profile(name: &str) -> &'static CoreProfile {
    CoreProfile::by_name(name).unwrap_or_else(|| panic!("{name}"))
}

#[test]
fn mpc57xx_profiles_follow_the_core_comparison() {
    for (name, gpr, issue, signal, float, mpu, dcache, icache) in MPC57XX {
        let p = profile(name);
        let sizes = (p.gpr_bits, p.issue_width, p.mpu_entries);
        assert_eq!(sizes, (gpr, issue, mpu), "{name}");
        let caches = (p.dcache_bytes, p.icache_bytes);
        assert_eq!(caches, (dcache * 1024, icache * 1024), "{name}");
        let expected = [
            (Feature::Vle, true),
            (Feature::Booke, name == "e200z759n3"),
            (Feature::Mmu, name == "e200z759n3"),
            (Feature::Mpu, mpu > 0),
            (Feature::Lsp, signal == "LSP"),
            (Feature::Spe, signal == "SPE"),
            (Feature::Spe2, signal == "SPE2"),
            (Feature::EfpuScalar, !float.is_empty()),
            (Feature::EfpuVector, float == "vector"),
            (Feature::Dcache, dcache > 0),
            (Feature::Icache, icache > 0),
        ];
        for (feature, has) in expected {
            assert_eq!(p.has(feature), has, "{name} {feature:?}");
        }
    }
    for (name, has) in SATURATION {
        assert_eq!(profile(name).has(Feature::Saturation), has, "{name}");
    }
}

#[test]
fn older_profiles_follow_their_core_manuals() {
    for (name, gpr, booke, spe, tlb) in WITH_MANUAL {
        let p = profile(name);
        assert_eq!((p.gpr_bits, p.tlb_entries), (gpr, tlb), "{name}");
        let seen = [Feature::Booke, Feature::Spe, Feature::Mmu, Feature::Lsp];
        assert_eq!(
            seen.map(|f| p.has(f)),
            [booke, spe, tlb > 0, false],
            "{name}"
        );
        assert_eq!((p.mpu_entries, p.has(Feature::Mpu)), (0, false), "{name}");
    }
    // The first e200z6 has no VLE (e200z6RM Rev. 0). All other cores have it.
    let without = PROFILES.iter().filter(|p| !p.has(Feature::Vle));
    assert!(without.clone().count() > 0);
    assert!(without.clone().all(|p| p.family == "e200z6"));
}
