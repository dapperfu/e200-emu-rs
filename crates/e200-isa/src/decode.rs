use crate::{CoreProfile, INSNS, InsnDef};

/// A decoded instruction. `args` holds the operand fields in inventory order.
#[derive(Clone, Copy, Debug)]
pub struct Op {
    pub def: &'static InsnDef,
    /// The raw encoding, right-aligned.
    pub word: u32,
    pub pc: u32,
    pub args: [u32; 8],
}

impl Op {
    pub fn next_pc(&self) -> u32 {
        self.pc.wrapping_add(u32::from(self.def.width / 8))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// No form of this profile matches: the core takes an illegal instruction exception.
    Illegal { word: u32, width: u8 },
    /// A legal form this emulator does not implement: the simulation stops.
    Unimplemented { id: &'static str, word: u32 },
}

/// Decoder for one profile and one encoding mode.
#[derive(Debug)]
pub struct Decoder {
    vle: bool,
    /// Candidates by primary opcode (the top 6 bits), highest priority first.
    buckets: Vec<Vec<&'static InsnDef>>,
}

impl Decoder {
    pub fn new(profile: &CoreProfile, vle: bool) -> Self {
        let mut buckets = vec![Vec::new(); 64];
        for d in INSNS {
            let mode = if vle { d.vle } else { d.booke };
            if !mode || !d.requires.iter().all(|f| profile.has(*f)) {
                continue;
            }
            let shift = u32::from(d.width) - 6;
            for (op, b) in buckets.iter_mut().enumerate() {
                if (op as u32) & (d.mask >> shift) == d.value >> shift {
                    b.push(d);
                }
            }
        }
        for b in &mut buckets {
            b.sort_by_key(|d| (-i32::from(d.priority), d.id));
        }
        Decoder { vle, buckets }
    }

    /// VLE instruction length in bytes, from the first halfword.
    ///
    /// Purpose: Find the length before the second halfword is fetched.
    /// Reference: e200_references/instructions/Variable-Length Encoding Programming Environments Manual [VLEPEM].pdf, instruction length encoding
    /// Reference: Req: CPU-006, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn vle_length(first: u16) -> u32 {
        // Bits 0:3 of the form 0xx1 mark a 32-bit instruction.
        if first & 0x9000 == 0x1000 { 4 } else { 2 }
    }

    /// Decodes a right-aligned encoding fetched from `pc`.
    pub fn decode(&self, word: u32, pc: u32) -> Result<Op, DecodeError> {
        let width = if self.vle && word <= 0xFFFF && Self::vle_length(word as u16) == 2 {
            16
        } else {
            32
        };
        let bucket = &self.buckets[(word >> (width - 6)) as usize & 63];
        let Some(def) = bucket
            .iter()
            .find(|d| u32::from(d.width) == width && word & d.mask == d.value)
        else {
            return Err(DecodeError::Illegal {
                word,
                width: width as u8,
            });
        };
        if def.handler.is_none() {
            return Err(DecodeError::Unimplemented { id: def.id, word });
        }
        let mut args = [0; 8];
        for (a, f) in args.iter_mut().zip(def.fields) {
            *a = f.extract(word);
        }
        Ok(Op {
            def,
            word,
            pc,
            args,
        })
    }
}
