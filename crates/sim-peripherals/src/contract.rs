use e200_memory::{BusError, Width};
use serde::{Deserialize, Serialize};
use sim_kernel::{Rate, SimTime};
use sim_nets::{Drive, Logic};

/// A signal port of a model, such as channel 0 output A. Each model documents its numbering
/// with named constants. Device definitions map ports to pad mux inputs and outputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Port(pub u16);

/// An interrupt output of a model. The device definition maps it to an INTC source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct IrqLine(pub u16);

/// A DMA request output of a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DmaLine(pub u16);

/// A clock input of a model, such as a protocol clock or a module clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ClockInput(pub u8);

/// Names one pending timed event of a model. Scheduling a token again replaces it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Token(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ResetKind {
    PowerOn,
    Destructive,
    Functional,
}

/// What a model asks its surroundings to do. The device applies effects in order after the call
/// returns, so models can be tested without a device.
///
/// Reference: Req: INT-003, INT-004, INT-005, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Effect {
    /// Call `event(token)` at an absolute time.
    Schedule {
        at: SimTime,
        token: Token,
    },
    Cancel {
        token: Token,
    },
    /// Change this model's drive on one of its output ports.
    Output {
        port: Port,
        drive: Drive,
    },
    Irq {
        line: IrqLine,
        asserted: bool,
    },
    DmaRequest {
        line: DmaLine,
        asserted: bool,
    },
    /// Bus master read or write. The result arrives through `bus_complete`.
    BusRead {
        id: u32,
        addr: u32,
        width: Width,
    },
    BusWrite {
        id: u32,
        addr: u32,
        width: Width,
        data: u64,
    },
    /// A named internal signal to other models, such as a trigger or a fault. Device
    /// definitions route it to `trigger` of the receivers.
    Trigger {
        source: u16,
        level: bool,
    },
    /// Ask the device to reset.
    RequestReset {
        kind: ResetKind,
        reason: String,
    },
    /// New output frequency of a clock generator. `None` stops the clock.
    ClockOutput {
        output: u16,
        rate: Option<Rate>,
    },
    /// A frame-level message, in the encoding of the model's bus module.
    Frame {
        channel: u16,
        bytes: Vec<u8>,
    },
    /// Behavior that is not modeled and matters now. The device stops with this diagnostic.
    Unsupported {
        what: String,
    },
}

/// Call context: the current time and the effects collected so far.
#[derive(Debug)]
pub struct Ctx {
    now: SimTime,
    effects: Vec<Effect>,
}

impl Ctx {
    pub fn new(now: SimTime) -> Self {
        Ctx {
            now,
            effects: Vec::new(),
        }
    }
    pub fn now(&self) -> SimTime {
        self.now
    }
    pub fn push(&mut self, effect: Effect) {
        self.effects.push(effect);
    }
    pub fn schedule(&mut self, at: SimTime, token: Token) {
        self.push(Effect::Schedule { at, token });
    }
    pub fn cancel(&mut self, token: Token) {
        self.push(Effect::Cancel { token });
    }
    pub fn output(&mut self, port: Port, drive: Drive) {
        self.push(Effect::Output { port, drive });
    }
    pub fn irq(&mut self, line: IrqLine, asserted: bool) {
        self.push(Effect::Irq { line, asserted });
    }
    pub fn unsupported(&mut self, what: impl Into<String>) {
        self.push(Effect::Unsupported { what: what.into() });
    }
    pub fn effects(&self) -> &[Effect] {
        &self.effects
    }
    pub fn into_effects(self) -> Vec<Effect> {
        self.effects
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CapabilityStatus {
    Modeled,
    Partial,
    Unsupported,
    NotApplicable,
}

/// One entry of the capability manifest (DATA-007, MCU-032).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capability {
    pub feature: String,
    pub status: CapabilityStatus,
    /// Manual and section, or the reason for a limitation.
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateError(pub String);

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "peripheral state cannot be restored: {}", self.0)
    }
}
impl std::error::Error for StateError {}

/// A memory-mapped peripheral model.
///
/// Offsets are relative to the instance base. Register data is right-aligned. A register or
/// field that exists on hardware but is not modeled returns `BusErrorKind::Unsupported`; an
/// offset with no register returns what the manual specifies, normally `Denied`.
///
/// Reference: Req: INT-003, MCU-008, MCU-010, MCU-033, plans/20261230_215228_e200-sim-parallel-build.md
pub trait Peripheral: Send {
    fn reset(&mut self, kind: ResetKind, ctx: &mut Ctx);
    fn read(&mut self, offset: u32, width: Width, ctx: &mut Ctx) -> Result<u32, BusError>;
    fn write(
        &mut self,
        offset: u32,
        width: Width,
        data: u32,
        ctx: &mut Ctx,
    ) -> Result<(), BusError>;
    /// Reads a register without side effects (FW-012).
    fn peek(&self, offset: u32, width: Width) -> Option<u32>;
    /// Whether the read just made would give the same value and leave the same state each time,
    /// until something other than the passing of time reaches this model.
    ///
    /// Purpose: Let a loop that polls a status register be skipped up to the next event.
    /// Rationale: Only the model knows which reads clear a flag, take from a queue, or show a counter.
    /// Constraints: Without an answer from the model, each read is executed.
    /// Reference: Req: TIME-004, TIME-016, plans/20261231_111250_simulation-speed.md
    fn steady(&self, _offset: u32, _width: Width) -> bool {
        false
    }

    fn event(&mut self, _token: Token, _ctx: &mut Ctx) {}
    fn clock_changed(&mut self, _input: ClockInput, _rate: Option<Rate>, _ctx: &mut Ctx) {}
    /// A digital input port changed.
    fn input(&mut self, _port: Port, _level: Logic, _ctx: &mut Ctx) {}
    /// An analog input port changed, in microvolts. `None` means undriven.
    fn analog_input(&mut self, _port: Port, _microvolts: Option<i64>, _ctx: &mut Ctx) {}
    /// An internal signal routed from another model's `Effect::Trigger`.
    fn trigger(&mut self, _sink: u16, _level: bool, _ctx: &mut Ctx) {}
    fn bus_complete(&mut self, _id: u32, _result: Result<u64, BusError>, _ctx: &mut Ctx) {}
    /// The DMA controller finished the transfer for a request line.
    fn dma_done(&mut self, _line: DmaLine, _ctx: &mut Ctx) {}
    fn frame(&mut self, _channel: u16, _bytes: &[u8], _ctx: &mut Ctx) {}
    /// The device entered or left debug freeze.
    fn freeze(&mut self, _frozen: bool, _ctx: &mut Ctx) {}

    fn capabilities(&self) -> Vec<Capability>;
    /// Complete mutable state, postcard-encoded.
    fn save(&self) -> Vec<u8>;
    fn load(&mut self, state: &[u8]) -> Result<(), StateError>;
}
