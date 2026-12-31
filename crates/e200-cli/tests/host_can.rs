//! Every CAN network of a device on a host interface, in each run mode. Uses HeartBeatCAN and the
//! real broker of vcan-gui, with a wire in the memory of the broker.
//!
//! Reference: Req: CLI-009, CLI-010, NET-010, NET-012, plans/20261231_141251_host-can-and-run-modes.md

#[path = "../../sim-native/tests/common/vcand.rs"]
mod vcand;

use serde_json::{Value, json};
use sim_kernel::SimTime;
use sim_mcu::control::CanFrame;
use sim_native::broker::BrokerCan;
use sim_native::can::{CanPort, HostCan};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
/// Sends 0x103 every 50 ms. With the functional timing that `run` has by default, the scheduler
/// starts at about 33 ms.
const FIRMWARE: &str = "target/firmware/elf/HeartBeatCAN.elf";
const ALL: &str = "--can-host dut.CAN0=can0,dut.CAN_1=can0,dut.CAN_2=can0 --allow-physical-can";

fn command(line: &str) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_e200-sim"));
    c.args(line.split_whitespace()).current_dir(ROOT);
    c.stdout(Stdio::piped()).stderr(Stdio::piped());
    c
}

fn parts(name: &str) -> Option<(vcand::Broker, BrokerCan)> {
    if !Path::new(ROOT).join(FIRMWARE).exists() {
        eprintln!("not run: {FIRMWARE} is missing");
        return None;
    }
    let Some(broker) = vcand::start(name) else {
        eprintln!("not run: vcand is not installed");
        return None;
    };
    let peer = BrokerCan::open(broker.address, "can1", HostCan::PhysicalAllowed).unwrap();
    Some((broker, peer))
}

fn frame(id: u32) -> CanFrame {
    CanFrame {
        time: SimTime::ZERO,
        id,
        extended: false,
        remote: false,
        fd: false,
        brs: false,
        esi: false,
        data: vec![1, 2],
        source: String::new(),
    }
}

/// Frames with this identifier that arrive before `end` is true.
fn collect(peer: &mut BrokerCan, id: u32, mut end: impl FnMut(usize) -> bool) -> usize {
    let mut n = 0;
    let deadline = Instant::now() + Duration::from_secs(30);
    while !end(n) {
        assert!(Instant::now() < deadline, "{n} frames, and no end");
        while let Some(f) = peer.receive().unwrap() {
            n += usize::from(f.id == id);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    n
}

fn after(limit: Duration) -> impl FnMut(usize) -> bool {
    let start = Instant::now();
    move |_| start.elapsed() > limit
}

/// Verifies CLI-009, CLI-010, NET-006, NET-007, NET-010, TIME-023.
#[test]
fn all_networks_join_and_the_run_keeps_to_real_time() {
    let Some((broker, mut peer)) = parts("wall") else {
        return;
    };
    let record = Path::new(env!("CARGO_TARGET_TMPDIR")).join("host-can.jsonl");
    let _ = std::fs::remove_file(&record);
    let run = format!("run {FIRMWARE} --board DEVKIT-MPC5744P --time 400ms --json");
    let line = format!(
        "{run} {ALL} --can-broker {} --can-record {}",
        broker.address,
        record.display()
    );
    let start = Instant::now();
    let mut child = command(&line).spawn().unwrap();
    // The report is larger than a pipe, so somebody has to read it.
    let mut pipe = child.stdout.take().unwrap();
    let report = std::thread::spawn(move || {
        let mut text = vec![];
        pipe.read_to_end(&mut text).map(|_| text)
    });
    // The frame has to wait until the program has joined, which its own first frame shows.
    let first = collect(&mut peer, 0x103, |n| n > 0);
    peer.send(&frame(0x321)).unwrap();
    let rest = collect(&mut peer, 0x103, |_| report.is_finished());
    assert!(start.elapsed() >= Duration::from_millis(400));
    // 33, 83, up to 383 ms.
    let late = collect(&mut peer, 0x103, after(Duration::from_millis(50)));
    assert_eq!(first + rest + late, 8);
    assert!(child.wait().unwrap().success());
    let r: Value = serde_json::from_slice(&report.join().unwrap().unwrap()).unwrap();
    assert_eq!(r["live_interfaces"], json!(["can0", "can0", "can0"]));
    assert_eq!(r["reproducible"], false);
    assert!(
        r["defaults"].to_string().contains("pace"),
        "{}",
        r["defaults"]
    );

    // Each network admitted the frame, all in one recording that can be replayed.
    let text = std::fs::read_to_string(&record).unwrap();
    for network in ["dut.CAN0", "dut.CAN_1", "dut.CAN_2"] {
        let entry = |l: &&str| l.contains(network) && l.contains("801");
        assert_eq!(text.lines().filter(entry).count(), 1, "{network}");
    }
    let o = command(&format!("{run} --can-replay {}", record.display()));
    let o = { o }.output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

/// Sends one packet of the debugger.
fn packet(s: &mut TcpStream, body: &str) {
    let sum = body.bytes().fold(0u8, |a, b| a.wrapping_add(b));
    write!(s, "${body}#{sum:02x}").unwrap();
}

/// The body of the next packet, which is acknowledged.
fn reply(s: &mut TcpStream) -> String {
    let (mut text, mut byte) = (String::new(), [0]);
    while byte != *b"#" {
        s.read_exact(&mut byte).unwrap();
        text.push(byte[0].into());
    }
    s.read_exact(&mut [0; 2]).unwrap();
    s.write_all(b"+").unwrap();
    text[text.find('$').unwrap() + 1..text.len() - 1].into()
}

/// Verifies CLI-005, CLI-009, NET-012.
#[test]
fn frames_move_only_while_the_debugger_lets_the_program_run() {
    let Some((broker, mut peer)) = parts("step") else {
        return;
    };
    let line = format!(
        "run {FIRMWARE} --board DEVKIT-MPC5744P --pace step --gdb 127.0.0.1:0 --json {ALL} \
         --can-broker {}",
        broker.address
    );
    let mut child = command(&line).spawn().unwrap();
    let mut err = BufReader::new(child.stderr.take().unwrap());
    let mut first = String::new();
    err.read_line(&mut first).unwrap();
    let mut gdb = TcpStream::connect(first.split_whitespace().last().unwrap()).unwrap();
    gdb.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let quiet = Duration::from_millis(150);

    packet(&mut gdb, "?");
    assert!(reply(&mut gdb).starts_with('T'));
    packet(&mut gdb, "s");
    assert!(reply(&mut gdb).starts_with("T05"));
    assert_eq!(collect(&mut peer, 0x103, after(quiet)), 0);

    packet(&mut gdb, "c");
    let start = Instant::now();
    assert!(collect(&mut peer, 0x103, |n| n >= 3) >= 3);
    // The third frame is due at 133 ms.
    assert!(start.elapsed() >= Duration::from_millis(130));

    gdb.write_all(&[3]).unwrap();
    assert!(reply(&mut gdb).starts_with("T02"));
    collect(&mut peer, 0x103, after(Duration::from_millis(20)));
    assert_eq!(collect(&mut peer, 0x103, after(quiet)), 0);

    packet(&mut gdb, "c");
    assert!(collect(&mut peer, 0x103, |n| n > 0) > 0);
    gdb.write_all(&[3]).unwrap();
    reply(&mut gdb);
    packet(&mut gdb, "k");
    let o = child.wait_with_output().unwrap();
    let r: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(r["debugger"], true);
}

/// Verifies CLI-010: a client chooses two chips, and the list has to name the networks of both.
#[test]
fn a_server_checks_the_networks_of_every_chip() {
    let Some((broker, _peer)) = parts("serve") else {
        return;
    };
    let networks = |d: &str| format!("{d}.CAN_0=can0,{d}.CAN_1=can0,{d}.CAN_2=can0");
    let line = format!(
        "serve --once --allow-physical-can --can-broker {} --can-host {},{}",
        broker.address,
        networks("a"),
        networks("b")
    );
    let mut child = command(&line).spawn().unwrap();
    let mut err = BufReader::new(child.stderr.take().unwrap());
    let mut first = String::new();
    err.read_line(&mut first).unwrap();
    let mut s = TcpStream::connect(first.split_whitespace().last().unwrap()).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut replies = BufReader::new(s.try_clone().unwrap());
    let mut ask = |op: &str, params: Value| -> Value {
        writeln!(
            s,
            "{}",
            json!({"v": 1, "id": "x", "op": op, "params": params})
        )
        .unwrap();
        let mut line = String::new();
        replies.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    let config = |devices: Value| {
        json!({"config": {
            "devices": devices, "fidelity": "instruction_timed", "strict": true,
        }})
    };
    let chip = |name: &str| json!({"name": name, "device": "MPC5744P", "revision": "2"});
    ask("HELLO", json!({"versions": [1]}));
    let r = ask("CONFIGURE", config(json!([chip("a")])));
    assert!(r["error"].to_string().contains("b.CAN_0"), "{r}");
    let r = ask(
        "CONFIGURE",
        config(json!([chip("a"), chip("b"), chip("c")])),
    );
    assert!(r["error"].to_string().contains("leaves out c.CAN_0"), "{r}");
    let r = ask("CONFIGURE", config(json!([chip("a"), chip("b")])));
    assert_eq!(r["ok"], true, "{r}");
    drop((s, replies));
    assert!(child.wait().unwrap().success());
}
