use serde::{Deserialize, Serialize};

/// Bits after the stuffed part of a frame: CRC delimiter, ACK slot, ACK delimiter and 7 EOF.
pub const TAIL_BITS: u32 = 10;
pub const INTERMISSION_BITS: u64 = 3;

/// A classic CAN data or remote frame.
///
/// Reference: Req: MCU-024, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CanFrame {
    /// 11-bit or 29-bit identifier, right-aligned.
    pub id: u32,
    pub extended: bool,
    pub remote: bool,
    /// Data length code as sent. Values above 8 still carry 8 data bytes.
    pub dlc: u8,
    pub data: [u8; 8],
}

impl CanFrame {
    /// `None` when the identifier or the length does not fit.
    pub fn data(id: u32, extended: bool, payload: &[u8]) -> Option<Self> {
        let limit = if extended { 1 << 29 } else { 1 << 11 };
        if id >= limit || payload.len() > 8 {
            return None;
        }
        let mut data = [0; 8];
        data[..payload.len()].copy_from_slice(payload);
        Some(CanFrame {
            id,
            extended,
            remote: false,
            dlc: payload.len() as u8,
            data,
        })
    }

    pub fn data_len(&self) -> usize {
        if self.remote {
            0
        } else {
            usize::from(self.dlc.min(8))
        }
    }

    /// Unstuffed bits from SOF to the end of the CRC sequence. `true` is recessive.
    pub fn bits(&self) -> Vec<bool> {
        let mut b = Bits(Vec::with_capacity(128));
        b.push(0, 1);
        if self.extended {
            b.push(self.id >> 18, 11);
            b.push(0b11, 2); // SRR, IDE
            b.push(self.id, 18);
            b.push(u32::from(self.remote), 1);
            b.push(0, 2);
        } else {
            b.push(self.id, 11);
            b.push(u32::from(self.remote), 1);
            b.push(0, 2);
        }
        b.push(u32::from(self.dlc), 4);
        for byte in &self.data[..self.data_len()] {
            b.push(u32::from(*byte), 8);
        }
        let crc = crc15(&b.0);
        b.push(u32::from(crc), 15);
        b.0
    }

    pub fn crc(&self) -> u16 {
        let bits = self.bits();
        crc15(&bits[..bits.len() - 15])
    }

    /// Bits on the wire from SOF to the CRC sequence, stuff bits included.
    pub fn stuffed_bits(&self) -> Vec<bool> {
        stuff(&self.bits())
    }

    /// Exact frame length in bit times, SOF to the last EOF bit.
    pub fn wire_bits(&self) -> u32 {
        self.stuffed_bits().len() as u32 + TAIL_BITS
    }

    /// Arbitration field length in unstuffed bits after SOF, the RTR bit included.
    pub(crate) fn arbitration_bits(extended: bool) -> usize {
        if extended { 32 } else { 12 }
    }
}

struct Bits(Vec<bool>);
impl Bits {
    fn push(&mut self, value: u32, count: u32) {
        self.0
            .extend((0..count).rev().map(|i| (value >> i) & 1 != 0));
    }
}

/// CRC-15 of CAN 2.0, polynomial 0x4599 (x15+x14+x10+x8+x7+x4+x3+1), initial value 0.
pub fn crc15(bits: &[bool]) -> u16 {
    bits.iter().fold(0u16, |crc, &bit| {
        let feedback = bit != (crc & 0x4000 != 0);
        let next = (crc << 1) & 0x7FFF;
        if feedback { next ^ 0x4599 } else { next }
    })
}

/// Inserts a complementary bit after five equal bits. Stuff bits count for the next run.
pub fn stuff(bits: &[bool]) -> Vec<bool> {
    let mut out = Vec::with_capacity(bits.len() + bits.len() / 4);
    let mut run = 0;
    for &bit in bits {
        run = if out.last() == Some(&bit) { run + 1 } else { 1 };
        out.push(bit);
        if run == 5 {
            out.push(!bit);
            run = 1;
        }
    }
    out
}

/// Protocol errors of CAN 2.0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CanError {
    /// Sent recessive, saw dominant.
    Bit1,
    /// Sent dominant, saw recessive.
    Bit0,
    Ack,
    Crc,
    Form,
    Stuff,
}

/// Fault confinement counters.
///
/// Reference: Req: MCU-024, plans/20261230_215228_e200-sim-parallel-build.md
/// Reference: MPC5744P Reference Manual Rev. 6, 45.3.8
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Confinement {
    pub tec: u16,
    pub rec: u16,
    pub bus_off: bool,
}

impl Confinement {
    pub fn passive(&self) -> bool {
        self.tec >= 128 || self.rec >= 128
    }
    /// Raises the transmit counter. Returns whether the node went bus-off.
    pub fn tx_error(&mut self, by: u16) -> bool {
        self.tec = self.tec.saturating_add(by);
        let off = self.tec > 255 && !self.bus_off;
        if off {
            *self = Confinement {
                bus_off: true,
                ..Default::default()
            };
        }
        off
    }
    pub fn rx_error(&mut self, by: u16) {
        // The register field is 8 bits, and the counter stops once the node is passive.
        if self.rec < 128 {
            self.rec = (self.rec + by).min(255);
        }
    }
    pub fn tx_ok(&mut self) {
        self.tec = self.tec.saturating_sub(1);
    }
    pub fn rx_ok(&mut self) {
        // The manual allows any value from 119 to 127 here. This model uses 127.
        self.rec = if self.rec > 127 {
            127
        } else {
            self.rec.saturating_sub(1)
        };
    }
}
