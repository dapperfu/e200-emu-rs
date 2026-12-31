//! Times of the wire bits of a frame, with one or two bit rates.

use super::frame::CanFrame;
use serde::{Deserialize, Serialize};
use sim_kernel::{Rate, SimTime, TickClock};

/// Bits from the start of an error flag to the end of the error delimiter.
const ERROR_FLAG_AND_DELIMITER: u64 = 14;

/// Lengths in cycles of the protocol engine clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BitCycles {
    pub bit: u32,
    /// Start of the bit to its sample point. At most `bit`.
    pub sample: u32,
}

/// Bit timing of a node that takes part in CAN FD traffic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FdTiming {
    /// Protocol engine clock.
    pub clock: Rate,
    pub nominal: BitCycles,
    pub data: BitCycles,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct DataPhase {
    timing: FdTiming,
    /// Wire position of the BRS bit. The data bit rate starts at its sample point.
    brs: u32,
    /// Wire position of the CRC delimiter. The data bit rate ends at its sample point.
    delimiter: u32,
}

/// Purpose: Tell when each wire bit of a frame ends.
/// Rationale: Both bit times are whole numbers of cycles of one clock, so the times are exact.
/// Constraints: The times are those of the transmitter.
/// Reference: Req: MCU-024, BOARD-011, plans/20261230_215228_e200-sim-parallel-build.md
/// Reference: MPC5748G Reference Manual Rev. 7.1, 43.5.9.2 and figure 43-3
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameClock {
    /// Nominal bit clock, started at SOF.
    nominal: TickClock,
    data: Option<DataPhase>,
}

impl FrameClock {
    pub fn new(sof: SimTime, bit_rate: Rate, fd: Option<FdTiming>, frame: &CanFrame) -> Self {
        FrameClock {
            nominal: TickClock::new(sof, bit_rate),
            data: fd
                .filter(|_| frame.switches_rate())
                .map(|timing| DataPhase {
                    timing,
                    brs: frame.brs_position(),
                    delimiter: frame.stuffed_len(),
                }),
        }
    }

    pub fn start(&self) -> SimTime {
        self.nominal.epoch()
    }
    pub fn bit_rate(&self) -> Rate {
        self.nominal.rate()
    }

    /// End of the first `bits` wire bits of a frame without error.
    pub fn after(&self, bits: u32) -> SimTime {
        self.edge(bits.into(), u32::MAX)
    }

    /// End of the error delimiter when all nodes see an error in wire bit `bit`.
    pub fn after_error(&self, bit: u32) -> SimTime {
        self.edge(u64::from(bit) + 1 + ERROR_FLAG_AND_DELIMITER, bit)
    }

    /// Whether an error in wire bit `bit` belongs to a data phase with the data bit rate.
    pub fn in_data_phase(&self, bit: u32) -> bool {
        self.data.is_some_and(|d| bit > d.brs && bit <= d.delimiter)
    }

    /// Wire bit that is on the bus at `now`.
    pub fn bit_at(&self, now: SimTime) -> u32 {
        let Some(d) = self.data else {
            return self.nominal.ticks_at(now).try_into().unwrap_or(u32::MAX);
        };
        // No frame is longer than its data phase and the bits around it.
        let end = d.delimiter.saturating_add(super::frame::TAIL_BITS);
        (0..end).find(|&n| self.after(n + 1) > now).unwrap_or(end)
    }

    /// End of `bits` wire bits. The nominal bit rate returns at the sample point of the CRC
    /// delimiter or of the bit with an error, whichever comes first.
    fn edge(&self, bits: u64, error: u32) -> SimTime {
        let time = match self.data {
            Some(d) if bits > d.brs.into() && error > d.brs => {
                let FdTiming {
                    clock,
                    nominal,
                    data,
                } = d.timing;
                let [n, ns, f, fs] =
                    [nominal.bit, nominal.sample, data.bit, data.sample].map(u64::from);
                let (first, last) = (u64::from(d.brs), u64::from(d.delimiter.min(error)));
                let mut cycles = first * n + ns + f.saturating_sub(fs);
                cycles += bits.min(last).saturating_sub(first + 1) * f;
                if bits > last {
                    cycles += fs + n.saturating_sub(ns) + (bits - last - 1) * n;
                }
                TickClock::new(self.start(), clock).edge(cycles)
            }
            _ => self.nominal.edge(bits),
        };
        time.unwrap_or(SimTime::MAX)
    }
}
