use e200_isa::{CoreProfile, DecodeError, Decoder, Op};
use std::sync::Arc;

const SLOTS: usize = 4096;

#[derive(Clone, Copy, Debug)]
struct Slot {
    real: u32,
    word: u32,
    vle: bool,
    op: Op,
}

/// Decoded instructions by physical address.
///
/// Purpose: Avoid decoding the same instruction again.
/// Rationale: The core fetches from the bus every time, and an entry is used only for the
/// encoding it was made from. A write by any master therefore needs no notice, and a run with
/// an empty cache gives the same result.
/// Constraints: Not part of a snapshot and never a difference between two cores.
/// Reference: Req: IMPL-011, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, Default)]
pub struct DecodeCache {
    /// Decoders for Book E and VLE pages.
    decoders: [Option<Arc<Decoder>>; 2],
    slots: Vec<Option<Slot>>,
}

impl PartialEq for DecodeCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl DecodeCache {
    // Without this the result is copied twice, and this runs for every instruction.
    #[inline(always)]
    pub fn decode(
        &mut self,
        profile: &CoreProfile,
        real: u32,
        word: u32,
        vle: bool,
        pc: u32,
    ) -> Result<Op, DecodeError> {
        if let Some(Some(s)) = self.slots.get((real >> 1) as usize % SLOTS)
            && (s.real, s.word, s.vle) == (real, word, vle)
        {
            return Ok(Op { pc, ..s.op });
        }
        self.decode_new(profile, real, word, vle, pc)
    }

    #[cold]
    fn decode_new(
        &mut self,
        profile: &CoreProfile,
        real: u32,
        word: u32,
        vle: bool,
        pc: u32,
    ) -> Result<Op, DecodeError> {
        if self.slots.is_empty() {
            self.slots.resize(SLOTS, None);
        }
        let slot = &mut self.slots[(real >> 1) as usize % SLOTS];
        let op = self.decoders[usize::from(vle)]
            .get_or_insert_with(|| Arc::new(Decoder::new(profile, vle)))
            .decode(word, pc)?;
        *slot = Some(Slot {
            real,
            word,
            vle,
            op,
        });
        Ok(op)
    }

    /// Forgets all entries. Results do not change.
    pub fn clear(&mut self) {
        self.slots.clear();
    }
}
