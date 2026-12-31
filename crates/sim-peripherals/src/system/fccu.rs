//! Fault Collection and Control Unit (FCCU) with its output supervision unit (FOSU).
//!
//! Sources: MPC5744P Reference Manual Rev. 6, 7.12.3 and chapter 69; MPC5748G Reference Manual,
//! chapter 76. The devices differ in the reset values and in a few fields of CFG and DELTA_T.
//!
//! Trigger sinks: `n` is the level of non-critical fault input `n`, and `CHIP_MODE + m` reports
//! that the MC_ME entered mode `m`. Interrupt lines: `IRQ_ALARM` and `IRQ_CONFIG_TIMEOUT`.
//! Ports 0 and 1 are EOUT0 and EOUT1. Port `ERROR_INPUT` is the error input pin of the MPC5748G.
use super::regs::*;
use crate::{Capability, CapabilityStatus::*, ClockInput, Ctx, Peripheral, Port, ResetKind, Token};
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;
use sim_nets::{Drive, Logic};

pub const CHIP_MODE: u16 = 0x100;
pub const ERROR_INPUT: Port = Port(2);
/// Fault input behind that pin.
///
/// Reference: MPC5748GRM Rev. 7.1, Table 76-2
pub const ERROR_INPUT_FAULT: u16 = 54;

pub const IRQ_ALARM: usize = 0;
pub const IRQ_CONFIG_TIMEOUT: usize = 1;

/// Trigger sources.
pub const NMI: u16 = 0;
pub const SHORT_RESET: u16 = 1;
pub const LONG_RESET: u16 = 2;
/// The FOSU saw no reaction to a fault: a destructive reset source of the MC_RGM.
pub const FOSU_RESET: u16 = 3;

/// CLKSAFE, the 16 MHz internal RC oscillator.
pub const CLOCK_SAFE: ClockInput = ClockInput(0);

const FAULTS: u32 = 96;
const FOSU_COUNT: u64 = 65_535;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FccuConfig {
    /// CFG reset value. The MPC5744P loads it from the FCCU record in the UTEST flash.
    pub cfg: u32,
    pub cfg_writable: u32,
    /// CFG fields that are not modeled.
    pub cfg_unmodeled: u32,
    pub ncf_cfg: [u32; 3],
    pub ncfs_cfg: [u32; 5],
    pub ncf_e: [u32; 3],
    pub ncf_toe: [u32; 3],
    pub delta_t: (u32, u32),
    /// What an address without a register does. On the MPC5744P it gives no exception,
    /// whatever SSCM_ERROR says. That it then reads as zero is an assumption.
    ///
    /// Reference: MPC5744PRM Rev. 6, 7.11.1.4
    pub silent_gaps: bool,
}

impl FccuConfig {
    /// `cfg` is the FCCU_CFG value from the UTEST record.
    pub const fn mpc5744p(cfg: u32) -> Self {
        FccuConfig {
            cfg,
            cfg_writable: 0x01CF_9FFF,
            cfg_unmodeled: 0,
            ncf_cfg: [0xFFFF_FFFF, 0xFF7F_FFFF, 0x7FF],
            ncfs_cfg: [0; 5],
            ncf_e: [0xFFFF_FFFF, 0x0778_003F, 0x720],
            ncf_toe: [0xFFFF_FFFF, 0xFF7F_FFFF, 0x7FF],
            delta_t: (0, 0x3FFF),
            silent_gaps: true,
        }
    }
    pub const MPC5748G: Self = FccuConfig {
        cfg: 8,
        cfg_writable: 0xFFC0_FFFF,
        cfg_unmodeled: 0xFE00_6000,
        ncf_cfg: [0xFFFF_FFFF, 0xFFFF_FFFF, 0xFF],
        ncfs_cfg: [0x0008_2000, 0, 8, 0, 0],
        ncf_e: [0x240, 2, 0],
        ncf_toe: [0; 3],
        delta_t: (0x270F_0000, 0x3FFF_3FFF),
        silent_gaps: false,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FccuState {
    Normal,
    Config,
    Alarm,
    Fault,
}
use FccuState::{Alarm, Config, Fault as Failed, Normal};

#[derive(Clone, Copy)]
enum Timer {
    Alarm,
    Config,
    /// Minimum duration of the EOUT fault indication.
    Hold,
    /// Half period of the toggling EOUT protocols.
    Toggle,
    Fosu,
}
const TIMERS: [Timer; 5] = [
    Timer::Alarm,
    Timer::Config,
    Timer::Hold,
    Timer::Toggle,
    Timer::Fosu,
];

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    state: FccuState,
    ops: u32,
    /// Key registers hold their value until the next write.
    key: u32,
    clear_key: bool,
    unlocked: bool,
    locked_for_good: bool,
    inputs: u128,
    fake: u128,
    status: u128,
    /// Faults whose fault state reaction was given.
    reacted: u128,
    alarm_elapsed: bool,
    clock: Edges,
    /// End of each timer as a CLKSAFE edge.
    ends: [Option<u64>; 5],
    /// The error pins show a fault, and the phase of the toggling protocols.
    faulty: bool,
    phase: bool,
    pins: [Drive; 2],
    pin_levels: [bool; 2],
    out: Signals,
    irq: Lines,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len() && self.irq.len() == n.irq.len()
    }
}

/// Reference: Req: MCU-031, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Fccu {
    map: Map,
    st: St,
    cfg_register: usize,
    ncf_cfg: usize,
    ncfs_cfg: usize,
    ncf_e: usize,
    ncf_toe: usize,
    ncf_to: usize,
    cfg_to: usize,
    einout: usize,
    freeze: usize,
    irq_stat: usize,
    irq_en: usize,
    xtmr: usize,
    mcs: usize,
    delta_t: usize,
    alarm_en: usize,
    nmi_en: usize,
    eout_en: usize,
}

/// Registers that software can write only in the configuration state.
const CONFIG_REGISTERS: [&str; 10] = [
    "CFG",
    "NCF_CFG",
    "NCFS_CFG",
    "NCF_E",
    "NCF_TOE",
    "NCF_TO",
    "DELTA_T",
    "IRQ_ALARM_EN",
    "NMI_EN",
    "EOUT_SIG_EN",
];

const KEY_CONFIG: u32 = 0x9137_56AF;
const KEY_NORMAL: u32 = 0x825A_132B;
const KEY_CLEAR: u32 = 0xAB34_98FE;
const ABORTED: u32 = 2;
const SUCCESSFUL: u32 = 3;
const CFG_TO_STAT: u32 = 1;
const SM: u32 = 1 << 10;

/// Freeze registers, as offsets from the first.
const N2A: usize = 0;
const A2F: usize = 1;
const N2F: usize = 2;
const F2A: usize = 3;

impl Fccu {
    pub fn new(cfg: FccuConfig) -> Self {
        let all = u32::MAX;
        let mut regs = vec![
            Reg::new("CTRL", 0, 0xC0, 0xE000_0200),
            Reg::new("CTRLK", 4, 0, 0).widths(4),
            Reg::new("CFG", 8, cfg.cfg, cfg.cfg_writable).traps(cfg.cfg_unmodeled),
        ];
        // A register array with one reset value per element.
        let mut each = |name, off: u32, values: &[u32]| {
            for (i, v) in (0..).zip(values) {
                regs.push(Reg::new(name, off + 4 * i, *v, all));
            }
        };
        each("NCF_CFG", 0x1C, &cfg.ncf_cfg);
        each("NCFS_CFG", 0x4C, &cfg.ncfs_cfg);
        each("NCF_E", 0x94, &cfg.ncf_e);
        each("NCF_TOE", 0xA4, &cfg.ncf_toe);
        regs.extend([
            Reg::new("NCF_S", 0x80, 0, 0).array(3, 4),
            Reg::new("NCFK", 0x90, 0, 0).widths(4),
            Reg::new("NCF_TO", 0xB4, 0xFFFF, all),
            Reg::new("CFG_TO", 0xB8, 6, 7),
            Reg::new("EINOUT", 0xBC, 0, 3),
            Reg::ro("STAT", 0xC0, 0),
            Reg::ro("FREEZE", 0xC4, 0).array(4, 4),
            Reg::new("NCFF", 0xDC, 0, 0),
            Reg::w1c("IRQ_STAT", 0xE0, 0, CFG_TO_STAT),
            Reg::new("IRQ_EN", 0xE4, 0, 1),
            Reg::ro("XTMR", 0xE8, 0),
            Reg::ro("MCS", 0xEC, 0),
            Reg::new("TRANS_LOCK", 0xF0, 0, 0),
            Reg::new("PERMNT_LOCK", 0xF4, 0, 0),
            Reg::new("DELTA_T", 0xF8, cfg.delta_t.0, cfg.delta_t.1),
            Reg::new("IRQ_ALARM_EN", 0xFC, 0, all).array(3, 4),
            Reg::new("NMI_EN", 0x10C, 0, all).array(3, 4),
            Reg::new("EOUT_SIG_EN", 0x11C, 0, all).array(3, 4),
        ]);
        let map = Map::new(regs, Reserved::silent(cfg.silent_gaps));
        Fccu {
            st: St {
                regs: map.reset_values(),
                state: Normal,
                ops: SUCCESSFUL,
                key: 0,
                clear_key: false,
                unlocked: false,
                locked_for_good: false,
                inputs: 0,
                fake: 0,
                status: 0,
                reacted: 0,
                alarm_elapsed: false,
                clock: Edges::default(),
                ends: [None; 5],
                faulty: false,
                phase: false,
                pins: [Drive::Released; 2],
                pin_levels: [false; 2],
                out: Signals::default(),
                irq: Lines::new(2),
            },
            cfg_register: map.slot("CFG"),
            ncf_cfg: map.slot("NCF_CFG"),
            ncfs_cfg: map.slot("NCFS_CFG"),
            ncf_e: map.slot("NCF_E"),
            ncf_toe: map.slot("NCF_TOE"),
            ncf_to: map.slot("NCF_TO"),
            cfg_to: map.slot("CFG_TO"),
            einout: map.slot("EINOUT"),
            freeze: map.slot("FREEZE"),
            irq_stat: map.slot("IRQ_STAT"),
            irq_en: map.slot("IRQ_EN"),
            xtmr: map.slot("XTMR"),
            mcs: map.slot("MCS"),
            delta_t: map.slot("DELTA_T"),
            alarm_en: map.slot("IRQ_ALARM_EN"),
            nmi_en: map.slot("NMI_EN"),
            eout_en: map.slot("EOUT_SIG_EN"),
            map,
        }
    }
    pub fn state(&self) -> FccuState {
        self.st.state
    }

    fn mask(&self, first: usize) -> u128 {
        (0..3).fold(0, |m, i| m | u128::from(self.val(first + i)) << (32 * i))
    }
    fn reset_reaction(&self, fault: u32) -> u32 {
        let slot = self.ncfs_cfg + fault as usize / 16;
        self.val(slot) >> (2 * (fault % 16)) & 3
    }

    fn start(&mut self, timer: Timer, clocks: u64, ctx: &mut Ctx) {
        let end = self.st.clock.count(ctx.now()) + clocks;
        self.st.ends[timer as usize] = Some(end);
        self.arm(timer, ctx);
    }
    fn stop(&mut self, timer: Timer, ctx: &mut Ctx) {
        self.st.ends[timer as usize] = None;
        self.arm(timer, ctx);
    }
    fn arm(&self, timer: Timer, ctx: &mut Ctx) {
        let i = timer as usize;
        match self.st.ends[i].and_then(|end| self.st.clock.time(end)) {
            Some(at) => ctx.schedule(at, Token(i as u32)),
            None => ctx.cancel(Token(i as u32)),
        }
    }
    fn running(&self, timer: Timer) -> bool {
        self.st.ends[timer as usize].is_some()
    }
    fn left(&self, timer: Timer, ctx: &Ctx) -> Option<u32> {
        let end = self.st.ends[timer as usize]?;
        Some(end.saturating_sub(self.st.clock.count(ctx.now())) as u32)
    }

    fn raise(&mut self, faults: u128, ctx: &mut Ctx) {
        self.st.status |= faults;
        self.process(ctx);
    }
    /// Fault levels fell: hardware-recoverable faults recover without software.
    fn release(&mut self, faults: u128, ctx: &mut Ctx) {
        let gone = faults & !self.st.inputs & !self.st.fake;
        self.st.status &= !(gone & !self.mask(self.ncf_cfg));
        self.process(ctx);
    }

    /// Runs the state machine on the latched faults.
    fn process(&mut self, ctx: &mut Ctx) {
        self.st.reacted &= self.st.status;
        if self.st.state != Config {
            // The reaction to a fake fault cannot be masked.
            let active = self.st.status & (self.mask(self.ncf_e) | self.st.fake);
            let timed = self.mask(self.ncf_toe);
            let (hard, soft) = (active & !timed, active & timed);
            let before = self.st.state;
            let next = if hard != 0 || (soft != 0 && self.st.alarm_elapsed) {
                Failed
            } else if soft != 0 {
                Alarm
            } else {
                Normal
            };
            self.st.state = next;
            if before != next {
                let frozen = match (before, next) {
                    (Normal, Alarm) => Some((N2A, soft, 0)),
                    (Alarm, Failed) if hard == 0 => Some((A2F, soft, 2)),
                    (Alarm, Failed) => Some((A2F, hard, 2)),
                    (Normal, Failed) => Some((N2F, hard, 2)),
                    (Failed, Alarm) => Some((F2A, soft, 0)),
                    _ => None,
                };
                if let Some((register, causes, source)) = frozen {
                    self.put(self.freeze + register, cause_code(causes, source));
                }
                match next {
                    Alarm => {
                        let clocks = u64::from(self.val(self.ncf_to));
                        self.start(Timer::Alarm, clocks, ctx);
                    }
                    _ => self.stop(Timer::Alarm, ctx),
                }
            }
            if next == Normal {
                self.st.alarm_elapsed = false;
            }
            let expired = if self.st.alarm_elapsed { soft } else { 0 };
            let causes = if next == Failed { hard | expired } else { 0 };
            let new = causes & !self.st.reacted;
            self.st.reacted |= causes;
            let mut reacted = false;
            if new != 0 {
                reacted = self.react(new, ctx);
            }
            let alarm = soft & self.mask(self.alarm_en) != 0;
            let nmi = next == Failed && active & self.mask(self.nmi_en) != 0;
            let stat = self.val(self.irq_stat) & CFG_TO_STAT;
            self.put(
                self.irq_stat,
                stat | u32::from(alarm) << 1 | u32::from(nmi) << 2,
            );
            self.st.out.set(NMI, nmi, ctx);
            self.supervise(active, reacted || alarm || nmi || self.st.faulty, ctx);
        }
        self.update_irq(ctx);
        self.update_pins(ctx);
    }
    /// Gives the reset and error pin reactions of new causes. Returns whether there was one.
    fn react(&mut self, new: u128, ctx: &mut Ctx) -> bool {
        let worst = (0..FAULTS)
            .filter(|n| new >> n & 1 != 0)
            .map(|n| self.reset_reaction(n) % 3)
            .max();
        let source = match worst {
            Some(1) => Some(SHORT_RESET),
            Some(2) => Some(LONG_RESET),
            _ => None,
        };
        if let Some(source) = source {
            pulse(source, ctx);
        }
        let signaled = !self.bistable() || new & self.mask(self.eout_en) != 0;
        if signaled {
            let micros = 250 + u64::from(self.val(self.delta_t) & 0x3FFF);
            self.start(Timer::Hold, 16 * micros, ctx);
            self.st.faulty = true;
        }
        source.is_some() || signaled
    }
    /// The FOSU waits for any reaction after an enabled fault.
    fn supervise(&mut self, active: u128, reacted: bool, ctx: &mut Ctx) {
        let programmed = self.mask(self.alarm_en) | self.mask(self.nmi_en) != 0
            || self.mask(self.eout_en) != 0
            || (0..5).any(|i| self.val(self.ncfs_cfg + i) != 0);
        if reacted || active == 0 {
            self.stop(Timer::Fosu, ctx);
        } else if programmed && !self.running(Timer::Fosu) {
            self.start(Timer::Fosu, FOSU_COUNT, ctx);
        }
    }
    fn update_irq(&mut self, ctx: &mut Ctx) {
        let stat = self.val(self.irq_stat);
        self.st.irq.set(IRQ_ALARM, stat & 2 != 0, ctx);
        let timeout = stat & self.val(self.irq_en) & CFG_TO_STAT != 0;
        self.st.irq.set(IRQ_CONFIG_TIMEOUT, timeout, ctx);
    }

    fn mode(&self) -> u32 {
        self.val(self.cfg_register) >> 6 & 7
    }
    fn bistable(&self) -> bool {
        self.mode() == 2
    }
    fn update_pins(&mut self, ctx: &mut Ctx) {
        if !self.running(Timer::Hold) && self.st.state != Failed {
            self.st.faulty = false;
        }
        let toggling = self.mode() < 2 && self.val(self.cfg_register) >> 24 & 1 != 0;
        if !toggling {
            self.stop(Timer::Toggle, ctx);
        } else if !self.running(Timer::Toggle) {
            self.start(Timer::Toggle, self.half_period(), ctx);
        } else if self.val(self.cfg_register) & SM == 0 {
            // Slow switching: the pins change only at the end of a half period.
            return;
        }
        self.drive_pins(ctx);
    }
    fn half_period(&self) -> u64 {
        let cfg = self.val(self.cfg_register);
        (u64::from(cfg >> 9 & 0x40 | cfg & 0x3F) + 1) * 2048
    }
    fn drive_pins(&mut self, ctx: &mut Ctx) {
        let cfg = self.val(self.cfg_register);
        let (phase, faulty) = (self.st.phase, self.st.faulty);
        let polarity = cfg & 1 << 9 != 0;
        let forced = self.val(self.einout);
        let mut pins = match self.mode() {
            0 if faulty => [Some(phase); 2],
            1 if faulty => [Some(polarity), Some(!polarity)],
            0 | 1 => [Some(phase), Some(!phase)],
            2 => [Some(faulty == polarity), Some(faulty != polarity)],
            5 => [None, Some(forced & 2 != 0)],
            6 => [Some(forced & 1 != 0), Some(forced & 2 != 0)],
            7 => [Some(forced & 1 != 0), None],
            _ => [None; 2],
        };
        match cfg >> 22 & 3 {
            _ if self.mode() > 4 => {}
            1 => pins = [Some(false); 2],
            3 if !faulty => pins = [Some(true); 2],
            _ => {}
        }
        if cfg >> 24 & 1 == 0 {
            pins = [None; 2];
        }
        let open_drain = cfg & 1 << 12 != 0;
        for (i, level) in pins.into_iter().enumerate() {
            let drive = match level {
                Some(high) if !(high && open_drain) => Drive::strong(high),
                _ => Drive::Released,
            };
            if self.st.pins[i] != drive {
                self.st.pins[i] = drive;
                ctx.output(Port(i as u16), drive);
            }
        }
    }
    fn pin_level(&self, i: usize) -> bool {
        match self.st.pins[i] {
            Drive::Released => self.st.pin_levels[i],
            driven => driven == Drive::strong(true),
        }
    }

    fn operate(&mut self, op: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let key = std::mem::take(&mut self.st.key);
        let mut ops = SUCCESSFUL;
        match op {
            0 => return Ok(()),
            1 => {
                let open = self.st.unlocked && !self.st.locked_for_good;
                if key == KEY_CONFIG && open && self.st.state == Normal {
                    self.st.state = Config;
                    let clocks = 1 << (self.val(self.cfg_to) + 10);
                    self.start(Timer::Config, clocks, ctx);
                } else {
                    ops = ABORTED;
                }
            }
            2 if key != KEY_NORMAL => ops = ABORTED,
            2 => {
                if self.st.state == Config {
                    self.st.state = Normal;
                    self.stop(Timer::Config, ctx);
                    self.stop(Timer::Toggle, ctx);
                    self.process(ctx);
                }
            }
            3..=7 | 10 => {}
            13 => (0..4).for_each(|i| self.put(self.freeze + i, 0)),
            15 => ops = 0,
            17 => {
                let v = match self.st.state {
                    Normal => self.val(self.ncf_to),
                    _ => self.left(Timer::Alarm, ctx).unwrap_or(0),
                };
                self.put(self.xtmr, v);
            }
            19 => {
                let v = self.left(Timer::Config, ctx).unwrap_or(0x1_FFFF);
                self.put(self.xtmr, v);
            }
            21..=30 => ops = ABORTED,
            _ => return unsupported(format!("CTRL[OPR] = {op} is reserved")),
        }
        self.st.ops = ops;
        Ok(())
    }
    /// Clears software-recoverable flags. An input that is still active keeps its flag.
    fn clear_status(&mut self, bits: u128, ctx: &mut Ctx) {
        if !std::mem::take(&mut self.st.clear_key) {
            self.st.ops = ABORTED;
            return;
        }
        self.st.ops = SUCCESSFUL;
        self.st.fake &= !bits;
        self.st.status &= !(bits & self.mask(self.ncf_cfg) & !self.st.inputs);
        self.release(bits, ctx);
    }
}

fn cause_code(causes: u128, source: u32) -> u32 {
    if causes.is_power_of_two() {
        source << 8 | (causes.trailing_zeros() + 1)
    } else {
        (source | source >> 1) << 8 | 0xFF
    }
}

impl Block for Fccu {
    block_store!("FCCU");

    fn view(&self, h: Hit) -> Option<u32> {
        let v = self.val(h.slot);
        let pins = u32::from(self.pin_level(1)) << 5 | u32::from(self.pin_level(0)) << 4;
        Some(match h.reg.name {
            "CTRL" => v & !0xC0 | self.st.ops << 6,
            "NCF_S" => (self.st.status >> (32 * h.i)) as u32,
            "EINOUT" => v | pins,
            "STAT" => pins | u32::from(self.st.faulty) << 3 | self.st.state as u32,
            _ => v,
        })
    }
    fn steady(&self, _: Hit) -> bool {
        true
    }
    fn get(&mut self, h: Hit, _ctx: &mut Ctx) -> Result<u32, Fault> {
        Ok(self.view(h).unwrap_or(0))
    }

    fn set(&mut self, h: Hit, data: u32, lanes: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let configuring = self.st.state == Config;
        let name = h.reg.name;
        if CONFIG_REGISTERS.contains(&name) && !configuring || name == "CFG_TO" && configuring {
            return Err(Fault::Denied);
        }
        // A key is good only for the next register write.
        if name != "CTRL" {
            self.st.key = 0;
        }
        if name != "NCF_S" {
            self.st.clear_key = false;
        }
        match name {
            "CTRL" => {
                self.store(h, data, lanes);
                return self.operate(data & lanes & 0x1F, ctx);
            }
            "CTRLK" => self.st.key = data,
            "NCFK" => self.st.clear_key = data == KEY_CLEAR,
            "NCF_S" => self.clear_status(u128::from(data) << (32 * h.i), ctx),
            "NCFF" if lanes & 0x7F != 0 => {
                let fault = data & 0x7F;
                if fault >= FAULTS {
                    return unsupported(format!("NCFF code {fault} names no fault input"));
                }
                self.st.fake |= 1 << fault;
                self.raise(1 << fault, ctx);
            }
            "TRANS_LOCK" if lanes & 0xFF != 0 => self.st.unlocked = data & 0x1FF == 0xBC,
            "PERMNT_LOCK" => self.st.locked_for_good |= data & 0x1FF == 0xFF,
            _ => {
                self.store(h, data, lanes);
                match name {
                    "IRQ_STAT" | "IRQ_EN" => self.update_irq(ctx),
                    "EINOUT" => self.update_pins(ctx),
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

impl Peripheral for Fccu {
    block_io!();

    /// Functional resets leave the FCCU and its configuration alone.
    fn reset(&mut self, kind: ResetKind, ctx: &mut Ctx) {
        if kind == ResetKind::Functional {
            return;
        }
        let inputs = self.st.inputs;
        self.st.regs = self.map.reset_values();
        self.st.state = Normal;
        self.st.ops = SUCCESSFUL;
        (self.st.key, self.st.clear_key) = (0, false);
        (self.st.unlocked, self.st.locked_for_good) = (false, false);
        (self.st.fake, self.st.reacted) = (0, 0);
        self.st.status = inputs;
        (self.st.alarm_elapsed, self.st.faulty, self.st.phase) = (false, false, false);
        TIMERS.into_iter().for_each(|t| self.stop(t, ctx));
        self.process(ctx);
    }

    fn event(&mut self, token: Token, ctx: &mut Ctx) {
        let Some(timer) = TIMERS.get(token.0 as usize).copied() else {
            return;
        };
        self.st.ends[timer as usize] = None;
        match timer {
            Timer::Alarm => {
                self.st.alarm_elapsed = true;
                self.process(ctx);
            }
            Timer::Config => {
                for slot in 0..self.st.regs.len() {
                    let name = self.map.name(slot);
                    if CONFIG_REGISTERS.contains(&name) || name == "CFG_TO" || name == "EINOUT" {
                        self.put(slot, self.map.reset_values()[slot]);
                    }
                }
                self.put(self.irq_stat, self.val(self.irq_stat) | CFG_TO_STAT);
                self.st.state = Normal;
                self.stop(Timer::Toggle, ctx);
                self.process(ctx);
            }
            Timer::Hold => self.update_pins(ctx),
            Timer::Toggle => {
                self.st.phase = !self.st.phase;
                self.start(Timer::Toggle, self.half_period(), ctx);
                self.drive_pins(ctx);
            }
            Timer::Fosu => pulse(FOSU_RESET, ctx),
        }
    }
    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        if input == CLOCK_SAFE {
            let count = self.st.clock.count(ctx.now());
            self.st.clock.set(ctx.now(), rate);
            for timer in TIMERS {
                let end = &mut self.st.ends[timer as usize];
                *end = end.map(|e| e.saturating_sub(count));
                self.arm(timer, ctx);
            }
        }
    }
    fn input(&mut self, port: Port, level: Logic, ctx: &mut Ctx) {
        if port == ERROR_INPUT {
            self.trigger(ERROR_INPUT_FAULT, level.known() == Some(true), ctx);
        }
        if let Some(l) = self.st.pin_levels.get_mut(usize::from(port.0)) {
            *l = level.known().unwrap_or(false);
        }
    }
    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        if u32::from(sink) < FAULTS {
            let bit = 1u128 << sink;
            if level && self.st.inputs & bit == 0 {
                self.st.inputs |= bit;
                self.raise(bit, ctx);
            } else if !level {
                self.st.inputs &= !bit;
                self.release(bit, ctx);
            }
        } else if level && (CHIP_MODE..CHIP_MODE + 16).contains(&sink) {
            let entry = 0x80 | u32::from(self.st.state == Failed) << 6 | u32::from(sink & 0xF);
            self.put(self.mcs, self.val(self.mcs) << 8 | entry);
        }
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![
            cap("fault collection, states and reactions", Modeled, "RM 69.5"),
            cap(
                "operation handshake",
                Partial,
                "Operations finish at once; status registers read as live values",
            ),
            cap("EOUT protocols", Modeled, "RM 69.5.7"),
            cap(
                "EOUT toggling time and extended modes",
                Unsupported,
                "CFG[TGL] and CFG[FOME] of the MPC5748G",
            ),
            cap("output supervision (FOSU)", Modeled, "RM 69.7"),
            cap(
                "debug halt",
                Unsupported,
                "CTRL[DEBUG] is stored; the timers keep running in debug mode",
            ),
            cap(
                "glitch filter",
                NotApplicable,
                "RM 7.12.3.4: no effect on this chip",
            ),
        ]
    }
}
