//! DMA channel multiplexer (DMAMUX): routes request slots to 16 eDMA channels.
//!
//! Wiring for the device, all through `trigger` and `Effect::Trigger`:
//! - sinks 0 to 63: request level of a source slot
//! - sinks [`SINK_PERIODIC`] + n: periodic trigger of channel n
//! - sinks [`SINK_DONE`] + channel: end-of-service pulse from the eDMA
//! - sources 0 to 15: request level to the eDMA channel
//! - sources [`SOURCE_DONE`] + slot: end-of-service pulse, to be passed on as `dma_done`

use super::regs::{Fault, word_registers};
use crate::{Capability, CapabilityStatus, Ctx, Effect, Peripheral, ResetKind};
use serde::{Deserialize, Serialize};

pub const SINK_PERIODIC: u16 = 64;
pub const SINK_DONE: u16 = 80;
pub const SOURCE_DONE: u16 = 64;

const ENBL: u8 = 0x80;
const TRIG: u8 = 0x40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaMuxConfig {
    /// Channels with a periodic trigger input, counted from channel 0.
    pub triggers: u8,
    /// Slots that always request, one bit each.
    pub always_on: u64,
}

impl DmaMuxConfig {
    /// MPC5744P Reference Manual Rev. 6, tables 7-17 and 7-18.
    pub fn mpc5744p() -> Self {
        DmaMuxConfig {
            triggers: 4,
            always_on: 0x3F << 24,
        }
    }
    /// MPC5748G Reference Manual Rev. 7.1, table 71-1.
    pub fn mpc5748g() -> Self {
        DmaMuxConfig {
            triggers: 2,
            always_on: 3 << 62,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct State {
    chcfg: [u8; 16],
    slots: u64,
    periodic: u16,
    /// Periodic trigger seen while the source was requesting.
    armed: u16,
    driven: u16,
}

/// Purpose: connects peripheral DMA requests to eDMA channels.
/// Rationale: firmware chooses the channel of each peripheral at run time.
/// Assumptions: a periodic trigger acts on its rising edge.
/// Constraints: two channels with the same source are both driven; the manual leaves this open.
/// Reference: Req: MCU-029, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Debug)]
pub struct DmaMux {
    cfg: DmaMuxConfig,
    st: State,
}

impl DmaMux {
    pub fn new(cfg: DmaMuxConfig) -> Self {
        DmaMux {
            cfg,
            st: State::default(),
        }
    }

    fn valid(&self, _: &State) -> bool {
        true
    }

    fn requesting(&self, cfg: u8) -> bool {
        (self.st.slots | self.cfg.always_on) >> (cfg & 63) & 1 != 0
    }

    fn update(&mut self, ctx: &mut Ctx) {
        for ch in 0..16u8 {
            let cfg = self.st.chcfg[usize::from(ch)];
            let bit = 1u16 << ch;
            let request = cfg & ENBL != 0 && self.requesting(cfg);
            let gated = cfg & TRIG != 0 && ch < self.cfg.triggers;
            if !request || !gated {
                self.st.armed &= !bit;
            }
            let level = request && (!gated || self.st.armed & bit != 0);
            if level != (self.st.driven & bit != 0) {
                self.st.driven ^= bit;
                ctx.push(Effect::Trigger {
                    source: u16::from(ch),
                    level,
                });
            }
        }
    }

    fn pk(&self, word: u32) -> Option<u32> {
        let at = word as usize;
        let bytes: [u8; 4] = self.st.chcfg.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(u32::from_be_bytes(bytes))
    }

    fn rd(&mut self, word: u32, _mask: u32, _ctx: &mut Ctx) -> Result<u32, Fault> {
        self.pk(word).ok_or(Fault::Denied)
    }

    fn wr(&mut self, word: u32, value: u32, mask: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let new = super::regs::merge(self.pk(word).ok_or(Fault::Denied)?, value, mask);
        for (i, byte) in new.to_be_bytes().into_iter().enumerate() {
            let ch = word as usize + i;
            if self.st.chcfg[ch] != byte {
                self.st.chcfg[ch] = byte;
                self.st.armed &= !(1 << ch);
            }
        }
        self.update(ctx);
        Ok(())
    }
}

impl Peripheral for DmaMux {
    word_registers!();

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        self.st.chcfg = [0; 16];
        self.st.armed = 0;
        self.update(ctx);
    }

    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        if sink < SINK_PERIODIC {
            let bit = 1u64 << sink;
            self.st.slots = if level {
                self.st.slots | bit
            } else {
                self.st.slots & !bit
            };
        } else if sink < SINK_DONE {
            let bit = 1u16 << (sink - SINK_PERIODIC);
            if level && self.st.periodic & bit == 0 {
                // `update` drops the arming again when the source is not requesting.
                self.st.armed |= bit;
            }
            self.st.periodic = if level {
                self.st.periodic | bit
            } else {
                self.st.periodic & !bit
            };
        } else if let Some(&cfg) = self.st.chcfg.get(usize::from(sink - SINK_DONE)) {
            if level {
                self.st.armed &= !(1 << (sink - SINK_DONE));
            }
            if cfg & ENBL != 0 {
                ctx.push(Effect::Trigger {
                    source: SOURCE_DONE + u16::from(cfg & 63),
                    level,
                });
            }
        } else {
            return ctx.unsupported(format!("DMAMUX input {sink}"));
        }
        self.update(ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![Capability {
            feature: "DMAMUX routing and periodic triggers".into(),
            status: CapabilityStatus::Modeled,
            note: "MPC5744P RM 23.4".into(),
        }]
    }
}
