/// An optional facility of a core. Instruction forms and SPRs name the facilities they need.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Feature {
    Booke,
    Vle,
    Isel,
    Spe,
    /// The four extra SPE forms of EB689.
    SpeVleExtra,
    Spe2,
    /// Scalar single-precision embedded floating point.
    EfpuScalar,
    /// Vector single-precision embedded floating point.
    EfpuVector,
    /// EFPU version 2 additions.
    Efpu2,
    Lsp,
    /// Saturating integer arithmetic of the z2x5B and z410/z425B cores.
    Saturation,
    /// Volatile context save and restore multiples (EB696).
    VolatileContext,
    Wait,
    MachineCheckApu,
    DebugApu,
    CacheLineLock,
    Icache,
    Dcache,
    Mmu,
    Mpu,
    Reservation,
    /// Byte and halfword reservation forms.
    ReservationSubword,
    PerformanceMonitor,
}

/// One instantiated core variant.
///
/// Reference: Req: ISA-017, ISA-018, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Debug, PartialEq, Eq)]
pub struct CoreProfile {
    pub name: &'static str,
    pub family: &'static str,
    pub gpr_bits: u8,
    pub features: &'static [Feature],
    /// `None` when no manual states it. Reading PVR is then unsupported.
    pub pvr: Option<u32>,
    pub mpu_entries: u8,
    pub tlb_entries: u8,
    pub icache_bytes: u32,
    pub dcache_bytes: u32,
    pub issue_width: u8,
    pub reference: &'static str,
    pub notes: &'static str,
}

impl CoreProfile {
    pub fn has(&self, f: Feature) -> bool {
        self.features.contains(&f)
    }
    pub fn by_name(name: &str) -> Option<&'static CoreProfile> {
        crate::PROFILES.iter().find(|p| p.name == name)
    }
}
