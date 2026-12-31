use crate::link::not_ready;
use sim_mcu::control::SimControl;
use std::io::{self, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A debugger stub without I/O.
///
/// For `e200_debug::gdb::GdbStub`, `poll` is `receive` followed by `poll`, `busy` and
/// `finished` come from `status`, and `disconnected` is `release`.
///
/// Purpose: Let the GDB stub of `e200-debug` run over TCP without knowing about sockets.
/// Reference: Req: DBG-001, SEC-005, plans/20261230_215228_e200-sim-parallel-build.md
pub trait ByteStub {
    /// Takes received bytes, possibly none, and returns bytes to send. While the target runs,
    /// each call advances it by a bounded slice.
    fn poll(&mut self, sim: &mut dyn SimControl, input: &[u8]) -> Vec<u8>;
    /// True when `poll` should be called again without waiting for input.
    fn busy(&self) -> bool;
    /// True once the debugger has detached or ended the session.
    fn finished(&self) -> bool;
    /// The connection is gone. The stub gets ready for the next debugger.
    fn disconnected(&mut self, sim: &mut dyn SimControl);
}

/// Serves debuggers one after the other until `stop` is set, or one debugger with `once`.
/// A second debugger waits in the backlog of the listener. Bind with `listen_tcp`.
pub fn serve_stub(
    listener: &TcpListener,
    stub: &mut dyn ByteStub,
    sim: &mut dyn SimControl,
    stop: &AtomicBool,
    once: bool,
) -> io::Result<()> {
    const IDLE: Duration = Duration::from_millis(20);
    listener.set_nonblocking(true)?;
    while !stop.load(Ordering::Relaxed) {
        let mut stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if not_ready(&e) => {
                std::thread::sleep(IDLE);
                continue;
            }
            Err(e) => return Err(e),
        };
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(IDLE))?;
        stream.set_write_timeout(Some(Duration::from_secs(30)))?;
        let mut buf = [0; 4096];
        while !stop.load(Ordering::Relaxed) && !stub.finished() {
            stream.set_nonblocking(stub.busy())?;
            let n = match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if not_ready(&e) => 0,
                Err(_) => break,
            };
            let out = stub.poll(sim, &buf[..n]);
            stream.set_nonblocking(false)?;
            if stream.write_all(&out).is_err() {
                break;
            }
        }
        stub.disconnected(sim);
        if once {
            break;
        }
    }
    Ok(())
}
