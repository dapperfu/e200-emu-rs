use crate::link::{Link, Received};
use crate::listen::{Exposure, Incoming, Listener, listen_tcp};
use sim_mcu::control::SimControl;
use sim_protocol::{Disconnect, Options, Session, Target};
use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How long to wait for input before looking at the listeners and the stop flag.
const IDLE: Duration = Duration::from_millis(20);

/// Least time between two looks at the sockets during a run. Slices can be much shorter.
/// It decides when PAUSE or a lost connection is noticed, never what a run computes.
const CHECK: Duration = Duration::from_millis(1);

/// Something that exchanges data with the simulation between slices, such as a CAN bridge.
pub trait Adapter {
    fn pump(&mut self, sim: &mut dyn SimControl);
}

/// What happened, for a log.
///
/// Reference: Req: COMM-003, SEC-009, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Connected {
        peer: String,
    },
    /// Another client was connected, or the handshake failed.
    Refused {
        peer: String,
        reason: String,
    },
    Disconnected {
        peer: String,
        left: Disconnect,
    },
}

/// Settings of one `Server::serve` call.
pub struct Serve<'a> {
    pub adapters: &'a mut [&'a mut dyn Adapter],
    /// Set by another thread or a signal handler to end the call.
    pub stop: &'a AtomicBool,
    /// Return after the first client has left.
    pub once: bool,
    pub report: &'a mut dyn FnMut(Event),
}

/// Listeners that share one simulation.
///
/// One client controls the simulation at a time, over any of the listeners. Its requests run
/// in the order received. Others get the error `busy`. The simulation keeps its state when
/// a client leaves, and the next client learns how the last connection ended.
///
/// Rationale: Everything runs on the calling thread, so requests cannot interleave.
/// Reference: Req: SIL-022, SIL-027, COMM-002, COMM-003, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Server {
    listeners: Vec<Listener>,
    options: Rc<Options>,
    previous: Option<Disconnect>,
}

impl Server {
    pub fn new(options: Options) -> Self {
        Server {
            listeners: vec![],
            options: Rc::new(options),
            previous: None,
        }
    }
    fn add(&mut self, l: Listener) -> io::Result<()> {
        l.set_nonblocking()?;
        self.listeners.push(l);
        Ok(())
    }
    /// Listens for JSON Lines on TCP. Port 0 picks a free port.
    pub fn tcp(&mut self, addr: impl ToSocketAddrs, exposure: Exposure) -> io::Result<SocketAddr> {
        let l = listen_tcp(addr, exposure)?;
        let at = l.local_addr()?;
        self.add(Listener::Tcp(l)).map(|()| at)
    }
    /// Listens for WebSocket clients. Web pages may connect only from `origins`, such as
    /// `http://localhost:8080`. Clients that send no origin are not browsers and may connect.
    pub fn websocket(
        &mut self,
        addr: impl ToSocketAddrs,
        exposure: Exposure,
        origins: Vec<String>,
    ) -> io::Result<SocketAddr> {
        let l = listen_tcp(addr, exposure)?;
        let at = l.local_addr()?;
        self.add(Listener::Ws(l, origins)).map(|()| at)
    }
    /// Listens for JSON Lines on a Unix socket. The file is removed when the server is dropped.
    #[cfg(unix)]
    pub fn unix(&mut self, path: &std::path::Path) -> io::Result<()> {
        self.add(Listener::Unix(crate::listen::UnixSocket::bind(path)?))
    }
    #[cfg(not(unix))]
    pub fn unix(&mut self, _: &std::path::Path) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Unix sockets are not available on this platform",
        ))
    }

    /// Serves clients until `stop` is set, or after one client with `once`.
    pub fn serve(&mut self, target: &mut dyn Target, mut s: Serve<'_>) -> io::Result<()> {
        if self.listeners.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the server has no listener",
            ));
        }
        let mut next = None;
        while !s.stop.load(Ordering::Relaxed) {
            pump(&mut s, target);
            let waiting = next.take();
            let Some((incoming, peer)) = waiting.or_else(|| accept(&self.listeners)) else {
                std::thread::sleep(IDLE);
                continue;
            };
            match incoming.open(self.options.max_line) {
                Ok(mut link) => {
                    (s.report)(Event::Connected { peer: peer.clone() });
                    let session = Session::new(self.options.clone(), self.previous.take());
                    let left;
                    (left, next) = client(session, &self.listeners, link.as_mut(), target, &mut s);
                    self.previous = Some(left.clone());
                    (s.report)(Event::Disconnected { peer, left });
                    if s.once {
                        return Ok(());
                    }
                }
                Err(e) => (s.report)(Event::Refused {
                    peer,
                    reason: e.to_string(),
                }),
            }
        }
        Ok(())
    }
}

type Waiting<'a> = Option<(Incoming<'a>, String)>;

fn accept(listeners: &[Listener]) -> Waiting<'_> {
    listeners.iter().find_map(Listener::accept)
}

/// Serves one client. Returns how it left, and a new client that came after it left.
fn client<'a>(
    mut session: Session,
    listeners: &'a [Listener],
    link: &mut dyn Link,
    target: &mut dyn Target,
    s: &mut Serve<'_>,
) -> (Disconnect, Waiting<'a>) {
    let mut checked = Instant::now();
    while !s.stop.load(Ordering::Relaxed) {
        if !session.running() || checked.elapsed() >= CHECK {
            checked = Instant::now();
            // Accept first and read second. A client that closed before the new one connected
            // is then seen to be gone, and the new one is not refused.
            let other = accept(listeners);
            if session.accepts_input() {
                let wait = if session.busy() || other.is_some() {
                    Duration::ZERO
                } else {
                    IDLE
                };
                match link.receive(wait) {
                    Received::Nothing => {}
                    Received::Line(l) => {
                        // There is room, `accepts_input` was true.
                        let _ = session.push(l);
                    }
                    Received::Closed { partial } => {
                        return (session.disconnect(target, partial), other);
                    }
                }
            }
            if let Some((incoming, peer)) = other {
                incoming.refuse();
                (s.report)(Event::Refused {
                    peer,
                    reason: "another client is connected".into(),
                });
            }
        }
        if let Some(reply) = session.poll(target)
            && link.send(&reply).is_err()
        {
            break;
        }
        pump(s, target);
    }
    (session.disconnect(target, false), None)
}

fn pump(s: &mut Serve<'_>, target: &mut dyn Target) {
    if let Some(sim) = target.sim() {
        for a in s.adapters.iter_mut() {
            a.pump(sim);
        }
    }
}
