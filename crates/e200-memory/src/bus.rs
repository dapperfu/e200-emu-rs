use serde::{Deserialize, Serialize};
use std::fmt;

/// Transaction size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Width {
    Byte,
    Half,
    Word,
    Double,
}

impl Width {
    pub const fn bytes(self) -> u32 {
        match self {
            Width::Byte => 1,
            Width::Half => 2,
            Width::Word => 4,
            Width::Double => 8,
        }
    }
    pub const fn mask(self) -> u64 {
        match self {
            Width::Byte => 0xFF,
            Width::Half => 0xFFFF,
            Width::Word => 0xFFFF_FFFF,
            Width::Double => u64::MAX,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Access {
    Fetch,
    Read,
    Write,
}

/// Bus master number, as the device's crossbar and protection units see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MasterId(pub u8);

/// Attributes that travel with a transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Attrs {
    pub master: MasterId,
    pub supervisor: bool,
    pub cache_inhibited: bool,
    pub guarded: bool,
    /// Set for load-reserve and store-conditional.
    pub reservation: bool,
}

impl Attrs {
    pub const fn supervisor(master: MasterId) -> Self {
        Attrs {
            master,
            supervisor: true,
            cache_inhibited: false,
            guarded: false,
            reservation: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BusErrorKind {
    /// No device decodes the address.
    Unmapped,
    /// The device rejects the access: width, privilege or protection.
    Denied,
    /// The target reported an uncorrectable data error.
    DataError,
    /// The behavior exists on hardware but is not modeled. This stops the simulation; it is
    /// never delivered to the guest as a hardware fault.
    Unsupported { what: String },
}

/// A failed transaction with the context a diagnostic needs.
///
/// Reference: Req: MEM-013, MEM-014, CPU-023, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusError {
    pub addr: u32,
    pub access: Access,
    pub width: Width,
    pub kind: BusErrorKind,
}

impl fmt::Display for BusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match &self.kind {
            BusErrorKind::Unmapped => "unmapped address",
            BusErrorKind::Denied => "access denied",
            BusErrorKind::DataError => "data error",
            BusErrorKind::Unsupported { what } => what,
        };
        write!(
            f,
            "{:?} of {} bytes at 0x{:08X}: {what}",
            self.access,
            self.width.bytes(),
            self.addr
        )
    }
}
impl std::error::Error for BusError {}

/// Read data (right-aligned, zero-extended) and the wait states the target added.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BusResponse {
    pub data: u64,
    pub wait_states: u32,
}

/// Physical bus seen by a master. Data is big-endian: the byte at the lowest address is the
/// most significant byte of `data`.
pub trait Bus {
    fn read(
        &mut self,
        addr: u32,
        width: Width,
        access: Access,
        attrs: Attrs,
    ) -> Result<BusResponse, BusError>;
    fn write(
        &mut self,
        addr: u32,
        width: Width,
        data: u64,
        attrs: Attrs,
    ) -> Result<BusResponse, BusError>;
    /// Store-conditional. Returns whether the reservation held and the store was done.
    fn write_conditional(
        &mut self,
        addr: u32,
        width: Width,
        data: u64,
        attrs: Attrs,
    ) -> Result<bool, BusError>;
    /// Reads without side effects, for debuggers. `None` when that is impossible.
    fn peek(&self, addr: u32, width: Width) -> Option<u64>;
}
