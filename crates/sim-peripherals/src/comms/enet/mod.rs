//! Ethernet MAC with its descriptor DMA, connected at frame level.
//!
//! `Effect::Frame` and `Peripheral::frame` on channel 0 carry the bytes of one frame from the
//! destination address to the check sequence. A frame leaves at the end of its last byte on
//! the line and is received at the time of the call. Preamble, MII signals and collisions
//! are not visible at this level.

mod frame;
mod phy;

pub use frame::crc32;
pub use phy::PhyConfig;

use super::regs::{Fault, Pace, merge, set_irq, unsupported, word_registers};
use crate::{
    Capability, CapabilityStatus, ClockInput, Ctx, Effect, IrqLine, Peripheral, ResetKind, Token,
};
use e200_memory::{BusError, Width};
use frame::Ip;
use phy::Phy;
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;
use std::collections::VecDeque;

/// Clock of the PHY interface: MII transmit clock (4 bits per cycle) or RMII reference
/// clock (2 bits per cycle, or per ten cycles at 10 Mbit/s).
pub const CLOCK_LINE: ClockInput = ClockInput(0);
/// Internal module clock, the source of MDC.
pub const CLOCK_MODULE: ClockInput = ClockInput(1);
/// All events except those of the other lines.
pub const IRQ_ERROR: IrqLine = IrqLine(0);
pub const IRQ_RX: IrqLine = IrqLine(1);
pub const IRQ_TX: IrqLine = IrqLine(2);
/// `trigger` sink for the link state of the PHY. The link is up at power-on.
pub const SINK_LINK: u16 = 0;

const T_LINE: Token = Token(0);
const T_MDC: Token = Token(1);
const T_PAUSE: Token = Token(2);

const EIR: u32 = 0x004;
const EIMR: u32 = 0x008;
const RDAR: u32 = 0x010;
const TDAR: u32 = 0x014;
const ECR: u32 = 0x024;
const MMFR: u32 = 0x040;
const MSCR: u32 = 0x044;
const MIBC: u32 = 0x064;
const RCR: u32 = 0x084;
const TCR: u32 = 0x0C4;
const PALR: u32 = 0x0E4;
const PAUR: u32 = 0x0E8;
const OPD: u32 = 0x0EC;
const IAUR: u32 = 0x118;
const IALR: u32 = 0x11C;
const GAUR: u32 = 0x120;
const GALR: u32 = 0x124;
const TFWR: u32 = 0x144;
const RDSR: u32 = 0x180;
const TDSR: u32 = 0x184;
const MRBR: u32 = 0x188;
const RSFL: u32 = 0x190;
const RSEM: u32 = 0x194;
const RAFL: u32 = 0x19C;
const TIPG: u32 = 0x1AC;
const FTRL: u32 = 0x1B0;
const TACC: u32 = 0x1C0;
const RACC: u32 = 0x1C4;
const COUNTERS: u32 = 0x200;
const COUNTERS_END: u32 = 0x2E4;
const ATCR: u32 = 0x400;
const ATVR: u32 = 0x404;
const ATSTMP: u32 = 0x418;

/// Offset, reset value and writable bits of the stored registers.
const REGISTERS: [(u32, u32, u32); 46] = [
    (EIMR, 0, 0x7FFF_8000),
    (ECR, 0, 0xDE),
    (MMFR, 0, !0),
    (MSCR, 0, 0x7FE),
    (MIBC, 0xC000_0000, 0xA000_0000),
    (RCR, 0x05EE_0001, 0x7FFF_F33F),
    (TCR, 0, 0x3ED),
    (PALR, 0, !0),
    (PAUR, 0x8808, 0xFFFF_0000),
    (OPD, 0x0001_0000, 0xFFFF),
    (IAUR, 0, !0),
    (IALR, 0, !0),
    (GAUR, 0, !0),
    (GALR, 0, !0),
    (TFWR, 0, 0x13F),
    (RDSR, 0, !7),
    (TDSR, 0, !7),
    (MRBR, 0, 0x3FF0),
    (RSFL, 0, 0xFF),
    (RSEM, 0, 0),
    (0x198, 4, 0xFF),
    (RAFL, 4, 0xFF),
    (0x1A0, 0, 0xFF),
    (0x1A4, 4, 0xFF),
    (0x1A8, 8, 0xFF),
    (TIPG, 12, 0x1F),
    (FTRL, 0x7FF, 0x3FFF),
    (TACC, 0, 0x19),
    (RACC, 0, 0xC7),
    (ATCR, 0, 0x9C),
    (ATVR, 0, 0),
    (0x408, 0, !0),
    (0x40C, 0x3B9A_CA00, !0),
    (0x410, 0, 0x7FFF_FFFF),
    (0x414, 0, 0x7F7F),
    (ATSTMP, 0, 0),
    (0x604, 0, 0),
    (0x608, 0, 0x40),
    (0x60C, 0, !0),
    (0x610, 0, 0x40),
    (0x614, 0, !0),
    (0x618, 0, 0x40),
    (0x61C, 0, !0),
    (0x620, 0, 0x40),
    (0x624, 0, !0),
    (EIR, 0, 0),
];

/// MPC5748G registers for rings 1 and 2, coalescing and classification. They reset to zero.
#[rustfmt::skip]
const RING_REGISTERS: [u32; 21] = [
    0x0F0, 0x0F4, 0x0F8, 0x100, 0x104, 0x108, 0x160, 0x164, 0x168, 0x16C, 0x170, 0x174,
    0x1C8, 0x1CC, 0x1D8, 0x1DC, 0x1E0, 0x1E4, 0x1E8, 0x1EC, 0x1F0,
];

// EIR
const BABR: u32 = 0x4000_0000;
const BABT: u32 = 0x2000_0000;
const GRA: u32 = 0x1000_0000;
const TXF: u32 = 0x0800_0000;
const TXB: u32 = 0x0400_0000;
const RXF: u32 = 0x0200_0000;
const RXB: u32 = 0x0100_0000;
const MII: u32 = 0x0080_0000;
const EBERR: u32 = 0x0040_0000;
const PLR: u32 = 0x0004_0000;
const WAKEUP: u32 = 0x0002_0000;
const TS_AVAIL: u32 = 0x0001_0000;
const EVENTS: u32 = 0x7FFF_8000;

const ACTIVE: u32 = 0x0100_0000;

// ECR
const ECR_UNSUPPORTED: u32 = 0xF00;
const DBGEN: u32 = 0x40;
const EN1588: u32 = 0x10;
const SLEEP: u32 = 8;
const MAGICEN: u32 = 4;
const ETHEREN: u32 = 2;
const RESET: u32 = 1;

const MIB_DIS: u32 = 0x8000_0000;
const MIB_CLEAR: u32 = 0x2000_0000;

// RCR
const GRS: u32 = 0x8000_0000;
const NLC: u32 = 0x4000_0000;
const CFEN: u32 = 0x8000;
const RCR_CRCFWD: u32 = 0x4000;
const PAUFWD: u32 = 0x2000;
const PADEN: u32 = 0x1000;
const RMII_10T: u32 = 0x200;
const RMII_MODE: u32 = 0x100;
const FCE: u32 = 0x20;
const BC_REJ: u32 = 0x10;
const PROM: u32 = 8;
const MII_MODE: u32 = 4;
const DRT: u32 = 2;
const LOOP: u32 = 1;

// TCR
const TCR_CRCFWD: u32 = 0x200;
const ADDINS: u32 = 0x100;
const RFC_PAUSE: u32 = 0x10;
const TFC_PAUSE: u32 = 8;
const FDEN: u32 = 4;
const GTS: u32 = 1;

// TFWR, TACC and RACC
const STRFWD: u32 = 0x100;
const PROCHK: u32 = 0x10;
const IPCHK: u32 = 8;
const TX_SHIFT16: u32 = 1;
const RX_SHIFT16: u32 = 0x80;
const LINEDIS: u32 = 0x40;
const PRODIS: u32 = 4;
const IPDIS: u32 = 2;
const PADREM: u32 = 1;

// First halfword of a descriptor
const BD_ACTIVE: u16 = 0x8000;
const BD_WRAP: u16 = 0x2000;
const BD_LAST: u16 = 0x0800;
const TX_CRC: u16 = 0x0400;
const RX_MISS: u16 = 0x0100;
const RX_BC: u16 = 0x0080;
const RX_MC: u16 = 0x0040;
const RX_LG: u16 = 0x0020;
const RX_CR: u16 = 0x0004;
const RX_OV: u16 = 0x0002;
const RX_TR: u16 = 0x0001;
/// Bits of a receive descriptor that belong to software.
const RX_KEEP: u16 = 0x7000;

// Halfword at offset 8
const TX_INT: u16 = 0x4000;
const TX_TS: u16 = 0x2000;
const TX_PINS: u16 = 0x1000;
const TX_IINS: u16 = 0x0800;
/// Launch time and ring selection.
const TX_UNSUPPORTED: u16 = 0x01F0;
const RX_ME: u16 = 0x8000;
const RX_UC: u16 = 0x0100;
const RX_INT: u16 = 0x0080;

/// Receive FIFO: 256 words of 64 bits.
const FIFO_BYTES: usize = 2048;
/// Longest frame that RCR[MAX_FL] can describe.
const LONGEST: usize = 0x3FFF;

/// Differences between the devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnetConfig {
    /// Fixed upper bits of ECR.
    ecr_fixed: u32,
    /// Register set for three rings, which are not modeled.
    rings: bool,
    phy: Option<PhyConfig>,
}

impl EnetConfig {
    pub fn mpc5744p(phy: Option<PhyConfig>) -> Self {
        EnetConfig {
            ecr_fixed: 0xF000_0000,
            rings: false,
            phy,
        }
    }
    /// Both instances. ENET_1 has the MII-Lite interface only, which is the device's concern.
    pub fn mpc5748g(phy: Option<PhyConfig>) -> Self {
        EnetConfig {
            ecr_fixed: 0x7000_0000,
            rings: true,
            phy,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    Idle,
    /// Reads the first 8 bytes of a descriptor, then the next 8 of an enhanced one.
    Status,
    Control,
    /// Transmit: reads the buffer.
    Data,
    /// Transmit: a frame is complete. Receive: an empty buffer waits for a frame.
    Ready,
    /// Writes the queued data and then the descriptor.
    Close,
}

/// One descriptor ring and its DMA channel. It has one bus access at a time.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Ring {
    phase: Phase,
    /// RDAR or TDAR.
    active: bool,
    /// Software wrote RDAR or TDAR during a descriptor read that may be too old.
    again: bool,
    at: u32,
    status: u16,
    length: u16,
    buffer: u32,
    control: u16,
    /// Address, bytes and data.
    writes: VecDeque<(u32, u8, u64)>,
    /// Bytes of the access in progress.
    width: u8,
}

impl Ring {
    fn new() -> Self {
        Ring {
            phase: Phase::Idle,
            active: false,
            again: false,
            at: 0,
            status: 0,
            length: 0,
            buffer: 0,
            control: 0,
            writes: VecDeque::new(),
            width: 0,
        }
    }
    fn last(&self) -> bool {
        self.status & BD_LAST != 0
    }
}

/// A received frame in the FIFO with the descriptor content for its last buffer.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Received {
    data: Vec<u8>,
    stored: usize,
    status: u16,
    control: u16,
    /// Halfwords at offsets A, C and E.
    accelerator: [u16; 3],
    time: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Sending {
    frame: Vec<u8>,
    pause: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct State {
    regs: Vec<u32>,
    counters: Vec<u32>,
    tx: Ring,
    rx: Ring,
    /// Marks bus accesses, so that the result of an abandoned one is ignored.
    epoch: u32,
    /// Bytes read for the next frame.
    gathered: Vec<u8>,
    sending: Option<Sending>,
    fifo: VecDeque<Received>,
    line: Pace,
    /// Line clock tick at which the inter-packet gap ends.
    gap_end: u64,
    /// The transmitter reported its stop with GRA.
    stopped: bool,
    pause: Pace,
    pausing: bool,
    mdc: Pace,
    managing: bool,
    /// MMFR was written while MSCR was zero.
    postponed: bool,
    /// The 1588 timer, which never runs.
    time: u32,
    frozen: bool,
    phy: Phy,
    irqs: u64,
}

impl State {
    fn new(link: bool) -> Self {
        State {
            regs: REGISTERS.map(|r| r.1).to_vec(),
            counters: vec![0; ((COUNTERS_END - COUNTERS) / 4) as usize],
            tx: Ring::new(),
            rx: Ring::new(),
            epoch: 0,
            gathered: Vec::new(),
            sending: None,
            fifo: VecDeque::new(),
            line: Pace::default(),
            gap_end: 0,
            stopped: false,
            pause: Pace::default(),
            pausing: false,
            mdc: Pace::default(),
            managing: false,
            postponed: false,
            time: 0,
            frozen: false,
            phy: Phy::new(link),
            irqs: 0,
        }
    }
}

/// Splits a buffer into naturally aligned accesses of at most 8 bytes.
fn chunk(address: u32, left: usize) -> u8 {
    let aligned = 1 << address.trailing_zeros().min(3);
    let mut bytes = aligned;
    while usize::from(bytes) > left {
        bytes /= 2;
    }
    bytes
}

fn width(bytes: u8) -> Width {
    match bytes {
        8 => Width::Double,
        4 => Width::Word,
        2 => Width::Half,
        _ => Width::Byte,
    }
}

/// Ethernet MAC of the MPC5744P and MPC5748G.
///
/// - Purpose: moves frames between descriptor rings in memory and a frame-level link, with
///   address filtering, check sequences, pause frames, checksum functions and counters.
/// - Rationale: firmware sees rings, flags and line-rate timing; symbols on the MII do not
///   matter to it.
/// - Assumptions: full duplex. A complete frame is read before transmission starts.
/// - Constraints: one ring; the 1588 timer does not run.
///
/// Reference: Req: MCU-030, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Enet {
    config: EnetConfig,
    st: State,
}

impl Enet {
    pub fn new(config: EnetConfig) -> Self {
        Enet {
            config,
            st: State::new(true),
        }
    }

    fn slot(offset: u32) -> Option<usize> {
        REGISTERS.iter().position(|r| r.0 == offset)
    }
    fn reg(&self, offset: u32) -> u32 {
        let value = Self::slot(offset).and_then(|i| self.st.regs.get(i));
        value.copied().unwrap_or(0)
    }
    fn set(&mut self, offset: u32, value: u32) {
        if let Some(r) = Self::slot(offset).and_then(|i| self.st.regs.get_mut(i)) {
            *r = value;
        }
    }
    fn raise(&mut self, events: u32) {
        self.set(EIR, self.reg(EIR) | events);
    }
    fn enabled(&self) -> bool {
        self.reg(ECR) & ETHEREN != 0
    }
    fn enhanced(&self) -> bool {
        self.reg(ECR) & EN1588 != 0
    }
    /// Sleep or hardware freeze.
    fn halted(&self) -> bool {
        let ecr = self.reg(ECR);
        ecr & SLEEP != 0 || (ecr & DBGEN != 0 && self.st.frozen)
    }
    fn own_address(&self) -> [u8; 6] {
        let [a, b, c, d] = self.reg(PALR).to_be_bytes();
        let [e, f, ..] = self.reg(PAUR).to_be_bytes();
        [a, b, c, d, e, f]
    }

    fn valid(&self, st: &State) -> bool {
        st.regs.len() == REGISTERS.len()
            && st.counters.len() == ((COUNTERS_END - COUNTERS) / 4) as usize
            && st.fifo.iter().all(|f| f.stored <= f.data.len())
    }

    fn pk(&self, word: u32) -> Option<u32> {
        let flag = |set: bool, bit: u32| if set { bit } else { 0 };
        Some(match word {
            RDAR => flag(self.st.rx.active, ACTIVE),
            TDAR => flag(self.st.tx.active, ACTIVE),
            ECR => self.reg(ECR) | self.config.ecr_fixed,
            RCR => self.reg(RCR) | flag(self.halted(), GRS),
            TCR => self.reg(TCR) | flag(self.st.pausing, RFC_PAUSE),
            COUNTERS..COUNTERS_END if word != 0x278 && word != 0x27C && word != 0x280 => {
                *self.st.counters.get(((word - COUNTERS) / 4) as usize)?
            }
            _ if self.config.rings && RING_REGISTERS.contains(&word) => 0,
            _ => *self.st.regs.get(Self::slot(word)?)?,
        })
    }

    fn unknown(&self, word: u32) -> Fault {
        if self.config.rings {
            Fault::Unsupported(format!("ENET register {word:#x}"))
        } else {
            Fault::Denied
        }
    }

    fn rd(&mut self, word: u32, _mask: u32, _ctx: &mut Ctx) -> Result<u32, Fault> {
        self.pk(word).ok_or_else(|| self.unknown(word))
    }

    fn wr(&mut self, word: u32, value: u32, mask: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let old = self.pk(word).ok_or_else(|| self.unknown(word))?;
        let value = merge(old, value, mask);
        match word {
            EIR => {
                let ones = value & mask & EVENTS;
                self.set(EIR, old & !ones);
            }
            RDAR | TDAR => {
                if self.enabled() {
                    let ring = self.ring(word == TDAR);
                    ring.active = true;
                    ring.again = ring.phase == Phase::Status;
                    self.fetch(word == TDAR, ctx);
                }
            }
            ECR => return self.write_ecr(value, ctx),
            COUNTERS..COUNTERS_END => return unsupported("write of an ENET counter"),
            EIMR if self.config.rings && value & !EVENTS & 0x7FFF_FFFF != 0 => {
                return unsupported("ENET interrupts of rings 1 and 2");
            }
            RSEM if value != 0 => return unsupported("ENET automatic pause frames"),
            ATCR if value & 0x2001 != 0 => return unsupported("ENET 1588 timer"),
            ATCR if value & 0x0800 != 0 => self.set(ATVR, self.st.time),
            ATCR if value & 0x0200 != 0 => self.st.time = 0,
            ATVR => self.st.time = value,
            0x608 | 0x610 | 0x618 | 0x620 if value & 0x3D != 0 => {
                return unsupported("ENET 1588 timer channels");
            }
            _ if Self::slot(word).is_none() => {
                if value != 0 {
                    return unsupported(format!("ENET register {word:#x} for rings 1 and 2"));
                }
            }
            _ => self.store(word, old, value, ctx)?,
        }
        self.update(ctx);
        Ok(())
    }

    fn store(&mut self, word: u32, old: u32, value: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let mut writable = Self::slot(word).map_or(0, |i| REGISTERS[i].2);
        match word {
            MRBR if !self.config.rings => writable = 0x7F0,
            TCR if self.enabled() => writable &= !FDEN,
            _ => {}
        }
        // Status bits of `pk` are not stored.
        let stored = self.reg(word);
        self.set(word, merge(stored, value, writable));
        match word {
            MMFR if self.reg(MSCR) & 0x7E == 0 => self.st.postponed = true,
            MMFR => self.manage(ctx),
            MSCR if old & 0x7E == 0 && value & 0x7E != 0 && self.st.postponed => self.manage(ctx),
            MIBC if value & MIB_CLEAR != 0 => self.st.counters.fill(0),
            TCR => self.transmit(ctx),
            _ => {}
        }
        Ok(())
    }

    fn write_ecr(&mut self, value: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        if value & ECR_UNSUPPORTED != 0 {
            return unsupported("ENET descriptor byte swapping or S-VLAN detection");
        }
        let was = self.enabled();
        if value & RESET != 0 {
            self.disable(ctx);
            self.st.mdc.stop(T_MDC, ctx);
            (self.st.managing, self.st.postponed) = (false, false);
            self.st.regs = REGISTERS.map(|r| r.1).to_vec();
            self.st.counters.fill(0);
            self.st.time = 0;
            self.update(ctx);
            return Ok(());
        }
        // STOPEN exists on the MPC5744P only.
        let writable = if self.config.rings { 0x5E } else { 0xDE };
        self.set(ECR, value & writable);
        if was && !self.enabled() {
            self.disable(ctx);
        } else if !was && self.enabled() {
            self.enable(ctx);
        }
        self.transmit(ctx);
        self.store_received(ctx);
        self.update(ctx);
        Ok(())
    }

    fn enable(&mut self, ctx: &mut Ctx) {
        let rcr = self.reg(RCR);
        if rcr & MII_MODE == 0 || rcr & (LOOP | RMII_MODE) == LOOP | RMII_MODE {
            ctx.unsupported("ENET interface mode in RCR");
        }
        if self.reg(TCR) & FDEN == 0 && rcr & LOOP == 0 {
            ctx.unsupported("ENET half-duplex carrier sense and collisions");
        }
        self.st.tx.at = self.reg(TDSR);
        self.st.rx.at = self.reg(RDSR);
    }

    /// Abandons all transfers and forgets the ring positions.
    fn disable(&mut self, ctx: &mut Ctx) {
        self.set(ECR, self.reg(ECR) & !ETHEREN);
        let st = &mut self.st;
        st.epoch = st.epoch.wrapping_add(1);
        (st.tx, st.rx) = (Ring::new(), Ring::new());
        st.gathered.clear();
        st.fifo.clear();
        st.sending = None;
        st.line.stop(T_LINE, ctx);
        st.pause.stop(T_PAUSE, ctx);
        (st.pausing, st.stopped) = (false, false);
    }

    fn update(&mut self, ctx: &mut Ctx) {
        let pending = self.reg(EIR) & self.reg(EIMR);
        let irqs = &mut self.st.irqs;
        set_irq(irqs, IRQ_RX.0, pending & (RXF | RXB) != 0, ctx);
        set_irq(irqs, IRQ_TX.0, pending & (TXF | TXB) != 0, ctx);
        let rest = pending & !(RXF | RXB | TXF | TXB);
        set_irq(irqs, IRQ_ERROR.0, rest != 0, ctx);
    }

    /// Starts the management frame in MMFR.
    fn manage(&mut self, ctx: &mut Ctx) {
        self.st.postponed = false;
        if self.st.managing {
            ctx.unsupported("ENET MMFR write during a management frame");
            return;
        }
        let mscr = self.reg(MSCR);
        let bits = if mscr & 0x80 != 0 { 32 } else { 64 };
        let period = 2 * u64::from((mscr >> 1 & 0x3F) + 1);
        self.st.managing = true;
        self.st.mdc.after(bits * period, T_MDC, ctx);
    }

    fn managed(&mut self, ctx: &mut Ctx) {
        self.st.managing = false;
        let mmfr = self.reg(MMFR);
        let (start, op) = (mmfr >> 30, mmfr >> 28 & 3);
        let (address, register) = (mmfr >> 23 & 0x1F, mmfr >> 18 & 0x1F);
        let phy = self.config.phy.filter(|p| u32::from(p.address) == address);
        // The pull-up of MDIO gives ones when no PHY answers.
        let mut data = 0xFFFF;
        let result = match (start, op, phy) {
            (1, 1, Some(_)) => self.st.phy.write(register, mmfr as u16),
            (1, 2, Some(p)) => self.st.phy.read(p, register).map(|v| data = v),
            (1, 1 | 2, None) => Ok(()),
            _ => Err(format!("ENET management frame {mmfr:#010x}")),
        };
        if let Err(what) = result {
            ctx.unsupported(&what);
        }
        if op & 2 != 0 {
            self.set(MMFR, mmfr & 0xFFFF_0000 | u32::from(data));
        }
        self.raise(MII);
    }

    fn ring(&mut self, tx: bool) -> &mut Ring {
        if tx { &mut self.st.tx } else { &mut self.st.rx }
    }

    fn bus_read(&mut self, tx: bool, addr: u32, bytes: u8, ctx: &mut Ctx) {
        let id = self.st.epoch << 1 | u32::from(tx);
        self.ring(tx).width = bytes;
        ctx.push(Effect::BusRead {
            id,
            addr,
            width: width(bytes),
        });
    }

    /// Reads the current descriptor if the ring is active and has nothing else to do.
    fn fetch(&mut self, tx: bool, ctx: &mut Ctx) {
        let ring = self.ring(tx);
        if ring.active && ring.phase == Phase::Idle {
            ring.phase = Phase::Status;
            ring.again = false;
            let at = ring.at;
            self.bus_read(tx, at, 8, ctx);
        }
    }

    fn accessed(&mut self, tx: bool, value: u64, ctx: &mut Ctx) {
        let enhanced = self.enhanced();
        let ring = self.ring(tx);
        match ring.phase {
            Phase::Status => {
                ring.status = (value >> 48) as u16;
                ring.length = (value >> 32) as u16;
                ring.buffer = value as u32;
                ring.control = 0;
                if ring.status & BD_ACTIVE == 0 {
                    ring.phase = Phase::Idle;
                    ring.active = ring.again;
                    self.fetch(tx, ctx);
                } else if enhanced {
                    ring.phase = Phase::Control;
                    let at = ring.at.wrapping_add(8);
                    self.bus_read(tx, at, 8, ctx);
                } else {
                    self.fetched(tx, ctx);
                }
            }
            Phase::Control => {
                ring.control = (value >> 48) as u16;
                self.fetched(tx, ctx);
            }
            Phase::Data => {
                let bytes = usize::from(ring.width.min(8));
                self.st.gathered.extend(&value.to_be_bytes()[8 - bytes..]);
                let ring = &mut self.st.tx;
                ring.buffer = ring.buffer.wrapping_add(bytes as u32);
                ring.length = ring.length.saturating_sub(bytes as u16);
                self.gather(ctx);
            }
            Phase::Close => self.close(tx, ctx),
            Phase::Idle | Phase::Ready => {}
        }
    }

    fn fetched(&mut self, tx: bool, ctx: &mut Ctx) {
        let ring = self.ring(tx);
        if ring.buffer & (if tx { 7 } else { 15 }) != 0 {
            ctx.unsupported("ENET data buffer alignment");
        }
        if tx {
            if ring.control & TX_UNSUPPORTED != 0 {
                ctx.unsupported("ENET launch time or ring selection in a descriptor");
            }
            ring.phase = Phase::Data;
            self.gather(ctx);
        } else {
            ring.phase = Phase::Ready;
            self.store_received(ctx);
        }
    }

    /// Reads the rest of the transmit buffer.
    fn gather(&mut self, ctx: &mut Ctx) {
        let ring = &mut self.st.tx;
        if self.st.gathered.len() > LONGEST {
            ctx.unsupported("ENET transmit frame above 16 KiB");
            self.st.gathered.clear();
            ring.active = false;
            ring.phase = Phase::Idle;
        } else if ring.length > 0 {
            let (at, bytes) = (ring.buffer, chunk(ring.buffer, ring.length.into()));
            self.bus_read(true, at, bytes, ctx);
        } else if ring.last() {
            ring.phase = Phase::Ready;
            self.transmit(ctx);
        } else {
            self.release_tx(ctx);
        }
    }

    /// Gives the transmit descriptor back to software.
    fn release_tx(&mut self, ctx: &mut Ctx) {
        let (enhanced, time) = (self.enhanced(), self.st.time);
        let ring = &mut self.st.tx;
        let at = ring.at;
        if enhanced && ring.last() {
            ring.writes.extend([
                (at.wrapping_add(0xA), 2, 0),
                (at.wrapping_add(0x14), 4, time.into()),
                (at.wrapping_add(0x10), 2, 0x8000),
            ]);
        }
        let status = ring.status & !BD_ACTIVE;
        ring.writes.push_back((at, 2, status.into()));
        ring.phase = Phase::Close;
        self.close(true, ctx);
    }

    /// Issues the next queued write, or finishes the descriptor.
    fn close(&mut self, tx: bool, ctx: &mut Ctx) {
        let id = self.st.epoch << 1 | u32::from(tx);
        let enhanced = self.enhanced();
        let start = self.reg(if tx { TDSR } else { RDSR });
        let ring = self.ring(tx);
        if let Some((addr, bytes, data)) = ring.writes.pop_front() {
            ctx.push(Effect::BusWrite {
                id,
                addr,
                width: width(bytes),
                data,
            });
            return;
        }
        let (last, notify) = if tx {
            (ring.last(), ring.control & TX_INT != 0)
        } else {
            (ring.last(), ring.control & RX_INT != 0)
        };
        ring.phase = Phase::Idle;
        ring.at = if ring.status & BD_WRAP != 0 {
            start
        } else {
            ring.at.wrapping_add(if enhanced { 32 } else { 8 })
        };
        if notify || !enhanced {
            self.raise(match (tx, last) {
                (true, true) => TXF | TXB,
                (true, false) => TXB,
                (false, true) => RXF,
                (false, false) => RXB,
            });
        }
        self.fetch(tx, ctx);
    }

    fn cycles(&self, bytes: usize) -> u64 {
        let rcr = self.reg(RCR);
        let per_byte = match (rcr & RMII_MODE != 0, rcr & RMII_10T != 0) {
            (false, _) => 2,
            (true, false) => 4,
            (true, true) => 40,
        };
        bytes as u64 * per_byte
    }

    /// Starts the next frame on the line if nothing prevents it.
    fn transmit(&mut self, ctx: &mut Ctx) {
        if !self.enabled() || self.st.sending.is_some() {
            return;
        }
        let tcr = self.reg(TCR);
        let pause = tcr & TFC_PAUSE != 0 && !self.halted();
        if pause || tcr & GTS != 0 || self.st.pausing || self.halted() {
            if !self.st.stopped {
                self.st.stopped = true;
                self.raise(GRA);
            }
            if !pause {
                return;
            }
        } else {
            self.st.stopped = false;
        }
        let frame = if pause {
            let mut frame = frame::pause(self.own_address(), self.reg(OPD));
            frame.extend(crc32(&frame).to_le_bytes());
            frame
        } else if self.st.tx.phase == Phase::Ready {
            self.build(ctx)
        } else {
            return;
        };
        let start = self.st.line.tick(ctx).max(self.st.gap_end);
        // Preamble and start delimiter take eight bytes.
        let end = start.saturating_add(self.cycles(frame.len() + 8));
        self.st.sending = Some(Sending { frame, pause });
        self.st.line.at(end, T_LINE, ctx);
    }

    /// Makes the line frame from the gathered bytes.
    fn build(&mut self, ctx: &mut Ctx) -> Vec<u8> {
        let mut frame = std::mem::take(&mut self.st.gathered);
        let (tacc, tcr, tfwr) = (self.reg(TACC), self.reg(TCR), self.reg(TFWR));
        let ring = &self.st.tx;
        if tacc & TX_SHIFT16 != 0 {
            frame.drain(..frame.len().min(2));
        }
        if tcr & ADDINS != 0 && frame.len() >= 12 {
            frame[6..12].copy_from_slice(&self.own_address());
        }
        let header = ring.control & TX_IINS != 0 || tacc & IPCHK != 0;
        let protocol = ring.control & TX_PINS != 0 || tacc & PROCHK != 0;
        if (header || protocol)
            && let Some(ip) = Ip::find(&frame)
        {
            let watermark = (tfwr & 0x3F).max(1) as usize * 64;
            if tfwr & STRFWD == 0 && frame.len() > watermark {
                ctx.unsupported("ENET checksum insertion without store and forward");
            }
            if header {
                ip.insert_header_checksum(&mut frame);
            }
            if protocol {
                ip.insert_protocol_checksum(&mut frame);
            }
        }
        if ring.status & TX_CRC != 0 && tcr & TCR_CRCFWD == 0 {
            frame.resize(frame.len().max(60), 0);
            frame.extend(crc32(&frame).to_le_bytes());
        }
        frame
    }

    fn sent(&mut self, ctx: &mut Ctx) {
        self.st.line.done();
        let Some(Sending { frame, pause }) = self.st.sending.take() else {
            return;
        };
        let gap = match self.reg(TIPG) {
            n @ 8..=26 => n as usize,
            _ => 12,
        };
        self.st.gap_end = self.st.line.tick(ctx).saturating_add(self.cycles(gap));
        let good = self.count_frame(COUNTERS, &frame);
        if good {
            self.count(0x24C, 1);
            self.count(0x274, frame.len());
        }
        if frame.len() > self.max_length() {
            self.raise(BABT);
        }
        if pause {
            self.count(0x270, 1);
            self.set(TCR, self.reg(TCR) & !TFC_PAUSE);
        } else {
            if self.st.tx.control & TX_TS != 0 {
                self.set(ATSTMP, self.st.time);
                self.raise(TS_AVAIL);
            }
            self.release_tx(ctx);
        }
        if self.reg(RCR) & LOOP != 0 {
            self.receive(&frame, ctx);
        } else if self.st.phy.link || self.config.phy.is_none() {
            ctx.push(Effect::Frame {
                channel: 0,
                bytes: frame,
            });
        }
        self.transmit(ctx);
    }

    fn max_length(&self) -> usize {
        (self.reg(RCR) >> 16 & 0x3FFF) as usize
    }

    fn count(&mut self, offset: u32, amount: usize) {
        // The octet counters have 32 bits, the others 16.
        let mask = match offset {
            0x244 | 0x274 | 0x2C4 | 0x2E0 => !0,
            _ => 0xFFFF,
        };
        let enabled = self.reg(MIBC) & (MIB_DIS | MIB_CLEAR) == 0;
        let index = (offset.wrapping_sub(COUNTERS) / 4) as usize;
        if let (true, Some(c)) = (enabled, self.st.counters.get_mut(index)) {
            *c = c.wrapping_add(amount as u32) & mask;
        }
    }

    /// Counts a frame in the RMON group at `base` and tells whether its CRC is correct.
    fn count_frame(&mut self, base: u32, frame: &[u8]) -> bool {
        let good = frame::check(frame).1;
        let length = frame.len();
        self.count(base + 0x04, 1);
        self.count(base + 0x44, length);
        if frame.starts_with(&[0xFF; 6]) {
            self.count(base + 0x08, 1);
        } else if frame.first().is_some_and(|b| b & 1 != 0) {
            self.count(base + 0x0C, 1);
        }
        if !good {
            self.count(base + 0x10, 1);
        }
        let odd = if length < 64 {
            Some(if good { 0x14 } else { 0x1C })
        } else if length > self.max_length() {
            Some(if good { 0x18 } else { 0x20 })
        } else {
            None
        };
        if let Some(offset) = odd {
            self.count(base + offset, 1);
        }
        let bucket = match length {
            0..64 => return good,
            64 => 0x28,
            65..128 => 0x2C,
            128..256 => 0x30,
            256..512 => 0x34,
            512..1024 => 0x38,
            1024..2048 => 0x3C,
            _ => 0x40,
        };
        self.count(base + bucket, 1);
        good
    }

    /// Whether the address passes the filters, and whether only promiscuous mode lets it pass.
    fn accepts(&self, address: &[u8]) -> (bool, bool) {
        let rcr = self.reg(RCR);
        let listed = |upper: u32, lower: u32| {
            let bit = frame::hash(address);
            let table = u64::from(self.reg(upper)) << 32 | u64::from(self.reg(lower));
            table >> bit & 1 != 0
        };
        let hit = if address == [0xFF; 6] {
            rcr & BC_REJ == 0
        } else if address[0] & 1 != 0 {
            listed(GAUR, GALR)
        } else {
            address == self.own_address() || listed(IAUR, IALR)
        };
        (hit || rcr & PROM != 0, !hit)
    }

    fn receive(&mut self, line: &[u8], ctx: &mut Ctx) {
        let (rcr, ecr, racc) = (self.reg(RCR), self.reg(ECR), self.reg(RACC));
        if ecr & SLEEP != 0 {
            let own = self.own_address();
            let for_us = line.starts_with(&own) || line.first().is_some_and(|b| b & 1 != 0);
            let magic = frame::is_magic(frame::check(line).0, own);
            if ecr & MAGICEN != 0 && for_us && magic {
                self.raise(WAKEUP);
            }
            return;
        }
        if self.halted() || (rcr & DRT != 0 && self.st.sending.is_some()) {
            return;
        }
        if line.len() < 64 || line.len() > LONGEST {
            self.count_frame(COUNTERS + 0x80, line);
            ctx.unsupported("ENET reception of a frame below 64 bytes or above 16 KiB");
            return;
        }
        let (body, good) = frame::check(line);
        let (destination, rest) = body.split_at(6);
        let control = frame::half(rest, 6) == Some(frame::TYPE_CONTROL);
        let is_pause = control && frame::half(rest, 8) == Some(1);
        let (accepted, miss) = self.accepts(destination);
        if !accepted && !(is_pause && destination == frame::PAUSE_ADDRESS) {
            return;
        }
        self.count_frame(COUNTERS + 0x80, line);
        if good {
            self.count(0x2CC, 1);
            self.count(0x2E0, line.len());
        } else {
            self.count(0x2D0, 1);
        }
        if is_pause && good {
            self.count(0x2DC, 1);
            if rcr & FCE != 0 {
                self.pause_for(frame::half(rest, 10).unwrap_or(0), ctx);
            }
            if rcr & PAUFWD == 0 {
                return;
            }
        } else if control && rcr & CFEN != 0 {
            return;
        }

        let (vlan, kind, start) = frame::ethertype(body);
        let (payload, declared) = (body.len() - start, usize::from(kind));
        // Frames below the minimum payload are padded, so the length cannot be checked.
        let minimum = if vlan.is_some() { 42 } else { 46 };
        let bad_length = rcr & NLC != 0
            && kind < 0x600
            && (declared > payload || (declared >= minimum && declared != payload));
        let long = line.len() > self.max_length();
        if bad_length {
            self.raise(PLR);
        }
        if long {
            self.raise(BABR);
        }
        // Discarding needs the complete frame in the FIFO.
        let can_discard = self.reg(RSFL) == 0;
        if can_discard && racc & LINEDIS != 0 && (!good || long || bad_length) {
            return;
        }

        let ip = Ip::find(body);
        let header_ok = ip.as_ref().is_some_and(|ip| ip.header_ok(body));
        let protocol_ok = ip.as_ref().and_then(|ip| ip.protocol_ok(body));
        if can_discard
            && ((racc & IPDIS != 0 && ip.is_some() && !header_ok)
                || (racc & PRODIS != 0 && header_ok && protocol_ok == Some(false)))
        {
            return;
        }
        let mut accelerator = [0x0030, 0, 0];
        if let Some(tag) = vlan {
            accelerator[0] |= tag & 0xE000 | 0x0004;
        }
        if let Some(ip) = ip.as_ref().filter(|_| header_ok) {
            accelerator[0] &= !0x0020;
            if protocol_ok == Some(true) {
                accelerator[0] &= !0x0010;
            }
            accelerator[0] |= if ip.v6 { 2 } else { u16::from(ip.fragment) };
            accelerator[1] = ip.header_words(body) << 11 | u16::from(ip.protocol);
            accelerator[2] = ip.payload_sum(body) as u16;
        }

        let mut data = match &ip {
            Some(ip) if racc & PADREM != 0 => &body[..ip.payload.end],
            _ if rcr & PADEN != 0 && declared < minimum => &body[..start + declared],
            _ if rcr & (PADEN | RCR_CRCFWD) != 0 => body,
            _ => line,
        }
        .to_vec();
        let mut status = if destination == [0xFF; 6] {
            RX_BC
        } else if destination[0] & 1 != 0 {
            RX_MC
        } else {
            0
        };
        let mut control = if status == 0 { RX_UC } else { 0 };
        for (set, bit) in [(miss, RX_MISS), (long, RX_LG), (!good, RX_CR)] {
            status |= if set { bit } else { 0 };
        }
        let limit = self.reg(FTRL) as usize;
        if line.len() > limit {
            data.truncate(limit);
            status |= RX_TR | RX_CR;
        }
        if racc & RX_SHIFT16 != 0 {
            data.splice(0..0, [0, 0]);
        }
        let used: usize = self.st.fifo.iter().map(|f| f.data.len() - f.stored).sum();
        let room = FIFO_BYTES
            .saturating_sub(self.reg(RAFL) as usize * 8)
            .saturating_sub(used);
        // With an empty buffer at hand the DMA drains the FIFO during reception.
        if data.len() > room && !(self.st.fifo.is_empty() && self.st.rx.active) {
            self.count(0x2D8, 1);
            data.truncate(room);
            status = status & !(RX_MISS | RX_LG | RX_CR) | RX_OV;
            control |= RX_ME;
        }
        if !data.is_empty() {
            self.st.fifo.push_back(Received {
                data,
                stored: 0,
                status,
                control,
                accelerator,
                time: self.st.time,
            });
        }
        self.store_received(ctx);
    }

    fn pause_for(&mut self, quanta: u16, ctx: &mut Ctx) {
        self.st.pause.stop(T_PAUSE, ctx);
        self.st.pausing = quanta != 0;
        if self.st.pausing {
            // One quantum is 512 bit times.
            let cycles = self.cycles(64) * u64::from(quanta);
            self.st.pause.after(cycles, T_PAUSE, ctx);
        }
        self.transmit(ctx);
    }

    /// Moves received data into the empty buffer at hand.
    fn store_received(&mut self, ctx: &mut Ctx) {
        let enhanced = self.enhanced();
        let size = self.reg(MRBR) as usize;
        if self.st.rx.phase != Phase::Ready {
            return;
        }
        let Some(received) = self.st.fifo.front_mut() else {
            return;
        };
        if size == 0 {
            ctx.unsupported("ENET receive buffer size of zero");
            self.st.fifo.clear();
            return;
        }
        let ring = &mut self.st.rx;
        let mut rest = &received.data[received.stored..];
        rest = &rest[..rest.len().min(size)];
        let stored = rest.len();
        let mut at = ring.buffer;
        while !rest.is_empty() {
            let bytes = chunk(at, rest.len());
            let (part, next) = rest.split_at(bytes.into());
            let value = part.iter().fold(0, |v, b| v << 8 | u64::from(*b));
            ring.writes.push_back((at, bytes, value));
            at = at.wrapping_add(bytes.into());
            rest = next;
        }
        received.stored += stored;
        let last = received.stored == received.data.len();
        ring.status &= RX_KEEP;
        let mut length = stored;
        let mut control = ring.control & RX_INT | received.control & RX_UC;
        if last {
            ring.status |= received.status | BD_LAST;
            length = received.data.len();
            control |= received.control;
        }
        let base = ring.at;
        if enhanced {
            ring.writes
                .push_back((base.wrapping_add(8), 2, control.into()));
            if last {
                let [a, c, e] = received.accelerator.map(u64::from);
                ring.writes.extend([
                    (base.wrapping_add(0xA), 2, a),
                    (base.wrapping_add(0xC), 4, c << 16 | e),
                    (base.wrapping_add(0x14), 4, received.time.into()),
                    (base.wrapping_add(0x10), 2, 0x8000),
                ]);
            }
        }
        let head = u64::from(ring.status) << 16 | length as u64;
        ring.writes.push_back((base, 4, head));
        ring.phase = Phase::Close;
        if last {
            self.st.fifo.pop_front();
        }
        self.close(false, ctx);
    }
}

impl Peripheral for Enet {
    word_registers!();

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        self.disable(ctx);
        self.st.mdc.stop(T_MDC, ctx);
        let old = std::mem::replace(&mut self.st, State::new(true));
        self.st.phy = Phy::new(old.phy.link);
        (self.st.line, self.st.pause, self.st.mdc) = (old.line, old.pause, old.mdc);
        (self.st.gap_end, self.st.epoch) = (old.gap_end, old.epoch);
        (self.st.frozen, self.st.irqs) = (old.frozen, old.irqs);
        self.update(ctx);
    }

    fn event(&mut self, token: Token, ctx: &mut Ctx) {
        match token {
            T_LINE => self.sent(ctx),
            T_MDC => {
                self.st.mdc.done();
                self.managed(ctx);
            }
            _ => {
                self.st.pause.done();
                self.st.pausing = false;
                self.transmit(ctx);
            }
        }
        self.update(ctx);
    }

    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        if input == CLOCK_MODULE {
            self.st.mdc.change(rate, T_MDC, ctx);
        } else if input == CLOCK_LINE {
            self.st.pause.change(rate, T_PAUSE, ctx);
            if let Some(moved) = self.st.line.change(rate, T_LINE, ctx) {
                self.st.gap_end = self.st.gap_end.saturating_sub(moved);
            }
        }
    }

    fn trigger(&mut self, sink: u16, level: bool, _ctx: &mut Ctx) {
        if sink == SINK_LINK {
            self.st.phy.set_link(level);
        }
    }

    fn bus_complete(&mut self, id: u32, result: Result<u64, BusError>, ctx: &mut Ctx) {
        if id >> 1 != self.st.epoch & (u32::MAX >> 1) || !self.enabled() {
            return;
        }
        match result {
            Ok(value) => self.accessed(id & 1 != 0, value, ctx),
            Err(_) => {
                self.disable(ctx);
                self.raise(EBERR);
            }
        }
        self.update(ctx);
    }

    fn frame(&mut self, channel: u16, bytes: &[u8], ctx: &mut Ctx) {
        let connected = self.st.phy.link || self.config.phy.is_none();
        if channel == 0 && self.enabled() && connected && self.reg(RCR) & LOOP == 0 {
            self.receive(bytes, ctx);
            self.update(ctx);
        }
    }

    fn freeze(&mut self, frozen: bool, ctx: &mut Ctx) {
        self.st.frozen = frozen;
        self.transmit(ctx);
        self.update(ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        use CapabilityStatus::*;
        [
            ("ENET frames, descriptors, filters and pause frames", Modeled, "MPC5744P RM 53.5"),
            (
                "ENET address hash",
                Partial,
                "The bit order of the CRC in the hash is assumed; compare it with hardware",
            ),
            ("ENET checksum functions", Modeled, "MPC5744P RM 53.5.8"),
            (
                "ENET line interface",
                Partial,
                "Complete frames at line rate; no MII signals, symbol errors or truncated fragments",
            ),
            (
                "ENET FIFO thresholds",
                Partial,
                "Frames are read completely before transmission; underrun does not occur",
            ),
            (
                "ENET PHY",
                Partial,
                "Generic clause 22 registers 0 to 5; link state from the device",
            ),
            ("ENET half-duplex collisions", Unsupported, "MPC5744P RM 53.5.5.5"),
            ("ENET 1588 timer", Unsupported, "Time stamps hold the stopped timer value"),
            ("ENET rings 1 and 2, coalescing", Unsupported, "MPC5748G RM 42.5"),
            ("ENET S-VLAN detection", Unsupported, "MPC5748G RM 42.5.5"),
        ]
        .into_iter()
        .map(|(feature, status, note)| Capability {
            feature: feature.into(),
            status,
            note: note.into(),
        })
        .collect()
    }
}
