//! The commands that execute firmware: `run`, `gdb` and `core`.

use crate::args::{Args, Command, Opt, many, number, opt, pair, wrong};
use crate::bare::BareCore;
use crate::execute::{self, CAN, DEBUG, GOAL, Goal, Outside, PACE, REMOTE};
use crate::exit::{Outcome, Result, config};
use crate::report::Run;
use crate::select::{self, DEVICE, SETTINGS, TARGET};
use crate::{engine, firmware};
use serde_json::{Value, json};
use sim_kernel::Rate;
use sim_mcu::control::{BootMode, DeviceConfig};

pub const BOOT: &[Opt] = &[opt(
    "boot",
    "MODE",
    "header (default) finds the start as the boot ROM does. entry uses the ELF entry point.",
)];

pub const RUN: Command = Command {
    name: "run",
    operands: ("FILE", 1, 1),
    about: "Run firmware on a device or board until a time or an instruction count.",
    notes: "Choose the target with --board, --package or --device, and the end with --time or\n\
            --instructions. With --pace step or --halt-on-reset and no end, the run ends with the\n\
            debugger. --pace step listens on 127.0.0.1:3333 unless --gdb is given.",
    options: &[
        TARGET,
        BOOT,
        SETTINGS,
        &[select::NO_SKIP, PACE],
        GOAL,
        DEBUG,
        CAN,
    ],
};

pub const GDB: Command = Command {
    name: "gdb",
    operands: ("FILE", 1, 1),
    about: "Load firmware on a device or board and wait for GDB or LLDB before the first instruction.",
    notes: "The command ends when the debugger leaves. To debug without a device, use\n\
            'e200-sim core FILE --profile NAME --gdb ADDR --halt-on-reset'.",
    options: &[
        TARGET,
        BOOT,
        SETTINGS,
        &[
            opt(
                "listen",
                "ADDR",
                "Address of the listener. Default: 127.0.0.1:3333.",
            ),
            REMOTE,
            opt("json", "", "Print the full report as JSON."),
        ],
    ],
};

pub const CORE: Command = Command {
    name: "core",
    operands: ("FILE", 1, 1),
    about: "Run a program on one core with plain memory and no device.",
    notes: "The program starts at its ELF entry point. Memory exists where the segments of the file\n\
            are, and where --memory adds it. An access elsewhere stops the run with exit status 3.",
    options: &[
        &[
            opt(
                "profile",
                "NAME",
                "Core profile, such as e200z4251n3. Required.",
            ),
            many(
                "memory",
                "BASE:SIZE",
                "Add zeroed memory, as in 0x40000000:0x60000.",
            ),
            opt(
                "clock",
                "HZ",
                "Core clock, for the virtual time. Default: 100000000.",
            ),
        ],
        SETTINGS,
        &[PACE],
        GOAL,
        DEBUG,
    ],
};

pub fn boot(args: &Args, defaults: &mut Vec<select::Default>) -> Result<(BootMode, &'static str)> {
    if !args.flag("boot") {
        defaults.push(("boot", "header".into()));
    }
    match args.get("boot").unwrap_or("header") {
        "header" => Ok((BootMode::BootHeader, "header")),
        "entry" => Ok((BootMode::Entry, "entry")),
        other => Err(wrong("boot", other, "header or entry")),
    }
}

/// Reference: Req: CLI-002, MODE-002, FW-004, FW-005, plans/20261230_215228_e200-sim-parallel-build.md
pub fn run(args: &Args) -> Result<Outcome> {
    let goal = |defaults: &mut Vec<_>| Goal::read(args, defaults);
    on_device(args, "run", goal, Outside::open, engine::build)
}

/// Reference: Req: CLI-005, FW-009, plans/20261230_215228_e200-sim-parallel-build.md
pub fn gdb(args: &Args) -> Result<Outcome> {
    let open = |args: &Args| {
        let at = args.get("listen").unwrap_or(execute::DEFAULT_GDB);
        let mut debugger = execute::Debugger::listen(at, args)?;
        debugger.halt = true;
        Ok(Outside {
            debugger: Some(debugger),
            ..Outside::default()
        })
    };
    on_device(args, "gdb", |_| Ok(Goal::debugger()), open, engine::build)
}

fn on_device(
    args: &Args,
    command: &'static str,
    goal: impl FnOnce(&mut Vec<select::Default>) -> Result<Goal>,
    open: impl FnOnce(&Args) -> Result<Outside>,
    build: engine::Build,
) -> Result<Outcome> {
    let path = &args.operands[0];
    let mut target = select::target(args)?;
    let (mode, boot) = boot(args, &mut target.defaults)?;
    let goal = goal(&mut target.defaults)?;
    let (_, fw) = firmware::read(path)?;
    firmware::check(path, &fw, target.profile)?;
    let mut sim = build(&target.config)?;
    sim.load(DEVICE, &fw.image, mode)
        .map_err(|e| config(format!("{path}: {e}")))?;
    sim.skip_idle(!args.flag("no-idle-skip"));
    execute::attach(args, sim.as_mut())?;
    let mut outside = open(args)?;
    let end = execute::run(sim.as_mut(), &goal, &mut outside)?;
    let report = Run {
        command,
        path,
        firmware: &fw,
        boot,
        defaults: target.defaults,
        machine: Value::Null,
        limitation: None,
        debugger: outside.debugger.as_ref().is_some_and(|d| d.used),
        live: outside.live(),
        json: args.flag("json"),
    };
    Ok(report.finish(sim.as_ref(), &end))
}

/// Reference: Req: CLI-003, CPU-030, plans/20261230_215228_e200-sim-parallel-build.md
pub fn core(args: &Args) -> Result<Outcome> {
    let path = &args.operands[0];
    let name = args.get("profile");
    let profile = select::profile(name.ok_or_else(|| config("choose the core with --profile"))?)?;
    let mut defaults = vec![];
    let device = DeviceConfig {
        name: DEVICE.into(),
        device: "none".into(),
        revision: "none".into(),
        package: None,
        board: None,
        jumpers: vec![],
        watchdog: true,
        crystals: vec![],
        environment: vec![],
        lockstep: Default::default(),
    };
    let settings = select::settings(args, device, &mut defaults)?;
    let mut extra = vec![];
    for text in args.all("memory") {
        let block = pair(text, ':').filter(|(_, size)| *size > 0);
        extra.push(block.ok_or_else(|| wrong("memory", text, "BASE:SIZE"))?);
    }
    let hz = args.read("clock", "a frequency from 1 Hz to 10 GHz", |t| {
        number(t).filter(|n| (1..=10_000_000_000).contains(n))
    })?;
    if hz.is_none() {
        defaults.push(("clock", "100000000".into()));
    }
    let hz = hz.unwrap_or(100_000_000);
    let clock = Rate::hz(hz).ok_or_else(|| config("the clock is zero"))?;
    let goal = Goal::read(args, &mut defaults)?;
    let (_, fw) = firmware::read(path)?;
    firmware::check(path, &fw, profile)?;
    let vle = fw.is_vle(fw.image.entry);
    let mut sim = BareCore::new(settings, profile, &fw.image, vle, &extra, clock)
        .map_err(|e| config(format!("{path}: {e}")))?;
    let mut outside = Outside::open(args)?;
    let end = execute::run(&mut sim, &goal, &mut outside)?;
    let memory = sim.memory();
    let memory: Vec<_> = memory
        .iter()
        .map(|(base, size)| json!({"base": base, "size": size}))
        .collect();
    let report = Run {
        command: "core",
        path,
        firmware: &fw,
        boot: "entry",
        defaults,
        machine: json!({"kind": "bare core", "clock_hz": hz.to_string(), "memory": memory}),
        limitation: Some("A bare core has no device. All its memory is writable RAM."),
        debugger: outside.debugger.as_ref().is_some_and(|d| d.used),
        live: vec![],
        json: args.flag("json"),
    };
    Ok(report.finish(&sim, &end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit::Exit;
    use sim_kernel::SimTime;
    use sim_mcu::control::{SimConfig, SimControl, StopReason};
    use sim_mcu::fake::FakeSim;
    use sim_nets::Drive;

    const ELF: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../e200-debug/tests/data/inline.elf"
    );

    fn fake(c: &SimConfig) -> Result<Box<dyn SimControl>> {
        Ok(Box::new(FakeSim::new(c.clone(), &[])))
    }
    fn broken(c: &SimConfig) -> Result<Box<dyn SimControl>> {
        let mut sim = FakeSim::new(c.clone(), &["x"]);
        sim.script_output(SimTime(1), "x", Drive::strong(true))
            .unwrap();
        let message = "a test".into();
        sim.script_stop(SimTime(5000), StopReason::Unsupported { message })
            .unwrap();
        Ok(Box::new(sim))
    }

    fn run_with(line: &str, build: engine::Build) -> Result<Outcome> {
        let words = [ELF, "--device", "MPC5744P", "--json"].into_iter();
        let args = RUN.parse(words.chain(line.split_whitespace()).map(String::from))?;
        let goal = |d: &mut Vec<_>| Goal::read(&args, d);
        on_device(&args, "run", goal, Outside::open, build)
    }

    fn report(o: &Outcome) -> Value {
        serde_json::from_str(&o.text).unwrap()
    }

    /// Verifies CLI-002, CFG-008. The double takes 1 ns for each instruction.
    #[test]
    fn the_first_requested_end_counts() {
        let o = run_with("--time 1us --instructions 5", fake).unwrap();
        let r = report(&o);
        assert_eq!((o.exit, &r["time_ps"]), (Exit::Success, &json!("5000")));
        assert_eq!(r["stop"]["reason"], "instruction_limit");
        let o = run_with("--time 3ns --instructions 5", fake).unwrap();
        assert_eq!(report(&o)["stop"]["reason"], "time_reached");
        let defaults = report(&o)["defaults"].to_string();
        assert!(defaults.contains("revision") && !defaults.contains("\"time\""));
    }

    /// Verifies SAFE-009.
    #[test]
    fn an_early_stop_is_no_success() {
        let o = run_with("--time 1us", broken).unwrap();
        assert_eq!(o.exit, Exit::Simulation);
        assert_eq!(report(&o)["outcome"], "stopped");
        assert!(o.note.unwrap().contains("a test"));
        let e = run_with("--core 7 --time 1us", fake).unwrap_err();
        assert!(e.message.contains("Cores: 0"), "{}", e.message);
    }

    /// Verifies SAFE-007, SAFE-008. Sends nothing.
    #[test]
    fn a_live_bridge_marks_the_run() {
        if !std::path::Path::new("/sys/class/net/vcan0").exists() {
            eprintln!("not run: there is no vcan0");
            return;
        }
        let o = run_with("--time 1ms --can dut.CAN0=vcan0", fake).unwrap();
        let r = report(&o);
        assert_eq!(r["live_interfaces"], json!(["vcan0"]));
        assert_eq!(r["reproducible"], false);
    }
}
