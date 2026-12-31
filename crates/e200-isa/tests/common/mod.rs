//! Shared by the integration tests of the base instruction set.
#![allow(dead_code)]

use e200_isa::*;
use e200_memory::Width;
use std::collections::BTreeMap;

/// A profile with every facility that base forms need, so that tests reach all of them.
pub fn everything() -> &'static CoreProfile {
    use Feature::*;
    Box::leak(Box::new(CoreProfile {
        name: "everything",
        features: &[
            Booke,
            Vle,
            Isel,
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
            ReservationSubword,
            PerformanceMonitor,
        ],
        ..PROFILES[0]
    }))
}

/// Forms from the three inventory files that this suite covers.
pub fn is_base(d: &InsnDef) -> bool {
    ["booke.", "vle16.", "vle32."]
        .iter()
        .any(|g| d.id.starts_with(g))
}

/// xorshift32. A fixed seed keeps failures repeatable.
pub struct Random(pub u32);

impl Random {
    pub fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
}

/// Byte memory where an absent address misses the TLB, and a log of the other services.
#[derive(Default)]
pub struct Env {
    pub memory: BTreeMap<u32, u8>,
    pub reserved: Option<u32>,
    pub calls: Vec<String>,
}

fn bytes(ea: u32, width: Width) -> impl Iterator<Item = u32> {
    (0..width.bytes()).map(move |i| ea.wrapping_add(i))
}

impl ExecEnv for Env {
    fn load(&mut self, _: &CpuState, ea: u32, width: Width) -> Result<u64, Exception> {
        bytes(ea, width).try_fold(0, |v, a| match self.memory.get(&a) {
            Some(b) => Ok(v << 8 | u64::from(*b)),
            None => Err(Exception::DataTlb {
                ea: a,
                store: false,
            }),
        })
    }
    fn store(&mut self, _: &CpuState, ea: u32, width: Width, data: u64) -> Result<(), Exception> {
        assert_eq!(data & !width.mask(), 0, "store data wider than the access");
        if let Some(a) = bytes(ea, width).find(|a| !self.memory.contains_key(a)) {
            return Err(Exception::DataTlb { ea: a, store: true });
        }
        for (i, a) in bytes(ea, width).enumerate() {
            let shift = 8 * (width.bytes() - 1 - i as u32);
            self.memory.insert(a, (data >> shift) as u8);
        }
        Ok(())
    }
    fn load_reserve(&mut self, cpu: &CpuState, ea: u32, width: Width) -> Result<u64, Exception> {
        self.reserved = Some(ea);
        self.load(cpu, ea, width)
    }
    fn store_conditional(
        &mut self,
        cpu: &CpuState,
        ea: u32,
        width: Width,
        data: u64,
    ) -> Result<bool, Exception> {
        let done = self.reserved.take() == Some(ea);
        if done {
            self.store(cpu, ea, width, data)?;
        }
        Ok(done)
    }
    fn read_spr(&mut self, _: &mut CpuState, n: u16) -> Result<u32, Exception> {
        self.calls.push(format!("read spr {n}"));
        Ok(0xA5)
    }
    fn write_spr(&mut self, _: &mut CpuState, n: u16, v: u32) -> Result<(), Exception> {
        self.calls.push(format!("write spr {n} {v:x}"));
        Ok(())
    }
    fn read_dcr(&mut self, _: &mut CpuState, n: u16) -> Result<u32, Exception> {
        self.calls.push(format!("read dcr {n}"));
        Ok(0xA5)
    }
    fn write_dcr(&mut self, _: &mut CpuState, n: u16, v: u32) -> Result<(), Exception> {
        self.calls.push(format!("write dcr {n} {v:x}"));
        Ok(())
    }
    fn read_pmr(&mut self, _: &mut CpuState, n: u16) -> Result<u32, Exception> {
        self.calls.push(format!("read pmr {n}"));
        Ok(0xA5)
    }
    fn write_pmr(&mut self, _: &mut CpuState, n: u16, v: u32) -> Result<(), Exception> {
        self.calls.push(format!("write pmr {n} {v:x}"));
        Ok(())
    }
    fn cache(&mut self, _: &CpuState, op: CacheOp, ea: u32) -> Result<(), Exception> {
        self.calls.push(format!("{op:?} {ea:x}"));
        Ok(())
    }
    fn tlb(&mut self, _: &mut CpuState, op: TlbOp) -> Result<(), Exception> {
        self.calls.push(format!("{op:?}"));
        Ok(())
    }
    fn sync(&mut self, _: &CpuState, op: SyncOp) -> Result<(), Exception> {
        self.calls.push(format!("{op:?}"));
        Ok(())
    }
}
