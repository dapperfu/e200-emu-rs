//! Firmware files, debug information, disassembly listings and the GDB remote protocol.
#![forbid(unsafe_code)]

mod dwarf;
mod elf;
pub mod gdb;
mod listing;

pub use dwarf::{DebugInfo, Frame, SourceLine};
pub use elf::{
    Apu, Firmware, LoadError, LoadSegment, MAX_FILE, MAX_MEMORY, Section, Symbol, SymbolKind,
};
pub use listing::{Disassembler, ListingLine, render};
