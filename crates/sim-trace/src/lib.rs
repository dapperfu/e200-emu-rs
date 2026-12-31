//! Recorded signals: waveform measurements, VCD, CSV and JSON Lines export, and evidence records.
#![forbid(unsafe_code)]

mod evidence;
mod export;
mod sha256;
mod vcd;
mod wave;

pub use evidence::{DeviceRecord, Evidence, FirmwareRecord, Setting};
pub use export::{to_csv, to_json_lines};
pub use sha256::{hex, sha256};
pub use vcd::to_vcd;
pub use wave::{Channel, Doubt, EdgeKind, Level, Point, Run, Span, State, Trace, Wave};
