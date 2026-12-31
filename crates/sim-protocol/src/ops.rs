//! The operations, with their parameter and result types.

use crate::error::{ErrorCode, Failure};
use crate::wire::*;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

macro_rules! params {
    ($($(#[$m:meta])* $name:ident { $($(#[$fm:meta])* $f:ident: $t:ty,)* })*) => {$(
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[cfg_attr(test, derive(schemars::JsonSchema))]
        #[serde(deny_unknown_fields)]
        $(#[$m])*
        pub struct $name { $($(#[$fm])* pub $f: $t,)* }
    )*};
}

params! {
    Hello {
        /// Protocol versions the client can speak.
        versions: Vec<u32>,
        /// Free text for logs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client: Option<String>,
    }
    Empty {}
    Configure { config: Config, }
    /// Exactly one of `image` and `file` is given.
    Load {
        device: String,
        boot: Boot,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<Image>,
        /// A firmware file, for servers whose HELLO reply has `load_file` true.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<Base64>,
    }
    Reset {
        /// All devices when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device: Option<String>,
    }
    Connect { net: String, endpoints: Vec<String>, }
    Disconnect { endpoint: String, }
    DriveOne {
        source: String,
        endpoint: String,
        drive: Drive,
        /// Now when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Dec>,
    }
    Release {
        source: String,
        endpoint: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Dec>,
    }
    WavePoint { at: Dec, drive: Drive, }
    WaveTrack { endpoint: String, points: Vec<WavePoint>, }
    Wave { source: String, tracks: Vec<WaveTrack>, }
    FaultOne {
        name: String,
        fault: Fault,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Dec>,
    }
    Step {
        device: String,
        core: u8,
        /// Instructions to retire. One when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<Dec>,
        /// Stop at this time even if fewer instructions have retired.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<Dec>,
    }
    /// Exactly one of `until` (absolute) and `for` (relative) is given.
    RunUntil {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<Dec>,
        #[serde(default, rename = "for", skip_serializing_if = "Option::is_none")]
        duration: Option<Dec>,
    }
    Endpoints { endpoints: Vec<String>, }
    EdgeQuery {
        cursor: Dec,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<Dec>,
        /// Skip edges before this time.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<Dec>,
        /// End before the first edge after this time.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<Dec>,
    }
    CanSend {
        network: String,
        id: u32,
        #[serde(default)]
        extended: bool,
        #[serde(default)]
        remote: bool,
        #[serde(default)]
        fd: bool,
        /// Bit rate switch. Only with `fd`.
        #[serde(default)]
        brs: bool,
        /// Error state indicator: the sender is error-passive. Only with `fd`.
        #[serde(default)]
        esi: bool,
        data: Hex,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Dec>,
    }
    CanQuery {
        network: String,
        cursor: Dec,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<Dec>,
    }
    Snapshot {
        /// Keep the snapshot in the server under this name instead of returning it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep: Option<String>,
    }
    /// Exactly one of `data` and `kept` is given.
    Restore {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<Base64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kept: Option<String>,
    }
    CoverageQuery { categories: Vec<Category>, }
    TraceSelect { instructions: bool, registers: bool, interrupts: bool, }
    TraceQuery {
        cursor: Dec,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<Dec>,
    }

    /// Limits of this protocol server.
    ServerLimits {
        /// Longest request in bytes, without the line terminator.
        max_line: Dec,
        /// Longest reply in bytes, without the line terminator.
        max_reply: Dec,
        /// Requests that can wait. The server stops reading above this.
        max_queue: Dec,
        /// Most edges, frames or trace events in one reply.
        max_batch: Dec,
        /// Most points in one WAVE.
        max_points: Dec,
        max_kept_snapshots: Dec,
        /// Virtual time between checks for PAUSE and for a lost connection.
        slice_time: Dec,
        slice_instructions: Dec,
    }
    HelloResult {
        version: u32,
        versions: Vec<u32>,
        server: String,
        operations: Vec<String>,
        limits: ServerLimits,
        /// LOAD accepts `file`.
        load_file: bool,
        /// Host interfaces that make runs depend on the outside world (SAFE-008).
        live_interfaces: Vec<String>,
        /// How the previous client's connection ended.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        previous: Option<DisconnectInfo>,
    }
    /// The change was applied or scheduled.
    Done { time: Dec, }
    LimitsResult {
        server: ServerLimits,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        simulation: Option<SimLimits>,
    }
    DescribeResult {
        config: Config,
        cores: Vec<Core>,
        endpoints: Vec<Endpoint>,
        nets: Vec<String>,
        can_networks: Vec<String>,
        capabilities: Vec<Capability>,
        operations: Vec<String>,
    }
    ReadyResult {
        time: Dec,
        state: State,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop: Option<Stop>,
        /// False once a debugger changed guest state or something without a model was used.
        qualifying: bool,
        /// False while a live interface is attached.
        reproducible: bool,
        pending_events: Dec,
        instructions: Vec<CoreCount>,
        /// Resets since the program was loaded, one entry for each kind and cause.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        resets: Vec<ResetCount>,
        /// Memory cells that a test made faulty since the program was loaded.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        memory_cell_faults: Vec<CellFault>,
        /// Faults that a test put into a core since the program was loaded.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        core_faults: Vec<CoreFault>,
        /// One entry for each device whose checker core is not off.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        lockstep: Vec<Lockstep>,
    }
    RunResult {
        time: Dec,
        state: State,
        stop: Stop,
        instructions: Vec<CoreCount>,
    }
    PauseResult {
        time: Dec,
        /// A run was cut short by this request.
        interrupted: bool,
    }
    ObserveResult { time: Dec, observations: Vec<Observed>, }
    Channel { endpoint: String, channel: u32, }
    CaptureResult { time: Dec, channels: Vec<Channel>, }
    EdgeResult {
        edges: Vec<Edge>,
        /// Cursor for the next request.
        next: Dec,
        /// Edges that were dropped before they could be read.
        lost: Dec,
        /// More edges of the window are ready.
        more: bool,
    }
    CanResult {
        frames: Vec<CanFrame>,
        next: Dec,
        /// Frames that were dropped before they could be read.
        lost: Dec,
    }
    SnapshotResult {
        time: Dec,
        size: Dec,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<Base64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kept: Option<String>,
    }
    CoverageResult {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instructions: Option<Vec<InstructionCount>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        registers: Option<Vec<RegisterCount>>,
    }
    TraceResult {
        events: Vec<TraceEvent>,
        next: Dec,
        /// Events that were dropped before they could be read.
        lost: Dec,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Instructions,
    Registers,
}

/// One list drives parsing, the advertised operations and the JSON Schema.
macro_rules! operations {
    ($($name:literal $v:ident($p:ty) -> $r:ty;)*) => {
        /// Names of all operations.
        pub const OPERATIONS: &[&str] = &[$($name),*];

        #[derive(Clone, Debug)]
        pub(crate) enum Request { $($v($p)),* }

        impl Request {
            pub(crate) fn parse(op: &str, params: Option<&RawValue>) -> Result<Self, Failure> {
                let text = params.map_or("{}", RawValue::get);
                // serde would also take an array of the members in order.
                if !text.starts_with('{') {
                    return Err(Failure::params("'params' is not an object"));
                }
                match op {
                    $($name => serde_json::from_str::<$p>(text)
                        .map(Request::$v)
                        .map_err(|e| Failure::params(e.to_string())),)*
                    _ => Err(Failure::new(
                        ErrorCode::UnknownOperation,
                        format!("no operation '{op}'"),
                    )),
                }
            }
        }

        /// Name, parameter schema and result schema of every operation.
        #[cfg(test)]
        pub(crate) fn schemas(
            g: &mut schemars::SchemaGenerator,
        ) -> Vec<(&'static str, schemars::Schema, schemars::Schema)> {
            vec![$(($name, g.subschema_for::<$p>(), g.subschema_for::<$r>())),*]
        }
    };
}

operations! {
    "HELLO" Hello(Hello) -> HelloResult;
    "CONFIGURE" Configure(Configure) -> Done;
    "LOAD" Load(Load) -> Done;
    "LIMITS" Limits(Empty) -> LimitsResult;
    "DESCRIBE" Describe(Empty) -> DescribeResult;
    "READY" Ready(Empty) -> ReadyResult;
    "RESET" Reset(Reset) -> Done;
    "CONNECT" Connect(Connect) -> Done;
    "DISCONNECT" Disconnect(Disconnect) -> Done;
    "DRIVE" Drive(DriveOne) -> Done;
    "RELEASE" Release(Release) -> Done;
    "WAVE" Wave(Wave) -> Done;
    "FAULT" Fault(FaultOne) -> Done;
    "STEP" Step(Step) -> RunResult;
    "RUN_UNTIL" RunUntil(RunUntil) -> RunResult;
    "PAUSE" Pause(Empty) -> PauseResult;
    "OBSERVE" Observe(Endpoints) -> ObserveResult;
    "CAPTURE" Capture(Endpoints) -> CaptureResult;
    "EDGE_BATCH" EdgeBatch(EdgeQuery) -> EdgeResult;
    "CAN_SEND" CanSend(CanSend) -> Done;
    "CAN_RECEIVE" CanReceive(CanQuery) -> CanResult;
    "SNAPSHOT" Snapshot(Snapshot) -> SnapshotResult;
    "RESTORE" Restore(Restore) -> Done;
    "COVERAGE" Coverage(CoverageQuery) -> CoverageResult;
    "TRACE_SELECT" TraceSelect(TraceSelect) -> Done;
    "TRACE" Trace(TraceQuery) -> TraceResult;
}
