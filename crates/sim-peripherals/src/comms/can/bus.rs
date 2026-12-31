//! Frame-level CAN bus.

use super::frame::{CanError, CanFrame, INTERMISSION_BITS, TAIL_BITS};
use crate::StateError;
use crate::comms::regs;
use serde::{Deserialize, Serialize};
use sim_kernel::{Rate, SimTime, TickClock};

/// Controller to bus. This is the content of `Effect::Frame`, postcard-encoded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CanRequest {
    /// The controller takes part in bus traffic. `acknowledge` is false for listen-only and
    /// bus-off nodes. Sent again when a parameter changes.
    Attach { bit_rate: Rate, acknowledge: bool },
    /// The controller leaves the bus. A transmission in progress is destroyed.
    Detach,
    /// Offer a frame for the next arbitration. Replaces an earlier offer that has not started.
    Transmit {
        frame: CanFrame,
        error_passive: bool,
    },
    /// Take back an offer that has not started.
    Withdraw,
}

/// Bus to controller. This is the content of `Peripheral::frame`, postcard-encoded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CanIndication {
    /// Start of frame. `transmitter` tells the winner of the arbitration. A node that offered
    /// a frame and sees `false` has lost, and its offer stays pending on the bus.
    Start { transmitter: bool },
    /// The last bit of EOF, or the last bit of the error delimiter, has passed.
    End {
        frame: CanFrame,
        transmitter: bool,
        error: Option<CanError>,
    },
}

macro_rules! codec {
    ($t:ty) => {
        impl $t {
            pub fn encode(&self) -> Vec<u8> {
                regs::save(self)
            }
            pub fn decode(bytes: &[u8]) -> Result<Self, StateError> {
                regs::load(bytes, |_| true)
            }
        }
    };
}
codec!(CanRequest);
codec!(CanIndication);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Node {
    attached: Option<(Rate, bool)>,
    offer: Option<(CanFrame, bool)>,
    /// End of the 8 recessive bits this node must wait after its last transmission if it is
    /// error-passive.
    hold: SimTime,
}

impl Node {
    /// Earliest start of this node's offer.
    fn ready(&self, idle_at: SimTime) -> Option<SimTime> {
        let (_, passive) = self.offer?;
        self.attached?;
        Some(if passive {
            idle_at.max(self.hold)
        } else {
            idle_at
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Active {
    frame: CanFrame,
    /// Usually one node. Two nodes that send the same frame at once both transmit it.
    senders: Vec<usize>,
    error: Option<CanError>,
    clock: TickClock,
    end: SimTime,
}

/// A completed or failed transmission, for traces.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanObservation {
    pub start: SimTime,
    pub end: SimTime,
    pub node: usize,
    pub frame: CanFrame,
    pub error: Option<CanError>,
}

/// Error to apply to an upcoming transmission.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanFault {
    /// Wire bit, counted from SOF as 0, in which all nodes detect the error.
    pub bit: u32,
    pub error: CanError,
}

/// Purpose: Frame-level CAN network with one scheduled event per frame boundary.
/// Rationale: Frame times come from the transmitter's bit timing and the exact stuffed length,
/// so application-level timing holds without simulating bits.
/// Constraints: This mode has no pin waveform. It cannot show pin timing, sample points,
/// resynchronization, transceiver delay or any physical-layer behavior.
/// Constraints: A receiver whose bit rate differs by more than 0.5 % destroys the frame. The
/// position of that error is fixed, not computed.
/// Reference: Req: BOARD-011, BOARD-014, BOARD-015, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanBus {
    nodes: Vec<Node>,
    active: Option<Active>,
    /// Earliest SOF after the last frame and its intermission.
    idle_at: SimTime,
    faults: Vec<CanFault>,
    log: Vec<CanObservation>,
}

/// Message for a node, produced by `CanBus::advance`.
pub type Delivery = (usize, CanIndication);

const MISMATCH_BIT: u32 = 6;
const ERROR_FLAG_AND_DELIMITER: u64 = 14;
const SUSPEND_BITS: u64 = 8;

impl CanBus {
    /// What observations from this bus cannot demonstrate (BOARD-014).
    pub const FIDELITY_NOTE: &'static str = "frame-level CAN: no pin-level timing or physical-layer behavior can be demonstrated from these observations";

    pub fn new(nodes: usize) -> Self {
        CanBus {
            nodes: vec![Node::default(); nodes],
            active: None,
            idle_at: SimTime::ZERO,
            faults: Vec::new(),
            log: Vec::new(),
        }
    }

    pub fn save(&self) -> Vec<u8> {
        regs::save(self)
    }
    pub fn load(bytes: &[u8]) -> Result<Self, StateError> {
        regs::load(bytes, |b: &CanBus| {
            let n = b.nodes.len();
            b.active
                .as_ref()
                .is_none_or(|a| a.senders.iter().all(|&s| s < n))
        })
    }

    /// Applies an error to the next transmission that has none yet. Calls queue up.
    pub fn inject(&mut self, fault: CanFault) {
        self.faults.push(fault);
    }

    /// Takes the finished transmissions since the last call.
    pub fn take_log(&mut self) -> Vec<CanObservation> {
        std::mem::take(&mut self.log)
    }

    /// Handles a request. Requests made at one instant must all be given before `advance` is
    /// called for that instant, so that they take part in the same arbitration.
    pub fn request(&mut self, now: SimTime, node: usize, request: CanRequest) {
        let Some(n) = self.nodes.get_mut(node) else {
            return;
        };
        // An idle bus can start a frame now, not in the past.
        self.idle_at = self.idle_at.max(now);
        let running = self
            .active
            .as_ref()
            .is_some_and(|a| a.senders.contains(&node));
        match request {
            CanRequest::Attach {
                bit_rate,
                acknowledge,
            } => n.attached = Some((bit_rate, acknowledge)),
            CanRequest::Detach => {
                *n = Node::default();
                if running {
                    self.truncate(now);
                }
            }
            CanRequest::Transmit {
                frame,
                error_passive,
            } if n.attached.is_some() => n.offer = Some((frame, error_passive)),
            CanRequest::Transmit { .. } => {}
            CanRequest::Withdraw => n.offer = None,
        }
    }

    /// A transmitter vanished: the others see six equal bits, then send an error frame.
    fn truncate(&mut self, now: SimTime) {
        if let Some(a) = &mut self.active {
            let at = a.clock.ticks_at(now) + 6 + ERROR_FLAG_AND_DELIMITER;
            if a.error.is_none() {
                a.error = Some(CanError::Stuff);
                a.end = a.clock.edge(at).unwrap_or(SimTime::MAX);
            }
        }
    }

    pub fn next_event(&self) -> Option<SimTime> {
        match &self.active {
            Some(a) => Some(a.end),
            None => self
                .nodes
                .iter()
                .filter_map(|n| n.ready(self.idle_at))
                .min(),
        }
    }

    /// Handles everything due at or before `now`. Deliveries are in node order.
    pub fn advance(&mut self, now: SimTime) -> Vec<Delivery> {
        let mut out = Vec::new();
        if self.active.as_ref().is_some_and(|a| a.end <= now) {
            self.finish(&mut out);
        } else if self.active.is_none() && self.next_event().is_some_and(|t| t <= now) {
            self.start(now, &mut out);
        }
        out
    }

    fn finish(&mut self, out: &mut Vec<Delivery>) {
        let Some(a) = self.active.take() else { return };
        let after = |bits: u64| {
            let t = TickClock::new(a.end, a.clock.rate());
            t.edge(bits).unwrap_or(SimTime::MAX)
        };
        self.idle_at = after(INTERMISSION_BITS);
        for (i, n) in self.nodes.iter_mut().enumerate() {
            if n.attached.is_none() {
                continue;
            }
            let transmitter = a.senders.contains(&i);
            if transmitter {
                self.log.push(CanObservation {
                    start: a.clock.epoch(),
                    end: a.end,
                    node: i,
                    frame: a.frame,
                    error: a.error,
                });
            }
            out.push((
                i,
                CanIndication::End {
                    frame: a.frame,
                    transmitter,
                    error: a.error,
                },
            ));
        }
        let hold = after(INTERMISSION_BITS + SUSPEND_BITS);
        for &s in &a.senders {
            if let Some(n) = self.nodes.get_mut(s) {
                n.hold = hold;
            }
        }
    }

    fn start(&mut self, now: SimTime, out: &mut Vec<Delivery>) {
        let offer = |(i, n): (usize, &Node)| {
            n.ready(self.idle_at).filter(|&t| t <= now)?;
            Some((i, n.offer?.0, n.attached?.0))
        };
        let offers: Vec<(usize, CanFrame, Rate)> =
            self.nodes.iter().enumerate().filter_map(offer).collect();
        // Wired-AND arbitration: at the first difference the dominant bit stays on the bus.
        let mut winners: Vec<&(usize, CanFrame, Rate)> = Vec::new();
        let mut error = None;
        let mut error_bit = 0;
        for offer in &offers {
            let Some(best) = winners.first() else {
                winners.push(offer);
                continue;
            };
            let (a, b) = (best.1.stuffed_bits(), offer.1.stuffed_bits());
            let Some(at) = (0..a.len().min(b.len())).find(|&i| a[i] != b[i]) else {
                winners.push(offer);
                continue;
            };
            let recessive = if a[at] { best.1 } else { offer.1 };
            let decided = unstuffed_index(&recessive, at)
                .is_some_and(|i| i <= CanFrame::arbitration_bits(recessive.extended));
            if !decided {
                // Same identifier, different content: the recessive sender sees a bit error.
                error = Some(CanError::Bit1);
                error_bit = at as u32;
                winners.push(offer);
            } else if a[at] {
                winners = vec![offer];
                error = None;
            }
        }
        let Some(&&(first, frame, rate)) = winners.first() else {
            return;
        };
        let clock = TickClock::new(now, rate);
        let stuffed = frame.stuffed_bits().len() as u32;
        let peers = || {
            self.nodes
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != first)
                .filter_map(|(_, n)| n.attached)
        };
        if error.is_none() && !self.faults.is_empty() {
            let fault = self.faults.remove(0);
            error = Some(fault.error);
            error_bit = fault.bit.min(stuffed + TAIL_BITS - 1);
        }
        if error.is_none() && peers().any(|(r, ack)| ack && differs(r, rate)) {
            error = Some(CanError::Stuff);
            error_bit = MISMATCH_BIT;
        }
        if error.is_none() && !peers().any(|(_, ack)| ack) {
            error = Some(CanError::Ack);
            error_bit = stuffed + 1;
        }
        let bits = match error {
            None => u64::from(stuffed + TAIL_BITS),
            Some(_) => u64::from(error_bit) + 1 + ERROR_FLAG_AND_DELIMITER,
        };
        let end = clock.edge(bits).unwrap_or(SimTime::MAX);
        let senders: Vec<usize> = winners.iter().map(|w| w.0).collect();
        for (i, n) in self.nodes.iter_mut().enumerate() {
            let transmitter = senders.contains(&i);
            if transmitter {
                n.offer = None;
            }
            if n.attached.is_some() {
                out.push((i, CanIndication::Start { transmitter }));
            }
        }
        self.active = Some(Active {
            frame,
            senders,
            error,
            clock,
            end,
        });
    }
}

/// Index in the unstuffed sequence of wire bit `at`. `None` for a stuff bit.
fn unstuffed_index(frame: &CanFrame, at: usize) -> Option<usize> {
    let bits = frame.bits();
    let (mut run, mut last, mut wire) = (0, None, 0);
    for (i, &bit) in bits.iter().enumerate() {
        if wire == at {
            return Some(i);
        }
        run = if last == Some(bit) { run + 1 } else { 1 };
        last = Some(bit);
        wire += 1;
        if run == 5 {
            if wire == at {
                return None;
            }
            wire += 1;
            (run, last) = (1, Some(!bit));
        }
    }
    None
}

/// Whether two rates differ by more than 0.5 %.
fn differs(a: Rate, b: Rate) -> bool {
    let x = u128::from(a.numerator()) * u128::from(b.denominator());
    let y = u128::from(b.numerator()) * u128::from(a.denominator());
    match x.abs_diff(y).checked_mul(200) {
        Some(d) => d > x,
        None => true,
    }
}
