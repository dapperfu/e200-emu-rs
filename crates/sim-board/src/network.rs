//! Frame-level CAN networks between controllers and an outside node.
use serde::{Deserialize, Serialize};
use sim_kernel::{Rate, SimTime};
use sim_mcu::control::CanFrame;
use sim_peripherals::comms::can::{self, CanBus, CanIndication, CanRequest};
use std::collections::VecDeque;

/// A controller: index of the device and of the peripheral in it.
pub type Member = (usize, usize);

/// Purpose: Connect CAN controllers of any devices, and let a front end send and watch frames.
/// Rationale: The outside node acknowledges, as a bus analyzer on the bench does. Without it a
/// single ECU would repeat its first frame for ever.
/// Constraints: No pin carries these frames, see [`CanBus`]. A frame from outside keeps the
/// source name it was sent with.
/// Reference: Req: BOARD-007, BOARD-011, BOARD-014, BOARD-015, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Network {
    pub name: String,
    pub members: Vec<Member>,
    bus: CanBus,
    rates: Vec<Option<(Rate, bool)>>,
    outside: Option<Rate>,
    /// Frames from outside with their source names.
    sending: VecDeque<(can::CanFrame, String)>,
    offered: bool,
    pub frames: VecDeque<CanFrame>,
    /// Number of frames dropped from the front of `frames`.
    pub dropped: u64,
}

impl Network {
    pub fn new(name: String, members: Vec<Member>) -> Self {
        Network {
            name,
            bus: CanBus::new(members.len() + 1),
            rates: vec![None; members.len()],
            members,
            outside: None,
            sending: VecDeque::new(),
            offered: false,
            frames: VecDeque::new(),
            dropped: 0,
        }
    }

    /// Joins two quiet networks. Controllers that are on the bus stay on it. The frame log
    /// starts again.
    pub fn join(name: &str, now: SimTime, a: Network, b: Network) -> Result<Network, String> {
        for n in [&a, &b] {
            if n.bus.next_event().is_some() || !n.sending.is_empty() {
                return Err(format!("the CAN network {} is busy", n.name));
            }
        }
        let members = [a.members, b.members].concat();
        let mut all = Network::new(name.to_owned(), members);
        for (node, rate) in a.rates.into_iter().chain(b.rates).enumerate() {
            if let Some((bit_rate, acknowledge)) = rate {
                let request = CanRequest::Attach {
                    bit_rate,
                    acknowledge,
                };
                all.request(now, node, request);
            }
        }
        Ok(all)
    }

    pub fn request(&mut self, now: SimTime, node: usize, request: CanRequest) {
        match &request {
            CanRequest::Attach {
                bit_rate,
                acknowledge,
            } => {
                self.rates[node] = Some((*bit_rate, *acknowledge));
                if self.outside != Some(*bit_rate) {
                    self.outside = Some(*bit_rate);
                    let attach = CanRequest::Attach {
                        bit_rate: *bit_rate,
                        acknowledge: true,
                    };
                    self.bus.request(now, self.members.len(), attach);
                }
            }
            CanRequest::Detach => self.rates[node] = None,
            _ => {}
        }
        self.bus.request(now, node, request);
        self.offer(now);
    }

    pub fn send(&mut self, now: SimTime, frame: can::CanFrame, source: String) {
        self.sending.push_back((frame, source));
        self.offer(now);
    }
    fn offer(&mut self, now: SimTime) {
        if let (Some((frame, _)), Some(_), false) =
            (self.sending.front(), self.outside, self.offered)
        {
            let request = CanRequest::Transmit {
                frame: *frame,
                error_passive: false,
            };
            self.bus.request(now, self.members.len(), request);
            self.offered = true;
        }
    }

    pub fn next_event(&self) -> Option<SimTime> {
        self.bus.next_event()
    }

    /// Moves the bus on and returns the messages to the controllers. `name` gives the name of a
    /// controller. The log keeps `limit` frames.
    pub fn advance(
        &mut self,
        now: SimTime,
        limit: usize,
        name: impl Fn(Member) -> String,
    ) -> Vec<(Member, CanIndication)> {
        let deliveries = self.bus.advance(now);
        for o in self.bus.take_log() {
            if o.error.is_some() {
                continue;
            }
            if self.frames.len() >= limit.max(1) {
                self.frames.pop_front();
                self.dropped += 1;
            }
            let source = match self.members.get(o.node) {
                Some(m) => name(*m),
                None => self.sending.front().map_or(String::new(), |s| s.1.clone()),
            };
            self.frames.push_back(CanFrame {
                time: o.end,
                id: o.frame.id,
                extended: o.frame.extended,
                remote: o.frame.remote,
                fd: false,
                data: o.frame.data[..o.frame.data_len()].to_vec(),
                source,
            });
        }
        let mut out = vec![];
        for (node, message) in deliveries {
            if let Some(m) = self.members.get(node) {
                out.push((*m, message));
            } else if let CanIndication::End {
                transmitter: true,
                error,
                ..
            } = message
            {
                self.offered = false;
                if error.is_none() {
                    self.sending.pop_front();
                }
                self.offer(now);
            }
        }
        out
    }
}
