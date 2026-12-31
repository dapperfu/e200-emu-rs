//! Guest addresses, bus transactions and memory. Guest addresses are never host pointers.
#![forbid(unsafe_code)]

mod bus;
mod ecc;
mod mmu;
mod mpu;
mod phys;

pub use bus::{Access, Attrs, Bus, BusError, BusErrorKind, BusResponse, MasterId, Width};
pub use ecc::{flash_check, flash_decode};
pub use mmu::{Mas, PageSizes, Permission, Tlb, TlbFault, Translation};
pub use mpu::{Mpu, MpuAccess, MpuResult, mpu0csr0};
pub use phys::{Ecc, MAX_REGION, Memory, MemoryError, MemoryKind, ResetKind};
