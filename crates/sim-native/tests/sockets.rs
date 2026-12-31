//! Servers on loopback addresses and temporary paths.
//!
//! Reference: Req: SIL-022, SIL-023, SIL-027, COMM-002, COMM-003, SEC-005, SEC-006, plans/20261230_215228_e200-sim-parallel-build.md

use serde_json::{Value, json};
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_mcu::fake::FakeSim;
use sim_native::{ByteStub, Event, Exposure, Serve, Server, listen_tcp, serve_stub};
use sim_protocol::{Fixed, Options};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(20);

fn fake() -> FakeSim {
    let mut s = FakeSim::new(FakeSim::config(false), &["dut.PA0"]);
    s.load("dut", &Image::default(), BootMode::Entry).unwrap();
    s
}

struct Running {
    stop: Arc<AtomicBool>,
    events: mpsc::Receiver<Event>,
    thread: Option<JoinHandle<SimTime>>,
}

impl Running {
    /// Serves a `FakeSim` on another thread. `listen` adds the listeners there.
    fn start<T: Send + 'static>(
        options: fn() -> Options,
        listen: impl FnOnce(&mut Server) -> T + Send + 'static,
    ) -> (Self, T) {
        let stop = Arc::new(AtomicBool::new(false));
        let (bound, at) = mpsc::channel();
        let (report, events) = mpsc::channel();
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut server = Server::new(options());
            bound.send(listen(&mut server)).unwrap();
            let mut sim = fake();
            server
                .serve(
                    &mut Fixed(&mut sim),
                    Serve {
                        adapters: &mut [],
                        stop: &flag,
                        once: false,
                        report: &mut |e| {
                            let _ = report.send(e);
                        },
                    },
                )
                .unwrap();
            sim.now()
        });
        let at = at.recv_timeout(LIMIT).unwrap();
        let running = Running {
            stop,
            events,
            thread: Some(thread),
        };
        (running, at)
    }
    fn event(&self) -> Event {
        self.events.recv_timeout(LIMIT).unwrap()
    }
    fn end(mut self) -> SimTime {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap()
    }
}

/// A line client over any stream.
struct Lines<S: Read + Write>(BufReader<S>);

impl<S: Read + Write> Lines<S> {
    fn send(&mut self, op: &str, params: Value) {
        let line = json!({"v": 1, "id": op, "op": op, "params": params});
        writeln!(self.0.get_mut(), "{line}").unwrap();
    }
    fn read(&mut self) -> Value {
        let mut line = String::new();
        self.0.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
    fn call(&mut self, op: &str, params: Value) -> Value {
        self.send(op, params);
        let r = self.read();
        assert_eq!((&r["ok"], &r["id"]), (&json!(true), &json!(op)), "{r}");
        r["result"].clone()
    }
    fn hello(&mut self) -> Value {
        self.call("HELLO", json!({"versions": [1]}))
    }
}

fn tcp(at: SocketAddr) -> Lines<TcpStream> {
    let s = TcpStream::connect(at).unwrap();
    s.set_read_timeout(Some(LIMIT)).unwrap();
    Lines(BufReader::new(s))
}

fn loopback(s: &mut Server) -> SocketAddr {
    s.tcp("127.0.0.1:0", Exposure::Loopback).unwrap()
}

fn forever() -> Value {
    json!({"until": u64::MAX.to_string()})
}

/// Verifies SEC-004.
#[test]
fn only_loopback_without_the_option() {
    let mut s = Server::new(Options::default());
    let any = "0.0.0.0:0";
    let denied = |e: std::io::Error| e.kind() == ErrorKind::PermissionDenied;
    assert!(s.tcp(any, Exposure::Loopback).is_err_and(denied));
    assert!(
        s.websocket(any, Exposure::Loopback, vec![])
            .is_err_and(denied)
    );
    assert!(listen_tcp("[::]:0", Exposure::Loopback).is_err_and(denied));
    assert!(s.tcp("192.0.2.1:0", Exposure::Loopback).is_err_and(denied));
}

/// Verifies NET-002.
#[test]
fn tcp_clients_follow_each_other() {
    let (server, at) = Running::start(Options::default, loopback);
    let mut c = tcp(at);
    assert!(c.hello().get("previous").is_none());
    assert_eq!(
        c.call("RUN_UNTIL", json!({"until": "9007199254740993"}))["time"],
        "9007199254740993"
    );
    drop(c);
    let mut c = tcp(at);
    // The simulation kept its state, and the last connection ended with nothing open.
    let h = c.hello();
    assert_eq!(h["previous"]["time"], "9007199254740993");
    assert!(h["previous"].get("interrupted").is_none());
    assert_eq!(c.call("READY", json!({}))["time"], "9007199254740993");
    server.end();
}

#[test]
fn a_client_that_connects_right_after_a_close_is_served() {
    let (server, at) = Running::start(Options::default, loopback);
    for _ in 0..300 {
        tcp(at).hello();
    }
    server.end();
}

#[test]
fn a_second_client_is_refused_even_during_a_run() {
    let (server, at) = Running::start(Options::default, loopback);
    let mut a = tcp(at);
    a.hello();
    a.send("RUN_UNTIL", forever());
    let mut b = tcp(at);
    let r = b.read();
    assert_eq!(r["error"]["code"], "busy");
    assert_eq!(b.0.read_line(&mut String::new()).unwrap(), 0);
    a.send("PAUSE", json!({}));
    assert_eq!(a.read()["result"]["stop"]["reason"], "pause_requested");
    assert_eq!(a.read()["result"]["interrupted"], true);
    assert!(matches!(server.event(), Event::Connected { .. }));
    assert!(matches!(server.event(), Event::Refused { .. }));
    server.end();
}

#[test]
fn a_disconnect_ends_a_run() {
    let (server, at) = Running::start(Options::default, loopback);
    let mut a = tcp(at);
    a.hello();
    a.send("RUN_UNTIL", forever());
    a.send("READY", json!({}));
    a.0.get_mut().write_all(b"{\"v\":1").unwrap();
    // Let the server read all of it, then leave.
    std::thread::sleep(Duration::from_millis(100));
    drop(a);
    assert!(matches!(server.event(), Event::Connected { .. }));
    let Event::Disconnected { left, .. } = server.event() else {
        panic!("no disconnect");
    };
    assert_eq!(left.interrupted.unwrap().op.unwrap(), "RUN_UNTIL");
    assert_eq!(left.discarded[0].op.as_deref(), Some("READY"));
    assert!(left.partial_line);
    let mut b = tcp(at);
    let previous = b.hello()["previous"].clone();
    assert_eq!(previous["interrupted"]["op"], "RUN_UNTIL");
    assert_eq!(b.call("READY", json!({}))["time"], previous["time"]);
    server.end();
}

#[test]
fn stopping_the_server_ends_a_run() {
    let (server, at) = Running::start(Options::default, loopback);
    let mut a = tcp(at);
    a.hello();
    a.send("RUN_UNTIL", forever());
    std::thread::sleep(Duration::from_millis(50));
    assert!(server.end() > SimTime::ZERO);
}

#[test]
fn many_pipelined_requests_are_answered_in_order() {
    // More than the queue holds, so the server has to stop reading for a while.
    let options = || Options {
        max_queue: 4,
        ..Options::default()
    };
    let (server, at) = Running::start(options, loopback);
    let mut a = tcp(at);
    a.hello();
    let mut writer = a.0.get_ref().try_clone().unwrap();
    let sender = std::thread::spawn(move || {
        for i in 0..2000 {
            writeln!(
                writer,
                r#"{{"v":1,"id":"{i}","op":"RUN_UNTIL","params":{{"for":"1"}}}}"#
            )
            .unwrap();
        }
    });
    for i in 0..2000 {
        let r = a.read();
        assert_eq!(r["id"], i.to_string());
        assert_eq!(r["result"]["time"], (i + 1).to_string());
    }
    sender.join().unwrap();
    server.end();
}

#[test]
fn an_oversized_line_is_refused_and_the_next_one_works() {
    let options = || Options {
        max_line: 1000,
        ..Options::default()
    };
    let (server, at) = Running::start(options, loopback);
    let mut a = tcp(at);
    a.hello();
    let mut long = vec![b'x'; 300_000];
    long.push(b'\n');
    a.0.get_mut().write_all(&long).unwrap();
    assert_eq!(a.read()["error"]["code"], "too_large");
    a.call("READY", json!({}));
    server.end();
}

#[cfg(unix)]
/// Verifies NET-001.
#[test]
fn unix_sockets() {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    let dir = std::env::temp_dir().join(format!("sil-unix-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("s");
    // A socket file that nobody listens on is replaced.
    drop(UnixListener::bind(&path).unwrap());
    let at = path.clone();
    let (server, ()) = Running::start(Options::default, move |s| s.unix(&at).unwrap());
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let s = UnixStream::connect(&path).unwrap();
    s.set_read_timeout(Some(LIMIT)).unwrap();
    let mut c = Lines(BufReader::new(s));
    c.hello();
    c.call("STEP", json!({"device": "dut", "core": 0}));
    // A socket in use and an ordinary file are left alone.
    let in_use = |r: std::io::Result<()>| r.is_err_and(|e| e.kind() == ErrorKind::AddrInUse);
    assert!(in_use(Server::new(Options::default()).unix(&path)));
    let file = dir.join("f");
    std::fs::write(&file, "keep").unwrap();
    assert!(in_use(Server::new(Options::default()).unix(&file)));
    assert_eq!(std::fs::read(&file).unwrap(), b"keep");
    server.end();
    assert!(!path.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

fn upgrade(at: SocketAddr, extra: &str) -> (BufReader<TcpStream>, Vec<String>) {
    let mut s = TcpStream::connect(at).unwrap();
    s.set_read_timeout(Some(LIMIT)).unwrap();
    write!(
        s,
        "GET / HTTP/1.1\r\nHost: {at}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n{extra}\r\n"
    )
    .unwrap();
    let mut r = BufReader::new(s);
    let mut head = vec![];
    loop {
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        if line.trim().is_empty() {
            return (r, head);
        }
        head.push(line.trim().to_ascii_lowercase());
    }
}

/// Verifies NET-003, SEC-004.
#[test]
fn websocket_handshake_and_frames_of_rfc_6455() {
    let (server, at) = Running::start(Options::default, |s| {
        let origins = vec!["http://localhost:8080".into()];
        s.websocket("127.0.0.1:0", Exposure::Loopback, origins)
            .unwrap()
    });
    // Browsers from other pages are refused.
    let (_, head) = upgrade(at, "Origin: http://example.com\r\n");
    assert!(head[0].contains("403"), "{head:?}");
    assert!(matches!(server.event(), Event::Refused { .. }));

    // Key and answer are the example of RFC 6455 section 1.3.
    let (mut r, head) = upgrade(at, "Origin: http://localhost:8080\r\n");
    assert!(head[0].contains("101"), "{head:?}");
    let accept = "sec-websocket-accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=".to_ascii_lowercase();
    assert!(head.contains(&accept), "{head:?}");

    // A text frame with a mask, section 5.2: FIN and opcode 1, mask bit and length, mask.
    let text = r#"{"v":1,"id":"h","op":"HELLO","params":{"versions":[1]}}"#;
    let mask = [0x37, 0xFA, 0x21, 0x3D];
    let mut frame = vec![0x81, 0x80 | text.len() as u8];
    frame.extend(mask);
    frame.extend(text.bytes().zip(mask.iter().cycle()).map(|(b, m)| b ^ m));
    r.get_mut().write_all(&frame).unwrap();
    // The answer has no mask and a 16-bit length.
    let mut head = [0; 4];
    r.read_exact(&mut head).unwrap();
    assert_eq!(head[..2], [0x81, 126]);
    let mut body = vec![0; u16::from_be_bytes([head[2], head[3]]).into()];
    r.read_exact(&mut body).unwrap();
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["result"]["version"], 1);

    // Another client gets an HTTP error.
    let mut second = TcpStream::connect(at).unwrap();
    second.set_read_timeout(Some(LIMIT)).unwrap();
    let mut answer = [0; 12];
    second.read_exact(&mut answer).unwrap();
    assert_eq!(&answer, b"HTTP/1.1 503");
    server.end();
}

/// Verifies NET-003.
#[test]
fn websocket_runs_pause_and_disconnect() {
    let (server, at) = Running::start(Options::default, |s| {
        s.websocket("127.0.0.1:0", Exposure::Loopback, vec![])
            .unwrap()
    });
    let connect = || {
        let s = TcpStream::connect(at).unwrap();
        s.set_read_timeout(Some(LIMIT)).unwrap();
        tungstenite::client(format!("ws://{at}/"), s).unwrap().0
    };
    let request = |id: &str, op: &str, params: Value| {
        json!({"v": 1, "id": id, "op": op, "params": params}).to_string()
    };
    let mut ws = connect();
    ws.send(request("1", "HELLO", json!({"versions": [1]})).into())
        .unwrap();
    ws.send(request("2", "RUN_UNTIL", forever()).into())
        .unwrap();
    ws.send(request("3", "PAUSE", json!({})).into()).unwrap();
    for id in ["1", "2", "3"] {
        let m = ws.read().unwrap();
        let v: Value = serde_json::from_str(m.to_text().unwrap()).unwrap();
        assert_eq!((&v["id"], &v["ok"]), (&json!(id), &json!(true)));
    }
    ws.send(request("4", "RUN_UNTIL", forever()).into())
        .unwrap();
    std::thread::sleep(Duration::from_millis(50));
    drop(ws);
    assert!(matches!(server.event(), Event::Connected { .. }));
    let Event::Disconnected { left, .. } = server.event() else {
        panic!("no disconnect");
    };
    assert_eq!(left.interrupted.unwrap().id.unwrap(), "4");
    // A binary message is not part of the protocol.
    let mut ws = connect();
    ws.send(vec![1u8].into()).unwrap();
    assert!(matches!(
        ws.read(),
        Ok(tungstenite::Message::Close(Some(_)))
    ));
    server.end();
}

/// Echoes bytes, counts polls without input after `r`, and ends on `q`.
#[derive(Default)]
struct Echo {
    running: u32,
    quit: bool,
    lost: u32,
}

impl ByteStub for Echo {
    fn poll(&mut self, _: &mut dyn SimControl, input: &[u8]) -> Vec<u8> {
        if input.is_empty() && self.running > 0 {
            self.running -= 1;
            return if self.running == 0 {
                b"!".to_vec()
            } else {
                vec![]
            };
        }
        if input.contains(&b'r') {
            self.running = 1000;
        }
        self.quit |= input.contains(&b'q');
        input.to_vec()
    }
    fn busy(&self) -> bool {
        self.running > 0
    }
    fn finished(&self) -> bool {
        self.quit
    }
    fn disconnected(&mut self, _: &mut dyn SimControl) {
        self.lost += 1;
        self.quit = false;
    }
}

#[test]
fn a_byte_stub_is_served() {
    let l = listen_tcp("127.0.0.1:0", Exposure::Loopback).unwrap();
    let at = l.local_addr().unwrap();
    let client = std::thread::spawn(move || {
        let connect = || {
            let s = TcpStream::connect(at).unwrap();
            s.set_read_timeout(Some(LIMIT)).unwrap();
            s
        };
        let mut s = connect();
        let mut two = [0; 2];
        s.write_all(b"r").unwrap();
        s.read_exact(&mut two).unwrap();
        assert_eq!(&two, b"r!");
        s.write_all(b"q").unwrap();
        let mut rest = vec![];
        s.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, b"q");
    });
    let mut stub = Echo::default();
    let stop = AtomicBool::new(false);
    serve_stub(&l, &mut stub, &mut fake(), &stop, true).unwrap();
    client.join().unwrap();
    assert_eq!(stub.lost, 1);
}

#[test]
fn an_oversized_websocket_message_closes_with_code_1009() {
    let options = || Options {
        max_line: 1000,
        ..Options::default()
    };
    let (server, at) = Running::start(options, |s| {
        s.websocket("127.0.0.1:0", Exposure::Loopback, vec![])
            .unwrap()
    });
    let s = TcpStream::connect(at).unwrap();
    s.set_read_timeout(Some(LIMIT)).unwrap();
    let mut ws = tungstenite::client(format!("ws://{at}/"), s).unwrap().0;
    ws.send("x".repeat(1001).into()).unwrap();
    let Ok(tungstenite::Message::Close(Some(c))) = ws.read() else {
        panic!("no close frame");
    };
    assert_eq!(u16::from(c.code), 1009);
    server.end();
}
