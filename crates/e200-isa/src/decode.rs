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

type Forms = Vec<&'static InsnDef>;

/// Slots selected by `word >> shift & mask`, each with the few forms that can match there.
#[derive(Debug)]
struct Bucket {
    shift: u32,
    mask: u32,
    slots: Vec<Forms>,
}

impl Bucket {
    /// Purpose: Keep the candidate list of a crowded primary opcode short.
    /// Rationale: Extended opcodes sit in a different place in each format, so the position that
    /// separates the forms best is measured instead of written down per opcode.
    fn new(forms: &[&'static InsnDef]) -> Self {
        let split = |shift: u32, mask: u32| Bucket {
            shift,
            mask,
            slots: (0..=mask)
                .map(|slot| {
                    let agrees =
                        |d: &&&InsnDef| (slot << shift ^ d.value) & d.mask & mask << shift == 0;
                    forms.iter().filter(agrees).copied().collect()
                })
                .collect(),
        };
        if forms.len() <= 2 {
            return split(0, 0);
        }
        // Bits 21:31 hold the extended opcode of X, XO and SPE forms, bits 16:23 that of the
        // VLE D8, SCI8, I16A and I16L forms.
        let longest = |b: &Bucket| b.slots.iter().map(Vec::len).max();
        let (low, high) = (split(0, 0x7FF), split(8, 0xFF));
        if longest(&high) < longest(&low) {
            high
        } else {
            low
        }
    }

    fn find(&self, word: u32) -> Option<&'static InsnDef> {
        let slot = self.slots.get((word >> self.shift & self.mask) as usize)?;
        slot.iter().find(|d| word & d.mask == d.value).copied()
    }
}

/// Decoder for one profile and one encoding mode.
///
/// Reference: Req: ISA-005, ISA-029, CPU-006, CPU-007, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Debug)]
pub struct Decoder {
    vle: bool,
    /// The form for every halfword. Empty outside VLE mode.
    short: Vec<Option<&'static InsnDef>>,
    /// 32-bit forms by primary opcode (the top 6 bits).
    long: Vec<Bucket>,
}

impl Decoder {
    pub fn new(profile: &CoreProfile, vle: bool) -> Self {
        let mut live: Forms = INSNS
            .iter()
            .filter(|d| if vle { d.vle } else { d.booke })
            .filter(|d| d.requires.iter().all(|f| profile.has(*f)))
            .collect();
        live.sort_by_key(|d| (-i32::from(d.priority), d.id));
        let of = |width: u8, op: u32| -> Forms {
            let shift = u32::from(width) - 6;
            live.iter()
                .filter(|d| d.width == width && op & d.mask >> shift == d.value >> shift)
                .copied()
                .collect()
        };
        let short = if vle {
            (0..64)
                .flat_map(|op| {
                    let forms = of(16, op);
                    (op << 10..(op + 1) << 10)
                        .map(move |w| forms.iter().find(|d| w & d.mask == d.value).copied())
                })
                .collect()
        } else {
            vec![]
        };
        Decoder {
            vle,
            short,
            long: (0..64).map(|op| Bucket::new(&of(32, op))).collect(),
        }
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
        let is_short = self.vle && word <= 0xFFFF && Self::vle_length(word as u16) == 2;
        let (width, def) = if is_short {
            (16, self.short.get(word as usize).copied().flatten())
        } else {
            let bucket = self.long.get((word >> 26) as usize);
            (32, bucket.and_then(|b| b.find(word)))
        };
        let Some(def) = def else {
            return Err(DecodeError::Illegal { word, width });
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
