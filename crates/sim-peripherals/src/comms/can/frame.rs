use serde::{Deserialize, Serialize};

/// Bits after the stuffed part of a frame: CRC delimiter, ACK slot, ACK delimiter and 7 EOF.
pub const TAIL_BITS: u32 = 10;
pub const INTERMISSION_BITS: u64 = 3;
const MAX_DATA: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CanFormat {
    #[default]
    Classic,
    /// CAN FD.
    Fd {
        /// ISO 11898-1 format, with a stuff count. The original CAN FD format has none.
        iso: bool,
        /// Bit rate switch: the data phase runs at the data bit rate.
        brs: bool,
        /// Error state indicator: the sender is error-passive.
        esi: bool,
    },
}

/// A CAN data or remote frame in classic or CAN FD format.
///
/// Purpose: Frame content and its exact bits on the wire.
/// Rationale: The CAN FD layout, CRC lengths, polynomials and fixed stuff bits follow the
/// MPC5748G manual. In CAN FD all bits before the CRC field are known, and the CRC field has a
/// fixed length, so the frame duration never depends on a CRC value.
/// Assumptions: The manual says that the ISO format adds a 3-bit stuff count and a parity bit,
/// but not where. They are taken as the first four bits of the CRC sequence, so that one more
/// fixed stuff bit follows them.
/// Reference: Req: MCU-024, plans/20261230_215228_e200-sim-parallel-build.md
/// Reference: MPC5748G Reference Manual Rev. 7.1, 43.4.39, 43.4.40, 43.5.9.1 and 43.5.9.2
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CanFrame {
    /// 11-bit or 29-bit identifier, right-aligned.
    pub id: u32,
    pub extended: bool,
    /// Classic format only.
    pub remote: bool,
    pub format: CanFormat,
    /// Data length code as sent. In classic format, values above 8 still carry 8 data bytes.
    pub dlc: u8,
    #[serde(with = "halves")]
    pub data: [u8; MAX_DATA],
}

/// Serde implements arrays up to 32 elements.
mod halves {
    use super::MAX_DATA;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    type Halves = [[u8; MAX_DATA / 2]; 2];

    pub fn serialize<S: Serializer>(data: &[u8; MAX_DATA], s: S) -> Result<S::Ok, S::Error> {
        let mut halves = Halves::default();
        halves.as_flattened_mut().copy_from_slice(data);
        halves.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; MAX_DATA], D::Error> {
        let mut data = [0; MAX_DATA];
        data.copy_from_slice(Halves::deserialize(d)?.as_flattened());
        Ok(data)
    }
}

impl Default for CanFrame {
    fn default() -> Self {
        CanFrame {
            id: 0,
            extended: false,
            remote: false,
            format: CanFormat::Classic,
            dlc: 0,
            data: [0; MAX_DATA],
        }
    }
}

/// Data bytes of a CAN FD length code (MPC5748G RM table 43-10).
fn fd_len(dlc: u8) -> usize {
    match dlc {
        0..=8 => dlc.into(),
        9..=12 => 12 + 4 * usize::from(dlc - 9),
        13 => 32,
        14 => 48,
        _ => 64,
    }
}

impl CanFrame {
    /// A classic data frame. `None` when the identifier or the length does not fit.
    pub fn data(id: u32, extended: bool, payload: &[u8]) -> Option<Self> {
        Self::with_format(id, extended, CanFormat::Classic, payload)
    }

    /// A data frame. `None` when the identifier does not fit, or when no length code of the
    /// format stands for the length of the payload.
    pub fn with_format(id: u32, extended: bool, format: CanFormat, payload: &[u8]) -> Option<Self> {
        let limit = if extended { 1 << 29 } else { 1 << 11 };
        if id >= limit {
            return None;
        }
        let last = if format == CanFormat::Classic { 8 } else { 15 };
        let dlc = (0..=last).find(|&dlc| fd_len(dlc) == payload.len())?;
        let mut data = [0; MAX_DATA];
        data[..payload.len()].copy_from_slice(payload);
        Some(CanFrame {
            id,
            extended,
            remote: false,
            format,
            dlc,
            data,
        })
    }

    pub fn is_fd(&self) -> bool {
        self.format != CanFormat::Classic
    }
    /// Whether the data phase runs at the data bit rate.
    pub fn switches_rate(&self) -> bool {
        matches!(self.format, CanFormat::Fd { brs: true, .. })
    }

    pub fn data_len(&self) -> usize {
        if self.remote {
            0
        } else if self.is_fd() {
            fd_len(self.dlc)
        } else {
            usize::from(self.dlc.min(8))
        }
    }

    /// Unstuffed bits from SOF to the end of the data field. `true` is recessive.
    fn body(&self) -> Vec<bool> {
        let mut b = Bits(Vec::with_capacity(128));
        b.push(0, 1);
        if self.extended {
            b.push(self.id >> 18, 11);
            b.push(0b11, 2); // SRR, IDE
            b.push(self.id, 18);
        } else {
            b.push(self.id, 11);
        }
        // RTR in classic format, the dominant RRS in CAN FD.
        b.push(u32::from(self.remote), 1);
        if !self.extended {
            b.push(0, 1); // IDE
        }
        match self.format {
            CanFormat::Classic => b.push(0, if self.extended { 2 } else { 1 }),
            CanFormat::Fd { brs, esi, .. } => {
                b.push(0b10, 2); // EDL, r0
                b.push(u32::from(brs), 1);
                b.push(u32::from(esi), 1);
            }
        }
        b.push(u32::from(self.dlc), 4);
        for byte in &self.data[..self.data_len()] {
            b.push(u32::from(*byte), 8);
        }
        b.0
    }

    /// Unstuffed bits of a classic frame from SOF to the end of the CRC sequence.
    pub fn bits(&self) -> Vec<bool> {
        let mut b = Bits(self.body());
        let crc = crc15(&b.0);
        b.push(u32::from(crc), 15);
        b.0
    }

    /// CRC of a classic frame.
    pub fn crc(&self) -> u16 {
        crc15(&self.body())
    }

    /// CRC sequence as sent. `None` for the ISO CAN FD format: the manuals say that its CRC
    /// calculation differs from the original one, but not how.
    ///
    /// Assumptions: The CRC of the original CAN FD format starts at zero, as in classic CAN.
    /// The manual gives no initial value.
    pub fn sent_crc(&self) -> Option<u32> {
        match self.format {
            CanFormat::Classic => Some(self.crc().into()),
            CanFormat::Fd { iso: true, .. } => None,
            CanFormat::Fd { .. } if self.crc_bits() == 17 => {
                Some(crc(&self.stuffed_bits(), 17, 0x3685B))
            }
            CanFormat::Fd { .. } => Some(crc(&self.stuffed_bits(), 21, 0x30_2899)),
        }
    }

    fn crc_bits(&self) -> u32 {
        match (self.is_fd(), self.data_len()) {
            (false, _) => 15,
            (true, 0..=16) => 17,
            (true, _) => 21,
        }
    }

    /// Bits on the wire that arbitration can compare, stuff bits included: from SOF to the CRC
    /// sequence in classic format, and to the end of the data field in CAN FD.
    pub fn stuffed_bits(&self) -> Vec<bool> {
        if !self.is_fd() {
            return stuff(&self.bits());
        }
        // After the last data bit comes a fixed stuff bit, never a second one.
        let mut body = self.body();
        let last = body.pop();
        let mut wire = stuff(&body);
        wire.extend(last);
        wire
    }

    /// Wire bits from SOF to the last bit of the CRC sequence. This is also the position of the
    /// CRC delimiter.
    pub fn stuffed_len(&self) -> u32 {
        let wire = self.stuffed_bits().len() as u32;
        let CanFormat::Fd { iso, .. } = self.format else {
            return wire;
        };
        let sequence = self.crc_bits() + if iso { 4 } else { 0 };
        wire + 1 + sequence + sequence / 4
    }

    /// Exact frame length in bit times, SOF to the last EOF bit.
    pub fn wire_bits(&self) -> u32 {
        self.stuffed_len() + TAIL_BITS
    }

    /// Position on the wire of the bit that tells CAN FD from classic format.
    pub(crate) fn edl_position(&self) -> u32 {
        self.wire_position(if self.extended { 33 } else { 14 })
    }
    /// Position on the wire of the BRS bit of a CAN FD frame.
    pub(crate) fn brs_position(&self) -> u32 {
        self.wire_position(if self.extended { 35 } else { 16 })
    }
    fn wire_position(&self, unstuffed: usize) -> u32 {
        let body = self.body();
        stuff(&body[..unstuffed.min(body.len())]).len() as u32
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

/// Remainder of a bitwise CRC with initial value 0. The polynomial includes its highest term.
fn crc(bits: &[bool], width: u32, polynomial: u32) -> u32 {
    let top = 1 << width;
    bits.iter().fold(0, |crc, &bit| {
        let next = (crc << 1) ^ if bit { top } else { 0 };
        if next & top != 0 {
            next ^ polynomial
        } else {
            next
        }
    })
}

/// CRC-15 of CAN 2.0: x15+x14+x10+x8+x7+x4+x3+1, initial value 0.
pub fn crc15(bits: &[bool]) -> u16 {
    crc(bits, 15, 0xC599) as u16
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
