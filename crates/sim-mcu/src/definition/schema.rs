//! The file format of a device definition, version 1. See `docs/definitions.html`.

use serde::Deserialize;
use std::collections::BTreeMap;

/// The schema version that this crate reads.
pub const SCHEMA: u32 = 1;

/// Core profiles that a device may name. Each is a file in `definitions/cores`.
pub const CORE_PROFILES: [&str; 4] = ["e200z4251n3", "e200z424", "e200z4204n3", "e200z210n3"];

/// Peripheral models that a device may name. `unmodeled` marks a block that exists in
/// silicon and has no model, so that an access is reported by name.
pub const MODELS: [&str; 46] = [
    "siul2",
    "intc",
    "mc_me",
    "mc_cgm",
    "mc_rgm",
    "mc_pcu",
    "plldig",
    "xosc",
    "ircosc",
    "cmu",
    "pit",
    "stm",
    "swt",
    "sema4",
    "sscm",
    "pflash",
    "c55fmc",
    "pram",
    "memu",
    "fccu",
    "wkpu",
    "pmc",
    "pmcdig",
    "pcm",
    "eim",
    "xbic",
    "aips",
    "xbar",
    "smpu",
    "crc",
    "flexpwm",
    "etimer",
    "adc",
    "ctu",
    "bctu",
    "emios",
    "sgen",
    "flexcan",
    "linflexd",
    "dspi",
    "i2c",
    "edma",
    "dmamux",
    "enet",
    "rccu",
    "unmodeled",
];

/// The device file.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceFile {
    pub schema: u32,
    pub name: String,
    pub revision: String,
    /// Manual citation for each section of the file, by section name.
    pub source: BTreeMap<String, String>,
    /// What the references do not give. Each line is one gap.
    #[serde(default)]
    pub missing: Vec<String>,
    pub core: Vec<Core>,
    pub boot: Boot,
    pub memory: Vec<Memory>,
    #[serde(default)]
    pub flash_block: Vec<FlashBlock>,
    pub reset_domain: Vec<ResetDomain>,
    pub clock: ClockTree,
    /// Values around the device that a configuration may set.
    #[serde(default)]
    pub environment: Vec<Environment>,
    pub peripheral: Vec<Peripheral>,
    #[serde(default)]
    pub route: Vec<Route>,
    /// What each fault input of the FCCU stands for, such as `NCF0`.
    #[serde(default)]
    pub fault: BTreeMap<String, String>,
    /// Signals with a package pin and no MSCR.
    #[serde(default)]
    pub dedicated: Vec<Dedicated>,
}

/// The pad file that belongs to a device file.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PadFile {
    pub schema: u32,
    pub device: String,
    pub source: BTreeMap<String, String>,
    #[serde(default)]
    pub missing: Vec<String>,
    pub pad: Vec<Pad>,
    pub input: Vec<InputMux>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Core {
    pub id: u8,
    pub name: String,
    pub profile: String,
    /// False for a lockstep checker, which runs no program of its own.
    pub programmable: bool,
    /// The core that runs first after reset.
    #[serde(default)]
    pub boot: bool,
    /// The core that this checker follows.
    #[serde(default)]
    pub lockstep_of: Option<u8>,
    pub clock: String,
    /// Where the reset program counter comes from.
    pub reset: CoreReset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CoreReset {
    /// The device leaves reset with this core running the boot ROM or boot flash.
    BootCode,
    /// The core stays stopped until boot code or firmware starts it through MC_ME.
    Held,
    /// The core follows its lockstep partner.
    Lockstep,
}

/// The search for a boot header.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Boot {
    /// Entry address of the boot code, when the manual gives it.
    #[serde(default)]
    pub entry: Option<u32>,
    /// Header addresses in search order.
    pub locations: Vec<u32>,
    /// Locations that are skipped when the HSM is enabled.
    #[serde(default)]
    pub skipped_with_hsm: Vec<u32>,
    /// A header is valid when `header & mask == value`, on the 32-bit word at offset 0.
    pub mask: u32,
    pub value: u32,
    /// Mask of the VLE flag in the header word, when the format has one.
    #[serde(default)]
    pub vle_mask: Option<u32>,
    pub vector: Vec<BootVector>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootVector {
    pub core: u8,
    /// Offset of the start address from the header.
    pub offset: u32,
    /// Bit of the header word that enables the core. Absent when the core always starts.
    #[serde(default)]
    pub enable_mask: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MemoryKind {
    Flash,
    DataFlash,
    Utest,
    Sram,
    /// Data memory that belongs to a core.
    LocalData,
    /// Boot code in ROM or in flash that firmware does not program.
    BootCode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Retention {
    /// Contents survive loss of power.
    NonVolatile,
    /// Contents survive every reset except a power-on reset, unless a self-test ran.
    Powered,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Memory {
    pub name: String,
    pub base: u32,
    pub size: u32,
    pub kind: MemoryKind,
    /// The controller whose registers set the wait states.
    #[serde(default)]
    pub wait_states: Option<WaitStates>,
    /// Absent when the manual does not state it.
    #[serde(default)]
    pub retention: Option<Retention>,
    /// The region that this one shows at another address.
    #[serde(default)]
    pub mirror_of: Option<String>,
    /// Core that owns a local memory.
    #[serde(default)]
    pub core: Option<u8>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaitStates {
    pub module: String,
    pub register: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlashBlock {
    pub memory: String,
    pub base: u32,
    pub size: u32,
    /// Read-while-write partition.
    pub partition: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResetCause {
    PowerOn,
    Destructive,
    FunctionalLong,
    FunctionalShort,
    ExternalLong,
    ExternalShort,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResetDomain {
    pub name: String,
    pub cleared_by: Vec<ResetCause>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockTree {
    #[serde(default)]
    pub source: Vec<ClockSource>,
    #[serde(default)]
    pub pll: Vec<ClockPll>,
    #[serde(default)]
    pub selector: Vec<ClockSelector>,
    #[serde(default)]
    pub divider: Vec<ClockDivider>,
}

/// An oscillator or a clock that enters at a pin.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockSource {
    pub name: String,
    /// Nominal frequency. Absent when the board sets it.
    #[serde(default)]
    pub hz: Option<u32>,
    /// The peripheral that controls the oscillator.
    #[serde(default)]
    pub module: Option<String>,
    /// Lowest and highest crystal, both included. Absent when a configuration cannot set one.
    #[serde(default)]
    pub crystal_hz: Option<[u32; 2]>,
    #[serde(default)]
    pub source: Option<String>,
}

/// Purpose: Declare one value around the device that a model uses and a configuration may set.
/// Constraints: A value without documented limits stays out, so that no run leaves them unnoticed.
/// Reference: Req: CFG-002, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    pub name: String,
    /// Lowest and highest value in microvolts, both included.
    pub range_uv: [i64; 2],
    pub source: String,
}

/// One output of a PLL. The `plldig` model computes the frequency.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockPll {
    pub name: String,
    pub input: String,
    pub module: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockSelector {
    pub name: String,
    /// Absent when the mode logic, and not a register field of its own, selects.
    #[serde(default)]
    pub control: Option<RegisterField>,
    pub input: Vec<SelectorInput>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectorInput {
    pub value: u8,
    pub clock: String,
}

/// A divider. With `control` the divisor is the field plus one. With `fixed` it is constant.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockDivider {
    pub name: String,
    pub input: String,
    #[serde(default)]
    pub control: Option<RegisterField>,
    #[serde(default)]
    pub fixed: Option<u32>,
}

/// A register field. Bits use the numbering of the manuals: bit 0 is the most significant.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterField {
    pub module: String,
    pub offset: u32,
    pub first_bit: u8,
    pub last_bit: u8,
}

impl RegisterField {
    /// Extract the field from a register value.
    pub fn get(&self, register: u32) -> u32 {
        let width = u32::from(self.last_bit.saturating_sub(self.first_bit)) + 1;
        let shift = 31u32.saturating_sub(u32::from(self.last_bit));
        (register >> shift) & (u32::MAX >> (32 - width.min(32)))
    }
}

/// One instance of a block.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Peripheral {
    pub name: String,
    pub model: String,
    /// Address that register offsets count from. Absent when the block has no registers.
    #[serde(default)]
    pub base: Option<u32>,
    /// Bytes that the block decodes, from `base + window`.
    #[serde(default)]
    pub size: u32,
    /// First decoded offset, for blocks that share an address slot.
    #[serde(default)]
    pub window: u32,
    /// Peripheral control number: MC_ME_PCTLn.
    #[serde(default)]
    pub pctl: Option<u8>,
    /// True when the block has register protection.
    #[serde(default)]
    pub reg_prot: bool,
    /// Name of a reset domain.
    #[serde(default)]
    pub reset: Option<String>,
    /// Clock input of the model to node of the clock tree.
    #[serde(default)]
    pub clock: BTreeMap<String, String>,
    /// Clock input without a node to the reason and its source. A block that is not on this
    /// list needs every clock input of its model.
    #[serde(default)]
    pub no_clock: BTreeMap<String, String>,
    /// Interrupt line to INTC vector number.
    #[serde(default)]
    pub irq: BTreeMap<String, u16>,
    #[serde(default)]
    pub dma: Vec<DmaRequest>,
    #[serde(default)]
    pub param: BTreeMap<String, Param>,
    /// Citation, when it differs from the one for the section.
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

impl Peripheral {
    /// First address that the block decodes.
    pub fn start(&self) -> Option<u32> {
        self.base.map(|b| b.wrapping_add(self.window))
    }

    /// An integer instance parameter.
    pub fn int(&self, name: &str) -> Option<u32> {
        match self.param.get(name) {
            Some(Param::Int(v)) => Some(*v),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Param {
    Bool(bool),
    Int(u32),
    Text(String),
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DmaRequest {
    pub signal: String,
    /// The DMAMUX instance.
    pub mux: String,
    /// The value for CHCFG[SOURCE].
    pub slot: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signal {
    pub module: String,
    pub signal: String,
}

/// A connection between two blocks inside the device.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub from: Signal,
    pub to: Signal,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dedicated {
    pub name: String,
    pub role: String,
    /// False when an external signal must not drive the pin.
    pub drivable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PadKind {
    /// Digital input and output.
    Io,
    /// Input only: analog or digital input without an output driver.
    Input,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Pull {
    #[default]
    None,
    Up,
    Down,
}

/// Pad configuration out of reset. An absent flag is 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PadReset {
    /// Slew rate or drive strength field.
    pub slew: u8,
    pub obe: bool,
    pub ode: bool,
    pub smc: bool,
    pub apc: bool,
    pub ibe: bool,
    pub hys: bool,
    pub pull: Pull,
    pub sss: u8,
}

impl PadReset {
    /// The reset value of the MSCR register.
    ///
    /// Reference: MPC5744P RM Rev. 6 section 16.2.11, MPC5748G RM Rev. 7.1 section 15.2.11.
    pub fn mscr(&self) -> u32 {
        let bit = |on: bool, n: u32| u32::from(on) << (31 - n);
        (u32::from(self.slew & 3) << 28)
            | bit(self.obe, 6)
            | bit(self.ode, 7)
            | bit(self.smc, 8)
            | bit(self.apc, 9)
            | bit(self.ibe, 12)
            | bit(self.hys, 13)
            | bit(self.pull == Pull::Up, 14)
            | bit(self.pull != Pull::None, 15)
            | u32::from(self.sss)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pad {
    /// Port name without brackets, for example `PA0`.
    pub name: String,
    pub mscr: u16,
    pub kind: PadKind,
    /// Pad cell type, when the manual gives one.
    #[serde(default)]
    pub cell: Option<String>,
    /// Supply rail of the pad, when the manual gives one.
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub reset: PadReset,
    /// Outputs by MSCR[SSS]. SSS 0 is GPIO on an `io` pad and is not listed.
    #[serde(default)]
    pub out: Vec<PadOutput>,
    #[serde(default)]
    pub analog: Vec<AnalogInput>,
    /// Inputs that reach a block without an IMCR.
    #[serde(default)]
    pub direct: Vec<Signal>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PadOutput {
    pub sss: u8,
    pub module: String,
    pub signal: String,
    /// True when this setting of the output field selects an input of the block.
    #[serde(default)]
    pub input: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnalogInput {
    pub module: String,
    pub signal: String,
    /// Channel number in the converter. Absent when the function is not an ADC channel.
    #[serde(default)]
    pub channel: Option<u16>,
    /// Last channel, when an external multiplexer gives the pad a range of channels.
    #[serde(default)]
    pub last_channel: Option<u16>,
}

/// One input multiplexer: the IMCR of a block input.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputMux {
    pub imcr: u16,
    pub module: String,
    pub signal: String,
    pub select: Vec<InputSelect>,
}

/// One setting of IMCR[SSS]. Exactly one of the three sources is present.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputSelect {
    pub sss: u8,
    #[serde(default)]
    pub pad: Option<String>,
    #[serde(default)]
    pub level: Option<Level>,
    #[serde(default)]
    pub from: Option<Signal>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Level {
    Low,
    High,
    /// The manual says that the input is disabled and gives no level.
    Disabled,
}
