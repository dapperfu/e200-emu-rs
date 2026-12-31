//! The client of the vcan-gui broker, against a scripted broker and, when `vcand` is installed,
//! against the real one.
//!
//! Reference: Req: NET-010, NET-011, plans/20261231_141251_host-can-and-run-modes.md

use sim_kernel::SimTime;
use sim_mcu::control::CanFrame;
use sim_native::broker::BrokerCan;
use sim_native::can::{CanPort, HostCan};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

fn frame(id: u32, data: &[u8]) -> CanFrame {
    CanFrame {
        time: SimTime::ZERO,
        id,
        extended: false,
        remote: false,
        fd: false,
        brs: false,
        esi: false,
        data: data.to_vec(),
        source: String::new(),
    }
}

const STATUS: &str = r#"{"version":1,"ok":true,"result":{"version":"0.2.0","interfaces":[
    {"id":3,"name":"vcan0","state":"active","physical":null},
    {"id":4,"name":"vcan1","state":"down","physical":null},
    {"id":5,"name":"can0","state":"active","physical":{"name":"can0"}}]}}"#;

/// Answers the requests of one client, then hands the connection to `then`.
fn scripted<T: Send + 'static>(
    then: impl FnOnce(BufReader<TcpStream>) -> T + Send + 'static,
) -> (SocketAddr, JoinHandle<T>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    let broker = std::thread::spawn(move || {
        let mut peer = BufReader::new(listener.accept().unwrap().0);
        let limit = Some(Duration::from_secs(10));
        peer.get_ref().set_read_timeout(limit).unwrap();
        let mut line = String::new();
        while peer.read_line(&mut line).unwrap() > 0 {
            assert!(line.contains(r#""version":1"#), "{line}");
            let joins = line.contains(r#""command":"open_data""#);
            let reply = match joins {
                true => r#"{"version":1,"ok":true,"result":{"interface_ids":[3]}}"#.into(),
                false => STATUS.replace('\n', ""),
            };
            writeln!(peer.get_mut(), "{reply}").unwrap();
            if joins {
                break;
            }
            line.clear();
        }
        then(peer)
    });
    (at, broker)
}

/// The next frame or error, within a few seconds.
fn next(port: &mut BrokerCan) -> std::io::Result<CanFrame> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(f) = port.receive()? {
            return Ok(f);
        }
        assert!(Instant::now() < deadline, "nothing arrived");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The layout that the test `layout_is_fixed` of vcan-protocol states, without a time stamp.
#[rustfmt::skip]
const WIRE: [u8; 30] = [
    b'V', b'C', 1, 1, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0x01, 0x07, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0xAA, 0xBB,
];

/// Verifies NET-005, NET-008, NET-010.
#[test]
fn messages_have_the_layout_of_the_broker() {
    let (at, broker) = scripted(|mut peer| {
        let mut sent = [0; 30];
        peer.read_exact(&mut sent).unwrap();
        // Split in the middle of a header and of a payload.
        for part in [&WIRE[..5], &WIRE[5..29], &WIRE[29..]] {
            peer.get_mut().write_all(part).unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut faulty = WIRE;
        faulty[20] = 0b1_0100;
        peer.get_mut().write_all(&faulty).unwrap();
        let mut notice = WIRE;
        (notice[3], notice[16], notice[17], notice[22]) = (2, 2, 0, 0);
        peer.get_mut().write_all(&notice[..28]).unwrap();
        (notice[3], notice[16]) = (3, 77);
        peer.get_mut().write_all(&notice[..28]).unwrap();
        peer.get_mut().write_all(&[b'X'; 28]).unwrap();
        sent
    });
    let mut port = BrokerCan::open(at, "vcan0", HostCan::VirtualOnly).unwrap();
    let f = frame(0x701, &[0xAA, 0xBB]);
    port.send(&f).unwrap();
    assert_eq!(next(&mut port).unwrap(), f);
    let got = next(&mut port).unwrap();
    assert_eq!(
        (got.fd, got.brs, got.esi, got.data),
        (true, false, true, f.data.clone())
    );
    let e = next(&mut port).unwrap_err().to_string();
    assert!(e.contains("reserved"), "{e}");
    let e = next(&mut port).unwrap_err().to_string();
    assert!(e.contains("77"), "{e}");
    // After garbage the position in the stream is unknown, so the port stays closed.
    for _ in 0..2 {
        assert_eq!(next(&mut port).unwrap_err().kind(), ErrorKind::InvalidData);
    }
    assert!(port.send(&f).is_err());
    assert_eq!(broker.join().unwrap(), WIRE);
}

/// Verifies NET-011, SAFE-007.
#[test]
fn an_unusable_interface_is_told_apart() {
    for (name, allow, kind) in [
        ("vcan9", HostCan::VirtualOnly, ErrorKind::NotFound),
        ("vcan1", HostCan::VirtualOnly, ErrorKind::NetworkDown),
        ("can0", HostCan::VirtualOnly, ErrorKind::PermissionDenied),
    ] {
        let (at, broker) = scripted(drop);
        let e = BrokerCan::open(at, name, allow).err().unwrap();
        assert_eq!(e.kind(), kind, "{e}");
        broker.join().unwrap();
    }
    let (at, broker) = scripted(drop);
    assert!(BrokerCan::open(at, "can0", HostCan::PhysicalAllowed).is_ok());
    broker.join().unwrap();
    let open = |at: &str| BrokerCan::open(at.parse().unwrap(), "vcan0", HostCan::VirtualOnly);
    let kind = |at| open(at).err().unwrap().kind();
    // Nobody listens on this port, and the other address is not this computer.
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let nobody = free.local_addr().unwrap().to_string();
    drop(free);
    assert_eq!(kind(&nobody), ErrorKind::ConnectionRefused);
    assert_eq!(kind("192.0.2.1:29536"), ErrorKind::InvalidInput);
}

/// Verifies NET-008.
#[test]
fn a_lost_broker_is_an_error_and_not_silence() {
    let (at, broker) = scripted(drop);
    let mut port = BrokerCan::open(at, "vcan0", HostCan::VirtualOnly).unwrap();
    broker.join().unwrap();
    assert!(next(&mut port).is_err());
    assert!(port.send(&frame(1, &[])).is_err());
}

struct Broker(Child, SocketAddr);

impl Drop for Broker {
    /// Killed, so that it does not touch the interfaces of the kernel on its way out.
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts an own broker with two ends of a wire in its memory. `None` without `vcand`.
fn real_broker() -> Option<Broker> {
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = free.local_addr().unwrap();
    drop(free);
    let config = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("vcand.toml");
    let end = |n: u8| {
        format!(
            "[[physical]]\nname = \"can{n}\"\nbackend = \"sim\"\nserial = \"wire\"\n\
             channel = {n}\nfd = true\nautostart = true\n"
        )
    };
    std::fs::write(&config, format!("virtual = []\n{}{}", end(0), end(1))).unwrap();
    let child = Command::new("vcand")
        .arg("--config")
        .arg(&config)
        .args(["--listen", &at.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let broker = Broker(child, at);
    let deadline = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(at).is_err() {
        assert!(Instant::now() < deadline, "vcand does not listen");
        std::thread::sleep(Duration::from_millis(20));
    }
    Some(broker)
}

/// Verifies NET-005, NET-010.
#[test]
fn the_real_broker_carries_every_kind_of_frame() {
    let Some(broker) = real_broker() else {
        println!("not run: vcand is not installed");
        return;
    };
    let open = |name| BrokerCan::open(broker.1, name, HostCan::PhysicalAllowed).unwrap();
    let (mut a, mut b) = (open("can0"), open("can1"));
    let full: Vec<u8> = (0..64).collect();
    let extended = |f| CanFrame {
        extended: true,
        ..f
    };
    // The broker clears ESI on the way out, because the controller of a sender sets it.
    let fd = |f, brs| CanFrame { fd: true, brs, ..f };
    let frames = [
        frame(0x7FF, &full[..8]),
        frame(0, &[]),
        extended(frame(0x1FFF_FFFF, &full[..3])),
        CanFrame {
            remote: true,
            ..frame(5, &[0; 4])
        },
        fd(frame(1, &full), true),
        fd(extended(frame(2, &full[..12])), false),
    ];
    for f in &frames {
        a.send(f).unwrap();
        assert_eq!(&next(&mut b).unwrap(), f);
        b.send(f).unwrap();
        assert_eq!(&next(&mut a).unwrap(), f);
    }
    // Frames sent right before the end still arrive.
    for i in 0..500 {
        a.send(&frame(i, &[1])).unwrap();
    }
    drop(a);
    for i in 0..500 {
        assert_eq!(next(&mut b).unwrap().id, i);
    }
}
