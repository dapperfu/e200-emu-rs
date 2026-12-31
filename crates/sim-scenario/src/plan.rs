//! Validation of a scenario and its translation into simulator calls.

use crate::format::*;
use crate::uart::Pattern;
use crate::units::{Time, Volts};
use serde::Deserialize;
use serde_saphyr::Spanned;
use sim_board::definition as boards;
use sim_kernel::SimTime;
use sim_mcu::control::{
    self as c, BootMode, CanFrame, DeviceConfig, FaultSpec, Fidelity, Limits, SimConfig,
};
use sim_mcu::definition::{mpc5744p, mpc5748g};
use sim_nets::{Drive, Level, PULL_OHMS, Strength};
use sim_trace::Setting;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Most actions that the stimuli of one scenario may expand to.
const MAX_ACTIONS: usize = 1 << 20;

/// A problem in a scenario file, with the place it was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScenarioError {
    /// Line and column, counted from 1.
    pub position: Option<(u64, u64)>,
    /// Path of the entry, such as `assertions[2].period`. Empty for errors of the parser.
    pub path: String,
    pub message: String,
}

impl fmt::Display for ScenarioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some((line, column)) = self.position {
            write!(f, "line {line} column {column}: ")?;
        }
        if !self.path.is_empty() {
            write!(f, "{}: ", self.path)?;
        }
        f.write_str(&self.message)
    }
}
impl std::error::Error for ScenarioError {}

/// Something the test equipment does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Drive {
        source: String,
        endpoint: String,
        drive: Drive,
    },
    Fault {
        name: String,
        fault: Option<FaultSpec>,
    },
    Can {
        network: String,
        frame: CanFrame,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Timed {
    pub at: SimTime,
    pub action: Action,
}

/// A checked scenario in terms of the control interface.
#[derive(Clone, Debug)]
pub struct Plan {
    pub name: String,
    pub config: SimConfig,
    pub firmware: Vec<(String, Firmware, BootMode)>,
    pub duration: SimTime,
    pub nets: Vec<(String, Vec<String>)>,
    /// In time order. Actions at one time keep the order of the file.
    pub actions: Vec<Timed>,
    pub capture: Vec<String>,
    /// Assertions with their signals resolved to endpoints.
    pub assertions: Vec<Assertion>,
    pub settings: Vec<Setting>,
}

impl Scenario {
    /// Purpose: Read a scenario and refuse other versions before anything else in it.
    /// Reference: Req: FILE-004, SCN-006, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn parse(text: &str) -> Result<Self, ScenarioError> {
        #[derive(Deserialize)]
        struct Version {
            schema: Option<Spanned<u32>>,
        }
        let version: Version = read(text)?;
        if let Some(v) = version.schema
            && v.value != SCHEMA_VERSION
        {
            return Err(ScenarioError {
                position: position(&v),
                path: "schema".into(),
                message: format!(
                    "version {} is not supported, this simulator reads version {SCHEMA_VERSION}",
                    v.value
                ),
            });
        }
        read(text)
    }
}

/// The definition of a device by its name, which a scenario may write in any case.
fn definition(name: &str) -> Option<sim_mcu::definition::Device> {
    let mut all = [mpc5744p(), mpc5748g()].into_iter().flatten();
    all.find(|d| d.name().eq_ignore_ascii_case(name))
}

fn read<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, ScenarioError> {
    serde_saphyr::from_str(text).map_err(|e| {
        let e = e.without_snippet();
        let position = e.location().map(|l| (l.line(), l.column()));
        let full = e.to_string();
        // The position is reported on its own.
        let message = position.map(|(l, c)| {
            let message = full.strip_prefix(&format!("error: line {l} column {c}: "));
            let message = message.unwrap_or(&full);
            let place = format!(" at line {l}, column {c}");
            message.strip_suffix(&place).unwrap_or(message).to_owned()
        });
        ScenarioError {
            position,
            path: String::new(),
            message: message.unwrap_or(full),
        }
    })
}

fn position<T>(s: &Spanned<T>) -> Option<(u64, u64)> {
    Some((s.referenced.line(), s.referenced.column())).filter(|p| p.0 > 0)
}

fn drive_of(value: Value, strength: Option<DriveStrength>) -> Drive {
    let strength = match strength {
        Some(DriveStrength::Weak) => Strength::Weak,
        Some(DriveStrength::Resistor) => Strength::Resistor,
        Some(DriveStrength::Strong) | None => Strength::Strong,
    };
    let level = match value {
        Value::Released => return Drive::Released,
        Value::Digital(d) => level_of(d),
        Value::Unknown => Level::Unknown,
        Value::Voltage(v) => Level::Analog(v.0),
    };
    Drive::Active { level, strength }
}

fn level_of(d: Digital) -> Level {
    match d {
        Digital::Low => Level::Low,
        Digital::High => Level::High,
    }
}

/// A part that a person would operate, on the board or added by the scenario.
enum Part {
    Switch {
        endpoint: String,
        closed: Digital,
    },
    Potentiometer {
        endpoint: String,
        low: i64,
        high: i64,
    },
}

struct Planner<'a> {
    scenario: &'a Scenario,
    boards: BTreeMap<&'a str, boards::Board>,
    errors: Vec<ScenarioError>,
    /// Line and path of the entry in work.
    position: Option<(u64, u64)>,
    path: String,
    settings: Vec<Setting>,
    actions: Vec<Timed>,
    capture: Vec<String>,
}

impl Scenario {
    /// Purpose: Check every reference, time and range before a simulation is built.
    /// Reference: Req: SCN-006, CFG-007, CFG-008, CFG-009, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn plan(&self) -> Result<Plan, Vec<ScenarioError>> {
        let mut p = Planner {
            scenario: self,
            boards: BTreeMap::new(),
            errors: vec![],
            position: None,
            path: String::new(),
            settings: vec![],
            actions: vec![],
            capture: vec![],
        };
        p.set("schema", self.schema);
        p.set("name", &self.name);
        p.set("duration", self.duration);
        if self.duration.0 == 0 || self.duration.0 == u64::MAX {
            p.path = "duration".into();
            p.fail("the duration must be above zero and below the end of virtual time");
        }
        let config = p.config();
        let firmware = p.firmware();
        let nets = p.nets();
        p.components();
        let starts = p.stimuli();
        let assertions = p.assertions(&starts);
        for (i, name) in self.capture.iter().enumerate() {
            p.enter(format!("capture[{i}]"), None);
            let endpoint = p.signal(name);
            p.watch(endpoint);
        }
        p.actions.sort_by_key(|a| a.at);
        p.settings.sort_by(|a, b| a.path.cmp(&b.path));
        if !p.errors.is_empty() {
            return Err(p.errors);
        }
        Ok(Plan {
            name: self.name.clone(),
            config,
            firmware,
            duration: SimTime(self.duration.0),
            nets,
            actions: p.actions,
            capture: p.capture,
            assertions,
            settings: p.settings,
        })
    }
}

impl<'a> Planner<'a> {
    fn enter(&mut self, path: String, position: Option<(u64, u64)>) {
        (self.path, self.position) = (path, position);
    }
    fn fail(&mut self, message: impl Into<String>) {
        self.errors.push(ScenarioError {
            position: self.position,
            path: self.path.clone(),
            message: message.into(),
        });
    }
    fn set(&mut self, path: &str, value: impl fmt::Display) {
        self.settings.push(Setting {
            path: path.into(),
            value: value.to_string(),
            default: false,
        });
    }
    /// Records an optional value, or its default.
    fn choose<T: Clone + fmt::Debug>(&mut self, path: &str, given: Option<T>, default: T) -> T {
        let value = given.clone().unwrap_or(default);
        self.settings.push(Setting {
            path: path.into(),
            value: format!("{value:?}").trim_matches('"').into(),
            default: given.is_none(),
        });
        value
    }
    fn optional(&mut self, path: &str, given: Option<impl fmt::Display>) {
        self.settings.push(Setting {
            path: path.into(),
            value: given.as_ref().map_or("none".into(), ToString::to_string),
            default: given.is_none(),
        });
    }

    fn config(&mut self) -> SimConfig {
        let s = self.scenario;
        let fidelity = match s.timing.unwrap_or(Timing::Functional) {
            Timing::Functional => Fidelity::Functional,
            Timing::InstructionTimed => Fidelity::InstructionTimed,
            Timing::CycleAccurate => Fidelity::CycleAccurate,
        };
        self.choose("timing", s.timing.map(|_| fidelity), Fidelity::Functional);
        let strict = self.choose("strict", s.strict, true);
        if strict && !s.allow_unmodeled.is_empty() {
            self.enter("allow_unmodeled".into(), None);
            self.fail("strict mode allows no unmodeled registers. Set strict: false");
        }
        for (i, r) in s.allow_unmodeled.iter().enumerate() {
            self.enter(format!("allow_unmodeled[{i}]"), None);
            if r.first > r.last {
                self.fail("first is above last");
            }
            let text = format!("0x{:08X} to 0x{:08X}: {}", r.first, r.last, r.reason);
            self.set(&format!("allow_unmodeled[{i}]"), text);
        }
        let d = Limits::default();
        let given = |f: fn(&crate::format::Limits) -> Option<u64>| s.limits.as_ref().and_then(f);
        let instructions = given(|l| l.instructions);
        self.optional("limits.instructions", instructions);
        let mut size = |name: &str, given: Option<u64>, default: usize| {
            let path = format!("limits.{name}");
            let n = self.choose(&path, given, default as u64);
            usize::try_from(n).unwrap_or(usize::MAX)
        };
        let queued_events = size(
            "queued_events",
            given(|l| l.queued_events.map(u64::from)),
            d.queued_events,
        );
        let captured_edges = size(
            "captured_edges",
            given(|l| l.captured_edges.map(u64::from)),
            d.captured_edges,
        );
        let guest_memory = self.choose(
            "limits.guest_memory",
            given(|l| l.guest_memory),
            d.guest_memory,
        );
        if s.devices.is_empty() {
            self.enter("devices".into(), None);
            self.fail("a scenario needs a device");
        }
        let devices = s.devices.iter().map(|(n, d)| self.device(n, d)).collect();
        SimConfig {
            devices,
            fidelity,
            strict,
            allow_unmodeled: s
                .allow_unmodeled
                .iter()
                .map(|r| (r.first, r.last))
                .collect(),
            limits: Limits {
                time: None,
                instructions,
                queued_events,
                captured_edges,
                guest_memory,
            },
        }
    }

    fn device(&mut self, name: &'a str, d: &'a Device) -> DeviceConfig {
        let path = format!("devices.{name}");
        self.enter(path.clone(), None);
        if name == "net" || name.is_empty() || name.contains(['.', ':']) {
            self.fail("a device name cannot be empty or `net`, or contain `.` or `:`");
        }
        self.set(&format!("{path}.device"), &d.device);
        self.set(&format!("{path}.revision"), &d.revision);
        self.optional(&format!("{path}.package"), d.package.as_ref());
        for (jumper, pins) in &d.jumpers {
            self.set(&format!("{path}.jumpers.{jumper}"), pins.join(" "));
        }
        let watchdog = self.choose(&format!("{path}.watchdog"), d.watchdog, true);
        let lockstep = self.lockstep(&path, d);
        let found = d.board.as_deref().map(sim_board::board);
        // The record names the revision, whatever form the scenario used.
        let full = match &found {
            Some(Ok(b)) => Some(b.full_name()),
            _ => d.board.clone(),
        };
        self.optional(&format!("{path}.board"), full.as_ref());
        match found {
            None if !d.jumpers.is_empty() => self.fail("jumpers need a board"),
            None => {}
            Some(Err(e)) => self.fail(e.to_string()),
            Some(Ok(b)) => {
                if !b.file.device.eq_ignore_ascii_case(&d.device) {
                    self.fail(format!(
                        "the board carries {}, not {}",
                        b.file.device, d.device
                    ));
                }
                for jumper in d.jumpers.keys() {
                    if !b.file.jumper.iter().any(|j| j.name == *jumper) {
                        self.fail(format!("the board has no jumper `{jumper}`"));
                    }
                }
                self.boards.insert(name, b);
            }
        }
        let mut config = DeviceConfig {
            name: name.into(),
            device: d.device.clone(),
            revision: d.revision.clone(),
            package: d.package.clone(),
            board: full,
            jumpers: d.jumpers.clone().into_iter().collect(),
            watchdog,
            crystals: vec![],
            environment: vec![],
            lockstep,
        };
        self.surroundings(&path, d, &mut config);
        config
    }

    /// Purpose: Read the settings of the checker core.
    /// Reference: Req: MCU-034, plans/20261231_155226_lockstep-and-fault-injection.md
    fn lockstep(&mut self, path: &str, d: &Device) -> c::Lockstep {
        let default = c::Lockstep::default();
        let mode = match d.lockstep {
            Some(Lockstep::On) => c::LockstepMode::On,
            Some(Lockstep::Disabled) => c::LockstepMode::Disabled,
            Some(Lockstep::Off) | None => c::LockstepMode::Off,
        };
        if d.lockstep.is_none() && d.lockstep_delay.is_none() {
            return default;
        }
        self.set(
            &format!("{path}.lockstep"),
            format!("{mode:?}").to_lowercase(),
        );
        let delay = self.choose(
            &format!("{path}.lockstep_delay"),
            d.lockstep_delay,
            default.delay,
        );
        if d.lockstep_delay.is_some() && mode != c::LockstepMode::On {
            self.fail("`lockstep_delay` needs `lockstep: on`");
        }
        if delay > c::Lockstep::LONGEST {
            self.fail(format!(
                "`lockstep_delay` can be 0 to {}",
                c::Lockstep::LONGEST
            ));
        }
        c::Lockstep { mode, delay }
    }

    /// Checks the crystals and voltages against the device definition. An unknown device is
    /// reported when the simulation is built.
    ///
    /// Reference: Req: CFG-002, CFG-007, CFG-008, plans/20261230_215228_e200-sim-parallel-build.md
    fn surroundings(&mut self, path: &str, d: &Device, config: &mut DeviceConfig) {
        if d.crystals.is_empty() && d.environment.is_empty() {
            return;
        }
        let device = definition(&d.device);
        for (clock, frequency) in &d.crystals {
            self.set(&format!("{path}.crystals.{clock}"), frequency);
            let hz = u32::try_from(frequency.0 / 1000);
            let Some(hz) = hz.ok().filter(|_| frequency.0 % 1000 == 0) else {
                self.fail(format!("the crystal {clock} needs a frequency in whole Hz"));
                continue;
            };
            if let Some(Err(e)) = device.as_ref().map(|x| x.check_crystal(clock, hz)) {
                self.fail(e);
            }
            config.crystals.push((clock.clone(), hz));
        }
        for (name, volts) in &d.environment {
            self.set(&format!("{path}.environment.{name}"), volts);
            if let Some(Err(e)) = device.as_ref().map(|x| x.check_environment(name, volts.0)) {
                self.fail(e);
            }
            config.environment.push((name.clone(), volts.0));
        }
    }

    fn firmware(&mut self) -> Vec<(String, Firmware, BootMode)> {
        let mut out = vec![];
        for (name, d) in &self.scenario.devices {
            let path = format!("devices.{name}");
            self.enter(format!("{path}.firmware"), None);
            self.set(&format!("{path}.firmware.path"), &d.firmware.path);
            if let Some(sha) = &d.firmware.sha256
                && sha.parse::<HexBytes>().map(|b| b.0.len()) != Ok(32)
            {
                self.fail("sha256 is not 64 hexadecimal digits");
            }
            let mode = d.boot.map(|b| match b {
                Boot::BootHeader => BootMode::BootHeader,
                Boot::Entry => BootMode::Entry,
            });
            let mode = self.choose(&format!("{path}.boot"), mode, BootMode::BootHeader);
            out.push((name.clone(), d.firmware.clone(), mode));
        }
        out
    }

    fn nets(&mut self) -> Vec<(String, Vec<String>)> {
        let mut out = vec![];
        let mut used = BTreeSet::new();
        for (name, net) in &self.scenario.nets {
            self.enter(format!("nets.{name}"), None);
            if name.is_empty() || name.contains(['.', ':']) {
                self.fail("a net name cannot be empty or contain `.` or `:`");
            }
            let mut ends = vec![];
            for end in &net.connect {
                if self.scenario.nets.contains_key(end) || end.starts_with("net:") {
                    self.fail(format!("`{end}` is a net. A net joins device endpoints"));
                    continue;
                }
                if !used.insert(end) {
                    self.fail(format!("`{end}` is already on a net"));
                }
                ends.push(self.signal(end));
            }
            self.set(&format!("nets.{name}"), ends.join(" "));
            out.push((name.clone(), ends));
        }
        out
    }

    /// Turns the name of a net or of a device pin into an endpoint.
    fn signal(&mut self, name: &str) -> String {
        let bare = name.strip_prefix("net:");
        if self.scenario.nets.contains_key(bare.unwrap_or(name)) {
            return format!("net:{}", bare.unwrap_or(name));
        }
        let device = name.split_once('.');
        let Some((device, alias)) = device.filter(|(d, _)| self.scenario.devices.contains_key(*d))
        else {
            self.fail(format!(
                "`{name}` is neither a net of this scenario nor <device>.<pin>"
            ));
            return name.into();
        };
        if let Some(board) = self.boards.get(device) {
            let error = board.resolve(alias).err().map(|e| e.to_string());
            let changed = &self.scenario.devices[device].jumpers;
            let open = board.open_jumper(alias);
            let open = open.filter(|j| !changed.contains_key(*j)).map(|j| {
                format!("`{alias}` is disconnected by jumper {j} as the board is delivered")
            });
            if let Some(message) = error.or(open) {
                self.fail(message);
            }
        }
        name.into()
    }

    /// Resolves a signal that an external source drives.
    fn drivable(&mut self, name: &str) -> String {
        let endpoint = self.signal(name);
        if let Some((device, alias)) = endpoint.split_once('.')
            && let Some(board) = self.boards.get(device)
            && let Err(e @ boards::AliasError::NotDrivable { .. }) = board.drivable(alias)
        {
            self.fail(e.to_string());
        }
        endpoint
    }

    fn watch(&mut self, endpoint: String) {
        if !self.capture.contains(&endpoint) {
            self.capture.push(endpoint);
        }
    }

    fn act(&mut self, at: u64, action: Action) {
        if self.actions.len() == MAX_ACTIONS {
            self.fail(format!(
                "the stimuli expand to more than {MAX_ACTIONS} actions"
            ));
        }
        if self.actions.len() <= MAX_ACTIONS {
            let at = SimTime(at);
            self.actions.push(Timed { at, action });
        }
    }
    fn drive(&mut self, at: u64, source: &str, endpoint: &str, drive: Drive) {
        let action = Action::Drive {
            source: source.into(),
            endpoint: endpoint.into(),
            drive,
        };
        self.act(at, action);
    }

    /// The end of something that begins at `at`, if it is inside the run.
    fn end(&mut self, at: Time, length: Time) -> Option<u64> {
        let end = at.0.checked_add(length.0);
        let end = end.filter(|t| *t <= self.scenario.duration.0);
        if end.is_none() {
            self.fail(format!(
                "{length} after {at} is past the duration {}",
                self.scenario.duration
            ));
        }
        end
    }
    fn inside(&mut self, t: Time) {
        if t > self.scenario.duration {
            let duration = self.scenario.duration;
            self.fail(format!("{t} is past the duration {duration}"));
        }
    }

    fn components(&mut self) {
        for (name, component) in &self.scenario.components {
            self.enter(format!("components.{name}"), None);
            if name.contains(['.', ':']) || self.scenario.devices.contains_key(name) {
                self.fail("a component name cannot contain `.` or `:` or name a device");
            }
            let ohms = match component {
                Component::Switch(s) if s.pull.is_none() && s.ohms.is_some() => {
                    self.fail("`ohms` belongs to a `pull`");
                    None
                }
                Component::Switch(s) => s.ohms,
                Component::Pull(p) => p.ohms,
                _ => None,
            };
            if let Some(n) = ohms.filter(|n| !PULL_OHMS.contains(n)) {
                let (first, last) = PULL_OHMS.into_inner();
                self.fail(format!(
                    "a pull of {n} Ohm: the simulator only knows pulls that win against a pad's \
                     pull and lose against its output, {first} to {last} Ohm"
                ));
            }
            let mut fixed = |signal: &str, source: String, drive| {
                let endpoint = self.drivable(signal);
                self.drive(0, &source, &endpoint, drive);
            };
            match component {
                Component::Switch(s) => {
                    if let Some(to) = s.pull {
                        let drive = drive_of(Value::Digital(to), Some(DriveStrength::Resistor));
                        fixed(&s.signal, format!("{name}.pull"), drive);
                    }
                }
                Component::Potentiometer(_) => {}
                Component::Pull(p) => {
                    let drive = drive_of(Value::Digital(p.to), Some(DriveStrength::Resistor));
                    fixed(&p.signal, name.clone(), drive);
                }
                Component::Source(s) => fixed(&s.signal, name.clone(), Drive::analog(s.voltage.0)),
            }
        }
    }

    fn part(&mut self, name: &str) -> Option<Part> {
        match self.scenario.components.get(name) {
            Some(Component::Switch(s)) => {
                return Some(Part::Switch {
                    endpoint: self.drivable(&s.signal),
                    closed: s.closes_to,
                });
            }
            Some(Component::Potentiometer(p)) => {
                return Some(Part::Potentiometer {
                    endpoint: self.drivable(&p.signal),
                    low: p.low.0,
                    high: p.high.0,
                });
            }
            Some(_) => {
                self.fail(format!(
                    "component `{name}` is not a switch or a potentiometer"
                ));
                return None;
            }
            None => {}
        }
        let found = self.board_part(name);
        found.map_err(|e| self.fail(e)).ok()
    }

    /// Reference: Req: BOARD-006, SCN-004, plans/20261230_215228_e200-sim-parallel-build.md
    fn board_part(&self, name: &str) -> Result<Part, String> {
        let unknown = || {
            format!(
                "`{name}` is neither a component of this scenario nor a switch or potentiometer \
                 of a device's board"
            )
        };
        let (device, part) = name.split_once('.').ok_or_else(unknown)?;
        let board = &self.boards.get(device).ok_or_else(unknown)?.file;
        if let Some(s) = board.switch.iter().find(|s| s.name == part) {
            return Ok(Part::Switch {
                endpoint: name.into(),
                closed: match s.active {
                    boards::Active::Low => Digital::Low,
                    boards::Active::High => Digital::High,
                },
            });
        }
        let p = board.potentiometer.iter().find(|p| p.name == part);
        let p = p.ok_or_else(unknown)?;
        // The definition gives the voltages for the board as delivered.
        for jumper in self.scenario.devices[device].jumpers.keys() {
            let mut notes = board.jumper.iter().filter(|j| j.name == *jumper);
            if notes.any(|j| j.note.contains(part)) {
                return Err(format!(
                    "jumper {jumper} changes the voltage of `{part}`. Drive its pin with a voltage"
                ));
            }
        }
        let changed = &self.scenario.devices[device];
        if board.device == "MPC5744P" && changed.environment.contains_key("adc_reference") {
            return Err(format!(
                "adc_reference changes the voltage of `{part}`. Drive its pin with a voltage"
            ));
        }
        Ok(Part::Potentiometer {
            endpoint: name.into(),
            low: i64::from(p.low_mv) * 1000,
            high: i64::from(p.high_mv) * 1000,
        })
    }

    /// Start times of a repeated stimulus, all inside the run.
    fn starts(&mut self, at: Time, repeat: Option<(Time, Option<u32>)>) -> Vec<u64> {
        let Some((period, count)) = repeat else {
            return vec![at.0];
        };
        if period.0 == 0 {
            self.fail("the period is zero");
            return vec![];
        }
        let fit = self.scenario.duration.0.saturating_sub(at.0) / period.0 + 1;
        let wanted = count.map_or(fit, u64::from);
        if wanted > fit {
            self.fail(format!(
                "only {fit} of {wanted} periods start inside the duration"
            ));
        }
        let limit = MAX_ACTIONS as u64 + 1;
        (0..wanted.min(fit).min(limit))
            .map(|i| at.0 + i * period.0)
            .collect()
    }

    /// Expands every stimulus and returns the start time of each named one.
    ///
    /// Reference: Req: SCN-004, SCN-005, plans/20261230_215228_e200-sim-parallel-build.md
    fn stimuli(&mut self) -> BTreeMap<String, Time> {
        let mut names = BTreeMap::new();
        for (i, spanned) in self.scenario.stimuli.iter().enumerate() {
            let s = &spanned.value;
            let path = format!("stimuli[{i}].{}", s.kind.name());
            self.enter(path.clone(), position(spanned));
            self.inside(s.at);
            if let Some(id) = &s.id
                && names.insert(id.clone(), s.at).is_some()
            {
                self.fail(format!("the id `{id}` is used twice"));
            }
            self.stimulus(s, &path);
        }
        names
    }

    fn source(&mut self, path: &str, given: &Option<String>) -> String {
        if given.as_ref().is_some_and(|s| s.contains('.')) {
            self.fail("a source name cannot contain `.`");
        }
        self.choose(&format!("{path}.source"), given.clone(), "stimulus".into())
    }

    fn stimulus(&mut self, s: &Stimulus, path: &str) {
        match &s.kind {
            StimulusKind::Drive(d) => {
                let endpoint = self.drivable(&d.signal);
                let source = self.source(path, &d.source);
                let strength = Some(self.choose(
                    &format!("{path}.strength"),
                    d.strength,
                    DriveStrength::Strong,
                ));
                self.drive(s.at.0, &source, &endpoint, drive_of(d.value, strength));
            }
            StimulusKind::Release(r) => {
                let endpoint = self.drivable(&r.signal);
                let source = self.source(path, &r.source);
                self.drive(s.at.0, &source, &endpoint, Drive::Released);
            }
            StimulusKind::Periodic(p) => {
                if p.high.0 == 0 || p.high >= p.period {
                    self.fail("the high time must be above zero and below the period");
                }
                let endpoint = self.drivable(&p.signal);
                let source = self.source(path, &p.source);
                for start in self.starts(s.at, Some((p.period, p.count))) {
                    self.drive(start, &source, &endpoint, Drive::strong(true));
                    let fall = start.checked_add(p.high.0);
                    if let Some(t) = fall.filter(|t| *t <= self.scenario.duration.0) {
                        self.drive(t, &source, &endpoint, Drive::strong(false));
                    }
                }
            }
            StimulusKind::Waveform(w) => self.waveform(s.at, w, path),
            StimulusKind::Press(p) => {
                let Some(Part::Switch { endpoint, closed }) = self.wanted(&p.part, "switch") else {
                    return;
                };
                let source = format!("part.{}", p.part);
                self.drive(
                    s.at.0,
                    &source,
                    &endpoint,
                    drive_of(Value::Digital(closed), None),
                );
                if let Some(end) = p.hold.and_then(|t| self.end(s.at, t)) {
                    self.drive(end, &source, &endpoint, Drive::Released);
                }
            }
            StimulusKind::Open(o) => {
                if let Some(Part::Switch { endpoint, .. }) = self.wanted(&o.part, "switch") {
                    let source = format!("part.{}", o.part);
                    self.drive(s.at.0, &source, &endpoint, Drive::Released);
                }
            }
            StimulusKind::Turn(t) => {
                if t.to.0 > 1_000_000 {
                    self.fail("the position is above 100 %");
                }
                let part = self.wanted(&t.part, "potentiometer");
                if let Some(Part::Potentiometer {
                    endpoint,
                    low,
                    high,
                }) = part
                {
                    let travel = i128::from(high) - i128::from(low);
                    let uv = i128::from(low) + travel * i128::from(t.to.0) / 1_000_000;
                    let source = format!("part.{}", t.part);
                    let uv = i64::try_from(uv).unwrap_or(high);
                    self.drive(s.at.0, &source, &endpoint, Drive::analog(uv));
                }
            }
            StimulusKind::Can(c) => self.can(s.at, c, path),
            StimulusKind::Fault(f) => self.fault(s, f),
        }
    }

    /// The part `name`, if it is of the kind the action needs.
    fn wanted(&mut self, name: &str, kind: &str) -> Option<Part> {
        let part = self.part(name)?;
        let is = match part {
            Part::Switch { .. } => "switch",
            Part::Potentiometer { .. } => "potentiometer",
        };
        if is != kind {
            self.fail(format!("`{name}` is a {is}, not a {kind}"));
            return None;
        }
        Some(part)
    }

    fn waveform(&mut self, at: Time, w: &Waveform, path: &str) {
        let last = w.points.last().map_or(0, |p| p.after.0);
        if w.points.is_empty() || w.points.windows(2).any(|p| p[0].after >= p[1].after) {
            self.fail("a waveform needs points in rising time order");
            return;
        }
        if w.repeat.as_ref().is_some_and(|r| r.period.0 <= last) {
            self.fail("the repeat period must be longer than the waveform");
            return;
        }
        let endpoint = self.drivable(&w.signal);
        let source = self.source(path, &w.source);
        let endless = w.repeat.as_ref().is_some_and(|r| r.count.is_none());
        let starts = self.starts(at, w.repeat.as_ref().map(|r| (r.period, r.count)));
        // The end of the run cuts off only an endless repetition.
        if !endless && let Some(start) = starts.last() {
            self.end(Time(*start), Time(last));
        }
        for start in starts {
            for p in &w.points {
                let t = start.checked_add(p.after.0);
                if let Some(t) = t.filter(|t| *t <= self.scenario.duration.0) {
                    self.drive(t, &source, &endpoint, drive_of(p.value, None));
                }
            }
        }
    }

    fn can(&mut self, at: Time, c: &CanStimulus, path: &str) {
        let extended = self.choose(&format!("{path}.extended"), c.extended, false);
        let fd = self.choose(&format!("{path}.fd"), c.fd, false);
        // Recorded only when given, so that the report of a classic frame stays as it was.
        let mut flag = |name: &str, value: Option<bool>| {
            value.is_some_and(|v| self.choose(&format!("{path}.{name}"), Some(v), false))
        };
        let (brs, esi) = (flag("brs", c.brs), flag("esi", c.esi));
        let remote = self.choose(&format!("{path}.remote"), c.remote, false);
        self.identifier(c.id, extended);
        let n = c.data.0.len();
        // ISO 11898-1:2015 lengths of classical and FD data fields.
        let long = [12, 16, 20, 24, 32, 48, 64].contains(&n);
        if n > 8 && !(fd && long) {
            self.fail(format!(
                "a {} frame cannot carry {n} bytes",
                if fd { "CAN FD" } else { "CAN" }
            ));
        }
        if remote && (fd || n > 0) {
            self.fail("a remote frame has no data and does not exist in CAN FD");
        }
        let frame = CanFrame {
            time: SimTime::ZERO,
            id: c.id,
            extended,
            remote,
            fd,
            brs,
            esi,
            data: c.data.0.clone(),
            source: "external".into(),
        };
        if let Err(e) = frame.check_flags() {
            self.fail(e);
        }
        for start in self.starts(at, c.repeat.as_ref().map(|r| (r.period, r.count))) {
            let mut frame = frame.clone();
            frame.time = SimTime(start);
            let network = c.network.clone();
            self.act(start, Action::Can { network, frame });
        }
    }

    fn identifier(&mut self, id: u32, extended: bool) {
        let (max, kind) = if extended {
            (0x1FFF_FFFF, "extended")
        } else {
            (0x7FF, "standard")
        };
        if id > max {
            self.fail(format!(
                "0x{id:X} is above the largest {kind} identifier 0x{max:X}"
            ));
        }
    }

    fn fault(&mut self, s: &Stimulus, f: &Fault) {
        let name = s.id.clone().unwrap_or_else(|| self.path.clone());
        let fault = Some(match &f.kind {
            FaultKind::Disconnect(e) => FaultSpec::Disconnect {
                endpoint: self.signal(e),
            },
            FaultKind::Short([a, b]) => FaultSpec::Short {
                a: self.signal(a),
                b: self.signal(b),
            },
            FaultKind::StuckHigh(e) => FaultSpec::StuckHigh {
                endpoint: self.signal(e),
            },
            FaultKind::StuckLow(e) => FaultSpec::StuckLow {
                endpoint: self.signal(e),
            },
            FaultKind::MemoryCell(c) => {
                self.cell(c);
                if f.until.is_some() {
                    self.fail("only a write repairs a memory cell, so the fault takes no `until`");
                }
                FaultSpec::MemoryCell {
                    device: c.device.clone(),
                    address: c.address,
                    wrong_bits: c.wrong_bits,
                }
            }
            FaultKind::Core(f) => match self.core_fault(f) {
                Some(fault) => FaultSpec::Core {
                    device: f.device.clone(),
                    fault,
                },
                None => return,
            },
        });
        if let FaultKind::Core(c) = &f.kind
            && c.mode == FaultMode::Flip
            && f.until.is_some()
        {
            self.fail("a flip happens once, so the fault takes no `until`");
        }
        self.act(
            s.at.0,
            Action::Fault {
                name: name.clone(),
                fault,
            },
        );
        if let Some(until) = f
            .until
            .filter(|_| !matches!(f.kind, FaultKind::MemoryCell(_)))
        {
            self.inside(until);
            if until <= s.at {
                self.fail("the fault ends before it begins");
            }
            self.act(until.0, Action::Fault { name, fault: None });
        }
    }

    /// Purpose: Check a fault of a core as far as the scenario alone can tell.
    /// Reference: Req: SCN-023, SAFE-012, plans/20261231_155226_lockstep-and-fault-injection.md
    fn core_fault(&mut self, f: &CoreFault) -> Option<c::CoreFault> {
        let Some(d) = self.scenario.devices.get(&f.device) else {
            self.fail(format!("there is no device `{}`", f.device));
            return None;
        };
        if f.core == Side::Checker && d.lockstep != Some(Lockstep::On) {
            self.fail(format!(
                "the checker of `{}` needs `lockstep: on`",
                f.device
            ));
        }
        let target: c::CoreTarget = match f.target.parse() {
            Ok(t) => t,
            Err(e) => {
                self.fail(e);
                return None;
            }
        };
        if f.mask == 0 || f.mask & !target.bits() != 0 {
            let bits = target.bits();
            self.fail(format!(
                "the mask must have bits of {target}, which are 0x{bits:X}"
            ));
        }
        Some(c::CoreFault {
            side: match f.core {
                Side::Main => c::CoreSide::Main,
                Side::Checker => c::CoreSide::Checker,
            },
            target,
            mask: f.mask,
            mode: match f.mode {
                FaultMode::Flip => c::CoreFaultMode::Flip,
                FaultMode::StuckHigh => c::CoreFaultMode::StuckHigh,
                FaultMode::StuckLow => c::CoreFaultMode::StuckLow,
            },
            after: f.after_instructions,
        })
    }

    /// Checks the place of a faulty cell against the device definition.
    ///
    /// Reference: Req: MEM-012, CFG-007, plans/20261230_215228_e200-sim-parallel-build.md
    fn cell(&mut self, c: &MemoryCell) {
        let Some(d) = self.scenario.devices.get(&c.device) else {
            return self.fail(format!("there is no device `{}`", c.device));
        };
        let device = definition(&d.device);
        if let Some(Err(e)) = device.map(|x| x.check_cells(c.address, c.wrong_bits)) {
            self.fail(e);
        }
    }

    fn assertions(&mut self, starts: &BTreeMap<String, Time>) -> Vec<Assertion> {
        let mut out = vec![];
        let mut ids = BTreeSet::new();
        for (i, spanned) in self.scenario.assertions.iter().enumerate() {
            let mut a = spanned.value.clone();
            let path = format!("assertions[{i}].{}", a.kind.name());
            self.enter(path.clone(), position(spanned));
            if !ids.insert(a.id.clone()) {
                self.fail(format!("the id `{}` is used twice", a.id));
            }
            self.check(&mut a.kind, &path, starts);
            out.push(a);
        }
        out
    }

    /// Resolves the signal in place and captures it.
    fn observed(&mut self, signal: &mut String) {
        *signal = self.signal(signal);
        self.watch(signal.clone());
    }

    fn interval(&mut self, i: &Interval) {
        self.inside(i.to);
        if i.from >= i.to {
            self.fail(format!("the interval {i} is empty"));
        }
    }

    fn voltage_tolerance(&mut self, equals: Expect, given: bool) {
        match (matches!(equals, Expect::Voltage(Volts(_))), given) {
            (true, false) => self.fail("a voltage needs a tolerance"),
            (false, true) => self.fail("only a voltage has a tolerance"),
            _ => {}
        }
    }

    fn check(&mut self, check: &mut Check, path: &str, starts: &BTreeMap<String, Time>) {
        match check {
            Check::LevelAt(c) => {
                self.lamp(&c.signal, &mut c.equals);
                self.observed(&mut c.signal);
                self.inside(c.at);
                self.voltage_tolerance(c.equals, c.tolerance.is_some());
            }
            Check::LevelThroughout(c) => {
                self.lamp(&c.signal, &mut c.equals);
                self.observed(&mut c.signal);
                self.interval(&c.between);
                self.voltage_tolerance(c.equals, c.tolerance.is_some());
            }
            Check::EdgeCount(c) => {
                self.observed(&mut c.signal);
                self.count(c.count);
                self.interval(&c.between);
            }
            Check::Resets(c) => {
                self.count(c.count);
                if !self.scenario.devices.contains_key(&c.device) {
                    self.fail(format!("no device `{}`", c.device));
                }
            }
            Check::CoreFault(c) => {
                let is_it = |s: &&Spanned<Stimulus>| {
                    let core = matches!(&s.value.kind, StimulusKind::Fault(f)
                        if matches!(f.kind, FaultKind::Core(_)));
                    core && s.value.id.as_ref() == Some(&c.fault)
                };
                if self.scenario.stimuli.iter().find(is_it).is_none() {
                    self.fail(format!("no core fault has the id `{}`", c.fault));
                }
                if c.within.is_some() && c.outcome != FaultOutcome::Detected {
                    self.fail("`within` needs `outcome: detected`");
                }
            }
            Check::EdgeOrder(c) => {
                self.interval(&c.between);
                if c.order.is_empty() {
                    self.fail("the order is empty");
                }
                c.order
                    .iter_mut()
                    .for_each(|e| self.observed(&mut e.signal));
            }
            Check::NoEdge(c) => {
                self.observed(&mut c.signal);
                self.interval(&c.between);
                let any = sim_trace::EdgeKind::Any;
                c.edge = Some(self.choose(&format!("{path}.edge"), c.edge, any));
            }
            Check::PulseWidth(c) => {
                self.observed(&mut c.signal);
                self.interval(&c.between);
            }
            Check::Period(c) => {
                self.observed(&mut c.signal);
                self.interval(&c.between);
                self.above_zero(c.equals.0);
            }
            Check::Frequency(c) => {
                self.observed(&mut c.signal);
                self.interval(&c.between);
                self.above_zero(c.equals.0);
            }
            Check::Duty(c) => {
                self.observed(&mut c.signal);
                self.interval(&c.between);
                if c.equals.0 == 0 || c.equals.0 >= 1_000_000 {
                    self.fail("a constant level has no duty cycle. Use level_throughout");
                }
            }
            Check::Response(c) => self.response(c, starts),
            Check::NeverTogether(c) => {
                self.interval(&c.between);
                c.signals.iter_mut().for_each(|s| self.observed(s));
                let distinct: BTreeSet<_> = c.signals.iter().collect();
                if distinct.len() < 2 || distinct.len() < c.signals.len() {
                    self.fail("give two or more different signals");
                }
            }
            Check::CanFrames(c) => self.can_frames(c, path),
            Check::UartText(c) => {
                self.observed(&mut c.signal);
                self.interval(&c.between);
                self.above_zero(c.baud.into());
                let usual = UartFormat::N8;
                c.format = Some(self.choose(&format!("{path}.format"), c.format, usual));
                if c.lines.is_empty() {
                    self.fail("give at least one line");
                }
                for line in &c.lines {
                    if let Err(why) = line.parse::<Pattern>() {
                        self.fail(format!("the line `{line}`: {why}"));
                    }
                }
            }
        }
    }

    fn count(&mut self, c: Count) {
        if c.max.is_some_and(|max| max < c.min) {
            self.fail("max is below min");
        }
    }

    fn above_zero(&mut self, value: u64) {
        if value == 0 {
            self.fail("the expected value must be above zero");
        }
    }

    /// Finds the level that lights the LED behind `lit` and `dark`.
    ///
    /// Reference: Req: BOARD-005, plans/20261230_215228_e200-sim-parallel-build.md
    fn lamp(&mut self, signal: &str, expect: &mut Expect) {
        let Expect::Led { by, .. } = expect else {
            return;
        };
        let part = signal.split_once('.');
        let led = part.and_then(|(device, part)| {
            let mut leds = self.boards.get(device)?.file.led.iter();
            leds.find(|l| l.name == part)
        });
        *by = led.map(|l| match l.active {
            boards::Active::Low => Digital::Low,
            boards::Active::High => Digital::High,
        });
        if by.is_none() {
            self.fail(format!(
                "`{signal}` is no LED of a board, so it is neither lit nor dark"
            ));
        }
    }

    fn response(&mut self, c: &mut Response, starts: &BTreeMap<String, Time>) {
        if let Some(becomes) = &mut c.becomes {
            self.lamp(&c.signal, becomes);
        }
        self.observed(&mut c.signal);
        if c.becomes.is_some() == c.edge.is_some() {
            self.fail("give either becomes or edge");
        }
        if matches!(c.becomes, Some(Expect::Voltage(_))) {
            self.fail("becomes takes low, high, high-z, lit or dark");
        }
        if c.not_before.is_some_and(|t| t > c.within) {
            self.fail("not_before is above within");
        }
        if let After::Stimulus(id) = &c.after {
            match starts.get(id) {
                Some(t) => c.after = After::Time(*t),
                None => self.fail(format!("there is no stimulus with the id `{id}`")),
            }
        }
        match &mut c.after {
            After::Time(t) => {
                let deadline = self.end(*t, c.within);
                if let Some(until) = c.stays_until {
                    self.inside(until);
                    if c.becomes.is_none() {
                        self.fail("stays_until needs becomes");
                    }
                    if deadline.is_some_and(|d| until.0 <= d) {
                        self.fail("stays_until is not after the deadline");
                    }
                }
            }
            After::Edge(e) => {
                self.observed(&mut e.signal);
                self.interval(&e.between);
                if c.stays_until.is_some() {
                    self.fail("stays_until needs a single start: a time or a stimulus");
                }
            }
            After::Stimulus(_) => {}
        }
    }

    fn can_frames(&mut self, c: &mut CanFrames, path: &str) {
        self.interval(&c.between);
        let extended = self.choose(&format!("{path}.extended"), c.extended, false);
        c.extended = Some(extended);
        self.identifier(c.id, extended);
        if c.fd == Some(false) && (c.brs == Some(true) || c.esi == Some(true)) {
            self.fail("brs and esi exist only in CAN FD frames");
        }
        match (&c.mask, &c.data) {
            (Some(_), None) => self.fail("a mask needs data"),
            (Some(m), Some(d)) if m.0.len() != d.0.len() => {
                self.fail("mask and data differ in length");
            }
            _ => {}
        }
        if c.period.is_some() != c.tolerance.is_some() {
            self.fail("period and tolerance belong together");
        }
        if let Some(p) = c.period {
            self.above_zero(p.0);
        }
        let default = Count { min: 1, max: None };
        let count = self.choose(&format!("{path}.count"), c.count, default);
        self.count(count);
        c.count = Some(count);
    }
}
