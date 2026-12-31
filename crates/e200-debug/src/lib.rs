//! Firmware files, debug information, and disassembly listings.
#![forbid(unsafe_code)]

mod dwarf;
mod elf;
mod listing;

pub use dwarf::{DebugInfo, Frame, SourceLine};
pub use elf::{
    Apu, Firmware, LoadError, LoadSegment, MAX_FILE, MAX_MEMORY, Section, Symbol, SymbolKind,
};
pub use listing::{Disassembler, ListingLine, render};
