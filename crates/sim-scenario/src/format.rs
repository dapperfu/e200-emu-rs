//! The scenario file as types. `docs/scenarios.html` gives the meaning of each field.
//!
//! Purpose: Describe a test without a script.
//! Reference: Req: SCN-001, SCN-002, SCN-003, SCN-004, SCN-005, CFG-002, CFG-003, CFG-004, CFG-005, plans/20261230_215228_e200-sim-parallel-build.md

use crate::units::{Frequency, Percent, Time, Tolerance, Volts};
use serde::Deserialize;
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_saphyr::Spanned;
use sim_trace::EdgeKind;
use std::collections::BTreeMap;
use std::fmt;

/// The version of the format that this crate reads.
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub schema: u32,
    pub name: String,
    pub description: Option<String>,
    pub devices: BTreeMap<String, Device>,
    pub duration: Time,
    pub timing: Option<Timing>,
    pub strict: Option<bool>,
    pub limits: Option<Limits>,
    #[serde(default)]
    pub allow_unmodeled: Vec<AddressRange>,
    #[serde(default)]
    pub nets: BTreeMap<String, Net>,
    #[serde(default)]
    pub components: BTreeMap<String, Component>,
    #[serde(default)]
    pub stimuli: Vec<Spanned<Stimulus>>,
    #[serde(default)]
    pub capture: Vec<String>,
    #[serde(default)]
    pub assertions: Vec<Spanned<Assertion>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Timing {
    Functional,
    InstructionTimed,
    CycleAccurate,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub device: String,
    pub revision: String,
    pub package: Option<String>,
    pub board: Option<String>,
    #[serde(default)]
    pub jumpers: BTreeMap<String, Vec<String>>,
    /// Whether SWT_0 runs after a reset. Default true.
    pub watchdog: Option<bool>,
    /// Crystals other than those of the board, by clock source.
    #[serde(default)]
    pub crystals: BTreeMap<String, Frequency>,
    /// Voltages around the device other than those of the board, by name.
    #[serde(default)]
    pub environment: BTreeMap<String, Volts>,
    /// What the checker core does. Default `off`.
    pub lockstep: Option<Lockstep>,
    /// Core clock cycles between core 0 and its checker. Default 2.
    pub lockstep_delay: Option<u32>,
    pub firmware: Firmware,
    pub boot: Option<Boot>,
}

/// Reference: Req: MCU-034, plans/20261231_155226_lockstep-and-fault-injection.md
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lockstep {
    Off,
    On,
    Disabled,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Firmware {
    pub path: String,
    pub sha256: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Boot {
    BootHeader,
    Entry,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub instructions: Option<u64>,
    pub queued_events: Option<u32>,
    pub captured_edges: Option<u32>,
    pub guest_memory: Option<u64>,
}

/// Both addresses are included.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddressRange {
    pub first: u32,
    pub last: u32,
    pub reason: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Net {
    pub connect: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Component {
    Switch(Switch),
    Potentiometer(Potentiometer),
    Pull(Pull),
    Source(Source),
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Switch {
    pub signal: String,
    pub closes_to: Digital,
    pub pull: Option<Digital>,
    pub ohms: Option<u32>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Potentiometer {
    pub signal: String,
    pub low: Volts,
    pub high: Volts,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pull {
    pub signal: String,
    pub to: Digital,
    pub ohms: Option<u32>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub signal: String,
    pub voltage: Volts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Digital {
    Low,
    High,
}

/// Types that a map gives as plain fields and exactly one key that names the variant.
///
/// Purpose: Keep `at` and `id` next to the action without losing the line of an error, as
/// `serde(flatten)` would.
macro_rules! tagged {
    (
        $outer:ident { $($field:ident: $fty:ty = $missing:expr,)* }
        $inner:ident { $($key:literal => $variant:ident($vty:ty),)* }
    ) => {
        #[derive(Clone, Debug)]
        pub struct $outer {
            $(pub $field: $fty,)*
            pub kind: $inner,
        }
        #[derive(Clone, Debug)]
        pub enum $inner {
            $($variant($vty),)*
        }
        impl $inner {
            pub const NAMES: &'static [&'static str] = &[$($key),*];
            pub fn name(&self) -> &'static str {
                match self {
                    $($inner::$variant(_) => $key,)*
                }
            }
        }
        impl<'de> Deserialize<'de> for $outer {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                const FIELDS: &[&str] = &[$(stringify!($field),)* $($key),*];
                struct V;
                impl<'de> Visitor<'de> for V {
                    type Value = $outer;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        write!(f, "a map with one of the keys {}", $inner::NAMES.join(", "))
                    }
                    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<$outer, A::Error> {
                        $(let mut $field: Option<$fty> = $missing;)*
                        let mut kind = None;
                        while let Some(key) = map.next_key::<String>()? {
                            let new = match key.as_str() {
                                $(stringify!($field) => {
                                    $field = Some(map.next_value()?);
                                    continue;
                                })*
                                $($key => $inner::$variant(map.next_value()?),)*
                                _ => return Err(de::Error::unknown_field(&key, FIELDS)),
                            };
                            if let Some(old) = kind.replace(new) {
                                let old: $inner = old;
                                let text = format!("`{key}` cannot stand next to `{}`", old.name());
                                return Err(de::Error::custom(text));
                            }
                        }
                        let missing = || {
                            let names = $inner::NAMES.join(", ");
                            de::Error::custom(format!("one of these keys is missing: {names}"))
                        };
                        Ok($outer {
                            $($field: $field.ok_or_else(|| {
                                de::Error::missing_field(stringify!($field))
                            })?,)*
                            kind: kind.ok_or_else(missing)?,
                        })
                    }
                }
                d.deserialize_struct(stringify!($outer), FIELDS, V)
            }
        }
    };
}

tagged! {
    Stimulus { id: Option<String> = Some(None), at: Time = None, }
    StimulusKind {
        "drive" => Drive(DriveTo),
        "release" => Release(Release),
        "periodic" => Periodic(Periodic),
        "waveform" => Waveform(Waveform),
        "press" => Press(Press),
        "open" => Open(Open),
        "turn" => Turn(Turn),
        "can" => Can(CanStimulus),
        "fault" => Fault(Fault),
    }
}

tagged! {
    Fault { until: Option<Time> = Some(None), }
    FaultKind {
        "disconnect" => Disconnect(String),
        "short" => Short([String; 2]),
        "stuck_high" => StuckHigh(String),
        "stuck_low" => StuckLow(String),
        "memory_cell" => MemoryCell(MemoryCell),
        "core" => Core(CoreFault),
    }
}

tagged! {
    Assertion { id: String = None, requirements: Vec<String> = Some(vec![]), }
    Check {
        "level_at" => LevelAt(LevelAt),
        "level_throughout" => LevelThroughout(LevelThroughout),
        "edge_count" => EdgeCount(EdgeCount),
        "edge_order" => EdgeOrder(EdgeOrder),
        "no_edge" => NoEdge(NoEdge),
        "pulse_width" => PulseWidth(PulseWidth),
        "period" => Period(Period),
        "frequency" => Frequency(FrequencyCheck),
        "duty" => Duty(Duty),
        "response" => Response(Response),
        "never_together" => NeverTogether(NeverTogether),
        "can_frames" => CanFrames(CanFrames),
        "uart_text" => UartText(UartText),
        "resets" => Resets(Resets),
        "core_fault" => CoreFault(CoreFaultCheck),
    }
}

/// What a driver puts on a signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value {
    Digital(Digital),
    /// An active driver whose level is not known.
    Unknown,
    Released,
    Voltage(Volts),
}

/// What an assertion wants to see. Unknown is not a value one can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect {
    Digital(Digital),
    HighZ,
    Voltage(Volts),
    /// An LED of a board is lit or dark. The planner fills in the level that lights it.
    Led {
        lit: bool,
        by: Option<Digital>,
    },
}

impl std::str::FromStr for Value {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        Ok(match text {
            "low" => Value::Digital(Digital::Low),
            "high" => Value::Digital(Digital::High),
            "unknown" => Value::Unknown,
            "release" => Value::Released,
            _ => Value::Voltage(
                text.parse()
                    .map_err(|e| format!("{e}. Other values are low, high, unknown and release"))?,
            ),
        })
    }
}

impl std::str::FromStr for Expect {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        Ok(match text {
            "low" => Expect::Digital(Digital::Low),
            "high" => Expect::Digital(Digital::High),
            "high-z" => Expect::HighZ,
            "lit" | "dark" => Expect::Led {
                lit: text == "lit",
                by: None,
            },
            _ => {
                Expect::Voltage(text.parse().map_err(|e| {
                    format!("{e}. Other values are low, high, high-z, lit and dark")
                })?)
            }
        })
    }
}

macro_rules! from_text {
    ($($name:ident),*) => {$(
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                String::deserialize(d)?.parse().map_err(de::Error::custom)
            }
        }
    )*};
}
from_text!(Value, Expect, HexBytes);

/// Bytes written as hexadecimal digits, with optional blanks between bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HexBytes(pub Vec<u8>);

impl std::str::FromStr for HexBytes {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        let bad = || format!("`{text}` is not pairs of hexadecimal digits");
        let mut out = vec![];
        for group in text.split_ascii_whitespace() {
            let digits: Option<Vec<_>> = group.chars().map(|c| c.to_digit(16)).collect();
            let (pairs, rest) = digits.as_deref().ok_or_else(bad)?.as_chunks::<2>();
            if !rest.is_empty() {
                return Err(bad());
            }
            out.extend(pairs.iter().map(|[a, b]| (a << 4 | b) as u8));
        }
        Ok(HexBytes(out))
    }
}

/// A faulty memory cell. It is no way to write memory (SAFE-001).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryCell {
    pub device: String,
    /// Any address of the doubleword.
    pub address: u32,
    /// 1, which the ECC corrects, or 2, which it detects.
    pub wrong_bits: u8,
}

/// Wrong bits inside core 0 or its checker. It is no debugger write.
///
/// Reference: Req: SCN-023, SAFE-012, plans/20261231_155226_lockstep-and-fault-injection.md
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreFault {
    pub device: String,
    pub core: Side,
    /// A register such as `r3`, or `address`, `write_data` or `read_data` of the next access.
    pub target: String,
    pub mask: u64,
    #[serde(default)]
    pub mode: FaultMode,
    /// Wait for so many more instructions of core 0.
    pub after_instructions: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Main,
    Checker,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaultMode {
    #[default]
    Flip,
    StuckHigh,
    StuckLow,
}

/// What must have become of a core fault at the end of the run.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreFaultCheck {
    /// The `id` of its stimulus.
    pub fault: String,
    pub outcome: FaultOutcome,
    /// Longest time from the first wrong bit to its detection.
    pub within: Option<Time>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaultOutcome {
    Detected,
    NoEffect,
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DriveStrength {
    Strong,
    /// A resistor outside the chip.
    Resistor,
    /// The pull inside a pad.
    Weak,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriveTo {
    pub signal: String,
    pub value: Value,
    pub strength: Option<DriveStrength>,
    pub source: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub signal: String,
    pub source: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Periodic {
    pub signal: String,
    pub period: Time,
    /// Length of the high part, which comes first.
    pub high: Time,
    pub count: Option<u32>,
    pub source: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Waveform {
    pub signal: String,
    pub points: Vec<WavePoint>,
    pub repeat: Option<Repeat>,
    pub source: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WavePoint {
    pub after: Time,
    pub value: Value,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repeat {
    pub period: Time,
    pub count: Option<u32>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Press {
    pub part: String,
    #[serde(rename = "for")]
    pub hold: Option<Time>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Open {
    pub part: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Turn {
    pub part: String,
    pub to: Percent,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanStimulus {
    pub network: String,
    pub id: u32,
    pub extended: Option<bool>,
    pub fd: Option<bool>,
    /// Bit rate switch and error state indicator of a CAN FD frame.
    pub brs: Option<bool>,
    pub esi: Option<bool>,
    pub remote: Option<bool>,
    #[serde(default)]
    pub data: HexBytes,
    pub repeat: Option<Repeat>,
}

/// A measured interval: closed at the start and open at the end, unless `include_end` is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    pub from: Time,
    pub to: Time,
    pub include_end: bool,
}

impl<'de> Deserialize<'de> for Interval {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields, rename = "Interval")]
        struct Long {
            from: Time,
            to: Time,
            #[serde(default)]
            include_end: bool,
        }
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Interval;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("[start, end] or a map with from, to and include_end")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Interval, A::Error> {
                let short = |n| de::Error::invalid_length(n, &"a start and an end");
                let from = seq.next_element()?.ok_or_else(|| short(0))?;
                let to = seq.next_element()?.ok_or_else(|| short(1))?;
                if seq.next_element::<Time>()?.is_some() {
                    return Err(short(3));
                }
                Ok(Interval {
                    from,
                    to,
                    include_end: false,
                })
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Interval, A::Error> {
                let long = Long::deserialize(de::value::MapAccessDeserializer::new(map))?;
                Ok(Interval {
                    from: long.from,
                    to: long.to,
                    include_end: long.include_end,
                })
            }
        }
        d.deserialize_any(V)
    }
}

impl fmt::Display for Interval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let close = if self.include_end { ']' } else { ')' };
        write!(f, "[{}, {}{close}", self.from, self.to)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LevelAt {
    pub signal: String,
    pub at: Time,
    pub equals: Expect,
    pub tolerance: Option<Tolerance<Volts>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LevelThroughout {
    pub signal: String,
    pub between: Interval,
    pub equals: Expect,
    pub tolerance: Option<Tolerance<Volts>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resets {
    pub device: String,
    /// A part of the cause. Without it all resets count.
    pub cause: Option<String>,
    pub count: Count,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EdgeCount {
    pub signal: String,
    pub between: Interval,
    pub edge: EdgeKind,
    pub count: Count,
}

/// An exact number, or a range with both ends included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Count {
    pub min: u64,
    pub max: Option<u64>,
}

impl<'de> Deserialize<'de> for Count {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields, rename = "Count")]
        struct Range {
            min: Option<u64>,
            max: Option<u64>,
        }
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Count;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a number or a map with min and max")
            }
            fn visit_u64<E: de::Error>(self, n: u64) -> Result<Count, E> {
                Ok(Count {
                    min: n,
                    max: Some(n),
                })
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Count, A::Error> {
                let r = Range::deserialize(de::value::MapAccessDeserializer::new(map))?;
                if r.min.is_none() && r.max.is_none() {
                    return Err(de::Error::custom("give min, max or both"));
                }
                Ok(Count {
                    min: r.min.unwrap_or(0),
                    max: r.max,
                })
            }
        }
        d.deserialize_any(V)
    }
}

impl fmt::Display for Count {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.max {
            Some(max) if max == self.min => write!(f, "{max}"),
            Some(max) => write!(f, "{} to {max}", self.min),
            None => write!(f, "at least {}", self.min),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EdgeOf {
    pub signal: String,
    pub edge: EdgeKind,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EdgeOrder {
    pub between: Interval,
    pub order: Vec<EdgeOf>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoEdge {
    pub signal: String,
    pub between: Interval,
    pub edge: Option<EdgeKind>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PulseWidth {
    pub signal: String,
    pub between: Interval,
    pub level: Digital,
    pub equals: Time,
    pub tolerance: Tolerance<Time>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Period {
    pub signal: String,
    pub between: Interval,
    pub equals: Time,
    pub tolerance: Tolerance<Time>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrequencyCheck {
    pub signal: String,
    pub between: Interval,
    pub equals: Frequency,
    pub tolerance: Tolerance<Frequency>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Duty {
    pub signal: String,
    pub between: Interval,
    pub equals: Percent,
    /// Percentage points.
    pub tolerance: Percent,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub after: After,
    pub within: Time,
    pub not_before: Option<Time>,
    pub signal: String,
    pub becomes: Option<Expect>,
    pub edge: Option<EdgeKind>,
    pub stays_until: Option<Time>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum After {
    Stimulus(String),
    Time(Time),
    Edge(TriggerEdge),
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TriggerEdge {
    pub signal: String,
    pub edge: EdgeKind,
    pub between: Interval,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeverTogether {
    pub signals: Vec<String>,
    pub level: Digital,
    pub between: Interval,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanFrames {
    pub network: String,
    pub id: u32,
    pub extended: Option<bool>,
    /// Format and flags of CAN FD. Not compared unless given.
    pub fd: Option<bool>,
    pub brs: Option<bool>,
    pub esi: Option<bool>,
    pub data: Option<HexBytes>,
    /// Bits of `data` that are compared. All of them without a mask.
    pub mask: Option<HexBytes>,
    pub between: Interval,
    pub count: Option<Count>,
    pub period: Option<Time>,
    pub tolerance: Option<Tolerance<Time>>,
}

/// Data bits, parity and stop bits of a UART frame, named as usual.
///
/// A second stop bit needs no format of its own, because a receiver reads it as an idle line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum UartFormat {
    #[serde(rename = "8N1")]
    N8,
    #[serde(rename = "8E1")]
    E8,
    #[serde(rename = "8O1")]
    O8,
    #[serde(rename = "7E1")]
    E7,
    #[serde(rename = "7O1")]
    O7,
}

/// Purpose: Text that a UART sends on a pin.
/// Reference: Req: SCN-009, SCN-011, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UartText {
    pub signal: String,
    pub between: Interval,
    /// Bits per second.
    pub baud: u32,
    pub format: Option<UartFormat>,
    /// Patterns for whole lines, in the order in which they come.
    pub lines: Vec<String>,
}
