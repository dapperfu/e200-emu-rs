//! Runs a simulation to its goal, with a debugger or a CAN bridge between slices if asked.

use crate::args::{Args, Opt, many, opt, time, wrong};
use crate::exit::{Exit, Failure, Result, config, simulation};
use crate::select::Default;
use e200_debug::gdb::{DEFAULT_SLICE, GdbStub, Status};
use sim_kernel::SimTime;
use sim_mcu::control::{CoreRef, SimControl, StopReason};
use sim_native::{Adapter, Exposure, can, listen_tcp};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

/// Virtual time that ends a run without --time, so that a sleeping core cannot run forever.
const DEFAULT_TIME: SimTime = SimTime(1_000_000_000_000);

pub const GOAL: &[Opt] = &[
    opt(
        "time",
        "TIME",
        "End at this virtual time: a number with s, ms, us, ns or ps.",
    ),
    opt(
        "instructions",
        "N",
        "End after N instructions of the core chosen with --core.",
    ),
    opt(
        "core",
        "N",
        "Core that --instructions counts. Default: the first core.",
    ),
    opt("json", "", "Print the full report as JSON."),
];

pub const DEBUG: &[Opt] = &[
    opt(
        "gdb",
        "ADDR",
        "Listen for one debugger, as in 127.0.0.1:3333. Port 0 picks a free port.",
    ),
    opt(
        "halt-on-reset",
        "",
        "Wait for the debugger before the first instruction.",
    ),
    REMOTE,
];

pub const REMOTE: Opt = opt(
    "expose-to-network",
    "",
    "Allow listeners on addresses other than loopback. They have no login and no encryption: \
     everyone who reaches the port controls the simulation and can read the firmware.",
);

pub const CAN: &[Opt] = &[
    many(
        "can",
        "NETWORK=IFACE",
        "Join a simulated CAN network to an existing host interface.",
    ),
    opt(
        "allow-physical-can",
        "",
        "Allow --can on interfaces other than vcan. Frames then reach real hardware.",
    ),
    opt(
        "can-record",
        "FILE",
        "Record the frames that --can brings in, for --can-replay. FILE must not exist.",
    ),
    opt(
        "can-replay",
        "FILE",
        "Schedule recorded frames instead of using a live interface.",
    ),
];

pub fn exposure(args: &Args) -> Exposure {
    if args.flag(REMOTE.name) {
        Exposure::AnyAddress
    } else {
        Exposure::Loopback
    }
}

pub struct Goal {
    time: SimTime,
    /// False for the default time, which is a safety limit and not a goal.
    time_asked: bool,
    /// The run ends with the debugging session.
    endless: bool,
    instructions: Option<u64>,
    core: Option<u8>,
}

impl Goal {
    pub fn read(args: &Args, defaults: &mut Vec<Default>) -> Result<Self> {
        let asked = args.read("time", "a time such as 10ms", |t| {
            time(t).filter(|t| t.0 > 0)
        })?;
        let instructions = args.number("instructions")?;
        let endless = asked.is_none() && instructions.is_none();
        if endless && !args.flag("halt-on-reset") {
            return Err(config(
                "give the end of the run with --time or --instructions",
            ));
        }
        if asked.is_none() && !endless {
            defaults.push(("time", format!("{} ps", DEFAULT_TIME.0)));
        }
        Ok(Goal {
            time: asked.unwrap_or(DEFAULT_TIME),
            time_asked: asked.is_some(),
            endless,
            instructions,
            core: args.read("core", "a core number", |t| t.parse().ok())?,
        })
    }

    /// The run ends when the debugger leaves.
    pub fn debugger() -> Self {
        Goal {
            time: SimTime::MAX,
            time_asked: false,
            endless: true,
            instructions: None,
            core: None,
        }
    }

    fn core(&self, sim: &dyn SimControl) -> Result<CoreRef> {
        let cores = sim.describe().cores;
        let found = match self.core {
            None => cores.first(),
            Some(n) => cores.iter().find(|(c, _)| c.core == n),
        };
        let numbers: Vec<_> = cores.iter().map(|(c, _)| c.core.to_string()).collect();
        found.map(|(c, _)| c.clone()).ok_or_else(|| {
            config(format!(
                "there is no such core. Cores: {}",
                numbers.join(", ")
            ))
        })
    }
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// The end that the user asked for.
    Reached(StopReason),
    Stopped(StopReason),
    /// The debugger ended the simulation.
    Killed,
    /// A debugging session without a goal is over.
    Debugged,
}

/// Everything outside the simulation that takes part in a run.
#[derive(Default)]
pub struct Outside {
    pub debugger: Option<Debugger>,
    pub bridges: Vec<Bridge>,
}

impl Outside {
    /// Opens what the options name. Nothing is opened without an option.
    ///
    /// Reference: Req: CLI-005, CLI-006, SEC-004, SEC-005, SEC-006, SAFE-007, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn open(args: &Args) -> Result<Self> {
        let debugger = args
            .get("gdb")
            .map(|at| Debugger::listen(at, args))
            .transpose()?;
        if debugger.is_none() && args.flag("halt-on-reset") {
            return Err(config("--halt-on-reset needs --gdb"));
        }
        Ok(Outside {
            debugger,
            bridges: bridges(args)?,
        })
    }

    /// Host interfaces whose traffic makes a run impossible to repeat.
    pub fn live(&self) -> Vec<String> {
        self.bridges.iter().map(|b| b.interface.clone()).collect()
    }
}

/// Checks the networks of --can and schedules the frames of --can-replay. Call it once the
/// firmware is loaded.
///
/// Reference: Req: NET-007, CFG-007, plans/20261230_215228_e200-sim-parallel-build.md
pub fn attach(args: &Args, sim: &mut dyn SimControl) -> Result<()> {
    for text in args.all("can") {
        let network = text.split_once('=').map_or(text, |(n, _)| n);
        let known = sim.can_frames(network, 0, 0);
        known.map_err(|e| config(format!("--can {text}: {e}")))?;
    }
    if let Some(path) = args.get("can-replay") {
        let named = |e: io::Error| config(format!("{path}: {e}"));
        let file = std::fs::File::open(path).map_err(named)?;
        can::replay(sim, io::BufReader::new(file)).map_err(named)?;
    }
    Ok(())
}

/// Purpose: Advance to the goal in one call, or in slices when somebody outside takes part.
/// Rationale: Slices end at fixed virtual times, so a debugger that only reads changes nothing.
/// Reference: Req: CLI-002, CLI-005, SAFE-009, RES-002, plans/20261230_215228_e200-sim-parallel-build.md
pub fn run(sim: &mut dyn SimControl, goal: &Goal, outside: &mut Outside) -> Result<End> {
    let core = goal.core(sim)?;
    let sliced = outside.debugger.is_some() || !outside.bridges.is_empty();
    let start = sim.retired(&core).map_err(simulation)?;
    let mut first = true;
    loop {
        for b in &mut outside.bridges {
            b.pump(sim);
        }
        if let Some(d) = &mut outside.debugger {
            let wait = d.halt && first;
            match d.attend(sim, wait)? {
                Some(_) if goal.endless => return Ok(End::Debugged),
                Some(Status::Killed) => return Ok(End::Killed),
                _ => {}
            }
        }
        first = false;
        if let Some(
            reason @ (StopReason::Unsupported { .. }
            | StopReason::Internal { .. }
            | StopReason::ResourceLimit { .. }),
        ) = sim.stop_reason()
        {
            return Ok(End::Stopped(reason.clone()));
        }
        let done = sim
            .retired(&core)
            .map_err(simulation)?
            .saturating_sub(start);
        let left = goal.instructions.map(|n| n.saturating_sub(done));
        if left == Some(0) {
            return Ok(End::Reached(StopReason::InstructionLimit));
        }
        if sim.now() >= goal.time {
            return Ok(goal.timeout());
        }
        let until = match sliced {
            true => goal
                .time
                .min(SimTime(sim.now().0.saturating_add(DEFAULT_SLICE.0))),
            false => goal.time,
        };
        let before = sim.now();
        let reason = match left {
            Some(n) => sim.run_instructions(&core, n, until),
            None => sim.run_until(until),
        };
        match reason.map_err(simulation)? {
            StopReason::InstructionLimit if left.is_some() => {}
            StopReason::TimeReached if sim.now() > before => {}
            other => return Ok(End::Stopped(other)),
        }
    }
}

impl Goal {
    fn timeout(&self) -> End {
        match self.time_asked {
            true => End::Reached(StopReason::TimeReached),
            false => End::Stopped(StopReason::ResourceLimit {
                message: "the default time limit was reached first. Set --time".into(),
            }),
        }
    }
}

/// A listener that takes one debugger.
pub struct Debugger {
    listener: Option<TcpListener>,
    pub halt: bool,
    /// Whether a debugger was connected.
    pub used: bool,
}

const IDLE: Duration = Duration::from_millis(20);

impl Debugger {
    pub fn listen(at: &str, args: &Args) -> Result<Self> {
        let failed = |e: io::Error| match e.kind() {
            ErrorKind::PermissionDenied if !args.flag(REMOTE.name) => {
                config(format!("{at}: {e}: --{}", REMOTE.name))
            }
            _ => config(format!("{at}: {e}")),
        };
        let listener = listen_tcp(at, exposure(args)).map_err(failed)?;
        listener.set_nonblocking(true).map_err(failed)?;
        // The port may have been chosen by the system, so the user has to see it.
        say!(
            "gdb: listening on {}",
            listener.local_addr().map_err(failed)?
        );
        Ok(Debugger {
            listener: Some(listener),
            halt: args.flag("halt-on-reset"),
            used: false,
        })
    }

    /// Serves a debugger that has connected, until it leaves. With `wait`, waits for one.
    pub fn attend(&mut self, sim: &mut dyn SimControl, wait: bool) -> Result<Option<Status>> {
        let Some(listener) = &self.listener else {
            return Ok(None);
        };
        let failed = |e: io::Error| config(format!("gdb: {e}"));
        let stream = loop {
            match listener.accept() {
                Ok((s, _)) => break s,
                Err(e) if e.kind() == ErrorKind::WouldBlock && wait => std::thread::sleep(IDLE),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(None),
                Err(e) => return Err(failed(e)),
            }
        };
        self.listener = None;
        self.used = true;
        let device = sim.config().devices.first().map(|d| d.name.clone());
        let mut stub = GdbStub::new(sim, &device.unwrap_or_default()).map_err(simulation)?;
        // A lost connection ends the session like a detach.
        if let Err(e) = session(stream, &mut stub, sim) {
            say!("gdb: connection lost: {e}");
        }
        let status = stub.status();
        stub.release(sim);
        Ok(Some(status))
    }
}

/// Purpose: Serve one connected debugger.
/// Rationale: `sim_native::serve_stub` waits for the connection itself, which leaves no way to
/// attach to a simulation that already runs.
/// Reference: Req: DBG-001, plans/20261230_215228_e200-sim-parallel-build.md
fn session(mut stream: TcpStream, stub: &mut GdbStub, sim: &mut dyn SimControl) -> io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let mut buffer = [0; 4096];
    while matches!(stub.status(), Status::Stopped | Status::Running) {
        stream.set_nonblocking(stub.status() == Status::Running)?;
        let n = match stream.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => 0,
            Err(e) => return Err(e),
        };
        let mut out = stub.receive(sim, &buffer[..n]);
        out.extend(stub.poll(sim));
        stream.set_nonblocking(false)?;
        stream.write_all(&out)?;
    }
    Ok(())
}

/// A CAN bridge that tells the user about lost frames.
pub struct Bridge {
    interface: String,
    adapter: Box<dyn Adapter>,
}

impl Adapter for Bridge {
    fn pump(&mut self, sim: &mut dyn SimControl) {
        self.adapter.pump(sim);
    }
}

struct Reported<P: can::CanPort> {
    bridge: can::CanBridge<P>,
    network: String,
    /// Problems at which the next message is due. It doubles, so a dead interface stays quiet.
    next: u64,
}

impl<P: can::CanPort> Adapter for Reported<P> {
    /// Reference: Req: NET-008, plans/20261230_215228_e200-sim-parallel-build.md
    fn pump(&mut self, sim: &mut dyn SimControl) {
        self.bridge.pump(sim);
        let s = self.bridge.stats();
        let problems = s.dropped_in + s.dropped_out + s.errors;
        if problems >= self.next {
            self.next = problems.saturating_mul(2);
            say!(
                "can {}: {} host frames and {} simulated frames dropped, {} errors, last: {}",
                self.network,
                s.dropped_in,
                s.dropped_out,
                s.errors,
                s.last_error.as_deref().unwrap_or("none")
            );
        }
    }
}

fn bridges(args: &Args) -> Result<Vec<Bridge>> {
    let mut out = vec![];
    let pairs: Vec<_> = args.all("can").collect();
    let record = args.get("can-record");
    if pairs.is_empty() && (record.is_some() || args.flag("allow-physical-can")) {
        return Err(config("--can-record and --allow-physical-can need --can"));
    }
    if !pairs.is_empty() && args.flag("can-replay") {
        return Err(config("--can-replay replaces the live interface of --can"));
    }
    if pairs.len() > 1 && record.is_some() {
        return Err(config("--can-record works with one --can"));
    }
    for text in pairs {
        let (network, interface) = text
            .split_once('=')
            .filter(|(n, i)| !n.is_empty() && !i.is_empty())
            .ok_or_else(|| wrong("can", text, "NETWORK=IFACE"))?;
        let port = open_can(interface, args)?;
        // Written frame by frame, so that an interrupted run keeps its recording.
        let record = record
            .map(|path| {
                let file = std::fs::File::create_new(path);
                file.map(|f| Box::new(f) as Box<dyn Write>)
                    .map_err(|e| config(format!("{path}: {e}")))
            })
            .transpose()?;
        out.push(Bridge {
            interface: interface.into(),
            adapter: Box::new(Reported {
                bridge: can::CanBridge::new(port, network, record),
                network: network.into(),
                next: 1,
            }),
        });
    }
    Ok(out)
}

/// Opens an existing interface. Interfaces are never created or configured.
///
/// Reference: Req: CLI-006, SAFE-007, ENV-005, plans/20261230_215228_e200-sim-parallel-build.md
fn open_can(interface: &str, args: &Args) -> Result<can::SocketCan> {
    let allow = match args.flag("allow-physical-can") {
        true => can::HostCan::PhysicalAllowed,
        false => can::HostCan::VirtualOnly,
    };
    can::SocketCan::open(interface, allow).map_err(|e| match e.kind() {
        ErrorKind::Unsupported => Failure {
            exit: Exit::Unavailable,
            message: e.to_string(),
        },
        ErrorKind::PermissionDenied if allow == can::HostCan::VirtualOnly => {
            config(format!("{e}: --allow-physical-can"))
        }
        _ => config(e),
    })
}
