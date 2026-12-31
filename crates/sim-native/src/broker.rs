//! A client of `vcand`, the CAN broker of the vcan-gui project.
//!
//! Purpose: Give the simulation host CAN interfaces on Windows, which has no SocketCAN.
//! Rationale: The protocol is one line of JSON and a fixed binary layout. The crates of the
//! project would bring in an async runtime, and their receive call can wait on Windows.
//! Constraints: One thread. Nothing here waits for the broker once the interface is joined.
//! Reference: vcan-gui, crates/vcan-protocol/src/control.rs and data.rs, protocol version 1
//! Reference: Req: NET-010, NET-011, SAFE-007, SEC-004, plans/20261231_141251_host-can-and-run-modes.md

use crate::can::{CanPort, HostCan};
use crate::link::not_ready;
use serde_json::{Value, json};
use sim_kernel::SimTime;
use sim_mcu::control::CanFrame;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

/// Where the broker listens unless its configuration says otherwise.
pub const DEFAULT_BROKER: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 29536);

const VERSION: u8 = 1;
const HEADER: usize = 28;
const FRAME: u8 = 1;
const TX_ERROR: u8 = 2;
const DROPPED: u8 = 3;

const EXTENDED: u16 = 1;
const REMOTE: u16 = 1 << 1;
const FD: u16 = 1 << 2;
const BRS: u16 = 1 << 3;
const ESI: u16 = 1 << 4;

const CONNECT: Duration = Duration::from_millis(500);
const REPLY: Duration = Duration::from_secs(5);
/// Time for the last frames to reach the broker when the port is closed.
const FAREWELL: Duration = Duration::from_secs(1);
/// A reply longer than this is not one.
const MAX_REPLY: usize = 1 << 20;
/// Bytes that may wait while the broker does not read. About ten thousand frames.
const MAX_WAITING: usize = 512 << 10;

/// One interface of the broker.
pub struct BrokerCan {
    stream: TcpStream,
    interface: u32,
    received: Vec<u8>,
    waiting: Vec<u8>,
    /// The stream cannot be read any more, for this reason.
    broken: Option<(ErrorKind, String)>,
}

fn error(kind: ErrorKind, text: impl Into<String>) -> io::Error {
    io::Error::new(kind, text.into())
}

fn invalid(text: impl Into<String>) -> io::Error {
    error(ErrorKind::InvalidData, text)
}

/// Sends a request and returns its result. Bytes after the reply stay in `rest`.
fn request(stream: &mut TcpStream, rest: &mut Vec<u8>, mut body: Value) -> io::Result<Value> {
    body["version"] = VERSION.into();
    stream.write_all(format!("{body}\n").as_bytes())?;
    let deadline = Instant::now() + REPLY;
    let end = loop {
        if let Some(n) = rest.iter().position(|b| *b == b'\n') {
            break n;
        }
        if rest.len() > MAX_REPLY || Instant::now() > deadline {
            return Err(invalid("the CAN broker does not answer as expected"));
        }
        let mut chunk = [0; 4096];
        match stream.read(&mut chunk) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(n) => rest.extend(&chunk[..n]),
            Err(e) if not_ready(&e) => {}
            Err(e) => return Err(e),
        }
    };
    let line: Vec<u8> = rest.drain(..=end).collect();
    let mut reply: Value = serde_json::from_slice(&line)
        .map_err(|_| invalid("the program at this address is not a CAN broker"))?;
    if reply["ok"] == true {
        return Ok(reply["result"].take());
    }
    let why = reply["error"].as_str().unwrap_or("unknown error");
    Err(io::Error::other(format!("the CAN broker refused: {why}")))
}

impl BrokerCan {
    /// Joins an interface that runs. Never creates, starts or configures one.
    ///
    /// The kind of the error tells what is wrong: `ConnectionRefused` without a broker,
    /// `NotFound` without the interface, `NetworkDown` when it does not run, and
    /// `PermissionDenied` for a real bus without permission.
    pub fn open(at: SocketAddr, interface: &str, allow: HostCan) -> io::Result<Self> {
        if !at.ip().is_loopback() {
            let text = format!("CAN broker {at}: only a broker on this computer can be used");
            return Err(error(ErrorKind::InvalidInput, text));
        }
        let mut stream = TcpStream::connect_timeout(&at, CONNECT).map_err(|e| {
            let text = format!("no CAN broker (vcand) answers at {at}: {e}");
            error(ErrorKind::ConnectionRefused, text)
        })?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(CONNECT))?;
        stream.set_write_timeout(Some(REPLY))?;
        let mut received = vec![];
        let status = request(&mut stream, &mut received, json!({"command": "status"}))?;
        let known = status["interfaces"].as_array().into_iter().flatten();
        let found = known.into_iter().find(|i| i["name"] == interface);
        let refuse =
            |kind, text: &str| Err(error(kind, format!("CAN interface '{interface}' {text}")));
        let Some(found) = found else {
            return refuse(ErrorKind::NotFound, "does not exist");
        };
        if allow == HostCan::VirtualOnly && !found["physical"].is_null() {
            return refuse(
                ErrorKind::PermissionDenied,
                "can reach real hardware, which needs an explicit option",
            );
        }
        if found["state"] != "active" {
            return refuse(ErrorKind::NetworkDown, "is not running");
        }
        let join = json!({
            "command": "open_data",
            "interfaces": [interface],
            "client": "e200-sim",
        });
        let opened = request(&mut stream, &mut received, join)?;
        let id = opened["interface_ids"][0].as_u64();
        let interface = id
            .and_then(|i| u32::try_from(i).ok())
            .ok_or_else(|| invalid("the CAN broker gave no interface number"))?;
        stream.set_nonblocking(true)?;
        Ok(BrokerCan {
            stream,
            interface,
            received,
            waiting: vec![],
            broken: None,
        })
    }

    fn fail<T>(&mut self, e: io::Error) -> io::Result<T> {
        self.broken = Some((e.kind(), e.to_string()));
        Err(e)
    }

    fn check(&self) -> io::Result<()> {
        match &self.broken {
            Some((kind, text)) => Err(error(*kind, text.clone())),
            None => Ok(()),
        }
    }

    /// Hands over as much as the broker takes now.
    fn flush(&mut self) -> io::Result<()> {
        while !self.waiting.is_empty() {
            match self.stream.write(&self.waiting) {
                Ok(0) => return self.fail(ErrorKind::WriteZero.into()),
                Ok(n) => drop(self.waiting.drain(..n)),
                Err(e) if not_ready(&e) => return Ok(()),
                Err(e) => return self.fail(e),
            }
        }
        Ok(())
    }

    /// Takes one message out of the received bytes.
    fn message(&mut self) -> io::Result<Option<Message>> {
        let Some((header, rest)) = self.received.split_first_chunk::<HEADER>() else {
            return Ok(None);
        };
        let length = match payload(header) {
            Ok(n) => n,
            Err(e) => return self.fail(e),
        };
        let Some(data) = rest.get(..length) else {
            return Ok(None);
        };
        let message = decode(header, data);
        self.received.drain(..HEADER + length);
        message.map(Some)
    }
}

enum Message {
    Frame(CanFrame),
    Notice(String),
}

fn field<const N: usize>(header: &[u8; HEADER], at: usize) -> [u8; N] {
    std::array::from_fn(|i| header[at + i])
}

/// Bytes that follow a header.
fn payload(header: &[u8; HEADER]) -> io::Result<usize> {
    let length = usize::from(header[22]);
    if header[..2] != *b"VC" || header[2] != VERSION || length > 64 {
        return Err(invalid("the CAN broker sent something else than a message"));
    }
    let remote = u16::from_le_bytes(field(header, 20)) & REMOTE != 0;
    Ok(if remote { 0 } else { length })
}

fn decode(header: &[u8; HEADER], data: &[u8]) -> io::Result<Message> {
    let value = u32::from_le_bytes(field(header, 16));
    let flags = u16::from_le_bytes(field(header, 20));
    let has = |bit| flags & bit != 0;
    match header[3] {
        FRAME => Ok(Message::Frame(CanFrame {
            time: SimTime::ZERO,
            id: value,
            extended: has(EXTENDED),
            remote: has(REMOTE),
            fd: has(FD),
            brs: has(BRS),
            esi: has(ESI),
            data: match has(REMOTE) {
                true => vec![0; header[22].into()],
                false => data.to_vec(),
            },
            source: String::new(),
        })),
        TX_ERROR => {
            let why = match value {
                1 => "the interface is not running",
                2 => "another program has reserved the interface",
                3 => "the adapter refused it or timed out",
                _ => "unknown reason",
            };
            Ok(Message::Notice(format!("a frame was not sent: {why}")))
        }
        DROPPED => Ok(Message::Notice(format!(
            "the CAN broker dropped {value} frames so far, because they were not read in time"
        ))),
        other => Err(invalid(format!(
            "unknown message {other} of the CAN broker"
        ))),
    }
}

fn encode(interface: u32, f: &CanFrame, out: &mut Vec<u8>) -> io::Result<()> {
    let most = if f.fd { 64 } else { 8 };
    let highest = if f.extended { 0x1FFF_FFFF } else { 0x7FF };
    let length = u8::try_from(f.data.len()).unwrap_or(u8::MAX);
    if length > most || f.id > highest || (f.fd && f.remote) {
        // The broker would end the connection.
        return Err(error(ErrorKind::InvalidInput, "not a valid CAN frame"));
    }
    let bits = [
        (f.extended, EXTENDED),
        (f.remote, REMOTE),
        (f.fd, FD),
        (f.fd && f.brs, BRS),
        (f.fd && f.esi, ESI),
    ];
    let flags = bits.iter().filter(|b| b.0).fold(0, |all, b| all | b.1);
    out.extend(b"VC");
    out.extend([VERSION, FRAME]);
    out.extend(interface.to_le_bytes());
    // Time stamp. Virtual time means nothing to the host.
    out.extend([0; 8]);
    out.extend(f.id.to_le_bytes());
    out.extend(u16::to_le_bytes(flags));
    // Length, no clock, and a sequence number that nobody reads.
    out.extend([length, 0, 0, 0, 0, 0]);
    if !f.remote {
        out.extend(&f.data);
    }
    Ok(())
}

impl CanPort for BrokerCan {
    fn receive(&mut self) -> io::Result<Option<CanFrame>> {
        self.check()?;
        self.flush()?;
        loop {
            match self.message()? {
                Some(Message::Frame(f)) => return Ok(Some(f)),
                Some(Message::Notice(text)) => return Err(io::Error::other(text)),
                None => {}
            }
            let mut chunk = [0; 16 << 10];
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    let text = "the CAN broker closed the connection";
                    return self.fail(error(ErrorKind::UnexpectedEof, text));
                }
                Ok(n) => self.received.extend(&chunk[..n]),
                Err(e) if not_ready(&e) => return Ok(None),
                Err(e) => return self.fail(e),
            }
        }
    }

    fn send(&mut self, frame: &CanFrame) -> io::Result<()> {
        self.check()?;
        if self.waiting.len() > MAX_WAITING {
            self.flush()?;
            if self.waiting.len() > MAX_WAITING {
                return Err(io::Error::other("the CAN broker does not take more frames"));
            }
        }
        encode(self.interface, frame, &mut self.waiting)?;
        self.flush()
    }
}

/// Purpose: Deliver the last frames of a run.
/// Rationale: A socket that is closed with unread input discards what the peer has not read.
impl Drop for BrokerCan {
    fn drop(&mut self) {
        if self.broken.is_some() || self.stream.set_nonblocking(false).is_err() {
            return;
        }
        let _ = self.stream.set_write_timeout(Some(FAREWELL));
        let _ = self.stream.set_read_timeout(Some(FAREWELL));
        let sent = self.stream.write_all(&self.waiting);
        if sent.is_err() || self.stream.shutdown(Shutdown::Write).is_err() {
            return;
        }
        let deadline = Instant::now() + FAREWELL;
        let mut chunk = [0; 4096];
        while Instant::now() < deadline && matches!(self.stream.read(&mut chunk), Ok(1..)) {}
    }
}
