//! The command that serves the SIL protocol.

use crate::args::{Args, Command, many, opt};
use crate::execute::{self, CAN, Outside, PACE, Pace, REMOTE, exposure};
use crate::exit::{Failure, Outcome, Result, config};
use crate::run::{BOOT, boot};
use crate::select::{self, DEVICE, NO_SKIP, SETTINGS, TARGET};
use crate::{engine, firmware};
use e200_debug::Firmware;
use sim_mcu::control::{ControlError, SimConfig};
use sim_native::{Event, Serve, Server};
use sim_protocol::{Configurable, Fixed, Options, Target};
use std::io::ErrorKind;
use std::path::Path;
use std::sync::atomic::AtomicBool;

pub const SERVE: Command = Command {
    name: "serve",
    operands: ("[FILE]", 0, 1),
    about: "Serve the SIL protocol of docs/protocol.html to one client at a time.",
    notes: "With a target, the simulation is ready when a client connects, and FILE is loaded into\n\
            it. Without one, the client sends CONFIGURE. No listener has a login or encryption.",
    options: &[
        &[
            opt(
                "tcp",
                "ADDR",
                "Listen on TCP. Default without another listener: 127.0.0.1:0.",
            ),
            opt(
                "unix",
                "PATH",
                "Listen on a Unix socket that only you can open.",
            ),
            opt("websocket", "ADDR", "Listen for WebSocket clients."),
            many(
                "origin",
                "URL",
                "Let web pages from this origin use --websocket.",
            ),
            REMOTE,
            opt("once", "", "End when the first client leaves."),
            opt("verbose", "", "Report clients that connect and leave."),
            NO_SKIP,
            PACE,
        ],
        TARGET,
        BOOT,
        SETTINGS,
        CAN,
    ],
};

/// Purpose: Offer the simulation to test programs outside this process.
/// Reference: Req: SIL-001, SEC-004, SEC-005, SEC-006, CFG-006, COMM-003, plans/20261230_215228_e200-sim-parallel-build.md
pub fn serve(args: &Args) -> Result<Outcome> {
    serve_with(args, engine::build)
}

fn serve_with(args: &Args, build: engine::Build) -> Result<Outcome> {
    let fixed = TARGET.iter().any(|o| args.flag(o.name));
    if !fixed {
        // With a list of all networks, the check waits until the client has chosen the devices.
        let can = if args.flag("can-host") { &[] } else { CAN };
        let mut needy = [BOOT, SETTINGS, can].into_iter().flatten();
        if let Some(o) = needy.find(|o| args.flag(o.name)) {
            return Err(config(format!(
                "--{} needs a target such as --board",
                o.name
            )));
        }
        if !args.operands.is_empty() {
            return Err(config("a firmware file needs a target such as --board"));
        }
    }
    if Pace::read(args)? == Pace::Step {
        return Err(config(
            "--pace step belongs to run. A client of serve decides itself when time moves",
        ));
    }
    if args.flag("origin") && !args.flag("websocket") {
        return Err(config("--origin needs --websocket"));
    }
    let mut unused = vec![];
    let target = fixed.then(|| select::target(args)).transpose()?;
    let (mode, _) = boot(args, &mut unused)?;
    let program = args
        .operands
        .first()
        .map(|p| firmware::read(p).map(|r| (p, r.1)));
    let program = program.transpose()?;
    if let (Some((path, fw)), Some(t)) = (&program, &target) {
        firmware::check(path, fw, t.profile)?;
    }
    let skip_idle = !args.flag("no-idle-skip");
    let build = move |config: &SimConfig| {
        let mut sim = build(config)?;
        sim.skip_idle(skip_idle);
        Ok(sim)
    };
    let mut sim = target.map(|t| build(&t.config)).transpose()?;
    if let Some(sim) = &mut sim {
        if let Some((path, fw)) = &program {
            let loaded = sim.load(DEVICE, &fw.image, mode);
            loaded.map_err(|e| config(format!("{path}: {e}")))?;
        }
        execute::attach(args, sim.as_mut())?;
    }
    let mut outside = Outside::open(args)?;
    let mut server = Server::new(Options {
        loader: Some(Box::new(|file| {
            let read = Firmware::parse(file);
            read.map(|f| f.image).map_err(|e| e.to_string())
        })),
        live_interfaces: outside.live(),
        ..Options::default()
    });
    listen(args, &mut server)?;
    match sim {
        // A bridge belongs to the networks of this simulation, so a client cannot replace it.
        Some(mut sim) => answer(args, &mut server, &mut Fixed(sim.as_mut()), &mut outside),
        None => {
            let listed = args.clone();
            let build = move |c| {
                let refused = |e: Failure| ControlError::Invalid { message: e.message };
                let sim = build(&c).map_err(refused)?;
                execute::check(&listed, sim.as_ref()).map_err(refused)?;
                Ok(sim)
            };
            let mut target = Configurable {
                sim: None,
                build: Box::new(build),
            };
            answer(args, &mut server, &mut target, &mut outside)
        }
    }
}

fn listen(args: &Args, server: &mut Server) -> Result<()> {
    let failed = |at: &str, e: std::io::Error| match e.kind() {
        ErrorKind::PermissionDenied if !args.flag(REMOTE.name) => {
            config(format!("{at}: {e}: --{}", REMOTE.name))
        }
        _ => config(format!("{at}: {e}")),
    };
    let other = args.flag("unix") || args.flag("websocket");
    if let Some(at) = args.get("tcp").or((!other).then_some("127.0.0.1:0")) {
        let bound = server.tcp(at, exposure(args)).map_err(|e| failed(at, e))?;
        say!("serve: tcp {bound}");
    }
    if let Some(at) = args.get("websocket") {
        let origins = args.all("origin").map(String::from).collect();
        let bound = server.websocket(at, exposure(args), origins);
        say!("serve: websocket {}", bound.map_err(|e| failed(at, e))?);
    }
    if let Some(path) = args.get("unix") {
        server.unix(Path::new(path)).map_err(|e| failed(path, e))?;
        say!("serve: unix {path}");
    }
    Ok(())
}

fn answer(
    args: &Args,
    server: &mut Server,
    target: &mut dyn Target,
    outside: &mut Outside,
) -> Result<Outcome> {
    let verbose = args.flag("verbose");
    let mut adapters = outside.adapters();
    let served = server.serve(
        target,
        Serve {
            adapters: &mut adapters,
            stop: &AtomicBool::new(false),
            once: args.flag("once"),
            report: &mut |event| match event {
                // A refused client is worth a line even in quiet operation (SEC-009).
                Event::Refused { peer, reason } => say!("serve: refused {peer}: {reason}"),
                Event::Connected { peer } if verbose => say!("serve: connected {peer}"),
                Event::Disconnected { peer, .. } if verbose => say!("serve: left {peer}"),
                _ => {}
            },
        },
    );
    served.map_err(|e| config(format!("serve: {e}")))?;
    Ok(String::new().into())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use sim_mcu::control::{SimConfig, SimControl};
    use sim_mcu::fake::FakeSim;
    use sim_native::Exposure;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;

    fn fake(c: &SimConfig) -> Result<Box<dyn SimControl>> {
        Ok(Box::new(FakeSim::new(c.clone(), &["dut.PA0"])))
    }

    fn args(line: &str) -> Args {
        let words = line.split_whitespace().map(String::from);
        SERVE.parse(words).unwrap()
    }

    #[test]
    fn one_client_talks_to_the_chosen_target() {
        let path = std::env::temp_dir().join(format!("e200-cli-serve-{}", std::process::id()));
        let at = path.clone();
        let client = std::thread::spawn(move || {
            let mut socket = loop {
                match UnixStream::connect(&at) {
                    Ok(s) => break s,
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
                }
            };
            socket
                .write_all(
                    b"{\"v\":1,\"id\":\"a\",\"op\":\"HELLO\",\"params\":{\"versions\":[1]}}\n",
                )
                .unwrap();
            let mut line = String::new();
            BufReader::new(socket).read_line(&mut line).unwrap();
            line
        });
        let line = format!("--device MPC5744P --once --unix {}", path.display());
        let done = serve_with(&args(&line), fake).unwrap();
        assert!(done.text.is_empty());
        let reply = client.join().unwrap();
        assert!(
            reply.contains("\"id\":\"a\"") && reply.contains("\"ok\":true"),
            "{reply}"
        );
        assert!(!path.exists());
    }

    #[test]
    fn listeners_stay_on_this_computer_unless_told_otherwise() {
        for option in ["tcp", "websocket"] {
            let a = args(&format!("--device MPC5744P --{option} 0.0.0.0:0"));
            let e = serve_with(&a, fake).unwrap_err().message;
            assert!(e.contains("--expose-to-network"), "{e}");
        }
        // Checked without opening a port to the network.
        assert_eq!(exposure(&args("")), Exposure::Loopback);
        assert_eq!(exposure(&args("--expose-to-network")), Exposure::AnyAddress);
    }

    #[test]
    fn an_unknown_can_network_is_refused() {
        if !Path::new("/sys/class/net/vcan0").exists() {
            eprintln!("not run: there is no vcan0");
            return;
        }
        let a = args("--device MPC5744P --once --can nowhere=vcan0");
        let e = serve_with(&a, fake).unwrap_err().message;
        assert!(e.contains("nowhere"), "{e}");
    }
}
