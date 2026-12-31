//! The operations every front end uses: debugger, scenarios, SIL protocol, browser and CLI.
//!
//! Purpose: Give all adapters one set of operations and one set of semantics.
//! Reference: Req: INT-009, API-001, API-003, SAFE-001, plans/20261230_215228_e200-sim-parallel-build.md

use serde::{Deserialize, Serialize};
use sim_kernel::SimTime;
use sim_nets::{Drive, Logic};
use std::fmt;

/// Purpose: Say what a caller may do next.
/// Constraints: Every [`SimControl`] keeps these guards. A call that its state does not allow is
/// [`ControlError::State`] and changes nothing.
///
/// | From | Call | To |
/// |---|---|---|
/// | any | `load` | `Ready` when every device has firmware, otherwise `Unconfigured` |
/// | any | `restore` | the state in the snapshot |
/// | any but `Unconfigured` | `reset` | `Ready` |
/// | `Ready`, `Paused`, `Halted` | a run or a step | `Running`, and at its end one of the next rows |
/// | `Running` | the requested time, count or pause is reached | `Paused` |
/// | `Running` | breakpoint or watchpoint | `Halted` |
/// | `Running` | the limit `time` or `instructions` is used up and the run asked for more | `Completed` |
/// | `Running` | unsupported behavior, a fault of the simulator, a full event queue | `Error` |
///
/// Reference: Req: MODE-001, MODE-002, MODE-003, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SimState {
    /// A device has no firmware.
    Unconfigured,
    Ready,
    /// Only while a call runs, so no caller sees it.
    Running,
    Paused,
    Halted,
    /// A configured limit ended the run in good order. Time and counts go on over a reset, so
    /// the next run ends here at once.
    Completed,
    Error,
}

/// Why the simulation is not running (MODE-005).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StopReason {
    /// The requested time was reached.
    TimeReached,
    /// The requested number of instructions was reached.
    InstructionLimit,
    Breakpoint {
        core: CoreRef,
        pc: u32,
    },
    Watchpoint {
        core: CoreRef,
        address: u32,
        write: bool,
    },
    StepDone {
        core: CoreRef,
    },
    PauseRequested,
    /// Behavior that is not modeled. Always an error in strict mode.
    Unsupported {
        message: String,
    },
    /// A configured limit ended the run. The message names it as [`Limits`] does.
    ResourceLimit {
        message: String,
    },
    /// A fault in the simulator, not in the guest.
    Internal {
        message: String,
    },
}

impl StopReason {
    /// Purpose: Name the limit that ended a run in the same words everywhere.
    /// Reference: Req: RES-002, MODE-005, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn limit(name: &str, value: impl fmt::Display) -> Self {
        StopReason::ResourceLimit {
            message: format!("the configured limit `{name}` of {value} is reached"),
        }
    }
}

/// One core of one device. `device` is the instance name given in the configuration.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CoreRef {
    pub device: String,
    pub core: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fidelity {
    Functional,
    InstructionTimed,
    CycleAccurate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BootMode {
    /// Search flash for the boot header, as the device does (FW-004).
    BootHeader,
    /// Start at the image entry point (FW-005).
    Entry,
}

/// A loadable program. Loaders for file formats produce this.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    pub entry: u32,
    pub segments: Vec<Segment>,
    /// SHA-256 of the source file, for evidence.
    pub sha256: [u8; 32],
}

/// Bytes at a physical address. `zero_fill` more bytes follow them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub address: u32,
    pub data: Vec<u8>,
    pub zero_fill: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceConfig {
    /// Instance name, the prefix of its endpoints, such as `dut`.
    pub name: String,
    pub device: String,
    pub revision: String,
    pub package: Option<String>,
    pub board: Option<String>,
    /// Named board jumpers changed from their default, with the pins now joined.
    pub jumpers: Vec<(String, Vec<String>)>,
    /// Whether SWT_0 runs after a reset. It does on a chip without a DCF record for it. Clear it
    /// for a chip whose record turns the watchdog off: UTEST_MISC[SWT_0_DIS] on the MPC5748G,
    /// soc_conf[WDE] on the MPC5744P.
    ///
    /// Reference: MPC5748GRM Rev. 7.1, 11.5.1 and 52.1; MPC5744PRM Rev. 6, 7.11.1.2
    pub watchdog: bool,
    /// Crystals other than those of the board: clock source of the device definition, such as
    /// `XOSC`, and Hz.
    ///
    /// Reference: Req: CFG-002, plans/20261230_215228_e200-sim-parallel-build.md
    #[serde(default)]
    pub crystals: Vec<(String, u32)>,
    /// Voltages around the device other than those of the board, in microvolts, by the names in
    /// the device definition: `adc_reference`, and on the MPC5748G `adc_supply`.
    #[serde(default)]
    pub environment: Vec<(String, i64)>,
    #[serde(default)]
    pub lockstep: Lockstep,
}

/// What the checker core of a device does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LockstepMode {
    /// It is not simulated, and the capability list says so.
    #[default]
    Off,
    /// It follows core 0, and the outputs of both are compared.
    On,
    /// The chip has it turned off by the DCF record soc_conf[CCE], and reports that.
    Disabled,
}

/// Purpose: Choose whether and how far behind core 0 the checker core runs.
/// Rationale: Off by default, because every instruction then runs once and not twice.
/// Assumptions: The delay of the core checker is that of the DMA checker of the same chip and of the
/// core checkers of the MPC5777M and MPC5746R.
/// Reference: MPC5744PRM Addendum Rev. 2, 2.9; MPC5777MRM Rev. 4.3, 6.4.2; MPC5746RRM Rev. 6, 75.4.2
/// Reference: Req: MCU-034, plans/20261231_155226_lockstep-and-fault-injection.md
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lockstep {
    pub mode: LockstepMode,
    /// Core clock cycles, up to [`Lockstep::LONGEST`].
    pub delay: u32,
}

impl Lockstep {
    pub const LONGEST: u32 = 1000;
}

impl Default for Lockstep {
    fn default() -> Self {
        Lockstep {
            mode: LockstepMode::Off,
            delay: 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    /// A run that asks for more ends here as `Completed`.
    pub time: Option<SimTime>,
    /// Total over all cores and resets. A run that asks for more ends here as `Completed`.
    pub instructions: Option<u64>,
    /// Of the bench and of each device. A run ends in `Error` when an event finds no place.
    pub queued_events: usize,
    /// Edges kept, and CAN frames kept per network. The oldest go first, and are counted.
    pub captured_edges: usize,
    pub guest_memory: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            time: None,
            instructions: None,
            queued_events: 1 << 20,
            captured_edges: 1 << 22,
            guest_memory: 1 << 28,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimConfig {
    pub devices: Vec<DeviceConfig>,
    pub fidelity: Fidelity,
    pub strict: bool,
    /// Address ranges where unmodeled registers read as zero, as first and last address, both
    /// included. Not allowed in strict mode.
    pub allow_unmodeled: Vec<(u32, u32)>,
    pub limits: Limits,
}

/// Endpoints are strings: `<device>.<alias>` for a pad, package pin, connector pin or board
/// part, and `net:<name>` for a named net.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointInfo {
    pub name: String,
    /// The silicon pad behind the endpoint, when there is one.
    pub pad: Option<String>,
    pub net: Option<String>,
    pub drivable: bool,
    /// Pad kind, or the reason the endpoint cannot be driven.
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Description {
    pub cores: Vec<(CoreRef, String)>,
    pub endpoints: Vec<EndpointInfo>,
    pub nets: Vec<String>,
    pub can_networks: Vec<String>,
    /// Feature, status (modeled, partial, unsupported, not-applicable) and note.
    pub capabilities: Vec<(String, String, String)>,
}

/// Purpose: Count the resets of one kind and cause.
/// Rationale: A reset shows at the pins as a glitch only. A device in a reset loop looks alive.
/// Constraints: One entry for each cause keeps the list short in an endless loop.
/// Reference: Req: MCU-007, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetCount {
    pub device: String,
    /// `functional`, `destructive` or `power-on`.
    pub kind: String,
    pub cause: String,
    pub count: u64,
    pub first: SimTime,
    pub last: SimTime,
}

/// Whether an LED of a board shines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LedState {
    On,
    Off,
    /// The level is unknown or analog, or drivers contend.
    Unknown,
}

impl LedState {
    /// Purpose: Derive the light from the level of the net and the level that lights the LED.
    /// Assumptions: The other side of the LED is powered. Without a driver no current flows.
    /// Reference: Req: BOARD-005, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn of(logic: Logic, analog: bool, contention: bool, active_high: bool) -> Self {
        match logic {
            _ if analog || contention => LedState::Unknown,
            Logic::Unknown => LedState::Unknown,
            Logic::High if active_high => LedState::On,
            Logic::Low if !active_high => LedState::On,
            Logic::High | Logic::Low | Logic::HighZ => LedState::Off,
        }
    }
}

/// The state of an endpoint, with the pad's own drive kept apart (PAD-022).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observation {
    pub time: SimTime,
    pub logic: Logic,
    pub microvolts: Option<i64>,
    pub pad_drive: Option<Drive>,
    pub contention: bool,
    /// Set for an endpoint that names an LED of the board, such as `dut.LED_RED`.
    pub led: Option<LedState>,
}

/// One captured transition. `seq` increases by one per edge over the whole simulation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edge {
    pub seq: u64,
    pub time: SimTime,
    /// Index into the channel list returned by `channels`.
    pub channel: u32,
    pub logic: Logic,
    pub microvolts: Option<i64>,
    pub contention: bool,
}

/// Edges from a cursor. `lost` counts edges dropped before `edges` begins (SIL-024).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EdgeBatch {
    pub edges: Vec<Edge>,
    pub next: u64,
    pub lost: u64,
}

/// CAN frames from a cursor. `lost` counts frames dropped before `frames` begins.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanBatch {
    pub frames: Vec<CanFrame>,
    pub next: u64,
    pub lost: u64,
}

/// Trace events from a cursor. `lost` counts events dropped before `events` begins.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceBatch {
    pub events: Vec<TraceEvent>,
    pub next: u64,
    pub lost: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FaultSpec {
    /// Open the connection of an endpoint.
    Disconnect {
        endpoint: String,
    },
    /// Join the nets of two endpoints.
    Short {
        a: String,
        b: String,
    },
    StuckHigh {
        endpoint: String,
    },
    StuckLow {
        endpoint: String,
    },
    /// Wrong bits in a doubleword of SRAM or flash. This is a faulty cell and not a write: the
    /// content stays, and it shows only to a master that reads it. Nothing but a write of the
    /// doubleword, an erase, a loss of the contents or a `load` ends it.
    MemoryCell {
        device: String,
        /// Any address of the doubleword.
        address: u32,
        /// 1, which the ECC corrects, or 2, which it detects.
        wrong_bits: u8,
    },
    /// Wrong bits inside core 0 or its checker.
    Core {
        device: String,
        fault: CoreFault,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoreSide {
    /// Core 0.
    Main,
    Checker,
}

/// The place of a core fault. The bus signals are those of loads and stores, not of fetches. Data
/// is right-aligned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoreTarget {
    Register(Register),
    Address,
    WriteData,
    ReadData,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoreFaultMode {
    /// Inverts the bits once: at once in a register, or in the next access that has them.
    Flip,
    /// Holds the bits until the fault is cleared, also over a reset.
    StuckHigh,
    StuckLow,
}

/// Purpose: Describe a hardware fault inside one of the two cores.
/// Constraints: This is no debugger write. It is allowed in a strict run, and reports list it.
/// Reference: Req: SAFE-002, SAFE-012, plans/20261231_155226_lockstep-and-fault-injection.md
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreFault {
    pub side: CoreSide,
    pub target: CoreTarget,
    pub mask: u64,
    pub mode: CoreFaultMode,
    /// Wait for so many more instructions of core 0. Both cores then meet the fault at the same
    /// instruction. Without it, the fault starts at its time.
    pub after: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoreFaultOutcome {
    /// The fault has not begun.
    Waiting,
    /// No comparison took place.
    NotCompared,
    /// Both cores have the same state.
    NoEffect,
    /// The states differ, and no output has shown it.
    Hidden,
    Detected {
        time: SimTime,
        /// Instructions of core 0 since the fault began.
        instructions: u64,
        /// The first output that differed.
        cause: String,
    },
}

/// Purpose: Record a fault of a core that a test injected, so that a run says so.
/// Reference: Req: SAFE-012, plans/20261231_155226_lockstep-and-fault-injection.md
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreFaultRecord {
    pub name: String,
    pub device: String,
    pub fault: CoreFault,
    /// When it was injected.
    pub time: SimTime,
    /// When it first changed something.
    pub began: Option<SimTime>,
    pub outcome: CoreFaultOutcome,
}

/// The state of the comparison in a device that has a checker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockstepState {
    pub device: String,
    pub lockstep: Lockstep,
    /// The first difference since the last reset. The comparison has stopped then.
    pub mismatch: Option<Mismatch>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mismatch {
    pub time: SimTime,
    /// The input of the FCCU that reports it.
    pub fault: u16,
    pub cause: String,
}

impl fmt::Display for LockstepState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (device, delay) = (&self.device, self.lockstep.delay);
        match (self.lockstep.mode, &self.mismatch) {
            (LockstepMode::Off, _) => write!(f, "{device}: the checker core is not simulated"),
            (LockstepMode::Disabled, _) => write!(f, "{device}: the checker core is disabled"),
            (_, None) => write!(f, "{device}: in lockstep, {delay} cycles behind"),
            (_, Some(m)) => write!(
                f,
                "{device}: out of lockstep since {} ps, NCF[{}], {}",
                m.time.0, m.fault, m.cause
            ),
        }
    }
}

impl CoreTarget {
    /// The bits that a fault can change.
    pub fn bits(self) -> u64 {
        match self {
            CoreTarget::Register(Register::Pc) => 0xFFFF_FFFE,
            // The bus gives the address of a doubleword and the bytes in it.
            CoreTarget::Address => 0xFFFF_FFF8,
            CoreTarget::Register(Register::Acc) | CoreTarget::WriteData | CoreTarget::ReadData => {
                u64::MAX
            }
            CoreTarget::Register(_) => 0xFFFF_FFFF,
        }
    }
}

impl fmt::Display for CoreTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CoreTarget::Register(Register::Gpr(n)) => return write!(f, "r{n}"),
            CoreTarget::Register(Register::Spr(n)) => return write!(f, "spr{n}"),
            CoreTarget::Register(Register::Pc) => "pc",
            CoreTarget::Register(Register::Lr) => "lr",
            CoreTarget::Register(Register::Ctr) => "ctr",
            CoreTarget::Register(Register::Cr) => "cr",
            CoreTarget::Register(Register::Xer) => "xer",
            CoreTarget::Register(Register::Msr) => "msr",
            CoreTarget::Register(Register::Acc) => "acc",
            CoreTarget::Register(Register::Spefscr) => "spefscr",
            CoreTarget::Address => "address",
            CoreTarget::WriteData => "write_data",
            CoreTarget::ReadData => "read_data",
        })
    }
}

/// The accumulator is no target: only SPE instructions use it, and no core with a checker has them.
impl std::str::FromStr for CoreTarget {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        use Register::*;
        Ok(CoreTarget::Register(match s {
            "address" => return Ok(CoreTarget::Address),
            "write_data" => return Ok(CoreTarget::WriteData),
            "read_data" => return Ok(CoreTarget::ReadData),
            "pc" => Pc,
            "lr" => Lr,
            "ctr" => Ctr,
            "cr" => Cr,
            "xer" => Xer,
            "msr" => Msr,
            "spefscr" => Spefscr,
            _ => {
                let number = |prefix| s.strip_prefix(prefix)?.parse().ok();
                let gpr = number("r").filter(|n| *n < 32).map(|n: u16| Gpr(n as u8));
                gpr.or_else(|| number("spr").map(Spr)).ok_or_else(|| {
                    format!(
                        "no fault target '{s}'. There are r0 to r31, pc, lr, ctr, cr, xer, msr, \
                         spefscr, sprN, address, write_data and read_data"
                    )
                })?
            }
        }))
    }
}

impl fmt::Display for CoreFaultRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let CoreFault {
            side, target, mask, ..
        } = self.fault;
        let mode = match self.fault.mode {
            CoreFaultMode::Flip => "flipped",
            CoreFaultMode::StuckHigh => "stuck high",
            CoreFaultMode::StuckLow => "stuck low",
        };
        let side = match side {
            CoreSide::Main => "core 0",
            CoreSide::Checker => "the checker",
        };
        let (name, device, time) = (&self.name, &self.device, self.time.0);
        write!(
            f,
            "injected core fault {name}: {device}, {target} of {side}, bits 0x{mask:X} {mode}, from {time} ps on: "
        )?;
        match &self.outcome {
            CoreFaultOutcome::Waiting => f.write_str("not begun"),
            CoreFaultOutcome::NotCompared => f.write_str("not compared"),
            CoreFaultOutcome::NoEffect => f.write_str("no effect"),
            CoreFaultOutcome::Hidden => f.write_str("hidden"),
            CoreFaultOutcome::Detected {
                time,
                instructions,
                cause,
            } => write!(
                f,
                "detected at {} ps after {instructions} instructions, {cause}",
                time.0
            ),
        }
    }
}

/// Purpose: Record a fault of memory cells that a test injected, so that a run says so.
/// Reference: Req: MEM-012, SAFE-002, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellFault {
    pub time: SimTime,
    pub device: String,
    /// Any address of the doubleword.
    pub address: u32,
    /// Wrong bits in the doubleword: 1, which the ECC corrects, or 2, which it detects.
    pub wrong_bits: u8,
}

impl fmt::Display for CellFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (device, address, bits) = (&self.device, self.address, self.wrong_bits);
        let time = self.time.0;
        write!(
            f,
            "injected memory cell fault: {device} at 0x{address:08X}, {bits} wrong bits, from {time} ps on"
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanFrame {
    pub time: SimTime,
    pub id: u32,
    pub extended: bool,
    pub remote: bool,
    pub fd: bool,
    /// Bit rate switch of a CAN FD frame.
    pub brs: bool,
    /// Error state indicator of a CAN FD frame: the sender is error-passive.
    pub esi: bool,
    pub data: Vec<u8>,
    /// Sender: `<device>.<controller>`. A frame from outside keeps the name it was sent with,
    /// which starts with `external`.
    pub source: String,
}

impl CanFrame {
    /// Purpose: Refuse the flags of CAN FD on a classic frame, which has no bits for them.
    /// Reference: Req: BOARD-015, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn check_flags(&self) -> Result<(), String> {
        if !self.fd && (self.brs || self.esi) {
            return Err("brs and esi exist only in CAN FD frames, so they need fd".into());
        }
        Ok(())
    }
}

/// A recorded event for instruction and peripheral tracing (SCN-019).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceEvent {
    pub seq: u64,
    pub time: SimTime,
    pub source: String,
    pub text: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceSelect {
    pub instructions: bool,
    pub registers: bool,
    pub interrupts: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coverage {
    /// Instruction form id and execution count.
    pub instructions: Vec<(String, u64)>,
    /// Peripheral instance, register offset, reads and writes.
    pub registers: Vec<(String, u32, u64, u64)>,
}

/// Registers a debugger can name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Register {
    Gpr(u8),
    Pc,
    Lr,
    Ctr,
    Cr,
    Xer,
    Msr,
    Acc,
    Spefscr,
    Spr(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BreakKind {
    Execute,
    Read,
    Write,
    Access,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ControlError {
    /// The operation is not valid in the current state.
    State {
        state: SimState,
        operation: String,
    },
    UnknownName {
        name: String,
    },
    Invalid {
        message: String,
    },
    /// Strict mode forbids it, such as a debugger write (MODE-012).
    Strict {
        operation: String,
    },
    Unsupported {
        message: String,
    },
    /// A snapshot that does not fit this configuration or is damaged.
    Snapshot {
        message: String,
    },
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::State { state, operation } => {
                write!(f, "{operation} is not possible in state {state:?}")
            }
            Self::UnknownName { name } => write!(f, "unknown name '{name}'"),
            Self::Invalid { message } => f.write_str(message),
            Self::Strict { operation } => write!(f, "strict mode does not allow {operation}"),
            Self::Unsupported { message } => write!(f, "not supported: {message}"),
            Self::Snapshot { message } => write!(f, "snapshot rejected: {message}"),
        }
    }
}
impl std::error::Error for ControlError {}

pub type Control<T> = Result<T, ControlError>;

/// Why a run is no evidence.
///
/// Reference: Req: MODE-013, SAFE-008, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flaw {
    /// A debugger or a client wrote registers or memory.
    GuestChanged,
    /// The program used a register or an output function without a model, and the run went on.
    NoModel,
}

impl std::fmt::Display for Flaw {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Flaw::GuestChanged => "a debugger or a client changed the state",
            Flaw::NoModel => "the program used a part without a model",
        })
    }
}

/// A configured simulation. A failed call changes nothing (SIL-026).
pub trait SimControl {
    fn config(&self) -> &SimConfig;
    fn describe(&self) -> Description;
    fn state(&self) -> SimState;
    fn stop_reason(&self) -> Option<&StopReason>;
    fn now(&self) -> SimTime;
    fn retired(&self, core: &CoreRef) -> Control<u64>;
    fn pending_events(&self) -> usize;
    /// Everything that keeps the run from being evidence.
    fn flaws(&self) -> Vec<Flaw>;
    fn qualifying(&self) -> bool {
        self.flaws().is_empty()
    }
    /// Resets since the program was loaded, without the one that started it.
    fn resets(&self) -> &[ResetCount] {
        &[]
    }

    /// Injected faults of memory cells that took place since the program was loaded.
    fn cell_faults(&self) -> &[CellFault] {
        &[]
    }
    /// Injected faults of cores since the program was loaded, with what became of them.
    fn core_faults(&self) -> Vec<CoreFaultRecord> {
        vec![]
    }
    /// One entry for each device whose checker is not off.
    fn lockstep(&self) -> Vec<LockstepState> {
        vec![]
    }

    fn load(&mut self, device: &str, image: &Image, boot: BootMode) -> Control<()>;
    /// Power-on reset of one device, or of all, to `Ready`. Virtual time continues, and
    /// breakpoints stay.
    fn reset(&mut self, device: Option<&str>) -> Control<()>;
    /// Runs through every event at or before `until` (TIME-010). A run in several parts gives
    /// the same state and the same events as one run to the last time.
    fn run_until(&mut self, until: SimTime) -> Control<StopReason>;
    /// Retires one instruction on `core`. Everything else runs on in virtual time (SIL-008).
    fn step(&mut self, core: &CoreRef) -> Control<StopReason>;
    /// Runs until `count` more instructions retire on `core`, or `until`.
    fn run_instructions(
        &mut self,
        core: &CoreRef,
        count: u64,
        until: SimTime,
    ) -> Control<StopReason>;

    /// Joins endpoints to a named net, creating it if needed.
    fn connect(&mut self, net: &str, endpoints: &[String]) -> Control<()>;
    fn disconnect(&mut self, endpoint: &str) -> Control<()>;
    /// Sets the contribution of the external driver `source` at `endpoint`, now or at `at`.
    /// `Drive::Released` releases it (PAD-018).
    fn drive(
        &mut self,
        source: &str,
        endpoint: &str,
        drive: Drive,
        at: Option<SimTime>,
    ) -> Control<()>;
    /// Applies or removes a named fault, now or at `at`.
    /// Applies or removes the fault `name`. A [`FaultSpec::MemoryCell`] has no use for the name.
    fn fault(&mut self, name: &str, fault: Option<FaultSpec>, at: Option<SimTime>) -> Control<()>;
    fn observe(&self, endpoint: &str) -> Control<Observation>;

    /// Starts capturing endpoints. Returns their channel numbers. The present state is not an
    /// edge: `observe` gives it.
    fn capture(&mut self, endpoints: &[String]) -> Control<Vec<u32>>;
    fn channels(&self) -> &[String];
    fn edges(&self, cursor: u64, max: usize) -> EdgeBatch;

    /// Queues a frame from outside the simulation. Time 0 or past times mean now.
    fn can_send(&mut self, network: &str, frame: CanFrame) -> Control<()>;
    /// Frames completed on a network since `cursor`.
    fn can_frames(&self, network: &str, cursor: u64, max: usize) -> Control<CanBatch>;

    fn snapshot(&self) -> Control<Vec<u8>>;
    fn restore(&mut self, bytes: &[u8]) -> Control<()>;
    fn coverage(&self) -> Coverage;
    fn set_trace(&mut self, select: TraceSelect);
    /// Whether to skip the rounds of an idle loop that change nothing. The results are the same
    /// either way. On by default where it exists.
    fn skip_idle(&mut self, _on: bool) {}
    fn trace(&self, cursor: u64, max: usize) -> TraceBatch;

    fn read_register(&self, core: &CoreRef, reg: Register) -> Control<u64>;
    fn write_register(&mut self, core: &CoreRef, reg: Register, value: u64) -> Control<()>;
    /// Reads memory without side effects. Fails where that is impossible (FW-012).
    fn read_memory(&self, core: &CoreRef, address: u32, len: usize) -> Control<Vec<u8>>;
    fn write_memory(&mut self, core: &CoreRef, address: u32, data: &[u8]) -> Control<()>;
    fn set_breakpoint(
        &mut self,
        core: &CoreRef,
        kind: BreakKind,
        address: u32,
        len: u32,
    ) -> Control<()>;
    fn clear_breakpoint(&mut self, core: &CoreRef, kind: BreakKind, address: u32) -> Control<()>;
}
