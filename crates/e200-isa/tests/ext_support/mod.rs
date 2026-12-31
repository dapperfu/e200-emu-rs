//! Harness for the extension tests: one instruction on a CPU state with a small memory.
#![allow(dead_code)]

use e200_isa::*;
use e200_memory::Width;
use std::sync::LazyLock;

const fn profile(name: &'static str, gpr_bits: u8, features: &'static [Feature]) -> CoreProfile {
    CoreProfile {
        name,
        family: "test",
        gpr_bits,
        features,
        pvr: None,
        mpu_entries: 0,
        tlb_entries: 0,
        icache_bytes: 0,
        dcache_bytes: 0,
        issue_width: 1,
        reference: "test profile",
        notes: "",
    }
}
use Feature::*;
/// SPE 1.1 with EFPU2, as in the z4 and z759 core manuals.
pub static SPE_CORE: CoreProfile =
    profile("spe", 64, &[Vle, Booke, Spe, EfpuScalar, EfpuVector, Efpu2]);
/// SPE 1.1 of a VLE device with the EB689 additions.
pub static EB689_CORE: CoreProfile = profile(
    "eb689",
    64,
    &[Vle, Booke, Spe, EfpuScalar, EfpuVector, SpeVleExtra],
);
pub static LSP_CORE: CoreProfile = profile("lsp", 32, &[Vle, EfpuScalar, Efpu2, Lsp]);
pub static SPE2_CORE: CoreProfile = profile(
    "spe2",
    64,
    &[Vle, Booke, Spe, Spe2, EfpuScalar, EfpuVector, Efpu2],
);
pub static ALL: [&CoreProfile; 4] = [&SPE_CORE, &EB689_CORE, &LSP_CORE, &SPE2_CORE];

pub const BASE: u32 = 0x1000;

/// Memory at `BASE`, with a log of the accesses. Outside it every access is a machine check.
pub struct Ram {
    pub bytes: Vec<u8>,
    pub log: Vec<(u32, u32, bool)>,
}
impl Ram {
    pub fn new() -> Ram {
        Ram {
            bytes: (0..64).collect(),
            log: vec![],
        }
    }
    fn at(&mut self, ea: u32, w: Width, store: bool) -> Result<&mut [u8], Exception> {
        self.log.push((ea, w.bytes(), store));
        let i = ea.wrapping_sub(BASE) as usize;
        self.bytes
            .get_mut(i..i.saturating_add(w.bytes() as usize))
            .ok_or(Exception::MachineCheck {
                ea: Some(ea),
                store,
            })
    }
}
fn no<T>() -> Result<T, Exception> {
    Err(Exception::Unsupported {
        what: "test environment".into(),
    })
}
impl ExecEnv for Ram {
    fn load(&mut self, _: &CpuState, ea: u32, w: Width) -> Result<u64, Exception> {
        Ok(self
            .at(ea, w, false)?
            .iter()
            .fold(0, |v, b| v << 8 | u64::from(*b)))
    }
    fn store(&mut self, _: &CpuState, ea: u32, w: Width, d: u64) -> Result<(), Exception> {
        let n = w.bytes() as usize;
        self.at(ea, w, true)?
            .copy_from_slice(&d.to_be_bytes()[8 - n..]);
        Ok(())
    }
    fn load_reserve(&mut self, _: &CpuState, _: u32, _: Width) -> Result<u64, Exception> {
        no()
    }
    fn store_conditional(
        &mut self,
        _: &CpuState,
        _: u32,
        _: Width,
        _: u64,
    ) -> Result<bool, Exception> {
        no()
    }
    fn read_spr(&mut self, _: &mut CpuState, _: u16) -> Result<u32, Exception> {
        no()
    }
    fn write_spr(&mut self, _: &mut CpuState, _: u16, _: u32) -> Result<(), Exception> {
        no()
    }
    fn read_dcr(&mut self, _: &mut CpuState, _: u16) -> Result<u32, Exception> {
        no()
    }
    fn write_dcr(&mut self, _: &mut CpuState, _: u16, _: u32) -> Result<(), Exception> {
        no()
    }
    fn read_pmr(&mut self, _: &mut CpuState, _: u16) -> Result<u32, Exception> {
        no()
    }
    fn write_pmr(&mut self, _: &mut CpuState, _: u16, _: u32) -> Result<(), Exception> {
        no()
    }
    fn cache(&mut self, _: &CpuState, _: CacheOp, _: u32) -> Result<(), Exception> {
        no()
    }
    fn tlb(&mut self, _: &mut CpuState, _: TlbOp) -> Result<(), Exception> {
        no()
    }
    fn sync(&mut self, _: &CpuState, _: SyncOp) -> Result<(), Exception> {
        no()
    }
}

/// Encodes a form from raw operand field values, in inventory order.
pub fn encode(id: &str, fields: &[u32]) -> u32 {
    let d = INSNS
        .iter()
        .find(|d| d.id == id)
        .unwrap_or_else(|| panic!("no form {id}"));
    let mut w = d.value;
    for (f, v) in d.fields.iter().zip(fields) {
        let (sh, len) = f.parts[0];
        assert!(*v < 1 << len, "{id}: operand {v} does not fit");
        w |= v << sh;
    }
    w
}

/// Decodes and executes one word on `core`, which is one of `ALL`.
pub fn run(
    core: &CoreProfile,
    cpu: &mut CpuState,
    ram: &mut Ram,
    word: u32,
) -> Result<Flow, Exception> {
    static DECODERS: LazyLock<Vec<Decoder>> =
        LazyLock::new(|| ALL.iter().map(|c| Decoder::new(c, true)).collect());
    let i = ALL.iter().position(|c| c.name == core.name).unwrap();
    DECODERS[i]
        .decode(word, 0x100)
        .unwrap_or_else(|e| panic!("{word:#010x} on {}: {e:?}", core.name))
        .execute(cpu, ram)
}

/// A state with MSR[SPE] set and the given 64-bit registers.
pub fn state(regs: &[(u32, u64)]) -> CpuState {
    let mut c = CpuState::default();
    c.msr = msr::SPE;
    for &(r, v) in regs {
        c.set_gpr64(r, v);
    }
    c
}

/// Deterministic 64-bit generator (splitmix64) that often returns boundary lanes.
pub struct Rng(pub u64);
impl Rng {
    pub fn raw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn lanes(&mut self) -> u64 {
        const EDGE: [u64; 6] = [0, 1, 0x7FFF, 0x8000, 0x8001, 0xFFFF];
        let (pick, v) = (self.raw(), self.raw());
        (0..4).fold(0, |a, i| {
            let p = pick >> (8 * i);
            let lane = if p & 1 != 0 {
                EDGE[(p >> 1) as usize % 6]
            } else {
                v >> (16 * i) & 0xFFFF
            };
            a << 16 | lane
        })
    }
}
