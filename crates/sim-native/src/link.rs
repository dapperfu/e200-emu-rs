use sim_protocol::{Framer, Line};
use std::io::{self, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};
use tungstenite::handshake::HandshakeError;
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::protocol::{CloseFrame, WebSocketConfig, frame::coding::CloseCode};
use tungstenite::{Error, Message, WebSocket};

/// How long a peer may refuse to take a reply before it counts as lost.
const WRITE_LIMIT: Duration = Duration::from_secs(30);
const HANDSHAKE_LIMIT: Duration = Duration::from_secs(5);

pub(crate) enum Received {
    Nothing,
    Line(Line),
    Closed { partial: bool },
}

/// A connection that carries lines.
pub(crate) trait Link {
    /// Waits at most `wait` for a line. Zero does not wait.
    fn receive(&mut self, wait: Duration) -> Received;
    fn send(&mut self, line: &str) -> io::Result<()>;
}

/// The socket settings that TCP and Unix streams share.
pub(crate) trait Stream: Read + Write {
    fn nonblocking(&self, on: bool) -> io::Result<()>;
    fn read_limit(&self, t: Duration) -> io::Result<()>;
    fn write_limit(&self, t: Duration) -> io::Result<()>;
}
macro_rules! stream {
    ($t:ty) => {
        impl Stream for $t {
            fn nonblocking(&self, on: bool) -> io::Result<()> {
                self.set_nonblocking(on)
            }
            fn read_limit(&self, t: Duration) -> io::Result<()> {
                self.set_read_timeout(Some(t))
            }
            fn write_limit(&self, t: Duration) -> io::Result<()> {
                self.set_write_timeout(Some(t))
            }
        }
    };
}
stream!(TcpStream);
#[cfg(unix)]
stream!(std::os::unix::net::UnixStream);

pub(crate) fn not_ready(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
    )
}

/// Makes the next read wait at most `wait`.
fn prepare(s: &impl Stream, wait: Duration) -> io::Result<()> {
    s.nonblocking(wait.is_zero())?;
    if !wait.is_zero() {
        s.read_limit(wait)?;
    }
    Ok(())
}

pub(crate) struct StreamLink<S> {
    stream: S,
    framer: Framer,
}

impl<S: Stream> StreamLink<S> {
    pub fn new(stream: S, max_line: usize) -> io::Result<Self> {
        stream.write_limit(WRITE_LIMIT)?;
        Ok(StreamLink {
            stream,
            framer: Framer::new(max_line),
        })
    }
}

impl<S: Stream> Link for StreamLink<S> {
    fn receive(&mut self, wait: Duration) -> Received {
        if let Some(l) = self.framer.next_line() {
            return Received::Line(l);
        }
        let mut buf = [0; 1 << 16];
        let read = prepare(&self.stream, wait).and_then(|()| self.stream.read(&mut buf));
        match read {
            Ok(n) if n > 0 => {
                self.framer.feed(&buf[..n]);
                self.framer
                    .next_line()
                    .map_or(Received::Nothing, Received::Line)
            }
            Err(e) if not_ready(&e) => Received::Nothing,
            _ => Received::Closed {
                partial: self.framer.partial(),
            },
        }
    }
    fn send(&mut self, line: &str) -> io::Result<()> {
        self.stream.nonblocking(false)?;
        self.stream.write_all(format!("{line}\n").as_bytes())
    }
}

/// One text message carries one line, without a terminator.
///
/// Reference: Req: SIL-023, SEC-006, plans/20261230_215228_e200-sim-parallel-build.md
pub(crate) struct WsLink {
    ws: WebSocket<TcpStream>,
}

impl WsLink {
    /// Performs the handshake. A request from a web page is refused unless its origin is
    /// listed, because any page a user visits can open sockets to this computer.
    pub fn accept(stream: TcpStream, origins: &[String], max_line: usize) -> io::Result<Self> {
        stream.write_limit(HANDSHAKE_LIMIT)?;
        prepare(&stream, Duration::from_millis(50))?;
        #[allow(clippy::result_large_err)] // The type is given by the library.
        let check = |request: &Request, response: Response| match request.headers().get("origin") {
            Some(o) if !origins.iter().any(|a| a.as_bytes() == o.as_bytes()) => {
                let mut refusal = ErrorResponse::new(Some("origin not allowed".into()));
                *refusal.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
                Err(refusal)
            }
            _ => Ok(response),
        };
        let config = WebSocketConfig::default()
            .max_message_size(Some(max_line))
            .max_frame_size(Some(max_line));
        let deadline = Instant::now() + HANDSHAKE_LIMIT;
        let mut state = tungstenite::accept_hdr_with_config(stream, check, Some(config));
        loop {
            state = match state {
                Ok(ws) => {
                    ws.get_ref().write_limit(WRITE_LIMIT)?;
                    return Ok(WsLink { ws });
                }
                Err(HandshakeError::Interrupted(h)) if Instant::now() < deadline => h.handshake(),
                Err(HandshakeError::Interrupted(_)) => return Err(ErrorKind::TimedOut.into()),
                Err(HandshakeError::Failure(e)) => return Err(io::Error::other(e)),
            };
        }
    }
    fn close(&mut self, code: CloseCode, reason: &str) -> Received {
        let frame = CloseFrame {
            code,
            reason: reason.to_owned().into(),
        };
        let _ = self.ws.get_ref().nonblocking(false);
        let _ = self.ws.close(Some(frame));
        let _ = self.ws.flush();
        Received::Closed { partial: true }
    }
}

impl Link for WsLink {
    fn receive(&mut self, wait: Duration) -> Received {
        if prepare(self.ws.get_ref(), wait).is_err() {
            return Received::Closed { partial: false };
        }
        match self.ws.read() {
            Ok(Message::Text(t)) => Received::Line(Line::Text(t.as_bytes().to_vec())),
            Ok(Message::Binary(_)) => self.close(CloseCode::Unsupported, "text messages only"),
            Ok(_) => Received::Nothing,
            Err(Error::Io(e)) if not_ready(&e) => Received::Nothing,
            Err(Error::Capacity(_)) => self.close(CloseCode::Size, "message too long"),
            Err(_) => Received::Closed { partial: false },
        }
    }
    fn send(&mut self, line: &str) -> io::Result<()> {
        self.ws.get_ref().nonblocking(false)?;
        self.ws.send(line.into()).map_err(io::Error::other)
    }
}
