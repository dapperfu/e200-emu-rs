//! Runs a simulation to its goal, with a debugger, CAN bridges and a pace between slices if asked.

use crate::args::{Args, Opt, many, opt, time, wrong};
use crate::exit::{Exit, Failure, Result, config, simulation};
use crate::select::Default;
use e200_debug::gdb::{DEFAULT_SLICE, GdbStub, Status};
use sim_kernel::SimTime;
use sim_mcu::control::{CoreRef, SimControl, StopReason};
use sim_native::{Adapter, Exposure, WallClock, broker, can, listen_tcp};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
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

pub const PACE: Opt = opt(
    "pace",
    "MODE",
    "wall: keep to real time. fast: do not wait. step: wait for a debugger before the first \
     instruction, as qemu -S does. Default: wall with host CAN, otherwise fast.",
);

pub const CAN: &[Opt] = &[
    opt(
        "can-host",
        "NETWORK=IFACE,...",
        "Join every simulated CAN network to a host interface. The list must name them all.",
    ),
    many(
        "can",
        "NETWORK=IFACE",
        "Join one simulated CAN network to an existing host interface.",
    ),
    opt(
        "can-broker",
        "ADDR",
        "Use the interfaces of the vcan-gui broker at this address instead of SocketCAN. On \
         Windows the default, at 127.0.0.1:29536.",
    ),
    opt(
        "allow-physical-can",
        "",
        "Allow interfaces that are not virtual. Frames then reach real hardware.",
    ),
    opt(
        "can-record",
        "FILE",
        "Record the frames that come in from the host, for --can-replay. FILE must not exist.",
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

/// How virtual time relates to real time.
///
/// Reference: Req: CLI-009, plans/20261231_141251_host-can-and-run-modes.md
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    Wall,
    Fast,
    /// Virtual time moves only while a debugger lets it, and then as with `Wall`.
    Step,
}

impl Pace {
    pub fn read(args: &Args) -> Result<Self> {
        let asked = args.read("pace", "wall, fast or step", |t| match t {
            "wall" => Some(Pace::Wall),
            "fast" => Some(Pace::Fast),
            "step" => Some(Pace::Step),
            _ => None,
        })?;
        Ok(asked.unwrap_or(match live(args) {
            true => Pace::Wall,
            false => Pace::Fast,
        }))
    }
}

/// Whether the options name a live host interface.
fn live(args: &Args) -> bool {
    args.flag("can") || args.flag("can-host")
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
        let stepped = Pace::read(args)? == Pace::Step;
        if !args.flag("pace") && live(args) {
            defaults.push(("pace", "wall".into()));
        }
        if endless && !stepped && !args.flag("halt-on-reset") {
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
    pub pace: Option<Paced>,
}

impl Outside {
    /// Opens what the options name. Nothing is opened without an option.
    ///
    /// Reference: Req: CLI-005, CLI-006, SEC-004, SEC-005, SEC-006, SAFE-007, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn open(args: &Args) -> Result<Self> {
        let pace = Pace::read(args)?;
        let step = pace == Pace::Step;
        let at = args.get("gdb").or(step.then_some(DEFAULT_GDB));
        let debugger = at.map(|at| Debugger::listen(at, args)).transpose()?;
        if debugger.is_none() && args.flag("halt-on-reset") {
            return Err(config("--halt-on-reset needs --gdb"));
        }
        Ok(Outside {
            debugger: debugger.map(|d| Debugger {
                halt: d.halt || step,
                ..d
            }),
            bridges: bridges(args)?,
            pace: (pace != Pace::Fast).then(Paced::default),
        })
    }

    /// Everything that takes part between slices. The pace is last, so frames do not wait.
    pub fn adapters(&mut self) -> Vec<&mut dyn Adapter> {
        let bridges = self.bridges.iter_mut().map(|b| b as &mut dyn Adapter);
        let pace = self.pace.iter_mut().map(|p| p as &mut dyn Adapter);
        bridges.chain(pace).collect()
    }

    /// Host interfaces whose traffic makes a run impossible to repeat.
    pub fn live(&self) -> Vec<String> {
        self.bridges.iter().map(|b| b.interface.clone()).collect()
    }
}

/// Where a debugger is expected unless an option says otherwise.
pub const DEFAULT_GDB: &str = "127.0.0.1:3333";

/// Checks the networks of --can and --can-host, and schedules the frames of --can-replay. Call it once the
/// firmware is loaded.
///
/// Reference: Req: NET-007, CFG-007, plans/20261230_215228_e200-sim-parallel-build.md
pub fn attach(args: &Args, sim: &mut dyn SimControl) -> Result<()> {
    check(args, sim)?;
    if let Some(path) = args.get("can-replay") {
        let named = |e: io::Error| config(format!("{path}: {e}"));
        let file = std::fs::File::open(path).map_err(named)?;
        can::replay(sim, io::BufReader::new(file)).map_err(named)?;
    }
    Ok(())
}

/// Purpose: Refuse a list that names a wrong network, or that leaves one out.
/// Rationale: A bus that stays unconnected without a word looks like firmware that is silent.
/// Reference: Req: CLI-006, CLI-010, CFG-007, plans/20261231_141251_host-can-and-run-modes.md
pub fn check(args: &Args, sim: &dyn SimControl) -> Result<()> {
    let joins = joins(args)?;
    let all = sim.describe().can_networks;
    let option = option(args);
    if let Some((n, _)) = joins.iter().find(|(n, _)| !all.contains(n)) {
        return Err(config(format!(
            "--{option}: there is no CAN network '{n}'. CAN networks: {}",
            all.join(", ")
        )));
    }
    let named = |n: &&String| joins.iter().any(|(j, _)| j == *n);
    let missing: Vec<_> = all.iter().filter(|n| !named(n)).cloned().collect();
    if args.flag("can-host") && !missing.is_empty() {
        return Err(config(format!(
            "--can-host leaves out {}. Give each CAN network an interface, as in {}=vcan0",
            missing.join(", "),
            missing[0]
        )));
    }
    Ok(())
}

/// Purpose: Advance to the goal in one call, or in slices when somebody outside takes part.
/// Rationale: Slices end at fixed virtual times, so a debugger that only reads changes nothing.
/// Reference: Req: CLI-002, CLI-005, SAFE-009, RES-002, plans/20261230_215228_e200-sim-parallel-build.md
pub fn run(sim: &mut dyn SimControl, goal: &Goal, outside: &mut Outside) -> Result<End> {
    let core = goal.core(sim)?;
    let sliced = outside.debugger.is_some() || !outside.adapters().is_empty();
    let start = sim.retired(&core).map_err(simulation)?;
    let mut first = true;
    loop {
        for a in outside.adapters() {
            a.pump(sim);
        }
        if let Some(mut d) = outside.debugger.take() {
            let wait = d.halt && first;
            let status = d.attend(sim, wait, &mut outside.adapters());
            outside.debugger = Some(d);
            match status? {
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
    pub fn attend(
        &mut self,
        sim: &mut dyn SimControl,
        wait: bool,
        adapters: &mut [&mut dyn Adapter],
    ) -> Result<Option<Status>> {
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
        if let Err(e) = session(stream, &mut stub, sim, adapters) {
            say!("gdb: connection lost: {e}");
        }
        let status = stub.status();
        stub.release(sim);
        Ok(Some(status))
    }
}

/// Purpose: Serve one connected debugger.
/// Rationale: `sim_native::serve_stub` waits for the connection itself, which leaves no way to
/// attach to a simulation that already runs. The adapters take part between slices, so CAN
/// frames move while the debugger lets the cores run, and stand still while it does not.
/// Reference: Req: DBG-001, plans/20261230_215228_e200-sim-parallel-build.md
/// Reference: Req: NET-012, plans/20261231_141251_host-can-and-run-modes.md
fn session(
    mut stream: TcpStream,
    stub: &mut GdbStub,
    sim: &mut dyn SimControl,
    adapters: &mut [&mut dyn Adapter],
) -> io::Result<()> {
    let mut pump = |sim: &mut dyn SimControl| adapters.iter_mut().for_each(|a| a.pump(sim));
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
        let waited = stub.status() == Status::Stopped;
        let mut out = stub.receive(sim, &buffer[..n]);
        if stub.status() == Status::Running {
            if waited {
                // Lets the pace know that time stood still.
                pump(sim);
            }
            out.extend(stub.poll(sim));
            pump(sim);
        }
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

/// Tells the user when the computer is too slow for real time.
#[derive(Default)]
pub struct Paced {
    clock: WallClock,
    /// Lost time at which the next message is due. It doubles, as with `Reported`.
    next: Duration,
}

impl Adapter for Paced {
    /// Reference: Req: TIME-023, plans/20261231_141251_host-can-and-run-modes.md
    fn pump(&mut self, sim: &mut dyn SimControl) {
        self.clock.pump(sim);
        let lost = self.clock.lost();
        if lost > self.next {
            self.next = lost.saturating_mul(2);
            say!(
                "pace: too slow for real time, {} ms lost so far",
                lost.as_millis()
            );
        }
    }
}

fn option(args: &Args) -> &'static str {
    match args.flag("can-host") {
        true => "can-host",
        false => "can",
    }
}

/// Network and interface of each join that the options ask for.
fn joins(args: &Args) -> Result<Vec<(String, String)>> {
    let option = option(args);
    let mut out: Vec<(String, String)> = vec![];
    for text in args.all(option).flat_map(|t| t.split(',')) {
        let (network, interface) = text
            .split_once('=')
            .filter(|(n, i)| !n.is_empty() && !i.is_empty())
            .ok_or_else(|| wrong(option, text, "NETWORK=IFACE"))?;
        if out.iter().any(|(n, _)| n == network) {
            return Err(config(format!("--{option} names {network} twice")));
        }
        out.push((network.into(), interface.into()));
    }
    Ok(out)
}

fn bridges(args: &Args) -> Result<Vec<Bridge>> {
    let record = args.get("can-record");
    if !live(args) {
        for needy in ["can-record", "can-broker", "allow-physical-can"] {
            if args.flag(needy) {
                return Err(config(format!("--{needy} needs --can or --can-host")));
            }
        }
        return Ok(vec![]);
    }
    if args.flag("can") && args.flag("can-host") {
        return Err(config(
            "--can-host joins every network, so --can has no place beside it",
        ));
    }
    if args.flag("can-replay") {
        return Err(config(
            "--can-replay replaces the live interfaces of --can and --can-host",
        ));
    }
    let host = Host::read(args)?;
    let (mut ports, mut problems) = (vec![], vec![]);
    for (network, interface) in joins(args)? {
        match host.open(&interface) {
            Ok(port) => ports.push((network, interface, port)),
            Err(e) if e.kind() == ErrorKind::Unsupported => {
                return Err(Failure {
                    exit: Exit::Unavailable,
                    message: e.to_string(),
                });
            }
            Err(e) => {
                let text = host.explain(&interface, &e);
                // Without a broker, every interface has the same problem.
                if !problems.contains(&text) {
                    problems.push(text);
                }
            }
        }
    }
    if !problems.is_empty() {
        return Err(config(problems.join("\n")));
    }
    // Written frame by frame, so that an interrupted run keeps its recording. All bridges admit
    // frames in the order of virtual time, so they can share the file.
    let named = |path: &str, e: io::Error| config(format!("{path}: {e}"));
    let file = record
        .map(|path| std::fs::File::create_new(path).map_err(|e| named(path, e)))
        .transpose()?;
    let mut out = vec![];
    for (network, interface, port) in ports {
        let copy = file.as_ref().map(|f| f.try_clone()).transpose();
        let copy = copy.map_err(|e| named(record.unwrap_or_default(), e))?;
        let record = copy.map(|f| Box::new(f) as Box<dyn Write>);
        out.push(Bridge {
            interface,
            adapter: Box::new(Reported {
                bridge: can::CanBridge::new(port, &network, record),
                network,
                next: 1,
            }),
        });
    }
    Ok(out)
}

/// Where host interfaces come from.
struct Host {
    /// The broker of vcan-gui, or `None` for SocketCAN.
    broker: Option<SocketAddr>,
    allow: can::HostCan,
}

impl Host {
    /// Reference: Req: CFG-006, NET-004, NET-010, plans/20261231_141251_host-can-and-run-modes.md
    fn read(args: &Args) -> Result<Self> {
        let asked = args.read("can-broker", "an address such as 127.0.0.1:29536", |t| {
            t.parse().ok()
        })?;
        Ok(Host {
            broker: asked.or(cfg!(windows).then_some(broker::DEFAULT_BROKER)),
            allow: match args.flag("allow-physical-can") {
                true => can::HostCan::PhysicalAllowed,
                false => can::HostCan::VirtualOnly,
            },
        })
    }

    /// Opens an existing interface. Interfaces are never created or configured.
    ///
    /// Reference: Req: CLI-006, SAFE-007, ENV-005, plans/20261230_215228_e200-sim-parallel-build.md
    fn open(&self, interface: &str) -> io::Result<Box<dyn can::CanPort>> {
        Ok(match self.broker {
            Some(at) => Box::new(broker::BrokerCan::open(at, interface, self.allow)?),
            None => Box::new(can::SocketCan::open(interface, self.allow)?),
        })
    }

    /// The problem, and the command that solves it where there is one.
    ///
    /// Reference: Req: NET-011, plans/20261231_141251_host-can-and-run-modes.md
    fn explain(&self, interface: &str, e: &io::Error) -> String {
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
        if e.kind() == ErrorKind::PermissionDenied && self.allow == can::HostCan::VirtualOnly {
            return format!("{e}: --allow-physical-can");
        }
        // The text is meant to be pasted into a shell.
        if !interface.chars().all(plain) || interface.starts_with('-') {
            return e.to_string();
        }
        let stem = interface.trim_end_matches(|c: char| c.is_ascii_digit());
        let number = &interface[stem.len()..];
        let is_virtual = stem == "vcan" && !number.is_empty();
        let command = match (self.broker, e.kind()) {
            (Some(_), ErrorKind::ConnectionRefused) => "vcanctl up".into(),
            (Some(_), ErrorKind::NotFound) if is_virtual => {
                format!("vcanctl add-virtual vcan {number} {number}")
            }
            (Some(_), ErrorKind::NotFound) => {
                format!("vcanctl bind {interface} --serial SERIAL, with a serial of vcanctl scan")
            }
            (Some(_), ErrorKind::NetworkDown) => format!("vcanctl start {interface}"),
            (None, ErrorKind::NotFound) if is_virtual => format!(
                "sudo ip link add dev {interface} type vcan && sudo ip link set {interface} up"
            ),
            (None, ErrorKind::NetworkDown) if is_virtual => {
                format!("sudo ip link set {interface} up")
            }
            (None, ErrorKind::NetworkDown) => {
                format!("sudo ip link set {interface} up type can bitrate BITRATE")
            }
            _ => return e.to_string(),
        };
        let at = match self.broker {
            Some(at) if at != broker::DEFAULT_BROKER => format!(" (with --broker {at})"),
            _ => String::new(),
        };
        format!("{e}. Try: {command}{at}")
    }
}
