//! A protocol server over the scripted `FakeSim`, for client tests. It executes no firmware.
//!
//! Usage: `sil_fake [--tcp ADDR] [--websocket ADDR] [--unix PATH]`. It prints one line per
//! listener and serves until its standard input ends.

use sim_mcu::fake::FakeSim;
use sim_native::{Exposure, Serve, Server};
use sim_protocol::{Configurable, Options};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

fn main() -> io::Result<()> {
    let mut server = Server::new(Options::default());
    let mut args = std::env::args().skip(1);
    while let (Some(kind), Some(at)) = (args.next(), args.next()) {
        match kind.as_str() {
            "--tcp" => println!("tcp {}", server.tcp(at, Exposure::Loopback)?),
            "--websocket" => {
                let bound = server.websocket(at, Exposure::Loopback, vec![])?;
                println!("websocket {bound}");
            }
            "--unix" => {
                server.unix(Path::new(&at))?;
                println!("unix {at}");
            }
            other => return Err(io::Error::other(format!("unknown option {other}"))),
        }
    }
    io::stdout().flush()?;
    let stop = Arc::new(AtomicBool::new(false));
    let ended = stop.clone();
    std::thread::spawn(move || {
        let _ = io::stdin().read_to_end(&mut vec![]);
        ended.store(true, Ordering::Relaxed);
    });
    let endpoints = ["dut.PA0", "dut.PA1", "dut.PB0"];
    let mut target = Configurable {
        sim: Some(Box::new(FakeSim::new(FakeSim::config(false), &endpoints))),
        build: Box::new(move |c| Ok(Box::new(FakeSim::new(c, &endpoints)))),
    };
    server.serve(
        &mut target,
        Serve {
            adapters: &mut [],
            stop: &stop,
            once: false,
            report: &mut |e| eprintln!("{e:?}"),
        },
    )
}
