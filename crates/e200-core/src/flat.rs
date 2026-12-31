use e200_memory::{
    Access, Attrs, Bus, BusError, BusErrorKind, BusResponse, Memory, MemoryError, MemoryKind, Width,
};
use serde::{Deserialize, Serialize};

/// A bus with one block of RAM and nothing else, for a core without a device.
///
/// Reference: Req: CPU-030, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FlatRam {
    ram: Memory,
    /// Added to every transaction.
    pub wait_states: u32,
}

impl FlatRam {
    pub fn new(base: u32, size: u32) -> Result<Self, MemoryError> {
        let kind = MemoryKind::Sram {
            ecc: false,
            keep_destructive: false,
            keep_functional: true,
        };
        Ok(FlatRam {
            ram: Memory::new(kind, base, size)?,
            wait_states: 0,
        })
    }
    /// Copies a program or data image.
    pub fn load(&mut self, addr: u32, bytes: &[u8]) -> Result<(), MemoryError> {
        self.ram.load(addr, bytes)
    }
    fn error(addr: u32, access: Access, width: Width, kind: BusErrorKind) -> BusError {
        BusError {
            addr,
            access,
            width,
            kind,
        }
    }
}

impl Bus for FlatRam {
    fn read(
        &mut self,
        addr: u32,
        width: Width,
        access: Access,
        _: Attrs,
    ) -> Result<BusResponse, BusError> {
        let data = self
            .ram
            .read(addr, width)
            .map_err(|kind| Self::error(addr, access, width, kind))?;
        Ok(BusResponse {
            data,
            wait_states: self.wait_states,
        })
    }
    fn write(
        &mut self,
        addr: u32,
        width: Width,
        data: u64,
        _: Attrs,
    ) -> Result<BusResponse, BusError> {
        self.ram
            .write(addr, width, data)
            .map_err(|kind| Self::error(addr, Access::Write, width, kind))?;
        Ok(BusResponse {
            data: 0,
            wait_states: self.wait_states,
        })
    }
    fn write_conditional(
        &mut self,
        addr: u32,
        width: Width,
        data: u64,
        attrs: Attrs,
    ) -> Result<bool, BusError> {
        self.write(addr, width, data, attrs).map(|_| true)
    }
    fn peek(&self, addr: u32, width: Width) -> Option<u64> {
        self.ram.peek(addr, width)
    }
}
