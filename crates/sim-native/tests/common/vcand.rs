//! Purpose: Run the broker of vcan-gui for one test, apart from the one that the user may run.
//! Reference: plans/20261231_141251_host-can-and-run-modes.md

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub struct Broker {
    child: Child,
    pub address: SocketAddr,
}

impl Drop for Broker {
    /// Killed, so that it does not touch the interfaces of the kernel on its way out.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts an own broker with two ends of a wire in its memory, `can0` and
/// `can1`. `None` without `vcand`.
pub fn start(name: &str) -> Option<Broker> {
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = free.local_addr().unwrap();
    drop(free);
    let config =
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("vcand-{name}.toml"));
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
    let broker = Broker { child, address: at };
    let deadline = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(at).is_err() {
        assert!(Instant::now() < deadline, "vcand does not listen");
        std::thread::sleep(Duration::from_millis(20));
    }
    Some(broker)
}
