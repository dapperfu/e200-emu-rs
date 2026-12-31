use crate::{CpuState, Exception, ExecEnv, Feature, Flow, Op};

/// Executes one decoded instruction. The core advances the PC, counts and times it.
pub type Handler = fn(&mut CpuState, &mut dyn ExecEnv, &Op) -> Result<Flow, Exception>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Unsigned,
    /// Sign-extended to 32 bits.
    Signed,
    /// 4-bit VLE register: 0-7 are r0-r7, 8-15 are r24-r31.
    Gpr4,
    /// 4-bit VLE alternate register: r8-r23.
    AltGpr4,
    /// VLE SCI8 immediate, from the concatenated F, SCL and UI8 fields.
    Sci8,
}

/// An operand field. `parts` are (right shift, length), most significant part first. A field
/// without parts is an operand that the form fixes to `bias`.
#[derive(Debug)]
pub struct FieldDef {
    pub name: &'static str,
    pub parts: &'static [(u8, u8)],
    pub kind: FieldKind,
    pub shift: u8,
    pub bias: u32,
}

impl FieldDef {
    pub fn extract(&self, word: u32) -> u32 {
        let (mut v, mut bits) = (0u32, 0u32);
        for &(sh, len) in self.parts {
            let mask = u32::MAX >> (32 - u32::from(len));
            v = v.unbounded_shl(u32::from(len)) | ((word >> sh) & mask);
            bits += u32::from(len);
        }
        let v = match self.kind {
            FieldKind::Unsigned => v,
            FieldKind::Signed => {
                let s = 32 - bits.min(32);
                ((v << s) as i32 >> s) as u32
            }
            FieldKind::Gpr4 => {
                if v < 8 {
                    v
                } else {
                    v + 16
                }
            }
            FieldKind::AltGpr4 => v + 8,
            FieldKind::Sci8 => {
                let sh = (v >> 8 & 3) * 8;
                let fill = if v & 0x400 != 0 { !(0xFF << sh) } else { 0 };
                (v & 0xFF) << sh | fill
            }
        };
        v.unbounded_shl(u32::from(self.shift))
            .wrapping_add(self.bias)
    }
}

/// One architectural instruction form from the inventory.
///
/// Reference: Req: ISA-002, ISA-003, ISA-004, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Debug)]
pub struct InsnDef {
    pub id: &'static str,
    pub mnemonic: &'static str,
    /// 16 or 32.
    pub width: u8,
    pub vle: bool,
    pub booke: bool,
    pub mask: u32,
    pub value: u32,
    /// Bits that are reserved but that hardware ignores. Reserved bits that must be zero are
    /// part of `mask`, so a nonzero value is an illegal instruction.
    pub reserved: u32,
    pub fields: &'static [FieldDef],
    /// Operand syntax for disassembly: field names in braces, with an optional format after a
    /// colon. See `disassemble`.
    pub syntax: &'static str,
    pub requires: &'static [Feature],
    pub privileged: bool,
    /// Higher wins when two forms match. Equal priorities may not overlap (ISA-007).
    pub priority: i16,
    /// `None`: a legal instruction this emulator does not implement (ISA-029).
    pub handler: Option<Handler>,
    /// Key into the core's latency table.
    pub timing: &'static str,
    pub requirement: &'static str,
    pub reference: &'static str,
    pub constraints: &'static str,
}
