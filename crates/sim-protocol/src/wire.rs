//! Message types as they appear in JSON.
//!
//! Purpose: Keep times, counts and sequence numbers exact in every JSON implementation.
//! Rationale: JavaScript numbers are exact only up to 2^53, so wide integers are strings
//! and a JSON number in their place is an error.
//! Reference: Req: SIL-020, SIL-021, API-005, plans/20261230_215228_e200-sim-parallel-build.md

use crate::error::Failure;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
use sim_kernel::SimTime;
use sim_mcu::control as c;
use sim_nets as n;

/// Declares a wire type. Unknown fields are errors.
macro_rules! wire {
    ($($(#[$m:meta])* pub $k:ident $name:ident $body:tt)*) => {$(
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[cfg_attr(test, derive(schemars::JsonSchema))]
        #[serde(deny_unknown_fields, rename_all = "snake_case")]
        $(#[$m])*
        pub $k $name $body
    )*};
}

/// A 64-bit unsigned integer, written as a decimal string without sign or leading zeros.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Dec(pub u64);

/// A 64-bit signed integer, written as a decimal string without leading zeros.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct SDec(pub i64);

/// Bytes in standard base64 with padding.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Base64(pub Vec<u8>);

/// Bytes as pairs of hexadecimal digits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hex(pub Vec<u8>);

impl Dec {
    pub fn time(self) -> SimTime {
        SimTime(self.0)
    }
    /// The value as a host size, saturating. Callers compare it with a limit.
    pub(crate) fn size(self) -> usize {
        usize::try_from(self.0).unwrap_or(usize::MAX)
    }
}
impl From<SimTime> for Dec {
    fn from(t: SimTime) -> Self {
        Dec(t.0)
    }
}
impl From<usize> for Dec {
    fn from(v: usize) -> Self {
        Dec(v as u64)
    }
}

/// Text that parses to a value and prints back to the same text.
fn canonical<'de, D: Deserializer<'de>, T>(d: D, what: &str) -> Result<T, D::Error>
where
    T: std::str::FromStr + ToString,
{
    let s = String::deserialize(d)?;
    match s.parse::<T>() {
        Ok(v) if v.to_string() == s => Ok(v),
        _ => Err(D::Error::custom(format!("expected {what}"))),
    }
}

impl Serialize for Dec {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&self.0)
    }
}
impl<'de> Deserialize<'de> for Dec {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        canonical(d, "a 64-bit unsigned integer as a decimal string").map(Dec)
    }
}
impl Serialize for SDec {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&self.0)
    }
}
impl<'de> Deserialize<'de> for SDec {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        canonical(d, "a 64-bit signed integer as a decimal string").map(SDec)
    }
}
impl Serialize for Base64 {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(&self.0))
    }
}
impl<'de> Deserialize<'de> for Base64 {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        STANDARD.decode(s).map(Base64).map_err(D::Error::custom)
    }
}
impl Serialize for Hex {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut out = String::with_capacity(self.0.len() * 2);
        for b in &self.0 {
            for nibble in [b >> 4, b & 15] {
                out.extend(char::from_digit(nibble.into(), 16));
            }
        }
        s.serialize_str(&out)
    }
}
impl<'de> Deserialize<'de> for Hex {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        let digits: Option<Vec<u8>> = s.chars().map(|c| c.to_digit(16).map(|v| v as u8)).collect();
        match digits {
            Some(v) if v.len() % 2 == 0 => Ok(Hex(v.chunks(2).map(|p| p[0] << 4 | p[1]).collect())),
            _ => Err(D::Error::custom("expected pairs of hexadecimal digits")),
        }
    }
}

fn is_false(b: &bool) -> bool {
    !b
}
fn strong() -> Strength {
    Strength::Strong
}

// ---- Signals ----

wire! {
    /// `weak` is the pull inside a pad, `resistor` a pull outside the chip.
    #[derive(Copy)]
    pub enum Strength { Weak, Resistor, Strong }

    /// The contribution of one external driver.
    #[derive(Copy)]
    #[serde(tag = "state")]
    pub enum Drive {
        Released {},
        Low { #[serde(default = "strong")] strength: Strength },
        High { #[serde(default = "strong")] strength: Strength },
        /// Driven, with an unknown level.
        Unknown { #[serde(default = "strong")] strength: Strength },
        Analog { microvolts: SDec, #[serde(default = "strong")] strength: Strength },
    }

    /// The resolved digital state of a pad or net.
    #[derive(Copy)]
    pub enum Signal { Low, High, HighZ, Unknown }

    /// Whether an LED of a board shines. `unknown` for an unknown or analog level, and when
    /// drivers contend.
    #[derive(Copy)]
    pub enum Led { On, Off, Unknown }

    pub struct Observed {
        pub endpoint: String,
        pub state: Signal,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub microvolts: Option<SDec>,
        /// What the pad itself drives, apart from the resolved state.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub pad_drive: Option<Drive>,
        pub contention: bool,
        /// Present for an endpoint that names an LED of the board.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub led: Option<Led>,
    }

    pub struct Edge {
        pub seq: Dec,
        pub time: Dec,
        pub endpoint: String,
        pub state: Signal,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub microvolts: Option<SDec>,
        pub contention: bool,
    }
}

impl From<Drive> for n::Drive {
    fn from(d: Drive) -> Self {
        let (level, strength) = match d {
            Drive::Released {} => return n::Drive::Released,
            Drive::Low { strength } => (n::Level::Low, strength),
            Drive::High { strength } => (n::Level::High, strength),
            Drive::Unknown { strength } => (n::Level::Unknown, strength),
            Drive::Analog {
                microvolts,
                strength,
            } => (n::Level::Analog(microvolts.0), strength),
        };
        n::Drive::Active {
            level,
            strength: match strength {
                Strength::Weak => n::Strength::Weak,
                Strength::Resistor => n::Strength::Resistor,
                Strength::Strong => n::Strength::Strong,
            },
        }
    }
}
impl From<n::Drive> for Drive {
    fn from(d: n::Drive) -> Self {
        let n::Drive::Active { level, strength } = d else {
            return Drive::Released {};
        };
        let strength = match strength {
            n::Strength::Weak => Strength::Weak,
            n::Strength::Resistor => Strength::Resistor,
            n::Strength::Strong => Strength::Strong,
        };
        match level {
            n::Level::Low => Drive::Low { strength },
            n::Level::High => Drive::High { strength },
            n::Level::Unknown => Drive::Unknown { strength },
            n::Level::Analog(v) => Drive::Analog {
                microvolts: SDec(v),
                strength,
            },
        }
    }
}
impl From<n::Logic> for Signal {
    fn from(l: n::Logic) -> Self {
        match l {
            n::Logic::Low => Signal::Low,
            n::Logic::High => Signal::High,
            n::Logic::HighZ => Signal::HighZ,
            n::Logic::Unknown => Signal::Unknown,
        }
    }
}
impl Observed {
    pub(crate) fn new(endpoint: &str, o: c::Observation) -> Self {
        Observed {
            endpoint: endpoint.into(),
            state: o.logic.into(),
            microvolts: o.microvolts.map(SDec),
            pad_drive: o.pad_drive.map(Into::into),
            contention: o.contention,
            led: o.led.map(|l| match l {
                c::LedState::On => Led::On,
                c::LedState::Off => Led::Off,
                c::LedState::Unknown => Led::Unknown,
            }),
        }
    }
}

// ---- Configuration ----

wire! {
    #[derive(Copy)]
    pub enum Fidelity { Functional, InstructionTimed, CycleAccurate }

    #[derive(Copy)]
    pub enum Boot {
        /// Search flash for the boot header, as the device does.
        BootHeader,
        /// Start at the image entry point.
        Entry,
    }

    pub struct Jumper { pub name: String, pub pins: Vec<String> }

    /// A crystal in place of the one on the board.
    pub struct Crystal {
        /// Clock source of the device, such as `XOSC`.
        pub clock: String,
        pub hz: u32,
    }

    /// A voltage around the device in place of the one on the board.
    pub struct Environment {
        /// Name in the device definition, such as `adc_reference`.
        pub name: String,
        pub microvolts: SDec,
    }

    pub struct Device {
        /// Instance name, the prefix of its endpoints.
        pub name: String,
        pub device: String,
        pub revision: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub package: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub board: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub jumpers: Vec<Jumper>,
        /// Whether SWT_0 runs after a reset. False stands for a chip with a DCF record that
        /// turns it off.
        #[serde(default = "yes")]
        pub watchdog: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub crystals: Vec<Crystal>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub environment: Vec<Environment>,
        /// What the checker core of the MPC5744P does.
        #[serde(default, skip_serializing_if = "LockstepMode::is_off")]
        pub lockstep: LockstepMode,
        /// Core clock cycles between core 0 and its checker, up to 1000. Default 2.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub lockstep_delay: Option<u32>,
    }

    #[derive(Copy, Default)]
    pub enum LockstepMode {
        /// It is not simulated.
        #[default]
        Off,
        /// It follows core 0, and their outputs are compared.
        On,
        /// The chip has it turned off, and reports NCF[45].
        Disabled,
    }

    /// First and last address, both included.
    pub struct AddressRange { pub start: u32, pub end: u32 }

    /// Absent members keep their default.
    pub struct SimLimits {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub time: Option<Dec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub instructions: Option<Dec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub queued_events: Option<Dec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub captured_edges: Option<Dec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub guest_memory: Option<Dec>,
    }

    pub struct Config {
        pub devices: Vec<Device>,
        pub fidelity: Fidelity,
        pub strict: bool,
        /// Ranges where unmodeled registers read as zero.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub allow_unmodeled: Vec<AddressRange>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub limits: Option<SimLimits>,
    }

    pub struct Segment {
        pub address: u32,
        pub data: Base64,
        /// Zero bytes that follow the data.
        #[serde(default)]
        pub zero_fill: u32,
    }

    pub struct Image {
        pub entry: u32,
        pub segments: Vec<Segment>,
        /// SHA-256 of the source file, 64 digits. All zeros when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub sha256: Option<Hex>,
    }
}

impl LockstepMode {
    fn is_off(&self) -> bool {
        *self == LockstepMode::Off
    }
}
impl From<c::LockstepMode> for LockstepMode {
    fn from(m: c::LockstepMode) -> Self {
        match m {
            c::LockstepMode::Off => LockstepMode::Off,
            c::LockstepMode::On => LockstepMode::On,
            c::LockstepMode::Disabled => LockstepMode::Disabled,
        }
    }
}

impl From<&c::Limits> for SimLimits {
    fn from(l: &c::Limits) -> Self {
        SimLimits {
            time: l.time.map(Into::into),
            instructions: l.instructions.map(Dec),
            queued_events: Some(l.queued_events.into()),
            captured_edges: Some(l.captured_edges.into()),
            guest_memory: Some(Dec(l.guest_memory)),
        }
    }
}
impl From<Config> for c::SimConfig {
    fn from(w: Config) -> Self {
        let mut limits = c::Limits::default();
        if let Some(l) = w.limits {
            limits.time = l.time.map(Dec::time);
            limits.instructions = l.instructions.map(|v| v.0);
            limits.queued_events = l.queued_events.map_or(limits.queued_events, Dec::size);
            limits.captured_edges = l.captured_edges.map_or(limits.captured_edges, Dec::size);
            limits.guest_memory = l.guest_memory.map_or(limits.guest_memory, |v| v.0);
        }
        c::SimConfig {
            devices: w
                .devices
                .into_iter()
                .map(|d| c::DeviceConfig {
                    name: d.name,
                    device: d.device,
                    revision: d.revision,
                    package: d.package,
                    board: d.board,
                    jumpers: d.jumpers.into_iter().map(|j| (j.name, j.pins)).collect(),
                    watchdog: d.watchdog,
                    crystals: d.crystals.into_iter().map(|x| (x.clock, x.hz)).collect(),
                    environment: (d.environment.into_iter())
                        .map(|x| (x.name, x.microvolts.0))
                        .collect(),
                    lockstep: c::Lockstep {
                        mode: match d.lockstep {
                            LockstepMode::Off => c::LockstepMode::Off,
                            LockstepMode::On => c::LockstepMode::On,
                            LockstepMode::Disabled => c::LockstepMode::Disabled,
                        },
                        delay: (d.lockstep_delay).unwrap_or(c::Lockstep::default().delay),
                    },
                })
                .collect(),
            fidelity: match w.fidelity {
                Fidelity::Functional => c::Fidelity::Functional,
                Fidelity::InstructionTimed => c::Fidelity::InstructionTimed,
                Fidelity::CycleAccurate => c::Fidelity::CycleAccurate,
            },
            strict: w.strict,
            allow_unmodeled: w.allow_unmodeled.iter().map(|r| (r.start, r.end)).collect(),
            limits,
        }
    }
}
impl From<&c::SimConfig> for Config {
    fn from(s: &c::SimConfig) -> Self {
        Config {
            devices: s
                .devices
                .iter()
                .map(|d| Device {
                    name: d.name.clone(),
                    device: d.device.clone(),
                    revision: d.revision.clone(),
                    package: d.package.clone(),
                    board: d.board.clone(),
                    jumpers: d
                        .jumpers
                        .iter()
                        .map(|(name, pins)| Jumper {
                            name: name.clone(),
                            pins: pins.clone(),
                        })
                        .collect(),
                    watchdog: d.watchdog,
                    crystals: (d.crystals.iter())
                        .map(|(clock, hz)| Crystal {
                            clock: clock.clone(),
                            hz: *hz,
                        })
                        .collect(),
                    environment: (d.environment.iter())
                        .map(|(name, uv)| Environment {
                            name: name.clone(),
                            microvolts: SDec(*uv),
                        })
                        .collect(),
                    lockstep: d.lockstep.mode.into(),
                    lockstep_delay: (d.lockstep.mode == c::LockstepMode::On)
                        .then_some(d.lockstep.delay),
                })
                .collect(),
            fidelity: match s.fidelity {
                c::Fidelity::Functional => Fidelity::Functional,
                c::Fidelity::InstructionTimed => Fidelity::InstructionTimed,
                c::Fidelity::CycleAccurate => Fidelity::CycleAccurate,
            },
            strict: s.strict,
            allow_unmodeled: s
                .allow_unmodeled
                .iter()
                .map(|&(start, end)| AddressRange { start, end })
                .collect(),
            limits: Some((&s.limits).into()),
        }
    }
}

// ---- State ----

wire! {
    #[derive(Copy)]
    pub enum State { Unconfigured, Ready, Running, Paused, Halted, Completed, Error }

    /// Why a run ended.
    #[serde(tag = "reason")]
    pub enum Stop {
        TimeReached {},
        InstructionLimit {},
        Breakpoint { device: String, core: u8, pc: u32 },
        Watchpoint { device: String, core: u8, address: u32, write: bool },
        StepDone { device: String, core: u8 },
        PauseRequested {},
        /// Guest behavior that is not modeled.
        Unsupported { message: String },
        ResourceLimit { message: String },
        /// A fault in the simulator.
        Internal { message: String },
    }

    pub struct CoreCount { pub device: String, pub core: u8, pub retired: Dec }

    pub struct ResetCount {
        pub device: String,
        /// `functional`, `destructive` or `power-on`.
        pub kind: String,
        pub cause: String,
        pub count: Dec,
        pub first: Dec,
        pub last: Dec,
    }

    /// A memory cell that a test made faulty.
    pub struct CellFault { pub time: Dec, pub device: String, pub address: u32, pub wrong_bits: u8 }

    #[derive(Copy)]
    pub enum CoreSide { Main, Checker }

    #[derive(Copy, Default)]
    pub enum CoreFaultMode {
        #[default]
        Flip,
        StuckHigh,
        StuckLow,
    }

    /// What became of a fault that a test put into a core.
    #[serde(tag = "kind")]
    pub enum CoreOutcome {
        /// The fault has not begun.
        Waiting {},
        /// No comparison took place.
        NotCompared {},
        /// Both cores have the same state.
        NoEffect {},
        /// The states differ, and no output has shown it.
        Hidden {},
        Detected {
            time: Dec,
            /// Instructions of core 0 since the fault began.
            instructions: Dec,
            /// The first output that differed.
            cause: String,
        },
    }

    /// A fault that a test put into core 0 or its checker.
    pub struct CoreFault {
        pub name: String,
        pub time: Dec,
        pub device: String,
        pub core: CoreSide,
        pub target: String,
        pub mask: Dec,
        pub mode: CoreFaultMode,
        /// When it first changed something.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub began: Option<Dec>,
        pub outcome: CoreOutcome,
    }

    /// The first difference between the cores since the last reset.
    pub struct Mismatch {
        pub time: Dec,
        /// Number of the FCCU input that reports it.
        pub fault: u32,
        pub cause: String,
    }

    pub struct Lockstep {
        pub device: String,
        pub mode: LockstepMode,
        pub delay: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub mismatch: Option<Mismatch>,
    }
}

fn yes() -> bool {
    true
}

impl From<&c::ResetCount> for ResetCount {
    fn from(r: &c::ResetCount) -> Self {
        ResetCount {
            device: r.device.clone(),
            kind: r.kind.clone(),
            cause: r.cause.clone(),
            count: Dec(r.count),
            first: r.first.into(),
            last: r.last.into(),
        }
    }
}

impl From<&c::CellFault> for CellFault {
    fn from(f: &c::CellFault) -> Self {
        CellFault {
            time: f.time.into(),
            device: f.device.clone(),
            address: f.address,
            wrong_bits: f.wrong_bits,
        }
    }
}

/// Reference: Req: SAFE-012, SIL-029, plans/20261231_155226_lockstep-and-fault-injection.md
impl From<&c::CoreFaultRecord> for CoreFault {
    fn from(f: &c::CoreFaultRecord) -> Self {
        CoreFault {
            name: f.name.clone(),
            time: f.time.into(),
            device: f.device.clone(),
            core: match f.fault.side {
                c::CoreSide::Main => CoreSide::Main,
                c::CoreSide::Checker => CoreSide::Checker,
            },
            target: f.fault.target.to_string(),
            mask: Dec(f.fault.mask),
            mode: match f.fault.mode {
                c::CoreFaultMode::Flip => CoreFaultMode::Flip,
                c::CoreFaultMode::StuckHigh => CoreFaultMode::StuckHigh,
                c::CoreFaultMode::StuckLow => CoreFaultMode::StuckLow,
            },
            began: f.began.map(Into::into),
            outcome: match &f.outcome {
                c::CoreFaultOutcome::Waiting => CoreOutcome::Waiting {},
                c::CoreFaultOutcome::NotCompared => CoreOutcome::NotCompared {},
                c::CoreFaultOutcome::NoEffect => CoreOutcome::NoEffect {},
                c::CoreFaultOutcome::Hidden => CoreOutcome::Hidden {},
                c::CoreFaultOutcome::Detected {
                    time,
                    instructions,
                    cause,
                } => CoreOutcome::Detected {
                    time: (*time).into(),
                    instructions: Dec(*instructions),
                    cause: cause.clone(),
                },
            },
        }
    }
}

/// Reference: Req: SIL-029, plans/20261231_155226_lockstep-and-fault-injection.md
impl From<&c::LockstepState> for Lockstep {
    fn from(l: &c::LockstepState) -> Self {
        Lockstep {
            device: l.device.clone(),
            mode: l.lockstep.mode.into(),
            delay: l.lockstep.delay,
            mismatch: l.mismatch.as_ref().map(|m| Mismatch {
                time: m.time.into(),
                fault: m.fault.into(),
                cause: m.cause.clone(),
            }),
        }
    }
}

impl From<c::SimState> for State {
    fn from(s: c::SimState) -> Self {
        match s {
            c::SimState::Unconfigured => State::Unconfigured,
            c::SimState::Ready => State::Ready,
            c::SimState::Running => State::Running,
            c::SimState::Paused => State::Paused,
            c::SimState::Halted => State::Halted,
            c::SimState::Completed => State::Completed,
            c::SimState::Error => State::Error,
        }
    }
}
impl From<&c::StopReason> for Stop {
    fn from(s: &c::StopReason) -> Self {
        use c::StopReason as R;
        match s.clone() {
            R::TimeReached => Stop::TimeReached {},
            R::InstructionLimit => Stop::InstructionLimit {},
            R::Breakpoint { core, pc } => Stop::Breakpoint {
                device: core.device,
                core: core.core,
                pc,
            },
            R::Watchpoint {
                core,
                address,
                write,
            } => Stop::Watchpoint {
                device: core.device,
                core: core.core,
                address,
                write,
            },
            R::StepDone { core } => Stop::StepDone {
                device: core.device,
                core: core.core,
            },
            R::PauseRequested => Stop::PauseRequested {},
            R::Unsupported { message } => Stop::Unsupported { message },
            R::ResourceLimit { message } => Stop::ResourceLimit { message },
            R::Internal { message } => Stop::Internal { message },
        }
    }
}

// ---- Faults and CAN ----

wire! {
    #[serde(tag = "kind")]
    pub enum Fault {
        /// Removes the named fault.
        Clear {},
        Disconnect { endpoint: String },
        Short { a: String, b: String },
        StuckHigh { endpoint: String },
        StuckLow { endpoint: String },
        /// A faulty memory cell: one or two wrong bits in the doubleword of SRAM or flash at
        /// `address`. This is no write. `clear` does not end it, a write by the guest does.
        MemoryCell { device: String, address: u32, wrong_bits: u8 },
        /// Wrong bits inside core 0 (`main`) or its checker. This is no debugger write. `clear`
        /// ends a fault that sticks.
        Core {
            device: String,
            core: CoreSide,
            /// `r0` to `r31`, `pc`, `lr`, `ctr`, `cr`, `xer`, `msr`, `acc`, `spefscr`, `sprN`, or
            /// `address`, `write_data` or `read_data` of the next access that has the bits.
            target: String,
            mask: Dec,
            #[serde(default)]
            mode: CoreFaultMode,
            /// Wait for so many more instructions of core 0.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            after_instructions: Option<Dec>,
        },
    }

    /// A CAN frame. The data of a remote frame is that many zero bytes, for its length code.
    pub struct CanFrame {
        pub time: Dec,
        pub id: u32,
        #[serde(default, skip_serializing_if = "is_false")]
        pub extended: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        pub remote: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        pub fd: bool,
        /// Bit rate switch. Only with `fd`.
        #[serde(default, skip_serializing_if = "is_false")]
        pub brs: bool,
        /// Error state indicator: the sender is error-passive. Only with `fd`.
        #[serde(default, skip_serializing_if = "is_false")]
        pub esi: bool,
        pub data: Hex,
        /// `<device>.<controller>` or `external`.
        pub source: String,
    }
}

impl Fault {
    pub(crate) fn spec(self) -> Result<Option<c::FaultSpec>, Failure> {
        Ok(Some(match self {
            Fault::Clear {} => return Ok(None),
            Fault::Core {
                device,
                core,
                target,
                mask,
                mode,
                after_instructions,
            } => c::FaultSpec::Core {
                device,
                fault: c::CoreFault {
                    side: match core {
                        CoreSide::Main => c::CoreSide::Main,
                        CoreSide::Checker => c::CoreSide::Checker,
                    },
                    target: target.parse().map_err(Failure::params)?,
                    mask: mask.0,
                    mode: match mode {
                        CoreFaultMode::Flip => c::CoreFaultMode::Flip,
                        CoreFaultMode::StuckHigh => c::CoreFaultMode::StuckHigh,
                        CoreFaultMode::StuckLow => c::CoreFaultMode::StuckLow,
                    },
                    after: after_instructions.map(|n| n.0),
                },
            },
            Fault::Disconnect { endpoint } => c::FaultSpec::Disconnect { endpoint },
            Fault::Short { a, b } => c::FaultSpec::Short { a, b },
            Fault::StuckHigh { endpoint } => c::FaultSpec::StuckHigh { endpoint },
            Fault::StuckLow { endpoint } => c::FaultSpec::StuckLow { endpoint },
            Fault::MemoryCell {
                device,
                address,
                wrong_bits,
            } => c::FaultSpec::MemoryCell {
                device,
                address,
                wrong_bits,
            },
        }))
    }
}

impl CanFrame {
    /// Checks the identifier range and the data length (ISO 11898-1 frame formats).
    pub fn checked(self) -> Result<c::CanFrame, Failure> {
        let max = if self.extended { 0x1FFF_FFFF } else { 0x7FF };
        if self.id > max {
            return Err(Failure::params(format!(
                "CAN identifier {:#x} is above {max:#x}",
                self.id
            )));
        }
        let len = self.data.0.len();
        if len > 8 && !(self.fd && matches!(len, 12 | 16 | 20 | 24 | 32 | 48 | 64)) {
            return Err(Failure::params(format!(
                "no CAN frame has {len} data bytes"
            )));
        }
        if self.remote && (self.fd || self.data.0.iter().any(|b| *b != 0)) {
            return Err(Failure::params(
                "a remote frame is a classic frame and its data is all zeros",
            ));
        }
        let frame = c::CanFrame {
            time: self.time.time(),
            id: self.id,
            extended: self.extended,
            remote: self.remote,
            fd: self.fd,
            brs: self.brs,
            esi: self.esi,
            data: self.data.0,
            source: self.source,
        };
        frame.check_flags().map_err(Failure::params)?;
        Ok(frame)
    }
}
impl From<c::CanFrame> for CanFrame {
    fn from(f: c::CanFrame) -> Self {
        CanFrame {
            time: f.time.into(),
            id: f.id,
            extended: f.extended,
            remote: f.remote,
            fd: f.fd,
            brs: f.brs,
            esi: f.esi,
            data: Hex(f.data),
            source: f.source,
        }
    }
}

// ---- Description ----

wire! {
    pub struct Core { pub device: String, pub core: u8, pub model: String }

    pub struct Endpoint {
        pub name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub pad: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub net: Option<String>,
        pub drivable: bool,
        /// Pad kind, or why the endpoint cannot be driven.
        pub detail: String,
    }

    pub struct Capability { pub feature: String, pub status: String, pub note: String }

    pub struct TraceEvent { pub seq: Dec, pub time: Dec, pub source: String, pub text: String }

    pub struct InstructionCount { pub instruction: String, pub count: Dec }

    pub struct RegisterCount {
        pub peripheral: String,
        pub offset: u32,
        pub reads: Dec,
        pub writes: Dec,
    }

    /// What the last client left behind when its connection ended.
    pub struct DisconnectInfo {
        pub time: Dec,
        /// The run that was cut short. The simulation stopped at `time`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub interrupted: Option<Outstanding>,
        /// Requests that were received and not executed.
        pub discarded: Vec<Outstanding>,
        /// The stream ended inside a line.
        pub partial_line: bool,
        /// Captured edges after the last cursor the client was given.
        pub edges_unread: bool,
        pub edge_cursor: Dec,
    }

    pub struct Outstanding { pub id: Option<String>, pub op: Option<String> }
}

wire! {
    /// One line of a CAN recording: a frame and the network it was put on.
    pub struct RecordedFrame { pub network: String, pub frame: CanFrame }
}
