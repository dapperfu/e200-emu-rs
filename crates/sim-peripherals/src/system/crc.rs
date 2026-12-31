//! Cyclic redundancy check unit. Sources: MPC5744P Reference Manual, chapter 67; MPC5748G
//! Reference Manual, chapter 78. The MPC5748G has one context and a fourth polynomial.
use super::regs::*;
use crate::{Capability, CapabilityStatus::*, Ctx, Peripheral, ResetKind};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CrcConfig {
    pub contexts: u32,
    /// POLYG = 11 selects CRC-8-H2F. Without it, the value is reserved.
    pub h2f: bool,
}

impl CrcConfig {
    pub const MPC5744P: Self = CrcConfig {
        contexts: 3,
        h2f: false,
    };
    pub const MPC5748G: Self = CrcConfig {
        contexts: 1,
        h2f: true,
    };
}

const INV: u32 = 1;
const SWAP: u32 = 2;
const SWAP_BITWISE: u32 = 0x10;
const SWAP_BYTEWISE: u32 = 0x20;

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len()
    }
}

/// Reference: Req: MCU-008, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Crc {
    h2f: bool,
    map: Map,
    st: St,
}

impl Crc {
    pub fn new(cfg: CrcConfig) -> Self {
        let mut regs = Vec::new();
        for i in 0..cfg.contexts {
            let base = 0x10 * i;
            // Every second context starts with the CRC-32 polynomial.
            regs.push(Reg::new("CFG", base, (i & 1) << 2, 0x3F));
            regs.push(Reg::new("INP", base + 4, 0, u32::MAX));
            regs.push(Reg::new("CSTAT", base + 8, u32::MAX, u32::MAX));
            regs.push(Reg::ro("OUTP", base + 12, u32::MAX));
        }
        let map = Map::new(regs, Reserved::Denied);
        Crc {
            h2f: cfg.h2f,
            st: St {
                regs: map.reset_values(),
            },
            map,
        }
    }
}

/// Width and generator polynomial of a CFG value.
fn polynomial(cfg: u32) -> (u32, u32) {
    match cfg >> 2 & 3 {
        0 => (16, 0x1021),
        1 => (32, 0x04C1_1DB7),
        2 => (8, 0x1D),
        _ => (8, 0x2F),
    }
}

fn low(bits: u32) -> u32 {
    u32::MAX >> (32 - bits)
}

/// Shifts `bits` bits of `data` into the signature, the least significant bit first.
fn feed(cfg: u32, crc: u32, data: u32, bits: u32) -> u32 {
    let (width, poly) = polynomial(cfg);
    let data = if cfg & SWAP_BITWISE != 0 {
        data.reverse_bits() >> (32 - bits)
    } else if cfg & SWAP_BYTEWISE != 0 {
        data.swap_bytes() >> (32 - bits)
    } else {
        data
    };
    (0..bits).fold(crc & low(width), |crc, i| {
        let feedback = (crc >> (width - 1) ^ data >> i) & 1;
        crc << 1 & low(width) ^ (poly * feedback)
    })
}

fn output(cfg: u32, status: u32) -> u32 {
    let mask = low(polynomial(cfg).0);
    let mut v = status & mask;
    if cfg & SWAP != 0 {
        v = v.reverse_bits() >> mask.leading_zeros();
    }
    if cfg & INV != 0 {
        v ^= mask;
    }
    status & !mask | v
}

impl Block for Crc {
    block_store!("CRC");

    fn view(&self, h: Hit) -> Option<u32> {
        Some(match h.reg.name {
            "OUTP" => output(self.val(h.slot - 3), self.val(h.slot - 1)),
            _ => self.val(h.slot),
        })
    }
    fn get(&mut self, h: Hit, _ctx: &mut Ctx) -> Result<u32, Fault> {
        Ok(self.view(h).unwrap_or(0))
    }
    fn set(&mut self, h: Hit, data: u32, lanes: u32, _ctx: &mut Ctx) -> Result<(), Fault> {
        if h.reg.name == "CFG" && data & lanes & 0xC == 0xC && !self.h2f {
            return unsupported("CFG[POLYG] = 11 is reserved");
        }
        self.store(h, data, lanes);
        if h.reg.name == "INP" {
            let v = (data & lanes) >> lanes.trailing_zeros();
            let crc = feed(
                self.val(h.slot - 1),
                self.val(h.slot + 1),
                v,
                lanes.count_ones(),
            );
            self.put(h.slot + 1, crc);
        }
        Ok(())
    }
}

impl Peripheral for Crc {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, _ctx: &mut Ctx) {
        self.st.regs = self.map.reset_values();
    }
    fn capabilities(&self) -> Vec<Capability> {
        vec![
            cap("signature computation", Modeled, "RM 67.6"),
            cap(
                "configuration phase",
                Partial,
                "CFG and CSTAT stay writable; the manual does not define the end of the phase",
            ),
        ]
    }
}
