//! SAR ADC, MPC5744P Reference Manual Rev 6 chapter 36 and MPC5748G Reference Manual chapter 32.
//!
//! Conventions, where the manuals leave room:
//! - A conversion uses the input level at the end of its sampling phase. The result is
//!   `floor(input * 2^bits / VREF)`, limited to the code range, so code `k` covers inputs from
//!   `k` up to `k + 1` LSB. Offset, gain and noise errors are not modeled.
//! - An undriven input has no defined result. It raises `Effect::Unsupported` and converts to
//!   0. With presampling on, the result is the presample voltage, which the manuals document
//!   for an open input.
//! - Trigger processing takes 2 AD_clk, as in the manual's formula and examples. The text calls
//!   them bus clocks, which differs only when AD_clk is half the bus clock.
//! - Calibration takes `12 * samples * (TSAMP + 56)` AD_clk. The manual gives only about 12 ms
//!   for 512 samples at 40 MHz, which this matches. It always succeeds unless aborted.
//! - PWDN set during a conversion acts when that conversion ends and drops both chains.
use super::util::{
    Lines, Timebase, WAKE, bit, denied, earliest, load, save, unsupported, with_bit,
};
use crate::{
    Capability, CapabilityStatus, ClockInput, Ctx, DmaLine, Effect, IrqLine, Peripheral, Port,
    ResetKind, StateError, Token,
};
use e200_memory::{Access, BusError, Width};
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;

const CHANNELS: usize = 96;

/// The bus clock of the module.
pub const CLOCK: ClockInput = ClockInput(0);
/// Analog input of ADC channel `n`, including the internal channels (bandgap, TSENS, supplies),
/// which the device drives.
pub const fn channel(n: u16) -> Port {
    Port(n)
}
/// End of conversion and end of chain.
pub const IRQ_CONVERSION: IrqLine = IrqLine(0);
pub const IRQ_WATCHDOG: IrqLine = IrqLine(1);
/// Self-test errors, MPC5744P only. Never raised, because self-test is not modeled.
pub const IRQ_ERROR: IrqLine = IrqLine(2);
pub const DMA: DmaLine = DmaLine(0);
/// `trigger` sinks for the external start of a normal and an injected chain.
pub const TRIGGER_NORMAL: u16 = 0;
pub const TRIGGER_INJECTED: u16 = 1;

/// Frames between a CTU or BCTU and an ADC.
pub mod ctu_link {
    /// Command to the ADC: one byte, the channel number.
    pub const COMMAND: u16 = 0;
    /// Result from the ADC: channel number and right-aligned code, big-endian. The ADC accepts
    /// the next command from this moment.
    pub const RESULT: u16 = 1;

    pub fn result(channel: u8, code: u16) -> Vec<u8> {
        let [hi, lo] = code.to_be_bytes();
        vec![channel, hi, lo]
    }
    pub fn parse_result(bytes: &[u8]) -> Option<(u8, u16)> {
        match *bytes {
            [channel, hi, lo] => Some((channel, u16::from_be_bytes([hi, lo]))),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Variant {
    Mpc5744p,
    Mpc5748g,
}

/// What differs between ADC instances.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdcConfig {
    variant: Variant,
    bits: u32,
    /// Implemented channels, one word for each register bank.
    channels: [u32; 3],
    watchdogs: usize,
    /// Which of CWSELR0 to CWSELR11 exist.
    cwselr: u16,
    /// Channel sampled with CTR1 on the MPC5744P.
    tsens: Option<usize>,
    calbist_reset: u32,
    vref_uv: i64,
    supply_uv: i64,
}

impl AdcConfig {
    /// ADC_0 and ADC_1 (`tsens` true) or ADC_2 and ADC_3 of the MPC5744P.
    pub fn mpc5744p(tsens: bool, vref_uv: i64, supply_uv: i64) -> Self {
        AdcConfig {
            variant: Variant::Mpc5744p,
            bits: 12,
            channels: [0xFFFF, 0, 0],
            watchdogs: 16,
            cwselr: 0x3,
            tsens: tsens.then_some(15),
            calbist_reset: 0xC037_06F0,
            vref_uv,
            supply_uv,
        }
    }
    /// The 10-bit ADC_0 of the MPC5748G.
    pub fn mpc5748g_adc0(vref_uv: i64, supply_uv: i64) -> Self {
        AdcConfig {
            variant: Variant::Mpc5748g,
            bits: 10,
            channels: [0x003E_FFFF & !(1 << 16), u32::MAX, u32::MAX],
            watchdogs: 6,
            cwselr: 0xFF7,
            tsens: None,
            calbist_reset: 0x4137_06F6,
            vref_uv,
            supply_uv,
        }
    }
    /// The 12-bit ADC_1 of the MPC5748G.
    pub fn mpc5748g_adc1(vref_uv: i64, supply_uv: i64) -> Self {
        AdcConfig {
            variant: Variant::Mpc5748g,
            bits: 12,
            channels: [0xFFFF, 0x003E_FFFF & !(1 << 16), u32::MAX],
            watchdogs: 3,
            cwselr: 0xFF3,
            tsens: None,
            calbist_reset: 0xC737_06F6,
            vref_uv,
            supply_uv,
        }
    }
    fn p(&self) -> bool {
        self.variant == Variant::Mpc5744p
    }
    fn banks(&self) -> usize {
        if self.p() { 1 } else { 3 }
    }
    fn implemented(&self, ch: usize) -> bool {
        self.channels.get(ch / 32).is_some_and(|&m| bit(m, ch % 32))
    }
    /// Sampling and presampling group of a channel.
    fn group(&self, ch: usize) -> usize {
        if self.p() {
            usize::from(self.tsens == Some(ch))
        } else {
            ch / 32
        }
    }
    /// Ideal code of a voltage.
    fn quantize(&self, uv: i64) -> u16 {
        let full = 1i128 << self.bits;
        let code = i128::from(uv) * full / i128::from(self.vref_uv.max(1));
        code.clamp(0, full - 1) as u16
    }
    fn mcr_mask(&self) -> u32 {
        if self.p() { 0xED72_81E7 } else { 0xE173_01E7 }
    }
}

// MCR bits.
const OWREN: u32 = 1 << 31;
const WLSIDE: u32 = 1 << 30;
const MODE: u32 = 1 << 29;
const TRGEN: u32 = 1 << 27;
const EDGE: u32 = 1 << 26;
const NSTART: u32 = 1 << 24;
const JTRGEN: u32 = 1 << 22;
const JEDGE: u32 = 1 << 21;
const JSTART: u32 = 1 << 20;
const CTUEN: u32 = 1 << 17;
const CTU_MODE: u32 = 1 << 16;
const ADCLKSEL: u32 = 1 << 8;
const ABORT_CHAIN: u32 = 1 << 7;
const ABORT: u32 = 1 << 6;
const ACKO: u32 = 1 << 5;
const REFSEL: u32 = 3 << 1;
const PWDN: u32 = 1;
// ISR and IMR bits.
const ECH: u32 = 1;
const EOC: u32 = 1 << 1;
const JECH: u32 = 1 << 2;
const JEOC: u32 = 1 << 3;
const EOCTU: u32 = 1 << 4;
// CDR bits.
const VALID: u32 = 1 << 19;
const OVERW: u32 = 1 << 18;
// DMAE bits.
const DCLR: u32 = 1 << 1;
const DMAEN: u32 = 1;
// CALBISTREG bits.
const BUSY: u32 = 1 << 15;
const TEST_FAIL: u32 = 1 << 3;
const TEST_EN: u32 = 1;
/// Self-test configuration and status registers of the MPC5744P with their reset values.
const SELF_TEST: [(u32, u32); 16] = [
    (0x340, 0x1818_2507),
    (0x344, 0x5),
    (0x348, 0x300),
    (0x34C, 0x0005_0000),
    (0x350, 0),
    (0x354, 0),
    (0x358, 0),
    (0x35C, 0),
    (0x370, 0),
    (0x374, 0),
    (0x380, 0x0727_04C5),
    (0x384, 0x0003_0001),
    (0x388, 0x03E8_0ED0),
    (0x38C, 0x0FF9),
    (0x394, 0x0010_0FF0),
    (0x398, 0x0010_0FF0),
];
/// STCR2 bits that start self-test (EN) or inject its errors (SERR).
const STCR2_RUN: u32 = 1 << 26 | 1 << 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Kind {
    Normal,
    Injected,
    Ctu,
}

/// The conversion in progress. Times are bus clock ticks.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Job {
    kind: Kind,
    ch: u8,
    wait_until: u64,
    sample_end: u64,
    end: u64,
    code: Option<u16>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct Chain {
    active: bool,
    /// Started by the external trigger, so NSTART does not keep a scan going.
    triggered: bool,
    /// Channels of this chain, and those not yet converted.
    all: [u32; 3],
    pending: [u32; 3],
}

impl Chain {
    fn first(&self) -> Option<usize> {
        self.pending
            .iter()
            .enumerate()
            .find(|(_, w)| **w != 0)
            .map(|(i, w)| 32 * i + w.trailing_zeros() as usize)
    }
    fn done(&mut self, ch: usize) {
        if let Some(w) = self.pending.get_mut(ch / 32) {
            *w = with_bit(*w, ch % 32, false);
        }
    }
    fn single(&self) -> bool {
        self.all.iter().map(|w| w.count_ones()).sum::<u32>() == 1
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct State {
    time: Timebase,
    mcr: u32,
    isr: u32,
    imr: u32,
    ceocfr: [u32; 3],
    cimr: [u32; 3],
    wtisr: u32,
    wtimr: u32,
    dmae: u32,
    dmar: [u32; 3],
    thrhlr: [u32; 16],
    pscr: u32,
    psr: [u32; 3],
    ctr: [u32; 3],
    ncmr: [u32; 3],
    jcmr: [u32; 3],
    dsdr: u32,
    pdedr: u32,
    cdr: Vec<u32>,
    cwselr: [u32; 12],
    cwenr: [u32; 3],
    aworr: [u32; 3],
    calbist: u32,
    self_test: [u32; 16],
    calibrated: bool,
    jabort: bool,
    ctu_started: bool,
    powered_down: bool,
    /// End of the power-up delay.
    ready_at: u64,
    calibration_end: Option<u64>,
    job: Option<Job>,
    last_end: Option<(Kind, u64)>,
    normal: Chain,
    injected: Chain,
    command: Option<u8>,
    dma_pending: bool,
    trigger_level: [bool; 2],
    inputs: Vec<Option<i64>>,
    irq: Lines,
    dma: Lines,
}

/// Purpose: One SAR ADC instance.
/// Assumptions: AD_clk phases start at the bus clock tick of the request.
/// Reference: Req: MCU-008, MCU-009, MCU-021, MCU-022, MCU-032, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug)]
pub struct Adc {
    config: AdcConfig,
    s: State,
}

impl Adc {
    pub fn new(config: AdcConfig) -> Self {
        let mut adc = Adc {
            config,
            s: State {
                inputs: vec![None; CHANNELS],
                ..State::default()
            },
        };
        adc.clear_registers();
        adc
    }

    fn clear_registers(&mut self) {
        let threshold = ((1 << self.config.bits) - 1) << 16;
        self.s = State {
            mcr: ADCLKSEL | PWDN,
            thrhlr: [threshold; 16],
            ctr: [0x14; 3],
            cdr: vec![0; CHANNELS],
            calbist: self.config.calbist_reset,
            self_test: SELF_TEST.map(|(_, reset)| reset),
            powered_down: true,
            time: self.s.time.clone(),
            inputs: std::mem::take(&mut self.s.inputs),
            trigger_level: self.s.trigger_level,
            irq: self.s.irq.clone(),
            dma: self.s.dma.clone(),
            ..State::default()
        };
    }

    /// Bus clocks per AD_clk.
    fn div(&self) -> u64 {
        if self.s.mcr & ADCLKSEL != 0 { 1 } else { 2 }
    }
    fn control_mode(&self) -> bool {
        self.s.mcr & CTUEN != 0 && (self.config.p() || self.s.mcr & CTU_MODE == 0)
    }

    fn next_tick(&self) -> Option<u64> {
        let s = &self.s;
        let waiting = s.job.is_none()
            && !s.powered_down
            && (s.mcr & (NSTART | JSTART) != 0 || s.command.is_some());
        let job = s.job.map(|j| {
            if j.code.is_none() {
                j.sample_end
            } else {
                j.end
            }
        });
        earliest(
            earliest(job, s.calibration_end),
            waiting.then_some(s.ready_at),
        )
    }

    fn advance(&mut self, ctx: &mut Ctx) -> u64 {
        let now = self.s.time.tick(ctx.now());
        while let Some(t) = self.next_tick().filter(|&t| t <= now) {
            if self.s.calibration_end == Some(t) {
                self.s.calibration_end = None;
                self.s.calbist &= !(BUSY | TEST_EN);
                self.s.calibrated = true;
            }
            if let Some(job) = self.s.job {
                if job.code.is_none() {
                    let code = self.sample(usize::from(job.ch), ctx);
                    self.s.job = Some(Job {
                        code: Some(code),
                        ..job
                    });
                } else {
                    self.s.job = None;
                    self.complete(job, t, ctx);
                }
            }
            self.start_next(t);
        }
        now
    }

    fn finish(&mut self, t: u64, ctx: &mut Ctx) {
        self.start_next(t);
        let s = &mut self.s;
        let enabled = s.isr & s.imr;
        let unmasked = s.ceocfr.iter().zip(&s.cimr).any(|(c, m)| c & m != 0);
        let conversion =
            enabled & (ECH | JECH) != 0 || unmasked && enabled & (EOC | JEOC | EOCTU) != 0;
        let watchdog = s.wtisr & s.wtimr != 0;
        s.irq.update(
            u32::from(conversion) | u32::from(watchdog) << 1,
            |n, level| ctx.irq(IrqLine(n), level),
        );
        s.dma.update(u32::from(s.dma_pending), |n, asserted| {
            ctx.push(Effect::DmaRequest {
                line: DmaLine(n),
                asserted,
            });
        });
        let next = self.next_tick();
        self.s.time.arm(next, ctx);
    }

    /// Starts the most urgent pending conversion when the converter is free.
    fn start_next(&mut self, t: u64) {
        if self.s.job.is_some() {
            return;
        }
        if self.s.mcr & PWDN != 0 {
            self.s.powered_down = true;
            self.s.mcr &= !(NSTART | JSTART);
            self.s.normal.active = false;
            self.s.injected.active = false;
            self.s.command = None;
            self.abort_calibration();
            return;
        }
        let requested = self.s.mcr & (NSTART | JSTART) != 0 || self.s.command.is_some();
        if requested && t >= self.s.ready_at {
            self.abort_calibration();
        }
        if t < self.s.ready_at {
            return;
        }
        if let Some(ch) = self.s.command.take() {
            self.start(Kind::Ctu, usize::from(ch), t);
            return;
        }
        if self.s.mcr & JSTART != 0 && !self.s.injected.active {
            self.s.mcr &= !JSTART;
            self.s.jabort = false;
            self.s.injected = self.new_chain(self.s.jcmr, false);
            if !self.s.injected.active {
                self.s.isr |= JECH;
            }
        }
        if let Some(ch) = self.s.injected.first().filter(|_| self.s.injected.active) {
            self.start(Kind::Injected, ch, t);
            return;
        }
        if self.s.mcr & NSTART != 0 && !self.s.normal.active {
            let triggered = self.s.normal.triggered;
            self.s.normal = self.new_chain(self.s.ncmr, triggered);
            if !self.s.normal.active {
                self.s.isr |= ECH;
            }
            // An empty scan would restart for ever, so it stops as well.
            if triggered || self.s.mcr & MODE == 0 || !self.s.normal.active {
                self.s.mcr &= !NSTART;
            }
        }
        if let Some(ch) = self.s.normal.first().filter(|_| self.s.normal.active) {
            self.start(Kind::Normal, ch, t);
        }
    }

    fn new_chain(&self, all: [u32; 3], triggered: bool) -> Chain {
        Chain {
            active: all != [0; 3],
            triggered,
            all,
            pending: all,
        }
    }

    fn abort_calibration(&mut self) {
        if self.s.calibration_end.take().is_some() {
            self.s.calbist = self.s.calbist & !(BUSY | TEST_EN) | TEST_FAIL;
            self.s.calibrated = false;
        }
    }

    fn start_calibration(&mut self, t: u64) {
        let c = self.s.calbist;
        let sampling = [22, 8, 16, 32][(c >> 27 & 3) as usize];
        let samples = if c & 1 << 4 != 0 {
            [16, 32, 128, 512][(c >> 5 & 3) as usize]
        } else {
            1
        };
        let cycles = 12 * samples * (sampling + 56);
        self.s.calibration_end = Some(t.max(self.s.ready_at) + cycles * self.div());
    }

    fn presampled(&self, ch: usize) -> bool {
        self.s.psr.get(ch / 32).is_some_and(|&w| bit(w, ch % 32))
    }

    /// Schedules the phases of one conversion (MPC5744PRM 36.5.12, MPC5748GRM 32.6.12).
    fn start(&mut self, kind: Kind, ch: usize, t: u64) {
        let samp = self.s.ctr.get(self.config.group(ch)).copied();
        let samp = u64::from(samp.unwrap_or(0) & 0xFF).max(8);
        let sampling = match (self.presampled(ch), self.s.pscr & 1 != 0) {
            (true, false) => 2 * samp + 2,
            _ => samp,
        };
        let overhead = match self.s.last_end {
            Some(last) if last == (kind, t) => u64::from(kind == Kind::Ctu),
            _ => 2,
        };
        // Only the MPC5744P has the 13-step normal mode.
        let steps = if self.config.p() && self.s.calbist >> 29 == 1 {
            13
        } else {
            14
        };
        let wait = if ch >= 64 { self.s.dsdr & 0xFFFF } else { 0 };
        let wait_until = t.saturating_add(u64::from(wait));
        let sample_end = wait_until.saturating_add(self.div() * (overhead + sampling));
        if kind == Kind::Ctu {
            self.s.ctu_started = true;
        }
        self.s.job = Some(Job {
            kind,
            ch: ch as u8,
            wait_until,
            sample_end,
            end: sample_end.saturating_add(self.div() * (4 * steps + 2)),
            code: None,
        });
    }

    fn sample(&self, ch: usize, ctx: &mut Ctx) -> u16 {
        let presampled = self.presampled(ch);
        let select = self.s.pscr >> (1 + 2 * self.config.group(ch)) & 3;
        let precharge = [0, self.config.supply_uv / 8, 0, self.config.vref_uv][select as usize];
        let input = self.s.inputs.get(ch).copied().flatten();
        let uv = if presampled && self.s.pscr & 1 != 0 {
            // The converter multiplies the one-eighth supply result by 8.
            if select == 1 {
                self.config.supply_uv
            } else {
                precharge
            }
        } else if let Some(uv) = input {
            uv
        } else if presampled {
            precharge
        } else {
            ctx.unsupported(format!("ADC converts channel {ch}, which nothing drives"));
            0
        };
        self.config.quantize(uv)
    }

    fn complete(&mut self, job: Job, t: u64, ctx: &mut Ctx) {
        let ch = usize::from(job.ch);
        let code = job.code.unwrap_or(0);
        self.s.last_end = Some((job.kind, t));
        self.store(ch, code, job.kind);
        self.watch(ch, code);
        if let Some(w) = self.s.ceocfr.get_mut(ch / 32) {
            *w |= 1 << (ch % 32);
        }
        if self.s.dmae & DMAEN != 0 && self.s.dmar.get(ch / 32).is_some_and(|&w| bit(w, ch % 32)) {
            self.s.dma_pending = true;
        }
        match job.kind {
            Kind::Normal => {
                self.s.isr |= EOC;
                self.s.normal.done(ch);
                self.end_normal_chain();
            }
            Kind::Injected => {
                self.s.isr |= JEOC;
                self.s.injected.done(ch);
                self.end_injected_chain();
            }
            Kind::Ctu => {
                self.s.isr |= EOCTU;
                if !self.control_mode() {
                    self.s.ctu_started = false;
                }
                ctx.push(Effect::Frame {
                    channel: ctu_link::RESULT,
                    bytes: ctu_link::result(job.ch, code),
                });
            }
        }
    }

    /// Reports the end of a normal chain and restarts a scan.
    fn end_normal_chain(&mut self) {
        if self.s.normal.first().is_some() {
            return;
        }
        self.s.isr |= ECH;
        self.s.normal.active = false;
        if self.s.normal.triggered && self.s.mcr & MODE != 0 {
            self.s.normal = self.new_chain(self.s.ncmr, true);
        }
    }
    fn end_injected_chain(&mut self) {
        if self.s.injected.first().is_none() {
            self.s.isr |= JECH;
            self.s.injected.active = false;
        }
    }

    fn store(&mut self, ch: usize, code: u16, kind: Kind) {
        let shift = if self.s.mcr & WLSIDE != 0 {
            16 - self.config.bits
        } else {
            0
        };
        let source = match kind {
            Kind::Normal => 0,
            Kind::Injected => 1,
            Kind::Ctu => 2,
        };
        let overwrite = self.s.mcr & OWREN != 0;
        let Some(cdr) = self.s.cdr.get_mut(ch) else {
            return;
        };
        let lost = *cdr & VALID != 0;
        if !lost || overwrite {
            *cdr = VALID | source << 16 | u32::from(code) << shift;
        }
        if lost {
            *cdr |= OVERW;
        }
    }

    fn watch(&mut self, ch: usize, code: u16) {
        let (bank, n) = (ch / 32, ch % 32);
        if !self.s.cwenr.get(bank).is_some_and(|&w| bit(w, n)) {
            return;
        }
        let select = self.s.cwselr.get(ch / 8).map_or(0, |w| w >> (4 * (ch % 8)));
        let dog = (select & 0xF) as usize;
        let Some(&limits) = self
            .s
            .thrhlr
            .get(dog)
            .filter(|_| dog < self.config.watchdogs)
        else {
            return;
        };
        let code = u32::from(code);
        let low = code < limits & 0xFFF;
        let high = code > limits >> 16 & 0xFFF;
        if low || high {
            self.s.wtisr |= (u32::from(low) | u32::from(high) << 1) << (2 * dog);
            if let Some(w) = self.s.aworr.get_mut(bank) {
                *w |= 1 << n;
            }
        }
    }

    /// A CTU command takes the converter from normal and injected conversions.
    fn command(&mut self, ch: u8) {
        let busy = self.s.command.is_some() || self.s.job.is_some_and(|j| j.kind == Kind::Ctu);
        if self.s.mcr & CTUEN == 0 || self.s.powered_down || busy {
            return;
        }
        if self.s.injected.active {
            self.s.injected.active = false;
            self.s.jabort = true;
        }
        self.s.job = None;
        self.s.command = Some(ch);
    }

    fn write_mcr(&mut self, v: u32, t: u64) {
        let old = self.s.mcr;
        let ctu_busy = self.s.command.is_some() || self.s.job.is_some_and(|j| j.kind == Kind::Ctu);
        let mut mcr = v & self.config.mcr_mask() & !(ABORT | ABORT_CHAIN);
        if old & PWDN == 0 {
            mcr = mcr & !ADCLKSEL | old & ADCLKSEL;
        }
        // Writing 0 to JSTART has no effect, and NSTART needs a powered converter.
        mcr |= old & JSTART;
        if old & PWDN != 0 {
            mcr &= !(NSTART | JSTART);
        }
        self.s.mcr = mcr;
        if self.control_mode() {
            self.s.mcr &= !(NSTART | JSTART);
            if self.s.ctu_started {
                self.s.mcr &= !PWDN;
            }
        }
        if ctu_busy {
            self.s.mcr &= !JSTART;
        }
        if mcr & CTUEN == 0 && !ctu_busy {
            self.s.ctu_started = false;
        }
        if mcr & NSTART != 0 && old & NSTART == 0 {
            self.s.normal.triggered &= self.s.normal.active;
        }
        if old & PWDN != 0 && mcr & PWDN == 0 {
            self.s.powered_down = false;
            self.s.ready_at = t + u64::from(self.s.pdedr & 0xFF) * self.div();
            if self.s.calbist & TEST_EN != 0 {
                self.start_calibration(t);
            }
        }
        if self.s.mcr & JSTART != 0 {
            // An injected chain suspends the normal channel, which converts again later.
            if self.s.job.is_some_and(|j| j.kind == Kind::Normal) {
                self.s.job = None;
            }
        }
        if !ctu_busy {
            if v & ABORT_CHAIN != 0 {
                self.abort_chain();
            } else if v & ABORT != 0 {
                self.abort_channel();
            }
        }
    }

    fn abort_channel(&mut self) {
        let Some(job) = self.s.job.take() else {
            return;
        };
        let ch = usize::from(job.ch);
        match job.kind {
            Kind::Normal if self.s.normal.single() => {}
            Kind::Normal => {
                self.s.normal.done(ch);
                self.end_normal_chain();
            }
            Kind::Injected => {
                self.s.injected.done(ch);
                self.end_injected_chain();
            }
            Kind::Ctu => self.s.job = Some(job),
        }
    }

    fn abort_chain(&mut self) {
        let Some(job) = self.s.job.take() else {
            return;
        };
        if job.kind == Kind::Injected {
            self.s.injected.active = false;
            self.s.isr |= JECH;
            if self.s.normal.active {
                self.s.normal.active = false;
                self.s.mcr &= !NSTART;
            }
        } else {
            self.s.normal.pending = [0; 3];
            self.end_normal_chain();
        }
    }

    fn msr(&self) -> u32 {
        let s = &self.s;
        let mut v = s.mcr & ACKO;
        for (n, on) in [
            (31, s.calibrated),
            (24, s.normal.active),
            (23, s.jabort),
            (20, s.injected.active),
            (16, s.ctu_started),
        ] {
            v = with_bit(v, n, on);
        }
        v | match s.job {
            _ if s.powered_down => 1,
            Some(j) => u32::from(j.ch) << 9 | if j.code.is_none() { 4 } else { 6 },
            None if s.calbist & BUSY != 0 => 3,
            None => 0,
        }
    }

    /// Position of a register in a bank of `count` words at `base`.
    fn index(offset: u32, base: u32, count: usize) -> Option<usize> {
        let n = (offset.checked_sub(base)? / 4) as usize;
        (n < count).then_some(n)
    }
    fn threshold_index(&self, offset: u32) -> Option<usize> {
        let n = Self::index(offset, 0x60, 4)
            .or_else(|| Self::index(offset, 0x280, 12).map(|n| n + 4))?;
        (n < self.config.watchdogs).then_some(n)
    }
    fn self_test_index(&self, offset: u32) -> Option<usize> {
        let n = SELF_TEST.iter().position(|(o, _)| *o == offset)?;
        self.config.p().then_some(n)
    }
    fn cwselr_index(&self, offset: u32) -> Option<usize> {
        let n = Self::index(offset, 0x2B0, 12)?;
        bit(self.config.cwselr.into(), n).then_some(n)
    }
    fn cdr_index(&self, offset: u32) -> Option<usize> {
        let n = Self::index(offset, 0x100, CHANNELS)?;
        self.config.implemented(n).then_some(n)
    }

    /// The per-channel register that holds `offset`.
    fn bank_mut(&mut self, offset: u32) -> Option<(usize, &mut u32)> {
        let banks = self.config.banks();
        let s = &mut self.s;
        for (base, words) in [
            (0x14, &mut s.ceocfr),
            (0x24, &mut s.cimr),
            (0x44, &mut s.dmar),
            (0x84, &mut s.psr),
            (0xA4, &mut s.ncmr),
            (0xB4, &mut s.jcmr),
            (0x2E0, &mut s.cwenr),
            (0x2F0, &mut s.aworr),
        ] {
            if let Some(n) = Self::index(offset, base, banks) {
                return words.get_mut(n).map(|w| (n, w));
            }
        }
        None
    }
    fn bank(&self, offset: u32) -> Option<u32> {
        let s = &self.s;
        [
            (0x14, &s.ceocfr),
            (0x24, &s.cimr),
            (0x44, &s.dmar),
            (0x84, &s.psr),
            (0xA4, &s.ncmr),
            (0xB4, &s.jcmr),
            (0x2E0, &s.cwenr),
            (0x2F0, &s.aworr),
        ]
        .into_iter()
        .find_map(|(base, words)| words.get(Self::index(offset, base, self.config.banks())?))
        .copied()
    }

    fn peek32(&self, offset: u32) -> Option<u32> {
        let s = &self.s;
        let p = self.config.p();
        Some(match offset {
            0x00 => s.mcr,
            0x04 => self.msr(),
            0x10 => s.isr,
            0x20 => s.imr,
            0x30 => s.wtisr,
            0x34 => s.wtimr,
            0x40 => s.dmae,
            0x80 => s.pscr,
            0x94 | 0x98 => *s.ctr.get((offset as usize - 0x94) / 4)?,
            0x9C if !p => s.ctr[2],
            0xC4 if !p => s.dsdr,
            0xC8 => s.pdedr,
            0x3A0 => s.calbist,
            0x3A8 => 0,
            _ => {
                if let Some(n) = self.threshold_index(offset) {
                    *s.thrhlr.get(n)?
                } else if let Some(n) = self.cdr_index(offset) {
                    *s.cdr.get(n)?
                } else if let Some(n) = self.cwselr_index(offset) {
                    *s.cwselr.get(n)?
                } else if let Some(n) = self.self_test_index(offset) {
                    *s.self_test.get(n)?
                } else {
                    return self.bank(offset);
                }
            }
        })
    }

    /// Registers whose written ones clear bits, so untouched bytes must be written as zero.
    fn write_one_to_clear(offset: u32) -> bool {
        matches!(offset, 0x10 | 0x14..=0x1C | 0x30 | 0x2F0..=0x2F8)
    }

    /// Refuses values whose effect is not modeled, before anything changes.
    fn check_write(&self, offset: u32, v: u32) -> Result<(), &'static str> {
        let p = self.config.p();
        match offset {
            0x00 if v & REFSEL != 0 => Err("MCR[REFSEL] selects a reserved reference"),
            0x344 if p && v & STCR2_RUN != 0 => Err("ADC self-test"),
            0x3A0 if p && !matches!(v >> 29, 1 | 6) => Err("CALBISTREG[OPMODE] is reserved"),
            0x3A8 if v & 0x03FF_00FF != 0 => Err("user offset and gain correction"),
            _ => Ok(()),
        }
    }

    fn write32(&mut self, offset: u32, v: u32, t: u64) {
        let p = self.config.p();
        match offset {
            0x00 => self.write_mcr(v, t),
            0x10 => self.s.isr &= !v,
            0x20 => self.s.imr = v & 0x1F,
            0x30 => self.s.wtisr &= !v,
            0x34 => {
                let dogs = 2 * self.config.watchdogs as u32;
                self.s.wtimr = v & u32::MAX.checked_shr(32 - dogs).unwrap_or(0);
            }
            0x40 => {
                self.s.dmae = v & (DCLR | DMAEN);
                self.s.dma_pending &= v & DMAEN != 0;
            }
            0x80 => self.s.pscr = v & if p { 0x7 } else { 0x7F },
            0x94 | 0x98 | 0x9C => {
                if let Some(ctr) = self.s.ctr.get_mut((offset as usize - 0x94) / 4) {
                    *ctr = v & 0xFF;
                }
            }
            0xC4 => self.s.dsdr = v & 0xFFFF,
            0xC8 => self.s.pdedr = v & 0xFF,
            0x3A0 => {
                let s = &mut self.s;
                let running = s.calbist & TEST_EN != 0;
                let fail = s.calbist & TEST_FAIL & !v;
                let status = s.calbist & (BUSY | TEST_EN) | fail;
                s.calbist = v & !(BUSY | TEST_EN | TEST_FAIL) | status;
                if v & TEST_EN != 0 && !running {
                    s.calbist = s.calbist & !TEST_FAIL | BUSY | TEST_EN;
                    s.calibrated = false;
                    if !s.powered_down {
                        self.start_calibration(t);
                    }
                }
            }
            _ => {
                let channels = self.config.channels;
                if let Some(n) = self.threshold_index(offset) {
                    if let Some(w) = self.s.thrhlr.get_mut(n) {
                        *w = v & 0x0FFF_0FFF;
                    }
                } else if let Some(n) = self.cwselr_index(offset) {
                    if let Some(w) = self.s.cwselr.get_mut(n) {
                        *w = v;
                    }
                } else if let Some(n) = self.self_test_index(offset) {
                    // Status and data registers stay zero.
                    if !(0x350..=0x374).contains(&offset)
                        && let Some(w) = self.s.self_test.get_mut(n)
                    {
                        *w = v;
                    }
                } else if let Some((n, w)) = self.bank_mut(offset) {
                    if Self::write_one_to_clear(offset) {
                        *w &= !v;
                    } else {
                        *w = v & channels.get(n).copied().unwrap_or(0);
                    }
                }
            }
        }
    }

    /// Splits an access into its word offset and the shift of its data.
    fn lane(offset: u32, width: Width) -> Option<(u32, u32)> {
        let len = width.bytes();
        (len <= 4 && offset.is_multiple_of(len))
            .then(|| (offset & !3, 8 * (4 - len - (offset & 3))))
    }
    fn width_mask(width: Width) -> u32 {
        u32::MAX >> (32 - 8 * width.bytes().min(4))
    }

    fn external_trigger(&mut self, injected: bool) {
        let (chain, enable, start) = if injected {
            (&self.s.injected, JTRGEN, JSTART)
        } else {
            (&self.s.normal, TRGEN, NSTART)
        };
        let blocked = chain.active || self.s.powered_down || self.control_mode();
        if self.s.mcr & enable == 0 || blocked {
            return;
        }
        if injected {
            let ctu = self.s.job.is_some_and(|j| j.kind == Kind::Ctu);
            if ctu {
                return;
            }
            self.s.job = None;
        } else {
            self.s.normal.triggered = true;
        }
        self.s.mcr |= start;
    }
}

impl Peripheral for Adc {
    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        let t = self.s.time.tick(ctx.now());
        self.clear_registers();
        self.s.time.wake_consumed();
        ctx.cancel(WAKE);
        self.finish(t, ctx);
    }

    fn steady(&self, offset: u32, _: Width) -> bool {
        // A conversion result loses its valid flag, and MSR shows a wait that ends without an event.
        let word = offset & !3;
        self.cdr_index(word).is_none() && (word != 4 || self.s.job.is_none())
    }
    fn read(&mut self, offset: u32, width: Width, ctx: &mut Ctx) -> Result<u32, BusError> {
        let t = self.advance(ctx);
        let value = self.peek(offset, width);
        if let Some((n, _)) =
            Self::lane(offset, width).and_then(|(o, s)| Some((self.cdr_index(o)?, s)))
        {
            if let Some(cdr) = self.s.cdr.get_mut(n) {
                *cdr &= !VALID;
            }
            if self.s.dmae & DCLR != 0 {
                self.s.dma_pending = false;
            }
        }
        self.finish(t, ctx);
        // MSR[ADCSTATUS] shows the wait for the external multiplexer until sampling starts.
        let waiting = self.s.job.is_some_and(|j| t < j.wait_until);
        let value = value.map(|v| {
            if waiting && offset & !3 == 4 && offset + width.bytes() == 8 {
                v & !7 | 2
            } else {
                v
            }
        });
        value.ok_or_else(|| denied(offset, Access::Read, width))
    }

    fn write(
        &mut self,
        offset: u32,
        width: Width,
        data: u32,
        ctx: &mut Ctx,
    ) -> Result<(), BusError> {
        let deny = || denied(offset, Access::Write, width);
        let (word, shift) = Self::lane(offset, width).ok_or_else(deny)?;
        let t = self.advance(ctx);
        let result = self.peek32(word).ok_or_else(deny).and_then(|old| {
            let mask = Self::width_mask(width) << shift;
            let keep = if Self::write_one_to_clear(word) {
                0
            } else if word == 0x3A0 {
                // TEST_FAIL is cleared by a written one.
                old & !TEST_FAIL
            } else {
                old
            };
            let v = keep & !mask | data << shift & mask;
            self.check_write(word, v)
                .map_err(|what| unsupported(offset, Access::Write, width, what))?;
            self.write32(word, v, t);
            Ok(())
        });
        self.finish(t, ctx);
        result
    }

    fn peek(&self, offset: u32, width: Width) -> Option<u32> {
        let (word, shift) = Self::lane(offset, width)?;
        Some(self.peek32(word)? >> shift & Self::width_mask(width))
    }

    fn event(&mut self, token: Token, ctx: &mut Ctx) {
        if token == WAKE {
            self.s.time.wake_consumed();
            let t = self.advance(ctx);
            self.finish(t, ctx);
        }
    }

    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        if input == CLOCK {
            let t = self.advance(ctx);
            self.s.time.set_rate(ctx.now(), rate);
            self.finish(t, ctx);
        }
    }

    fn analog_input(&mut self, port: Port, microvolts: Option<i64>, ctx: &mut Ctx) {
        let t = self.advance(ctx);
        if let Some(input) = self.s.inputs.get_mut(usize::from(port.0)) {
            *input = microvolts;
        }
        self.finish(t, ctx);
    }

    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        let t = self.advance(ctx);
        if let Some(last) = self.s.trigger_level.get_mut(usize::from(sink)) {
            let changed = std::mem::replace(last, level) != level;
            let edge = if sink == TRIGGER_INJECTED {
                JEDGE
            } else {
                EDGE
            };
            if changed && level == (self.s.mcr & edge != 0) {
                self.external_trigger(sink == TRIGGER_INJECTED);
            }
        }
        self.finish(t, ctx);
    }

    fn dma_done(&mut self, line: DmaLine, ctx: &mut Ctx) {
        let t = self.advance(ctx);
        if line == DMA && self.s.dmae & DCLR == 0 {
            self.s.dma_pending = false;
        }
        self.finish(t, ctx);
    }

    fn frame(&mut self, channel: u16, bytes: &[u8], ctx: &mut Ctx) {
        let t = self.advance(ctx);
        if let (ctu_link::COMMAND, &[ch]) = (channel, bytes) {
            if self.config.implemented(usize::from(ch)) {
                self.command(ch);
            } else {
                ctx.unsupported(format!("CTU command for missing ADC channel {ch}"));
            }
        }
        self.finish(t, ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        let cap = |feature: &str, status, note: &str| Capability {
            feature: format!("ADC {feature}"),
            status,
            note: note.into(),
        };
        use CapabilityStatus::{Modeled, NotApplicable, Partial, Unsupported};
        vec![
            cap(
                "normal, injected and CTU conversions",
                Modeled,
                "MPC5744PRM 36.5.1, 36.5.2; MPC5748GRM 32.6.1, 32.6.2",
            ),
            cap(
                "conversion time",
                Partial,
                "MPC5744PRM 36.5.12; MPC5748GRM 32.6.12. BCTU clock synchronization is not added",
            ),
            cap(
                "accuracy",
                Partial,
                "Ideal transfer function, also before calibration and after an aborted one",
            ),
            cap(
                "calibration",
                Partial,
                "Status flags; the duration is an estimate from the documented 12 ms",
            ),
            cap(
                "self-test",
                if self.config.p() {
                    Unsupported
                } else {
                    NotApplicable
                },
                "MPC5744PRM 36.5.11; enabling it is refused",
            ),
            cap(
                "user offset and gain",
                Unsupported,
                "The manuals do not give the arithmetic",
            ),
        ]
    }

    fn save(&self) -> Vec<u8> {
        save(&self.s)
    }
    fn load(&mut self, state: &[u8]) -> Result<(), StateError> {
        let s: State = load(state)?;
        if s.cdr.len() != CHANNELS || s.inputs.len() != CHANNELS {
            return Err(StateError("wrong number of ADC channels".into()));
        }
        self.s = s;
        Ok(())
    }
}
