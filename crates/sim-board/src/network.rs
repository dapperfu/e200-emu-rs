//! Frame-level CAN networks between controllers and an outside node.
use serde::{Deserialize, Serialize};
use sim_kernel::SimTime;
use sim_mcu::control::CanFrame;
use sim_peripherals::comms::can::{self, CanBus, CanFormat, CanIndication, CanLink, CanRequest};
use std::collections::VecDeque;

/// A controller: index of the device and of the peripheral in it.
pub type Member = (usize, usize);

/// Purpose: Connect CAN controllers of any devices, and let a front end send and watch frames.
/// Rationale: The outside node acknowledges, as a bus analyzer on the bench does. Without it a
/// single ECU would repeat its first frame for ever.
/// Constraints: No pin carries these frames, see [`CanBus`]. A frame from outside keeps the
/// source name it was sent with. The outside node uses the bit rates of the controller that
/// joined last, and reads CAN FD as soon as one controller does. It is error-passive while it
/// sends a frame that says so.
/// Reference: Req: BOARD-007, BOARD-011, BOARD-014, BOARD-015, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Network {
    pub name: String,
    pub members: Vec<Member>,
    bus: CanBus,
    links: Vec<Option<CanLink>>,
    outside: Option<CanLink>,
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
            links: vec![None; members.len()],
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
        for (node, link) in a.links.into_iter().chain(b.links).enumerate() {
            if let Some(link) = link {
                all.request(now, node, CanRequest::Attach(link));
            }
        }
        Ok(all)
    }

    pub fn request(&mut self, now: SimTime, node: usize, request: CanRequest) {
        match &request {
            CanRequest::Attach(link) => {
                self.links[node] = Some(*link);
                let outside = CanLink {
                    acknowledge: true,
                    fd: link.fd.or(self.outside.and_then(|o| o.fd)),
                    ..*link
                };
                if self.outside != Some(outside) {
                    self.outside = Some(outside);
                    let attach = CanRequest::Attach(outside);
                    self.bus.request(now, self.members.len(), attach);
                }
            }
            CanRequest::Detach => self.links[node] = None,
            _ => {}
        }
        self.bus.request(now, node, request);
        self.offer(now);
    }

    /// Format of a CAN FD frame from outside. `None` while no controller has CAN FD on.
    pub fn fd_format(&self, brs: bool, esi: bool) -> Option<CanFormat> {
        let fd = self.links.iter().flatten().find_map(|l| l.fd)?;
        Some(CanFormat::Fd {
            iso: fd.iso,
            brs,
            esi,
        })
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
                error_passive: matches!(frame.format, CanFormat::Fd { esi: true, .. }),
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
            let (brs, esi) = match o.frame.format {
                CanFormat::Fd { brs, esi, .. } => (brs, esi),
                CanFormat::Classic => (false, false),
            };
            self.frames.push_back(CanFrame {
                time: o.end,
                id: o.frame.id,
                extended: o.frame.extended,
                remote: o.frame.remote,
                fd: o.frame.is_fd(),
                brs,
                esi,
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use sim_kernel::Rate;
    use sim_peripherals::comms::can::{BitCycles, FdLink, FdTiming};

    pub(crate) fn attach(fd: Option<bool>) -> CanRequest {
        // 40 MHz, 500 kbit/s and 2 Mbit/s.
        let [nominal, data] = [(80, 64), (20, 16)].map(|(bit, sample)| BitCycles { bit, sample });
        let clock = Rate::hz(40_000_000).unwrap();
        CanRequest::Attach(CanLink {
            bit_rate: Rate::hz(500_000).unwrap(),
            acknowledge: true,
            fd: fd.map(|iso| FdLink {
                timing: FdTiming {
                    clock,
                    nominal,
                    data,
                },
                iso,
            }),
        })
    }

    fn run(n: &mut Network) {
        for _ in 0..4 {
            if let Some(t) = n.next_event() {
                n.advance(t, 10, |_| "ecu.CAN_1".into());
            }
        }
    }

    /// The outside node acknowledges a CAN FD frame, and the record of a front end shows it.
    /// Verifies BOARD-011.
    #[test]
    fn can_fd_frames_reach_the_record() {
        let mut n = Network::new("CAN_1".into(), vec![(0, 0)]);
        n.request(SimTime::ZERO, 0, attach(None));
        assert_eq!(n.fd_format(false, false), None);
        n.request(SimTime::ZERO, 0, attach(Some(true)));
        let format = CanFormat::Fd {
            iso: true,
            brs: true,
            esi: false,
        };
        let frame = can::CanFrame::with_format(0x555, false, format, &[0x55; 64]).unwrap();
        let request = CanRequest::Transmit {
            frame,
            error_passive: false,
        };
        n.request(SimTime::ZERO, 0, request);
        run(&mut n);
        // And one from outside.
        let format = n.fd_format(false, true).unwrap();
        let frame = can::CanFrame::with_format(1, false, format, &[7; 12]).unwrap();
        n.send(SimTime::from_ps(1_000_000_000), frame, "external".into());
        run(&mut n);
        let seen: Vec<_> = n
            .frames
            .iter()
            .map(|f| (f.id, f.fd, f.brs, f.esi, f.data.len()))
            .collect();
        assert_eq!(
            seen,
            [(0x555, true, true, false, 64), (1, true, false, true, 12)]
        );
        // 64 bytes with the rate switch: see the test of the controller for the sum.
        assert_eq!(n.frames[0].time, SimTime::from_ps(327_000_000));
    }
}
