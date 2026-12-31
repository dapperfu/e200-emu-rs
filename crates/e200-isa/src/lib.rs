//! e200 instruction inventory, decoder and semantics. No MCU knowledge.
#![forbid(unsafe_code)]

pub mod coverage;
mod decode;
mod def;
mod disasm;
mod env;
pub mod exec;
mod profile;
mod state;

pub use decode::{DecodeError, Decoder, Op};
pub use def::{FieldDef, FieldKind, Handler, InsnDef};
pub use disasm::disassemble;
pub use env::{CacheOp, ExecEnv, Flow, SyncOp, TlbOp};
pub use profile::{CoreProfile, Feature};
pub use state::{CpuState, Exception, msr, xer};

mod tables {
    use crate::{CoreProfile, Feature, FieldDef, FieldKind, InsnDef};
    include!(concat!(env!("OUT_DIR"), "/tables.rs"));
}
pub use tables::{INSNS, PROFILES};
