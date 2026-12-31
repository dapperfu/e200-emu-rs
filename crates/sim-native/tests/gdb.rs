//! The GDB stub of `e200-debug` behind the TCP loop.
//!
//! Reference: Req: DBG-001, SEC-005, plans/20261230_215228_e200-sim-parallel-build.md

use e200_debug::gdb::{GdbStub, Status};
use sim_mcu::control::*;
use sim_mcu::fake::FakeSim;
use sim_native::{ByteStub, Exposure, listen_tcp, serve_stub};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

struct Gdb(GdbStub);

impl ByteStub for Gdb {
    fn poll(&mut self, sim: &mut dyn SimControl, input: &[u8]) -> Vec<u8> {
        let mut out = self.0.receive(sim, input);
        out.extend(self.0.poll(sim));
        out
    }
    fn busy(&self) -> bool {
        self.0.status() == Status::Running
    }
    fn finished(&self) -> bool {
        matches!(self.0.status(), Status::Detached | Status::Killed)
    }
    fn disconnected(&mut self, sim: &mut dyn SimControl) {
        self.0.release(sim);
    }
}

/// Reads one packet and acknowledges it. Checksums are tested in `e200-debug`.
fn packet(s: &mut TcpStream) -> String {
    let mut text = String::new();
    let mut byte = [0];
    while byte != *b"#" {
        s.read_exact(&mut byte).unwrap();
        text.push(byte[0].into());
    }
    s.read_exact(&mut [0; 2]).unwrap();
    s.write_all(b"+").unwrap();
    let start = text.find('$').unwrap();
    text[start + 1..text.len() - 1].into()
}

#[test]
fn a_debugger_asks_continues_interrupts_and_detaches() {
    let l = listen_tcp("127.0.0.1:0", Exposure::Loopback).unwrap();
    let at = l.local_addr().unwrap();
    let client = std::thread::spawn(move || {
        let mut s = TcpStream::connect(at).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        // The checksum is the sum of the characters modulo 256.
        s.write_all(b"$?#3f").unwrap();
        let stopped = packet(&mut s);
        assert!(stopped.starts_with(['S', 'T']), "{stopped}");
        s.write_all(b"$c#63").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        s.write_all(&[3]).unwrap();
        // Signal 2 is the interrupt.
        let stopped = packet(&mut s);
        assert!(stopped.starts_with("T02") || stopped == "S02", "{stopped}");
        s.write_all(b"$D#44").unwrap();
        assert_eq!(packet(&mut s), "OK");
    });
    let mut sim = FakeSim::new(FakeSim::config(false), &[]);
    sim.load("dut", &Image::default(), BootMode::Entry).unwrap();
    let mut stub = Gdb(GdbStub::new(&sim, "dut").unwrap());
    serve_stub(&l, &mut stub, &mut sim, &AtomicBool::new(false), true).unwrap();
    client.join().unwrap();
    assert!(sim.now().0 > 0);
}
