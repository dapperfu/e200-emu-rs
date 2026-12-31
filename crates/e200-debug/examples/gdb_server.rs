//! Serves `tests/data/inline.elf` on one core with plain memory to GDB or LLDB, for trying the
//! protocol with a real debugger: `gdb_server [port] [strict]`. Packets go to standard error.
#[allow(dead_code)]
#[path = "../tests/common/mod.rs"]
mod common;

use common::flat::Flat;
use e200_debug::Firmware;
use e200_debug::gdb::{GdbStub, Status};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpListener;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let port: u16 = args.first().map_or(Ok(3333), |p| p.parse())?;
    let firmware = Firmware::parse(include_bytes!("../tests/data/inline.elf"))?;
    let mut sim = Flat::new(&firmware.image, args.iter().any(|a| a == "strict"));
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    eprintln!("listening on 127.0.0.1:{port}");
    let (mut socket, _) = listener.accept()?;
    socket.set_nodelay(true)?;
    let mut stub = GdbStub::new(&sim, "dut")?;
    let mut buffer = [0; 4096];
    while matches!(stub.status(), Status::Stopped | Status::Running) {
        socket.set_nonblocking(stub.status() == Status::Running)?;
        let input = match socket.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => &buffer[..n],
            Err(e) if e.kind() == ErrorKind::WouldBlock => &[],
            Err(e) => return Err(e.into()),
        };
        let mut output = stub.receive(&mut sim, input);
        output.extend(stub.poll(&mut sim));
        if !input.is_empty() {
            eprintln!("> {}", String::from_utf8_lossy(input));
        }
        if !output.is_empty() {
            eprintln!("< {}", String::from_utf8_lossy(&output));
        }
        socket.set_nonblocking(false)?;
        socket.write_all(&output)?;
    }
    eprintln!("ended: {:?}", stub.status());
    stub.release(&mut sim);
    Ok(())
}
