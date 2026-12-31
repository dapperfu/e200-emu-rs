use crate::wire::Dec;
use serde::{Deserialize, Serialize};
use sim_mcu::control::ControlError;

/// Machine-readable error codes.
///
/// Reference: Req: SIL-018, SIL-025, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// Not UTF-8, or not one JSON value.
    Malformed,
    /// JSON, but not a request envelope.
    InvalidRequest,
    /// A line or a reply is longer than the limit.
    TooLarge,
    UnsupportedVersion,
    /// HELLO has to come first.
    HelloRequired,
    UnknownOperation,
    InvalidParams,
    /// The operation is not possible in the current state.
    InvalidState,
    UnknownName,
    /// The time is before the current virtual time.
    TimeInPast,
    /// A count is above a protocol or simulation limit.
    LimitExceeded,
    /// Strict mode forbids it.
    Strict,
    /// The simulator or this server does not provide it.
    Unavailable,
    SnapshotRejected,
    /// Another client controls the simulation.
    Busy,
    /// A fault in the simulator.
    Internal,
}

/// The `error` member of a reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Failure {
    pub code: ErrorCode,
    pub message: String,
    /// Actions that took effect before the error. Absent when nothing changed (SIL-026).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed: Option<Dec>,
    /// Virtual time reached, when a run failed after it had advanced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<Dec>,
}

impl Failure {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Failure {
            code,
            message: message.into(),
            committed: None,
            time: None,
        }
    }
    pub(crate) fn params(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidParams, message)
    }
    pub(crate) fn limit(what: &str, value: usize, max: usize) -> Self {
        Self::new(
            ErrorCode::LimitExceeded,
            format!("{what}: {value} is above the limit of {max}"),
        )
    }
}

impl From<ControlError> for Failure {
    fn from(e: ControlError) -> Self {
        let code = match e {
            ControlError::State { .. } => ErrorCode::InvalidState,
            ControlError::UnknownName { .. } => ErrorCode::UnknownName,
            ControlError::Invalid { .. } => ErrorCode::InvalidParams,
            ControlError::Strict { .. } => ErrorCode::Strict,
            ControlError::Unsupported { .. } => ErrorCode::Unavailable,
            ControlError::Snapshot { .. } => ErrorCode::SnapshotRejected,
        };
        Failure::new(code, e.to_string())
    }
}
