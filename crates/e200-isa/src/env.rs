use crate::{CpuState, Exception};
use e200_memory::Width;

/// Where execution continues after an instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Next,
    Branch(u32),
    /// A return from interrupt. The handler has already restored MSR.
    Return(u32),
    /// Stop fetching until an interrupt (wait).
    Wait,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheOp {
    DataInvalidate,
    DataFlush,
    DataStore,
    DataZero,
    DataTouch,
    InsnInvalidate,
    InsnTouch,
    DataLockSet { ct: u8 },
    DataLockClear { ct: u8 },
    InsnLockSet { ct: u8 },
    InsnLockClear { ct: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlbOp {
    Read,
    Write,
    Search {
        ea: u32,
    },
    Invalidate {
        ea: u32,
    },
    Sync,
    /// Memory protection unit entry forms (mpure, mpuwe, mpusync).
    MpuRead,
    MpuWrite,
    MpuSync,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncOp {
    Context,
    Memory,
    MemoryBarrier { mo: u8 },
}

/// Services an instruction needs from the core around it. Effective addresses are used here;
/// the core translates, checks protection and accesses the bus.
///
/// Reference: Req: INT-002, CPU-004, plans/20261230_215228_e200-sim-parallel-build.md
pub trait ExecEnv {
    /// Loads right-aligned, zero-extended big-endian data. Misalignment rules belong to the core.
    fn load(&mut self, cpu: &CpuState, ea: u32, width: Width) -> Result<u64, Exception>;
    fn store(&mut self, cpu: &CpuState, ea: u32, width: Width, data: u64) -> Result<(), Exception>;
    fn load_reserve(&mut self, cpu: &CpuState, ea: u32, width: Width) -> Result<u64, Exception>;
    /// Returns whether the store was done.
    fn store_conditional(
        &mut self,
        cpu: &CpuState,
        ea: u32,
        width: Width,
        data: u64,
    ) -> Result<bool, Exception>;
    /// SPR access, including LR, CTR and XER. Checks existence and privilege.
    fn read_spr(&mut self, cpu: &mut CpuState, spr: u16) -> Result<u32, Exception>;
    fn write_spr(&mut self, cpu: &mut CpuState, spr: u16, value: u32) -> Result<(), Exception>;
    fn read_dcr(&mut self, cpu: &mut CpuState, dcr: u16) -> Result<u32, Exception>;
    fn write_dcr(&mut self, cpu: &mut CpuState, dcr: u16, value: u32) -> Result<(), Exception>;
    fn read_pmr(&mut self, cpu: &mut CpuState, pmr: u16) -> Result<u32, Exception>;
    fn write_pmr(&mut self, cpu: &mut CpuState, pmr: u16, value: u32) -> Result<(), Exception>;
    fn cache(&mut self, cpu: &CpuState, op: CacheOp, ea: u32) -> Result<(), Exception>;
    fn tlb(&mut self, cpu: &mut CpuState, op: TlbOp) -> Result<(), Exception>;
    fn sync(&mut self, cpu: &CpuState, op: SyncOp) -> Result<(), Exception>;
}
