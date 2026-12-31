//! Options that choose a device, package, board and simulation settings.

use crate::args::{Args, Opt, frequency, many, number, opt, pair, wrong};
use crate::exit::{Result, config};
use e200_isa::CoreProfile;
use sim_board::definition::{
    Board, PACKAGES, devkit_mpc5744p, devkit_mpc5748g_rev_b, devkit_mpc5748g_rev_d, package,
};
use sim_mcu::control::{DeviceConfig, Fidelity, Limits, Lockstep, LockstepMode, SimConfig};
use sim_mcu::definition::{DefinitionError, Device, mpc5744p, mpc5748g};

/// Instance name of the only device, and the prefix of its endpoints.
pub const DEVICE: &str = "dut";

pub const TARGET: &[Opt] = &[
    opt(
        "board",
        "NAME",
        "Board, such as DEVKIT-MPC5744P-rev-E1. Implies device and package.",
    ),
    opt("device", "NAME", "Device, such as MPC5744P."),
    opt(
        "revision",
        "TEXT",
        "Silicon revision. Default: the one that is defined.",
    ),
    opt("package", "NAME", "Package, such as MPC5744P-LQFP144."),
    many(
        "jumper",
        "NAME=PINS",
        "Joined pins of a board jumper, as in J19=2-3. No pins: open.",
    ),
    opt(
        "watchdog",
        "on|off",
        "SWT_0 after a reset: on (default), or off as on a chip whose DCF record turns it off.",
    ),
    many(
        "crystal",
        "CLOCK=HZ",
        "Crystal in place of the one on the board, as in XOSC=20MHz.",
    ),
    many(
        "environment",
        "NAME=VOLTS",
        "Voltage around the device in place of the one on the board, as in adc_reference=5V.",
    ),
    opt(
        "lockstep",
        "off|on|disabled",
        "Checker core of the MPC5744P: off (default) does not simulate it, on compares it with \
         core 0, disabled is a chip whose DCF record turns it off.",
    ),
    opt(
        "lockstep-delay",
        "CYCLES",
        "Core clock cycles between core 0 and its checker. Default 2.",
    ),
];

/// Reference: Req: TIME-004, plans/20261230_215228_e200-sim-parallel-build.md
pub const NO_SKIP: Opt = opt(
    "no-idle-skip",
    "",
    "Execute every round of an idle loop. Slower, with the same results.",
);

pub const SETTINGS: &[Opt] = &[
    opt(
        "timing",
        "MODE",
        "functional (default) or instruction-timed.",
    ),
    opt(
        "strict",
        "",
        "Stop on everything that is not modeled, refuse debugger writes. The default.",
    ),
    opt(
        "no-strict",
        "",
        "Allow debugger writes and --allow-unmodeled. The run is no evidence then.",
    ),
    many(
        "allow-unmodeled",
        "FIRST-LAST",
        "Registers without a model read as zero here. LAST is included.",
    ),
    opt("max-events", "N", "Limit of queued events."),
    opt("max-edges", "N", "Limit of captured edges."),
    opt("max-memory", "BYTES", "Limit of guest memory."),
];

type Loaded<T> = std::result::Result<T, Vec<DefinitionError>>;

fn loaded<T>(definition: Loaded<T>) -> Result<T> {
    definition.map_err(|e| {
        let all: Vec<_> = e.iter().map(ToString::to_string).collect();
        config(all.join("\n"))
    })
}

pub fn devices() -> Result<Vec<Device>> {
    [mpc5744p(), mpc5748g()].into_iter().map(loaded).collect()
}

pub fn boards() -> Result<Vec<Board>> {
    let all = [
        devkit_mpc5744p(),
        devkit_mpc5748g_rev_b(),
        devkit_mpc5748g_rev_d(),
    ];
    all.into_iter().map(loaded).collect()
}

pub fn board_name(b: &Board) -> String {
    format!("{}-rev-{}", b.file.name, b.file.revision)
}

pub fn device(name: &str) -> Result<Device> {
    let all = devices()?;
    let known: Vec<_> = all.iter().map(|d| d.name().to_owned()).collect();
    all.into_iter()
        .find(|d| d.name().eq_ignore_ascii_case(name))
        .ok_or_else(|| {
            config(format!(
                "unknown device '{name}'. Known: {}",
                known.join(", ")
            ))
        })
}

pub fn board(name: &str) -> Result<Board> {
    sim_board::board(name).map_err(config)
}

pub fn profile(name: &str) -> Result<&'static CoreProfile> {
    CoreProfile::by_name(name).ok_or_else(|| {
        let known: Vec<_> = e200_isa::PROFILES.iter().map(|p| p.name).collect();
        config(format!(
            "unknown core profile '{name}'. Known: {}",
            known.join(", ")
        ))
    })
}

/// The core that starts after reset.
pub fn boot_profile(d: &Device) -> Result<&'static CoreProfile> {
    let core = d.silicon.core.iter().find(|c| c.boot);
    let core = core.ok_or_else(|| config(format!("{} has no boot core", d.name())))?;
    profile(&core.profile)
}

/// A setting that the user did not give, for the report (CFG-008).
pub type Default = (&'static str, String);

pub struct Selection {
    pub config: SimConfig,
    pub profile: &'static CoreProfile,
    pub defaults: Vec<Default>,
}

/// Purpose: Check the whole choice before anything is built.
/// Reference: Req: CLI-002, CFG-001, CFG-002, CFG-007, CFG-008, plans/20261230_215228_e200-sim-parallel-build.md
pub fn target(args: &Args) -> Result<Selection> {
    let mut defaults = vec![];
    let board = args.get("board").map(board).transpose()?;
    let mut chosen_package = None;
    if let Some(wanted) = args.get("package") {
        let name = PACKAGES.iter().find(|p| p.eq_ignore_ascii_case(wanted));
        let found = name.and_then(|n| package(n)).ok_or_else(|| {
            config(format!(
                "unknown package '{wanted}'. Known: {}",
                PACKAGES.join(", ")
            ))
        })?;
        chosen_package = Some(loaded(found)?.1.file);
    }
    if let (Some(b), Some(p)) = (&board, &chosen_package)
        && b.file.package != p.name
    {
        return Err(config(format!(
            "the board carries {}, not {}",
            b.file.package, p.name
        )));
    }
    let implied = board
        .as_ref()
        .map(|b| b.file.device.as_str())
        .or(chosen_package.as_ref().map(|p| p.device.as_str()));
    let device = match (args.get("device"), implied) {
        (None, None) => {
            return Err(config(
                "choose a target with --board, --package or --device",
            ));
        }
        (Some(d), Some(i)) if !d.eq_ignore_ascii_case(i) => {
            return Err(config(format!(
                "the board or package belongs to {i}, not {d}"
            )));
        }
        (Some(d), _) | (None, Some(d)) => device(d)?,
    };
    let revision = device.silicon.revision.clone();
    match args.get("revision") {
        None => defaults.push(("revision", revision.clone())),
        Some(r) if r.eq_ignore_ascii_case(&revision) => {}
        Some(r) => {
            return Err(config(format!(
                "{} revision '{r}' is not defined, only '{revision}'",
                device.name()
            )));
        }
    }
    let watchdog = match args.get("watchdog") {
        None => {
            defaults.push(("watchdog", "on".into()));
            true
        }
        Some("on") => true,
        Some("off") => false,
        Some(other) => return Err(wrong("watchdog", other, "on or off")),
    };
    let lockstep = lockstep(args)?;
    let mut jumpers: Vec<(String, Vec<String>)> = vec![];
    for text in args.all("jumper") {
        let bad = |why: &str| wrong("jumper", text, why);
        let (name, pins) = text.split_once('=').ok_or_else(|| bad("NAME=PINS"))?;
        let b = board.as_ref().ok_or_else(|| bad("a board with jumpers"))?;
        if !b.file.jumper.iter().any(|j| j.name == name) {
            return Err(bad(&format!("a jumper of {}", board_name(b))));
        }
        if jumpers.iter().any(|j| j.0 == name) {
            return Err(bad("each jumper once"));
        }
        let pins = pins.split(',').filter(|p| !p.is_empty());
        jumpers.push((name.into(), pins.map(String::from).collect()));
    }
    let mut crystals: Vec<(String, u32)> = vec![];
    for text in args.all("crystal") {
        let bad = |why: &str| wrong("crystal", text, why);
        let (clock, value) = text.split_once('=').ok_or_else(|| bad("CLOCK=HZ"))?;
        if crystals.iter().any(|c| c.0 == clock) {
            return Err(bad("each crystal once"));
        }
        let hz = frequency(value).ok_or_else(|| bad("a frequency in whole Hz, such as 20MHz"))?;
        device.check_crystal(clock, hz).map_err(config)?;
        crystals.push((clock.into(), hz));
    }
    let mut environment: Vec<(String, i64)> = vec![];
    for text in args.all("environment") {
        let bad = |why: &str| wrong("environment", text, why);
        let (name, value) = text.split_once('=').ok_or_else(|| bad("NAME=VOLTS"))?;
        if environment.iter().any(|e| e.0 == name) {
            return Err(bad("each name once"));
        }
        let volts = value.parse::<sim_scenario::Volts>();
        let volts = volts.map_err(|_| bad("a voltage, such as 5V"))?;
        device.check_environment(name, volts.0).map_err(config)?;
        environment.push((name.into(), volts.0));
    }
    let package = board
        .as_ref()
        .map(|b| b.file.package.clone())
        .or(chosen_package.map(|p| p.name));
    Ok(Selection {
        profile: boot_profile(&device)?,
        config: settings(
            args,
            DeviceConfig {
                name: DEVICE.into(),
                device: device.name().into(),
                revision,
                package,
                board: board.as_ref().map(board_name),
                jumpers,
                watchdog,
                crystals,
                environment,
                lockstep,
            },
            &mut defaults,
        )?,
        defaults,
    })
}

/// Purpose: Read the settings of the checker core. Whether the device has one is checked when the
/// simulation is built.
/// Reference: Req: MCU-034, plans/20261231_155226_lockstep-and-fault-injection.md
fn lockstep(args: &Args) -> Result<Lockstep> {
    let mode = match args.get("lockstep") {
        None | Some("off") => LockstepMode::Off,
        Some("on") => LockstepMode::On,
        Some("disabled") => LockstepMode::Disabled,
        Some(other) => return Err(wrong("lockstep", other, "off, on or disabled")),
    };
    let what = format!("0 to {} cycles", Lockstep::LONGEST);
    let delay = args.read("lockstep-delay", &what, |t| {
        t.parse().ok().filter(|n| *n <= Lockstep::LONGEST)
    })?;
    if delay.is_some() && mode != LockstepMode::On {
        return Err(config("--lockstep-delay needs --lockstep on"));
    }
    let delay = delay.unwrap_or(Lockstep::default().delay);
    Ok(Lockstep { mode, delay })
}

/// Reference: Req: CLI-002, CFG-004, CFG-005, MODE-009, MODE-012, RES-001, plans/20261230_215228_e200-sim-parallel-build.md
pub fn settings(
    args: &Args,
    device: DeviceConfig,
    defaults: &mut Vec<Default>,
) -> Result<SimConfig> {
    let fidelity = match args.get("timing") {
        None => {
            defaults.push(("timing", "functional".into()));
            Fidelity::Functional
        }
        Some("functional") => Fidelity::Functional,
        Some("instruction-timed") => Fidelity::InstructionTimed,
        Some("cycle-accurate") => {
            return Err(config(
                "cycle-accurate timing is not available for any core",
            ));
        }
        Some(t) => return Err(wrong("timing", t, "functional or instruction-timed")),
    };
    let strict = match (args.flag("strict"), args.flag("no-strict")) {
        (true, true) => return Err(config("--strict and --no-strict exclude each other")),
        (false, false) => {
            defaults.push(("strict", "true".into()));
            true
        }
        (strict, _) => strict,
    };
    let mut allow_unmodeled = vec![];
    for text in args.all("allow-unmodeled") {
        if strict {
            return Err(config("--allow-unmodeled needs --no-strict"));
        }
        let range = pair(text, '-').filter(|(first, last)| first <= last);
        allow_unmodeled.push(
            range.ok_or_else(|| wrong("allow-unmodeled", text, "FIRST-LAST, both included"))?,
        );
    }
    let mut limits = Limits::default();
    let mut limit = |name: &'static str, default: u64| {
        let given = args.read(name, "a number above 0", |t| number(t).filter(|n| *n > 0))?;
        if given.is_none() {
            defaults.push((name, default.to_string()));
        }
        Ok(given.unwrap_or(default))
    };
    let size = |n: u64| usize::try_from(n).unwrap_or(usize::MAX);
    limits.queued_events = size(limit("max-events", limits.queued_events as u64)?);
    limits.captured_edges = size(limit("max-edges", limits.captured_edges as u64)?);
    limits.guest_memory = limit("max-memory", limits.guest_memory)?;
    Ok(SimConfig {
        devices: vec![device],
        fidelity,
        strict,
        allow_unmodeled,
        limits,
    })
}
