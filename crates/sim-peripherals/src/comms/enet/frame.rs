//! Ethernet frame checks and the IP accelerator functions.

use std::ops::Range;

pub const PAUSE_ADDRESS: [u8; 6] = [0x01, 0x80, 0xC2, 0x00, 0x00, 0x01];
pub const TYPE_CONTROL: u16 = 0x8808;
const TYPE_VLAN: u16 = 0x8100;
const TYPE_IPV4: u16 = 0x0800;
const TYPE_IPV6: u16 = 0x86DD;
const ICMP: u8 = 1;
const TCP: u8 = 6;
const UDP: u8 = 17;

/// CRC-32 register after `bytes`, without the final inversion.
fn crc_register(bytes: &[u8]) -> u32 {
    bytes.iter().fold(!0, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |c, _| {
            (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())
        })
    })
}

/// Frame check sequence. It follows the frame with the low byte first.
pub fn crc32(bytes: &[u8]) -> u32 {
    !crc_register(bytes)
}

/// Bit number in the 64-entry address hash table: the upper six bits of the CRC register.
pub fn hash(address: &[u8]) -> u32 {
    crc_register(address) >> 26
}

/// Splits off the check sequence and tells whether it is correct.
pub fn check(frame: &[u8]) -> (&[u8], bool) {
    let (body, fcs) = frame.split_at(frame.len().saturating_sub(4));
    (body, fcs == crc32(body).to_le_bytes())
}

pub fn half(bytes: &[u8], at: usize) -> Option<u16> {
    let pair = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([pair[0], pair[1]]))
}

/// One's complement sum of 16-bit words. A last odd byte is the upper half of a word.
fn sum(start: u32, bytes: &[u8]) -> u32 {
    bytes.chunks(2).fold(start, |acc, pair| {
        let low = pair.get(1).copied().unwrap_or(0);
        let next = acc + u32::from(u16::from_be_bytes([pair[0], low]));
        (next & 0xFFFF) + (next >> 16)
    })
}

/// VLAN tag control field, type or length of the payload, and payload position.
pub fn ethertype(frame: &[u8]) -> (Option<u16>, u16, usize) {
    match half(frame, 12) {
        Some(TYPE_VLAN) => (half(frame, 14), half(frame, 16).unwrap_or(0), 18),
        kind => (None, kind.unwrap_or(0), 14),
    }
}

/// An IP datagram found in a frame.
pub struct Ip {
    pub v6: bool,
    pub fragment: bool,
    pub protocol: u8,
    pub header: Range<usize>,
    pub payload: Range<usize>,
}

impl Ip {
    /// `None` for other frames and for datagrams that do not fit the frame.
    pub fn find(frame: &[u8]) -> Option<Self> {
        let (_, kind, start) = ethertype(frame);
        let first = *frame.get(start)?;
        let (header, end, protocol, fragment) = match (kind, first >> 4) {
            (TYPE_IPV4, 4) => {
                let header = usize::from(first & 0xF) * 4;
                let total = usize::from(half(frame, start + 2)?);
                let fragment = half(frame, start + 6)? & 0x3FFF != 0;
                (header, total, *frame.get(start + 9)?, fragment)
            }
            (TYPE_IPV6, 6) => {
                let length = usize::from(half(frame, start + 4)?);
                (40, 40 + length, *frame.get(start + 6)?, false)
            }
            _ => return None,
        };
        let (body, end) = (start + header, start + end);
        // An IPv4 header has at least five words; three bytes of payload are the minimum.
        (header >= 20 && end >= body + 3 && end <= frame.len()).then_some(Ip {
            v6: kind == TYPE_IPV6,
            fragment,
            protocol,
            header: start..body,
            payload: body..end,
        })
    }

    pub fn header_ok(&self, frame: &[u8]) -> bool {
        self.v6 || sum(0, &frame[self.header.clone()]) == 0xFFFF
    }

    /// Position of the checksum in the protocol header, for a known protocol.
    fn checksum_at(&self) -> Option<usize> {
        let (offset, length) = match self.protocol {
            ICMP => (2, 4),
            TCP => (16, 20),
            UDP => (6, 8),
            _ => return None,
        };
        let fits = self.payload.len() >= length && !self.fragment;
        fits.then_some(self.payload.start + offset)
    }

    /// Sum over the protocol data and, for TCP and UDP, the pseudo-header.
    fn protocol_sum(&self, frame: &[u8]) -> u32 {
        let mut acc = self.payload_sum(frame);
        if self.protocol != ICMP {
            let addresses = if self.v6 { 8..40 } else { 12..20 };
            let at = self.header.start;
            acc = sum(acc, &frame[at + addresses.start..at + addresses.end]);
            // The length fits 16 bits because it comes from the IP header.
            acc = sum(acc, &(self.payload.len() as u32).to_be_bytes());
            acc = sum(acc, &[0, self.protocol]);
        }
        acc
    }

    pub fn payload_sum(&self, frame: &[u8]) -> u32 {
        sum(0, &frame[self.payload.clone()])
    }

    /// `None` for an unknown protocol or a fragment.
    pub fn protocol_ok(&self, frame: &[u8]) -> Option<bool> {
        let at = self.checksum_at()?;
        let absent = self.protocol == UDP && !self.v6 && half(frame, at) == Some(0);
        Some(absent || self.protocol_sum(frame) == 0xFFFF)
    }

    /// Length of the IP and protocol headers in words.
    pub fn header_words(&self, frame: &[u8]) -> u16 {
        let protocol = match (self.checksum_at(), self.protocol) {
            (None, _) => 0,
            (_, ICMP) => 1,
            (_, UDP) => 2,
            _ => u16::from(frame[self.payload.start + 12] >> 4),
        };
        (self.header.len() / 4) as u16 + protocol
    }

    /// Writes the header checksum. The field was cleared by software.
    pub fn insert_header_checksum(&self, frame: &mut [u8]) {
        if !self.v6 {
            let value = !(sum(0, &frame[self.header.clone()]) as u16);
            let at = self.header.start + 10;
            frame[at..at + 2].copy_from_slice(&value.to_be_bytes());
        }
    }

    pub fn insert_protocol_checksum(&self, frame: &mut [u8]) {
        if let Some(at) = self.checksum_at() {
            let mut value = !(self.protocol_sum(frame) as u16);
            if value == 0 && self.protocol == UDP {
                value = 0xFFFF;
            }
            frame[at..at + 2].copy_from_slice(&value.to_be_bytes());
        }
    }
}

/// A pause frame without check sequence, padded to the minimum length.
pub fn pause(source: [u8; 6], opcode_and_quanta: u32) -> Vec<u8> {
    let mut frame = PAUSE_ADDRESS.to_vec();
    frame.extend(source);
    frame.extend(TYPE_CONTROL.to_be_bytes());
    frame.extend(opcode_and_quanta.to_be_bytes());
    frame.resize(60, 0);
    frame
}

/// Six bytes of ones and then the address sixteen times, anywhere in the frame.
pub fn is_magic(frame: &[u8], own: [u8; 6]) -> bool {
    let mut pattern = vec![0xFF; 6];
    pattern.extend(own.repeat(16));
    frame.windows(pattern.len()).any(|w| w == pattern)
}
