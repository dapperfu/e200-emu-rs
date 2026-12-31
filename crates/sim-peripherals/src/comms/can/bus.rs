//! Frame-level CAN bus.

use super::clock::{FdTiming, FrameClock};
use super::frame::{CanError, CanFormat, CanFrame, INTERMISSION_BITS, TAIL_BITS};
use crate::StateError;
use crate::comms::regs;
use serde::{Deserialize, Serialize};
use sim_kernel::{Rate, SimTime, TickClock};

/// How a node takes part in CAN FD traffic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FdLink {
    pub timing: FdTiming,
    /// The node uses the ISO 11898-1 format, not the original CAN FD format.
    pub iso: bool,
}

/// How a node takes part in bus traffic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanLink {
    pub bit_rate: Rate,
    /// False for listen-only and bus-off nodes.
    pub acknowledge: bool,
    /// `None` for a node that knows only classic frames.
    pub fd: Option<FdLink>,
}

/// Controller to bus. This is the content of `Effect::Frame`, postcard-encoded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CanRequest {
    /// The controller takes part in bus traffic. Sent again when a parameter changes.
    Attach(CanLink),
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
        /// The error was in a data phase with the data bit rate.
        fast: bool,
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
    attached: Option<CanLink>,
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
    /// The error is in a data phase with the data bit rate.
    fast: bool,
    /// Silent nodes that cannot read this CAN FD frame, and whether they fail in its data phase.
    lost: Vec<(usize, bool)>,
    clock: FrameClock,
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
/// Constraints: A receiver destroys a frame that it cannot read: its nominal or data bit rate
/// differs by more than 0.5 %, it has the other CAN FD format, or it knows only classic frames.
/// The position of that error is fixed, not computed. An error-passive receiver destroys the
/// frame too, although its error flag is recessive.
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

/// Assumed distance from the first bit that a receiver misreads to its error.
const MISMATCH_BIT: u32 = 6;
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
            CanRequest::Attach(link) => n.attached = Some(link),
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
        if let Some(a) = &mut self.active
            && a.error.is_none()
        {
            let bit = a.clock.bit_at(now).saturating_add(5);
            a.error = Some(CanError::Stuff);
            a.fast = a.clock.in_data_phase(bit);
            a.end = a.clock.after_error(bit);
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
            let t = TickClock::new(a.end, a.clock.bit_rate());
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
                    start: a.clock.start(),
                    end: a.end,
                    node: i,
                    frame: a.frame,
                    error: a.error,
                });
            }
            let lost = a.lost.iter().find(|l| l.0 == i);
            let (error, fast) = match (a.error, lost) {
                (None, Some(&(_, fast))) => (Some(CanError::Stuff), fast),
                (error, _) => (error, a.fast),
            };
            out.push((
                i,
                CanIndication::End {
                    frame: a.frame,
                    transmitter,
                    error,
                    fast,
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
            Some((i, n.offer?.0, n.attached?))
        };
        let offers: Vec<(usize, CanFrame, CanLink)> =
            self.nodes.iter().enumerate().filter_map(offer).collect();
        // Wired-AND arbitration: at the first difference the dominant bit stays on the bus.
        let mut winners: Vec<&(usize, CanFrame, CanLink)> = Vec::new();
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
        let Some(&&(first, frame, link)) = winners.first() else {
            return;
        };
        let timing = link.fd.map(|fd| fd.timing);
        let clock = FrameClock::new(now, link.bit_rate, timing, &frame);
        let stuffed = frame.stuffed_len();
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
        if error.is_none() {
            let readers = peers().filter(|p| p.acknowledge);
            let found = readers.filter_map(|p| misread(&p, &link, &frame));
            if let Some((bit, seen)) = found.min_by_key(|m| m.0) {
                error = Some(seen);
                error_bit = bit;
            }
        }
        if error.is_none() && !peers().any(|p| p.acknowledge) {
            error = Some(CanError::Ack);
            error_bit = stuffed + 1;
        }
        let end = match error {
            None => clock.after(stuffed + TAIL_BITS),
            Some(_) => clock.after_error(error_bit),
        };
        let fast = error.is_some() && clock.in_data_phase(error_bit);
        let senders: Vec<usize> = winners.iter().map(|w| w.0).collect();
        let lost = |(i, n): (usize, &Node)| {
            let node = n.attached.filter(|n| !n.acknowledge && frame.is_fd())?;
            let (bit, _) = misread(&node, &link, &frame)?;
            Some((i, clock.in_data_phase(bit)))
        };
        let lost = self.nodes.iter().enumerate().filter_map(lost).collect();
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
            fast,
            lost,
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

/// The wire bit in which a node destroys a frame that it cannot read, and the error that the
/// transmitter sees. `None` when the node can read the frame.
///
/// Rationale: A node without CAN FD reads the EDL bit as a reserved bit and the rest as a classic
/// frame, which ends in an error frame. The manuals of the FlexCAN do not describe this. The one
/// of another CAN controller does.
/// Reference: MPC5777C Reference Manual Rev. 8, 41.5.1.3
fn misread(node: &CanLink, sender: &CanLink, frame: &CanFrame) -> Option<(u32, CanError)> {
    if differs(node.bit_rate, sender.bit_rate) {
        return Some((MISMATCH_BIT, CanError::Stuff));
    }
    let CanFormat::Fd { iso, brs, .. } = frame.format else {
        return None;
    };
    let Some(fd) = node.fd else {
        return Some((frame.edl_position() + MISMATCH_BIT, CanError::Bit1));
    };
    let rate = |t: FdTiming| t.clock.divided_by(t.data.bit.into());
    let other_rate = || match (rate(fd.timing), sender.fd.and_then(|s| rate(s.timing))) {
        (Some(a), Some(b)) => differs(a, b),
        _ => true,
    };
    if brs && other_rate() {
        return Some((frame.brs_position() + MISMATCH_BIT, CanError::Bit1));
    }
    // The CRC fields of the two formats differ.
    (fd.iso != iso).then(|| (frame.stuffed_len() - 1, CanError::Bit1))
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
