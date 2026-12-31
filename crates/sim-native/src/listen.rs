use crate::link::{Link, StreamLink, WsLink};
use sim_protocol::busy_line;
use std::io::{self, Write};
use std::net::{SocketAddr, TcpListener, ToSocketAddrs};
use std::time::Duration;

/// Which addresses a listener may bind to.
///
/// Purpose: Make exposure beyond this computer a decision of the user.
/// Constraints: No listener authenticates its peer or encrypts.
/// Reference: Req: SEC-005, SEC-006, SAFE-006, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Exposure {
    #[default]
    Loopback,
    AnyAddress,
}

/// Binds a TCP listener after checking the address.
pub fn listen_tcp(addr: impl ToSocketAddrs, exposure: Exposure) -> io::Result<TcpListener> {
    let addrs: Vec<SocketAddr> = addr.to_socket_addrs()?.collect();
    if exposure == Exposure::Loopback
        && let Some(a) = addrs.iter().find(|a| !a.ip().is_loopback())
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{a} is not a loopback address, which needs an explicit option"),
        ));
    }
    TcpListener::bind(&addrs[..])
}

#[cfg(unix)]
pub(crate) struct UnixSocket {
    listener: std::os::unix::net::UnixListener,
    path: std::path::PathBuf,
}

#[cfg(unix)]
impl UnixSocket {
    /// Replaces a socket file that no process listens on. The file is for this user only.
    pub fn bind(path: &std::path::Path) -> io::Result<Self> {
        use std::os::unix::fs::{FileTypeExt, PermissionsExt};
        use std::os::unix::net::{UnixListener, UnixStream};
        if let Ok(m) = std::fs::symlink_metadata(path) {
            let stale = m.file_type().is_socket()
                && matches!(UnixStream::connect(path), Err(e) if e.kind() == io::ErrorKind::ConnectionRefused);
            if !stale {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    format!("{} exists", path.display()),
                ));
            }
            std::fs::remove_file(path)?;
        }
        let listener = UnixListener::bind(path)?;
        let socket = UnixSocket {
            listener,
            path: path.into(),
        };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(socket)
    }
}

#[cfg(unix)]
impl Drop for UnixSocket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

pub(crate) enum Listener {
    Tcp(TcpListener),
    #[cfg(unix)]
    Unix(UnixSocket),
    /// With the browser origins that may connect.
    Ws(TcpListener, Vec<String>),
}

/// A connection that is not yet accepted as the controlling client.
pub(crate) enum Incoming<'a> {
    Tcp(std::net::TcpStream),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixStream),
    Ws(std::net::TcpStream, &'a [String]),
}

impl Listener {
    pub fn set_nonblocking(&self) -> io::Result<()> {
        match self {
            Listener::Tcp(l) | Listener::Ws(l, _) => l.set_nonblocking(true),
            #[cfg(unix)]
            Listener::Unix(u) => u.listener.set_nonblocking(true),
        }
    }
    /// A waiting connection and the name of its peer.
    pub fn accept(&self) -> Option<(Incoming<'_>, String)> {
        match self {
            Listener::Tcp(l) => {
                let (s, a) = l.accept().ok()?;
                Some((Incoming::Tcp(s), format!("tcp {a}")))
            }
            #[cfg(unix)]
            Listener::Unix(u) => {
                let (s, _) = u.listener.accept().ok()?;
                Some((Incoming::Unix(s), format!("unix {}", u.path.display())))
            }
            Listener::Ws(l, origins) => {
                let (s, a) = l.accept().ok()?;
                Some((Incoming::Ws(s, origins), format!("websocket {a}")))
            }
        }
    }
}

impl Incoming<'_> {
    pub fn open(self, max_line: usize) -> io::Result<Box<dyn Link>> {
        Ok(match self {
            Incoming::Tcp(s) => {
                s.set_nodelay(true)?;
                Box::new(StreamLink::new(s, max_line)?)
            }
            #[cfg(unix)]
            Incoming::Unix(s) => Box::new(StreamLink::new(s, max_line)?),
            Incoming::Ws(s, origins) => {
                s.set_nodelay(true)?;
                Box::new(WsLink::accept(s, origins, max_line)?)
            }
        })
    }
    /// Tells the peer that another client is connected.
    pub fn refuse(self) {
        // Nothing useful can be done when the peer does not take the message.
        fn say(mut s: impl Write, text: &str) {
            let _ = s.write_all(text.as_bytes());
        }
        let line = busy_line() + "\n";
        let limit = Some(Duration::from_millis(100));
        match self {
            Incoming::Tcp(s) => {
                let _ = s.set_write_timeout(limit);
                say(&s, &line);
            }
            #[cfg(unix)]
            Incoming::Unix(s) => {
                let _ = s.set_write_timeout(limit);
                say(&s, &line);
            }
            Incoming::Ws(s, _) => {
                let _ = s.set_write_timeout(limit);
                say(
                    &s,
                    "HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                );
            }
        }
    }
}
