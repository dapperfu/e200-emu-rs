//! A bridge between a simulated CAN network and a host CAN interface.
//!
//! Purpose: Let host tools see and send frames, without losing repeatability silently.
//! Rationale: A live frame gets the virtual time at which it was admitted. That time depends
//! on the host, so every admitted frame can be recorded, and a recording gives the same run.
//! Constraints: The kernel does not report frames it drops when its receive buffer is full.
//! Reference: Req: SAFE-006, SAFE-007, SAFE-008, COMM-004, COMM-005, ENV-005, plans/20261230_215228_e200-sim-parallel-build.md

use crate::server::Adapter;
use sim_kernel::SimTime;
use sim_mcu::control::{CanFrame, SimControl};
use sim_protocol::wire::RecordedFrame;
use std::io::{self, BufRead, Write};

/// The host side of a bridge.
pub trait CanPort {
    /// The next waiting frame. Its time and source are ignored.
    fn receive(&mut self) -> io::Result<Option<CanFrame>>;
    fn send(&mut self, frame: &CanFrame) -> io::Result<()>;
}

impl<P: CanPort + ?Sized> CanPort for Box<P> {
    fn receive(&mut self) -> io::Result<Option<CanFrame>> {
        (**self).receive()
    }
    fn send(&mut self, frame: &CanFrame) -> io::Result<()> {
        (**self).send(frame)
    }
}

/// Counts of a bridge. A dropped frame was not delivered and is not in the recording.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CanStats {
    pub admitted: u64,
    pub sent: u64,
    /// Host frames that the simulation refused.
    pub dropped_in: u64,
    /// Simulated frames that the host refused, or that the simulator dropped before they were read.
    pub dropped_out: u64,
    /// Failures of the interface or of the recording.
    pub errors: u64,
    pub last_error: Option<String>,
}

pub struct CanBridge<P> {
    port: P,
    network: String,
    /// Picoseconds from now to the admission of a frame. At least one.
    delay: u64,
    record: Option<Box<dyn Write>>,
    /// Next simulated frame to send, unknown until the first pump.
    cursor: Option<u64>,
    last: SimTime,
    stats: CanStats,
}

/// Host frames taken in one pump. The rest waits in the kernel.
const PER_PUMP: usize = 256;

impl<P: CanPort> CanBridge<P> {
    /// Frames already on the network are not sent. Every admitted frame goes to `record`.
    pub fn new(port: P, network: &str, record: Option<Box<dyn Write>>) -> Self {
        CanBridge {
            port,
            network: network.into(),
            delay: 1000,
            record,
            cursor: None,
            last: SimTime::ZERO,
            stats: CanStats::default(),
        }
    }
    pub fn stats(&self) -> &CanStats {
        &self.stats
    }
    /// Ends the bridge and completes the recording.
    pub fn finish(mut self) -> io::Result<CanStats> {
        if let Some(r) = &mut self.record {
            r.flush()?;
        }
        Ok(self.stats)
    }
    fn failed(&mut self, e: impl ToString) {
        self.stats.errors += 1;
        self.stats.last_error = Some(e.to_string());
    }
    fn send_out(&mut self, sim: &dyn SimControl) {
        // Going back in time means that a snapshot was restored.
        let known = self.cursor.filter(|_| sim.now() >= self.last);
        self.last = sim.now();
        let mut cursor = known.unwrap_or(0);
        loop {
            let batch = match sim.can_frames(&self.network, cursor, PER_PUMP) {
                Ok(r) => r,
                Err(e) => return self.failed(e),
            };
            cursor = batch.next;
            if known.is_some() {
                self.stats.dropped_out += batch.lost;
            }
            self.cursor = Some(cursor);
            if batch.frames.is_empty() {
                return;
            }
            // Frames from outside are not sent back to the outside.
            let outside = |f: &&CanFrame| f.source.starts_with("external");
            for f in batch.frames.iter().filter(|f| !outside(f)) {
                if known.is_none() {
                    continue;
                }
                match self.port.send(f) {
                    Ok(()) => self.stats.sent += 1,
                    Err(e) => {
                        self.stats.dropped_out += 1;
                        self.stats.last_error = Some(e.to_string());
                    }
                }
            }
        }
    }
    fn take_in(&mut self, sim: &mut dyn SimControl) {
        for _ in 0..PER_PUMP {
            let mut frame = match self.port.receive() {
                Ok(Some(f)) => f,
                Ok(None) => return,
                Err(e) => return self.failed(e),
            };
            frame.source = "external".into();
            let sent = match sim.now().after(self.delay) {
                Ok(t) => {
                    frame.time = t;
                    sim.can_send(&self.network, frame.clone())
                        .map_err(|e| e.to_string())
                }
                Err(e) => Err(e.to_string()),
            };
            if let Err(e) = sent {
                self.stats.dropped_in += 1;
                self.stats.last_error = Some(e);
                continue;
            }
            self.stats.admitted += 1;
            if let Some(r) = &mut self.record {
                let line = RecordedFrame {
                    network: self.network.clone(),
                    frame: frame.into(),
                };
                let written = serde_json::to_string(&line)
                    .map_err(io::Error::other)
                    .and_then(|l| writeln!(r, "{l}"));
                if let Err(e) = written {
                    self.failed(e);
                }
            }
        }
    }
}

impl<P: CanPort> Adapter for CanBridge<P> {
    fn pump(&mut self, sim: &mut dyn SimControl) {
        self.send_out(sim);
        self.take_in(sim);
    }
}

/// Schedules the frames of a recording. All of it is checked before the first frame is
/// scheduled. Returns the number of frames.
pub fn replay(sim: &mut dyn SimControl, recording: impl BufRead) -> io::Result<usize> {
    let bad = |n: usize, e: String| {
        io::Error::new(io::ErrorKind::InvalidData, format!("line {}: {e}", n + 1))
    };
    let mut frames = vec![];
    let mut last = sim.now();
    let room = sim
        .config()
        .limits
        .queued_events
        .saturating_sub(sim.pending_events());
    for (n, line) in recording.lines().enumerate() {
        let r: RecordedFrame = serde_json::from_str(&line?).map_err(|e| bad(n, e.to_string()))?;
        sim.can_frames(&r.network, 0, 0)
            .map_err(|e| bad(n, e.to_string()))?;
        let frame = r.frame.checked().map_err(|e| bad(n, e.message))?;
        if frame.time < last {
            return Err(bad(n, format!("{} is before {last}", frame.time)));
        }
        if frames.len() == room {
            return Err(bad(n, format!("only {room} more events can be queued")));
        }
        last = frame.time;
        frames.push((r.network, frame));
    }
    let count = frames.len();
    for (n, (network, frame)) in frames.into_iter().enumerate() {
        sim.can_send(&network, frame)
            .map_err(|e| bad(n, format!("{e}, after {n} scheduled frames")))?;
    }
    Ok(count)
}

/// Which host interfaces a bridge may open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HostCan {
    /// Only `vcan` and `vxcan` interfaces.
    #[default]
    VirtualOnly,
    /// Also real buses. Frames then reach real hardware.
    PhysicalAllowed,
}

#[cfg(target_os = "linux")]
pub use linux::SocketCan;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use socketcan::{
        CanAnyFrame, CanDataFrame, CanFdFrame, CanFdSocket, CanRemoteFrame, EmbeddedFrame,
        ExtendedId, Id, Socket, StandardId,
    };
    use std::path::Path;

    /// A raw socket on one host CAN interface.
    pub struct SocketCan {
        socket: CanFdSocket,
    }

    /// True for `vcan` and `vxcan`. Everything that is not clearly virtual counts as
    /// physical. A serial adapter can appear under `virtual` too, hence the name check.
    fn is_virtual(interface: &str) -> bool {
        let link = Path::new("/sys/class/net").join(interface);
        let known = interface.starts_with("vcan") || interface.starts_with("vxcan");
        known
            && std::fs::canonicalize(&link).is_ok_and(|p| p.starts_with("/sys/devices/virtual/net"))
            && !link.join("device").exists()
    }

    fn is_up(interface: &str) -> bool {
        // IFF_UP, linux/if.h
        std::fs::read_to_string(Path::new("/sys/class/net").join(interface).join("flags"))
            .ok()
            .and_then(|t| u32::from_str_radix(t.trim().trim_start_matches("0x"), 16).ok())
            .is_some_and(|flags| flags & 1 != 0)
    }

    fn is_can(interface: &str) -> bool {
        // ARPHRD_CAN, linux/if_arp.h
        std::fs::read_to_string(Path::new("/sys/class/net").join(interface).join("type"))
            .is_ok_and(|t| t.trim() == "280")
    }

    impl SocketCan {
        /// Opens an existing interface. Never creates or configures one.
        pub fn open(interface: &str, allow: HostCan) -> io::Result<Self> {
            let refuse = |kind, text: &str| {
                Err(io::Error::new(
                    kind,
                    format!("CAN interface '{interface}' {text}"),
                ))
            };
            if interface.is_empty() || interface.contains(['/', '.']) || !is_can(interface) {
                return refuse(io::ErrorKind::NotFound, "does not exist");
            }
            if allow == HostCan::VirtualOnly && !is_virtual(interface) {
                return refuse(
                    io::ErrorKind::PermissionDenied,
                    "can reach real hardware, which needs an explicit option",
                );
            }
            if !is_up(interface) {
                return refuse(io::ErrorKind::NetworkDown, "is down");
            }
            let socket = CanFdSocket::open(interface)?;
            socket.set_nonblocking(true)?;
            Ok(SocketCan { socket })
        }
    }

    fn to_host(f: &CanFrame) -> Option<CanAnyFrame> {
        let id: Id = if f.extended {
            ExtendedId::new(f.id)?.into()
        } else {
            StandardId::new(u16::try_from(f.id).ok()?)?.into()
        };
        Some(match (f.fd, f.remote) {
            (true, _) => {
                let mut frame = CanFdFrame::new(id, &f.data)?;
                frame.set_brs(f.brs);
                frame.set_esi(f.esi);
                frame.into()
            }
            (_, true) => CanRemoteFrame::new_remote(id, f.data.len())?.into(),
            _ => CanDataFrame::new(id, &f.data)?.into(),
        })
    }

    /// `None` for an error frame, which is not a frame on the bus.
    fn from_host(f: CanAnyFrame) -> Option<CanFrame> {
        let (brs, esi) = match &f {
            CanAnyFrame::Fd(d) => (d.is_brs(), d.is_esi()),
            _ => (false, false),
        };
        let (fd, remote, data) = match &f {
            CanAnyFrame::Normal(d) => (false, false, d.data().to_vec()),
            CanAnyFrame::Remote(r) => (false, true, vec![0; r.dlc()]),
            CanAnyFrame::Fd(d) => (true, false, d.data().to_vec()),
            CanAnyFrame::Error(_) => return None,
        };
        let (id, extended) = match f.id() {
            Id::Standard(i) => (i.as_raw().into(), false),
            Id::Extended(i) => (i.as_raw(), true),
        };
        Some(CanFrame {
            time: SimTime::ZERO,
            id,
            extended,
            remote,
            fd,
            brs,
            esi,
            data,
            source: String::new(),
        })
    }

    impl CanPort for SocketCan {
        fn receive(&mut self) -> io::Result<Option<CanFrame>> {
            loop {
                match self.socket.read_frame() {
                    Ok(f) => {
                        if let Some(f) = from_host(f) {
                            return Ok(Some(f));
                        }
                    }
                    Err(e) if crate::link::not_ready(&e) => return Ok(None),
                    Err(e) => return Err(e),
                }
            }
        }
        fn send(&mut self, frame: &CanFrame) -> io::Result<()> {
            let f = to_host(frame).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "not a valid CAN frame")
            })?;
            self.socket.write_frame(&f)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn frames_convert_both_ways() {
            let frame = |id, extended, remote, fd, n: usize| CanFrame {
                time: SimTime::ZERO,
                id,
                extended,
                remote,
                fd,
                brs: false,
                esi: false,
                data: if remote {
                    vec![0; n]
                } else {
                    (1..=n as u8).collect()
                },
                source: String::new(),
            };
            // 0x12 as an extended identifier must not turn into a standard one.
            for f in [
                frame(0x7FF, false, false, false, 8),
                frame(0x12, true, false, false, 0),
                frame(0x1FFF_FFFF, true, true, false, 5),
                frame(0x12, true, false, true, 64),
                frame(1, false, false, true, 12),
            ] {
                assert_eq!(from_host(to_host(&f).unwrap()), Some(f));
            }
            for (brs, esi) in [(true, false), (false, true), (true, true)] {
                let f = CanFrame {
                    brs,
                    esi,
                    ..frame(1, false, false, true, 12)
                };
                assert_eq!(from_host(to_host(&f).unwrap()), Some(f));
            }
            assert_eq!(
                to_host(&frame(0x800, false, false, false, 0)),
                None::<CanAnyFrame>
            );
            assert!(to_host(&frame(1, false, false, false, 9)).is_none());
        }

        #[test]
        fn other_interfaces_are_refused() {
            let kind = |name| {
                SocketCan::open(name, HostCan::VirtualOnly)
                    .err()
                    .unwrap()
                    .kind()
            };
            for name in ["", "lo", "../net/lo", "nonexistent0"] {
                assert_eq!(kind(name), io::ErrorKind::NotFound, "{name}");
            }
            assert!(!is_virtual("can0") && !is_virtual("lo"));
        }
    }
}

/// SocketCAN exists only on Linux (ENV-005).
#[cfg(not(target_os = "linux"))]
pub struct SocketCan;

#[cfg(not(target_os = "linux"))]
impl SocketCan {
    pub fn open(_: &str, _: HostCan) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "SocketCAN is available only on Linux",
        ))
    }
}

#[cfg(not(target_os = "linux"))]
impl CanPort for SocketCan {
    fn receive(&mut self) -> io::Result<Option<CanFrame>> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn send(&mut self, _: &CanFrame) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
