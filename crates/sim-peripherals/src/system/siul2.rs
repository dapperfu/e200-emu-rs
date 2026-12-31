//! System Integration Unit Lite2 (SIUL2): pad configuration, input multiplexers, GPIO and
//! external interrupts.
//!
//! Sources: MPC5744P Reference Manual Rev. 6, 7.4.1 and chapter 16; MPC5748G Reference Manual,
//! chapter 15. The devices differ in the number of pads and input multiplexers, the signal
//! inversion bits and the identification registers.
//!
//! Ports: `Port(pad)` is the GPIO data output of a pad, low until the first `Effect::Output`,
//! and the pad level as input. `Port(EIRQ + n)` is the input of external interrupt `n`; the
//! device connects it to the pad that the signal table names. The device applies the pad
//! multiplexer: after each call it reads the changes with `take_pad_updates`.
//!
//! Interrupt line `v` combines the external interrupts `8v` to `8v + 7`. DMA line `n` belongs to
//! external interrupt `n`. Trigger source `ERROR_INPUT` is the flag of external interrupt 0, which
//! the MPC5744P uses as its error input pin. Trigger sink `OUTPUT_POWER_DOWN` follows the PDO state of the MC_ME.
use super::regs::*;
use crate::{
    Capability, CapabilityStatus::*, ClockInput, Ctx, DmaLine, Effect, Peripheral, Port, ResetKind,
    Token,
};
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;
use sim_nets::{Drive, Logic};
use std::collections::BTreeSet;

pub const EIRQ: u16 = 0x200;
pub const OUTPUT_POWER_DOWN: u16 = 0;
pub const ERROR_INPUT: u16 = 0;
/// Clock of the glitch filters.
pub const CLOCK_FILTER: ClockInput = ClockInput(0);

const DMA_LINES: usize = 4;
const IMCR_BASE: u32 = 0xA40;

#[derive(Clone, Debug)]
pub struct Siul2Config {
    pub midr1: u32,
    pub midr2: u32,
    pub pads: u32,
    /// 16-bit ports of PGPDO, PGPDI and MPGPDO.
    pub ports: u32,
    /// First IMCR number and count.
    pub inputs: (u32, u32),
    /// MSCR and IMCR have the INV bit.
    pub invert: bool,
    /// MSCR reset values that differ from `MSCR_RESET`, from the signal description.
    pub pad_resets: Vec<(u16, u32)>,
}

pub const MSCR_RESET: u32 = 0x0084_0000;

impl Siul2Config {
    /// MPC5744P, mask 1N15P. `bga` selects the 257MAPBGA identification.
    pub fn mpc5744p(bga: bool) -> Self {
        Siul2Config {
            midr1: if bga { 0x5744_4013 } else { 0x5744_3413 },
            midr2: 0x3900_5000,
            pads: 155,
            ports: 10,
            inputs: (32, 202),
            invert: true,
            pad_resets: Vec::new(),
        }
    }
    /// MPC5748G. `midr1` holds the package and mask, which the manual does not list.
    pub fn mpc5748g(midr1: u32) -> Self {
        Siul2Config {
            midr1: 0x5748_0000 | midr1 & 0x7CFF,
            midr2: 0x4200_4700,
            pads: 264,
            ports: 32,
            inputs: (0, 512),
            invert: false,
            pad_resets: Vec::new(),
        }
    }
}

/// Decoded MSCR.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PadConfig {
    /// SSS: 0 is the GPIO data output, other values are alternate functions.
    pub source: u8,
    pub invert: bool,
    /// OBE, and false while the outputs are powered down.
    pub output_enable: bool,
    pub open_drain: bool,
    pub input_enable: bool,
    pub hysteresis: bool,
    pub analog: bool,
    /// Pull-up is true, pull-down is false.
    pub pull: Option<bool>,
    /// SRC: bit 0 is full drive strength, bit 1 turns the slew rate control off.
    pub drive: u8,
}

/// Decoded IMCR.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputMux {
    pub source: u8,
    pub invert: bool,
}

/// A change that the device must apply to its pad multiplexers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PadUpdate {
    Pad { pad: u16, config: PadConfig },
    Input { imcr: u16, mux: InputMux },
}

/// One external interrupt input with its glitch filter.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct Eirq {
    raw: bool,
    /// Level that passed the counter, and the level at the edge detector two clocks later.
    counted: bool,
    level: bool,
    count_end: Option<u64>,
    output_at: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    /// Pad data, one bit per pad. Port `n` is `words[n]` with pad `16n` in the top bit.
    out: Vec<u16>,
    levels: Vec<u16>,
    eirq: Vec<Eirq>,
    clock: Edges,
    power_down: bool,
    /// Value store indexes of changed MSCR and IMCR registers.
    dirty: BTreeSet<usize>,
    irq: Lines,
    dma: Vec<bool>,
    out_signals: Signals,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len()
            && self.out.len() == n.out.len()
            && self.levels.len() == n.levels.len()
            && self.eirq.len() == n.eirq.len()
            && self.irq.len() == n.irq.len()
            && self.dma.len() == n.dma.len()
            && n.dirty.iter().all(|i| *i < n.regs.len())
    }
}

/// Reference: Req: MCU-011, PAD-005, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Siul2 {
    cfg: Siul2Config,
    map: Map,
    mscr: usize,
    imcr: usize,
    st: St,
}

const DISR: usize = 0;
const DIRER: usize = 1;
const DIRSR: usize = 2;
const IREER: usize = 3;
const IFEER: usize = 4;
const IFER: usize = 5;
const IFCPR: usize = 6;
const IFMCR: usize = 7;

const INV: u32 = 1 << 15;

impl Siul2 {
    pub fn new(cfg: Siul2Config) -> Self {
        let inv = if cfg.invert { INV } else { 0 };
        let all = u32::MAX;
        let words = cfg.pads.div_ceil(4);
        let map = Map::new(
            vec![
                Reg::w1c("DISR0", 0x10, 0, all),
                Reg::new("DIRER0", 0x18, 0, all),
                Reg::new("DIRSR0", 0x20, 0, all),
                Reg::new("IREER0", 0x28, 0, all),
                Reg::new("IFEER0", 0x30, 0, all),
                Reg::new("IFER0", 0x38, 0, all),
                Reg::new("IFCPR", 0xC0, 0, 0xF).widths(4),
                Reg::new("IFMCR", 0x40, 0, 0xF).array(32, 4).widths(4),
                Reg::new("MSCR", 0x240, MSCR_RESET, 0x33CF_000F | inv)
                    .array(cfg.pads, 4)
                    .write_widths(4),
                Reg::new("IMCR", IMCR_BASE + 4 * cfg.inputs.0, 0, 0xF | inv)
                    .array(cfg.inputs.1, 4)
                    .write_widths(4),
                Reg::ro("MIDR1", 4, cfg.midr1).widths(4),
                Reg::ro("MIDR2", 8, cfg.midr2).widths(4),
                Reg::new("GPDO", 0x1300, 0, 0x0101_0101).array(words, 4),
                Reg::ro("GPDI", 0x1500, 0).array(words, 4),
                Reg::new("PGPDO", 0x1700, 0, 0xFFFF)
                    .size(2)
                    .array(cfg.ports, 2),
                Reg::ro("PGPDI", 0x1740, 0).size(2).array(cfg.ports, 2),
                Reg::new("MPGPDO", 0x1780, 0, 0)
                    .array(cfg.ports, 4)
                    .widths(4),
            ],
            Reserved::Denied,
        );
        let ports = cfg.ports.max(cfg.pads.div_ceil(16)) as usize;
        let (mscr, imcr) = (map.slot("MSCR"), map.slot("IMCR"));
        let mut s = Siul2 {
            st: St {
                regs: Vec::new(),
                out: vec![0; ports],
                levels: vec![0; ports],
                eirq: vec![Eirq::default(); 32],
                clock: Edges::default(),
                power_down: false,
                dirty: BTreeSet::new(),
                irq: Lines::new(4),
                out_signals: Signals::default(),
                dma: vec![false; DMA_LINES],
            },
            map,
            mscr,
            imcr,
            cfg,
        };
        s.reset_registers();
        s
    }

    fn reset_registers(&mut self) {
        self.st.regs = self.map.reset_values();
        for i in 0..self.cfg.pad_resets.len() {
            let (pad, v) = self.cfg.pad_resets[i];
            self.put(self.mscr + usize::from(pad), v);
        }
        self.st.dirty = (self.mscr..self.mscr + self.cfg.pads as usize)
            .chain(self.imcr..self.imcr + self.cfg.inputs.1 as usize)
            .collect();
    }

    /// Present configuration of a pad.
    pub fn pad(&self, pad: u16) -> PadConfig {
        let slot = self.mscr + usize::from(pad);
        let v = if u32::from(pad) < self.cfg.pads {
            self.val(slot)
        } else {
            0
        };
        let bit = |n: u32| v >> n & 1 != 0;
        PadConfig {
            source: (v & 0xF) as u8,
            invert: bit(15),
            // SMC keeps the output on in SAFE mode.
            output_enable: bit(25) && (bit(23) || !self.st.power_down),
            open_drain: bit(24),
            input_enable: bit(19),
            hysteresis: bit(18),
            analog: bit(22),
            pull: bit(16).then(|| bit(17)),
            drive: (v >> 28 & 3) as u8,
        }
    }
    /// Present selection of input multiplexer register IMCR `n`.
    pub fn input_mux(&self, n: u16) -> InputMux {
        let v = u32::from(n)
            .checked_sub(self.cfg.inputs.0)
            .filter(|i| *i < self.cfg.inputs.1)
            .map_or(0, |i| self.val(self.imcr + i as usize));
        InputMux {
            source: (v & 0xF) as u8,
            invert: v & INV != 0,
        }
    }
    /// GPIO data output of a pad.
    pub fn output_level(&self, pad: u16) -> bool {
        bit_of(&self.st.out, usize::from(pad))
    }
    /// Pad and multiplexer changes since the last call, in register order. A reset reports all
    /// of them. After `load`, a device reads the present state with `pad` and `input_mux`.
    pub fn take_pad_updates(&mut self) -> Vec<PadUpdate> {
        std::mem::take(&mut self.st.dirty)
            .into_iter()
            .map(|slot| {
                if slot < self.imcr {
                    let pad = (slot - self.mscr) as u16;
                    PadUpdate::Pad {
                        pad,
                        config: self.pad(pad),
                    }
                } else {
                    let imcr = (slot - self.imcr) as u16 + self.cfg.inputs.0 as u16;
                    PadUpdate::Input {
                        imcr,
                        mux: self.input_mux(imcr),
                    }
                }
            })
            .collect()
    }

    fn set_port(&mut self, port: usize, value: u16, ctx: &mut Ctx) {
        let valid = (self.cfg.pads as usize).saturating_sub(16 * port).min(16);
        let value = value & !(0xFFFFu32 >> valid) as u16;
        let changed = self.st.out[port] ^ value;
        self.st.out[port] = value;
        for i in (0..16).filter(|i| changed >> (15 - i) & 1 != 0) {
            let level = value >> (15 - i) & 1 != 0;
            ctx.output(Port((16 * port + i) as u16), Drive::strong(level));
        }
    }
    /// A pad reads as low while its input buffer is off or its level is not known.
    fn pad_input(&self, pad: usize) -> bool {
        bit_of(&self.st.levels, pad)
            && pad < self.cfg.pads as usize
            && self.val(self.mscr + pad) >> 19 & 1 != 0
    }

    /// Filter clock number `n` from now, as an edge of the oscillator.
    fn filter_edge(&self, n: u64, ctx: &Ctx) -> u64 {
        let period = u64::from(self.val(IFCPR)) + 1;
        (self.st.clock.count(ctx.now()) / period + n) * period
    }
    fn update_eirq(&mut self, n: usize, ctx: &mut Ctx) {
        let max = u64::from(self.val(IFMCR + n));
        let now = self.st.clock.count(ctx.now());
        let mut e = self.st.eirq[n];
        if self.val(IFER) >> n & 1 == 0 || max < 3 {
            (e.count_end, e.output_at) = (None, None);
            e.counted = e.raw;
            self.change_level(n, &mut e);
        } else {
            if e.output_at.is_some_and(|t| now >= t) {
                e.output_at = None;
                self.change_level(n, &mut e);
            }
            if e.raw == e.counted {
                e.count_end = None;
            } else {
                match e.count_end {
                    None => e.count_end = Some(self.filter_edge(max, ctx)),
                    Some(t) if now >= t => {
                        e.count_end = None;
                        e.counted = e.raw;
                        e.output_at = Some(self.filter_edge(2, ctx));
                    }
                    Some(_) => {}
                }
            }
        }
        self.st.eirq[n] = e;
        for (k, edge) in [e.count_end, e.output_at].into_iter().enumerate() {
            let token = Token((32 * k + n) as u32);
            match edge.and_then(|t| self.st.clock.time(t)) {
                Some(at) => ctx.schedule(at, token),
                None => ctx.cancel(token),
            }
        }
        self.update_requests(ctx);
    }
    fn change_level(&mut self, n: usize, e: &mut Eirq) {
        if e.level != e.counted {
            e.level = e.counted;
            let enable = if e.level { IREER } else { IFEER };
            self.put(DISR, self.val(DISR) | self.val(enable) & 1 << n);
        }
    }
    /// Purpose: Bring the interrupt, DMA and fault outputs in line with the flags.
    /// Assumptions: The FCCU sees flag 0 itself, after the filter and the edge selection and
    /// before the interrupt enable. The manual names external interrupt 0 as the error input
    /// pin and does not say from which stage it is taken.
    /// Reference: MPC5744PRM Addendum Rev. 2, Table 2-22; MPC5744PRM Rev. 6, 16.3.4.2
    /// Reference: Req: MCU-011, MCU-031, plans/20261230_215228_e200-sim-parallel-build.md
    fn update_requests(&mut self, ctx: &mut Ctx) {
        let error = self.val(DISR) & 1 != 0;
        self.st.out_signals.set(ERROR_INPUT, error, ctx);
        let on = self.val(DISR) & self.val(DIRER);
        let (irq, dma) = (on & !self.val(DIRSR), on & self.val(DIRSR));
        for v in 0..4 {
            self.st.irq.set(v, irq >> (8 * v) & 0xFF != 0, ctx);
        }
        for n in 0..DMA_LINES {
            let asserted = dma >> n & 1 != 0;
            if self.st.dma[n] != asserted {
                self.st.dma[n] = asserted;
                ctx.push(Effect::DmaRequest {
                    line: DmaLine(n as u16),
                    asserted,
                });
            }
        }
    }
}

fn bit_of(ports: &[u16], pad: usize) -> bool {
    ports
        .get(pad / 16)
        .is_some_and(|w| w >> (15 - pad % 16) & 1 != 0)
}

impl Block for Siul2 {
    block_store!("SIUL2");

    fn view(&self, h: Hit) -> Option<u32> {
        let i = h.i as usize;
        let bytes = |level: &dyn Fn(usize) -> bool| {
            (0..4).fold(0, |v, k| v << 8 | u32::from(level(4 * i + k)))
        };
        Some(match h.reg.name {
            "GPDO" => bytes(&|pad| bit_of(&self.st.out, pad)),
            "GPDI" => bytes(&|pad| self.pad_input(pad)),
            "PGPDO" => u32::from(self.st.out[i]),
            "PGPDI" => (0..16).fold(0, |v, k| v << 1 | u32::from(self.pad_input(16 * i + k))),
            _ => self.val(h.slot),
        })
    }
    fn steady(&self, _: Hit) -> bool {
        true
    }
    fn get(&mut self, h: Hit, _ctx: &mut Ctx) -> Result<u32, Fault> {
        Ok(self.view(h).unwrap_or(0))
    }

    fn set(&mut self, h: Hit, data: u32, lanes: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let i = h.i as usize;
        match h.reg.name {
            "GPDO" => {
                let port = i / 4;
                let mut v = self.st.out[port];
                for k in (0..4).filter(|k| lanes >> (24 - 8 * k) & 1 != 0) {
                    let bit = 1 << (15 - 4 * (i % 4) - k);
                    v = v & !bit
                        | if data >> (24 - 8 * k) & 1 != 0 {
                            bit
                        } else {
                            0
                        };
                }
                self.set_port(port, v, ctx);
            }
            "PGPDO" => {
                let v = merge(&h.reg, u32::from(self.st.out[i]), data, lanes);
                self.set_port(i, v as u16, ctx);
            }
            "MPGPDO" => {
                let (mask, v) = ((data >> 16) as u16, data as u16);
                self.set_port(i, self.st.out[i] & !mask | v & mask, ctx);
            }
            name => {
                let (old, new) = self.store(h, data, lanes);
                match name {
                    "MSCR" | "IMCR" if old != new => {
                        self.st.dirty.insert(h.slot);
                    }
                    "IFER0" => (0..32).for_each(|n| self.update_eirq(n, ctx)),
                    "IFMCR" => self.update_eirq(i, ctx),
                    _ => self.update_requests(ctx),
                }
            }
        }
        Ok(())
    }
}

impl Peripheral for Siul2 {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        self.reset_registers();
        (0..self.st.out.len()).for_each(|p| self.set_port(p, 0, ctx));
        (0..32).for_each(|n| self.update_eirq(n, ctx));
    }

    fn input(&mut self, port: Port, level: Logic, ctx: &mut Ctx) {
        let (n, high) = (usize::from(port.0), level.known().unwrap_or(false));
        if let Some(line) = n.checked_sub(usize::from(EIRQ)) {
            if line < 32 {
                self.st.eirq[line].raw = high;
                self.update_eirq(line, ctx);
            }
        } else if let Some(w) = self.st.levels.get_mut(n / 16) {
            let bit = 1 << (15 - n % 16);
            *w = *w & !bit | if high { bit } else { 0 };
        }
    }
    fn event(&mut self, token: Token, ctx: &mut Ctx) {
        self.update_eirq(token.0 as usize % 32, ctx);
    }
    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        if input == CLOCK_FILTER {
            self.st.clock.set(ctx.now(), rate);
            for n in 0..32 {
                // The counters start again on the new clock.
                let e = &mut self.st.eirq[n];
                e.count_end = None;
                if e.output_at.take().is_some() {
                    e.counted = e.level;
                }
                self.update_eirq(n, ctx);
            }
        }
    }
    fn trigger(&mut self, sink: u16, level: bool, _ctx: &mut Ctx) {
        if sink == OUTPUT_POWER_DOWN && level != self.st.power_down {
            self.st.power_down = level;
            for slot in self.mscr..self.mscr + self.cfg.pads as usize {
                if self.val(slot) & 1 << 23 == 0 {
                    self.st.dirty.insert(slot);
                }
            }
        }
    }
    fn dma_done(&mut self, line: DmaLine, ctx: &mut Ctx) {
        if usize::from(line.0) < DMA_LINES {
            self.put(DISR, self.val(DISR) & !(1 << line.0));
            self.update_requests(ctx);
        }
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![
            cap("GPIO and pad configuration", Modeled, "RM 16.2"),
            cap(
                "external interrupts and glitch filters",
                Modeled,
                "RM 16.3.4",
            ),
            cap(
                "pad reset values",
                Partial,
                "Exceptions to 0x00840000 come from the device definition",
            ),
            cap(
                "MSCR fields per pad",
                Partial,
                "Every pad accepts all fields",
            ),
        ]
    }
}
