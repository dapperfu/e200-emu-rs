//! FlexCAN controller of the MPC5744P (classic CAN) and the MPC5748G (classic CAN and CAN FD).

use super::can::{
    BitCycles, BitEngine, BitTiming, CanError, CanFormat, CanFrame, CanIndication, CanLink,
    CanRequest, Confinement, EngineEvent, EngineMode, FdLink, FdTiming, FrameClock,
    INTERMISSION_BITS,
};
use super::regs::{Fault, merge, set_dma, set_irq, unsupported, word_registers};
use crate::{
    Capability, CapabilityStatus, ClockInput, Ctx, DmaLine, Effect, IrqLine, Peripheral, Port,
    ResetKind, Token,
};
use e200_memory::Width;
use serde::{Deserialize, Serialize};
use sim_kernel::{Rate, SimTime, TickClock};
use sim_nets::{Drive, Logic};

/// CAN_TX output.
pub const PORT_TX: Port = Port(0);
/// CAN_RX input.
pub const PORT_RX: Port = Port(1);
/// Oscillator clock, selected by CTRL1[CLKSRC] = 0.
pub const CLOCK_OSCILLATOR: ClockInput = ClockInput(0);
/// Peripheral clock, selected by CTRL1[CLKSRC] = 1.
pub const CLOCK_PERIPHERAL: ClockInput = ClockInput(1);
/// Errors, also those of the CAN FD data phase.
pub const IRQ_ERROR: IrqLine = IrqLine(0);
pub const IRQ_BUS_OFF: IrqLine = IrqLine(1);
pub const IRQ_TX_WARNING: IrqLine = IrqLine(2);
pub const IRQ_RX_WARNING: IrqLine = IrqLine(3);
pub const IRQ_BUS_OFF_DONE: IrqLine = IrqLine(4);
/// Line 8 covers message buffers 0 to 3, line 9 buffers 4 to 7, and so on. Devices OR the
/// lines that share a vector.
pub const IRQ_BUFFERS: IrqLine = IrqLine(8);
/// Receive FIFO request (MPC5748G).
pub const DMA_FIFO: DmaLine = DmaLine(0);

const T_HANDSHAKE: Token = Token(0);
const T_SOFT_RESET: Token = Token(1);
const T_SYNC: Token = Token(2);
const T_RECOVER: Token = Token(3);
const T_LOCAL_END: Token = Token(4);
const T_MOVE: Token = Token(5);
const T_ENGINE: Token = Token(6);

// MCR
const MDIS: u32 = 1 << 31;
const FRZ: u32 = 1 << 30;
const RFEN: u32 = 1 << 29;
const HALT: u32 = 1 << 28;
const NOTRDY: u32 = 1 << 27;
const SOFTRST: u32 = 1 << 25;
const FRZACK: u32 = 1 << 24;
const WRNEN: u32 = 1 << 21;
const LPMACK: u32 = 1 << 20;
const SRXDIS: u32 = 1 << 17;
const IRMQ: u32 = 1 << 16;
const DMA: u32 = 1 << 15;
const PNET_EN: u32 = 1 << 14;
const LPRIOEN: u32 = 1 << 13;
const AEN: u32 = 1 << 12;
const FDEN: u32 = 1 << 11;
const MCR_RESET: u32 = 0xD080_000F;
/// SUPV, WRNEN, SRXDIS, IRMQ, LPRIOEN, AEN, IDAM and MAXMB.
const MCR_FREEZE_ONLY: u32 = RFEN | 0x00A3_337F;

// CTRL1
const CTRL1_TIMING: u32 = 0xFFFF_0007;
const BOFFMSK: u32 = 1 << 15;
const ERRMSK: u32 = 1 << 14;
const CLKSRC: u32 = 1 << 13;
const LPB: u32 = 1 << 12;
const TWRNMSK: u32 = 1 << 11;
const RWRNMSK: u32 = 1 << 10;
const SMP: u32 = 1 << 7;
const BOFFREC: u32 = 1 << 6;
const TSYN: u32 = 1 << 5;
const LBUF: u32 = 1 << 4;
const LOM: u32 = 1 << 3;

// CTRL2
const ERRMSK_FAST: u32 = 1 << 31;
const BOFFDONEMSK: u32 = 1 << 30;
const ECRWRE: u32 = 1 << 29;
const WRMFRZ: u32 = 1 << 28;
const MRP: u32 = 1 << 18;
const RRS: u32 = 1 << 17;
const EACEN: u32 = 1 << 16;
const TIMER_SRC: u32 = 1 << 15;
const PREXCEN: u32 = 1 << 14;
const ISOCANFDEN: u32 = 1 << 12;

// ESR1
const ERROVR: u32 = 1 << 21;
const ERRINT_FAST: u32 = 1 << 20;
const BOFFDONEINT: u32 = 1 << 19;
const SYNCH: u32 = 1 << 18;
const TWRNINT: u32 = 1 << 17;
const RWRNINT: u32 = 1 << 16;
/// BIT1ERR to STFERR, and the same flags for the data phase of CAN FD frames with BRS.
const ERROR_BITS: u32 = 0xDC00_FC00;
const TXWRN: u32 = 1 << 9;
const RXWRN: u32 = 1 << 8;
const IDLE: u32 = 1 << 7;
const TX: u32 = 1 << 6;
const RX: u32 = 1 << 3;
const BOFFINT: u32 = 1 << 2;
const ERRINT: u32 = 1 << 1;

// FDCTRL
const FDRATE: u32 = 1 << 31;
const TDCEN: u32 = 1 << 15;
const FDCTRL_RESET: u32 = FDRATE | 1 << 8;
/// MBDSR2, MBDSR1, MBDSR0, TDCEN and TDCOFF.
const FDCTRL_FREEZE_ONLY: u32 = 0x00DB_9F00;
const TDCVAL: u32 = 0x3F;
const FDCBT_FIELDS: u32 = 0x3FF7_7CE7;

// Message buffer codes
const RX_INACTIVE: u32 = 0x0;
const FULL: u32 = 0x2;
const EMPTY: u32 = 0x4;
const OVERRUN: u32 = 0x6;
const TX_INACTIVE: u32 = 0x8;
const ABORT: u32 = 0x9;
const RANSWER: u32 = 0xA;
const TX_DATA: u32 = 0xC;
const TANSWER: u32 = 0xE;
const CS_EDL: u32 = 1 << 31;
const CS_BRS: u32 = 1 << 30;
const CS_ESI: u32 = 1 << 29;
const CS_IDE: u32 = 1 << 21;
const CS_RTR: u32 = 1 << 20;
const CS_SRR: u32 = 1 << 22;

const RAM_BASE: u32 = 0x80;
const RAM_WORDS: usize = (0xAE0 - 0x80) / 4;
/// With CAN FD the message buffers fill three blocks. Each has its own payload size.
const BLOCKS: u32 = 3;
const BLOCK_SIZE: u32 = 512;
const BLOCKS_END: u32 = RAM_BASE + BLOCKS * BLOCK_SIZE;
/// Fills data bytes that the length code asks for and the message buffer does not have.
const PADDING: u8 = 0xCC;
const GAP: &str = "FlexCAN memory between the message buffers of two CAN FD blocks";
const RXIMR_BASE: u32 = 0x880;
const FIFO_DEPTH: usize = 6;
const FIFO_AVAILABLE: u128 = 1 << 5;
const FIFO_WARNING: u128 = 1 << 6;
const FIFO_OVERFLOW: u128 = 1 << 7;

/// How the controller reaches the bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CanFidelity {
    /// Whole frames through `Effect::Frame`, as `CanRequest` and `CanIndication`. The TX port
    /// stays recessive. Cannot demonstrate pin-level timing (BOARD-014).
    Frame,
    /// Bits through `PORT_TX` and `PORT_RX`.
    Bit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    /// ECC registers. The manual describes no CAN FD.
    Mpc5744p,
    /// CAN FD registers. `pretended_networking` is true for FlexCAN_0.
    Mpc5748g { pretended_networking: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlexCanConfig {
    family: Family,
    mailboxes: u16,
    fidelity: CanFidelity,
}

impl FlexCanConfig {
    /// MPC5744P Reference Manual Rev. 6, 7.10.1 and chapter 45.
    pub fn mpc5744p(fidelity: CanFidelity) -> Self {
        FlexCanConfig {
            family: Family::Mpc5744p,
            mailboxes: 64,
            fidelity,
        }
    }
    /// MPC5748G Reference Manual Rev. 7.1, chapter 43.
    pub fn mpc5748g(instance: u8, fidelity: CanFidelity) -> Self {
        FlexCanConfig {
            family: Family::Mpc5748g {
                pretended_networking: instance == 0,
            },
            mailboxes: 96,
            fidelity,
        }
    }
    fn ctrl2_reset(&self) -> u32 {
        match self.family {
            Family::Mpc5744p => 0x0080_0000,
            Family::Mpc5748g { .. } => 0x0060_0000,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Mode {
    Disabled,
    Frozen,
    Running,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Destination {
    Fifo { hit: u16 },
    Mailbox(u16),
}

/// A received frame on its way to its destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Move {
    to: Destination,
    frame: CanFrame,
    stamp: u16,
}

/// The mailbox whose frame is on the bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Flight {
    mailbox: u16,
    frame: CanFrame,
    /// Software rewrote the mailbox, so the outcome is not reported there.
    orphaned: bool,
    abort: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    oscillator: Option<Rate>,
    peripheral: Option<Rate>,
    debug: bool,
    mode: Mode,
    handshake: bool,
    soft_reset: bool,
    mcr: u32,
    ctrl1: u32,
    ctrl2: u32,
    cbt: u32,
    esr1: u32,
    esr2: u32,
    fdctrl: u32,
    fdcbt: u32,
    /// Mailbox and CRC of the last transmission. `None` when the CRC is not known.
    crc: (u16, Option<u32>),
    rxfir: u32,
    iflag: u128,
    imask: u128,
    /// RXMGMASK, RX14MASK, RX15MASK, RXFGMASK.
    masks: [u32; 4],
    mecr: u32,
    /// ERRIAR, ERRIDPR, ERRIPPR.
    injection: [u32; 3],
    ram: Vec<u32>,
    timer: u16,
    timer_clock: Option<TickClock>,
    stamp: u16,
    locked: Option<u16>,
    /// Buffers whose content was read and unlocked since the last reception.
    serviced: u128,
    moving: Option<Move>,
    /// Frame that waits until its mailbox is unlocked.
    waiting: Option<Move>,
    fifo: Vec<(CanFrame, u16, u16)>,
    offered: Option<(u16, CanFrame)>,
    flight: Option<Flight>,
    /// Error counters live here for both fidelities.
    engine: BitEngine,
    /// Frame level: errors in data phases with the data bit rate.
    fast_errors: Confinement,
    engine_at: Option<SimTime>,
    /// Frame level: whether a frame is on the bus, and if this node sends it.
    busy: Option<bool>,
    synced: bool,
    idle: bool,
    /// Frame level: start of the current recessive stretch.
    quiet: Option<SimTime>,
    recovery: u16,
    recovery_held: bool,
    irq: u64,
    dma: u64,
    tx_level: bool,
}

/// Purpose: FlexCAN message buffers, FIFO, arbitration, matching and error state.
/// Rationale: Both fidelities share the mailbox logic. Only the path to the bus differs.
/// Constraints: Arbitration, matching and move-in take no time, so TASD has no effect. Mode
/// handshakes take 1 or 2 CAN bits, within the limits the manual gives.
/// Reference: Req: MCU-008, MCU-010, MCU-024, BOARD-011, BOARD-012, plans/20261230_215228_e200-sim-parallel-build.md
/// Reference: MPC5744P Reference Manual Rev. 6, chapter 45
/// Reference: MPC5748G Reference Manual Rev. 7.1, chapter 43
pub struct FlexCan {
    cfg: FlexCanConfig,
    st: State,
}

impl FlexCan {
    pub fn new(cfg: FlexCanConfig) -> Self {
        FlexCan {
            cfg,
            st: State {
                oscillator: None,
                peripheral: None,
                debug: false,
                mode: Mode::Disabled,
                handshake: false,
                soft_reset: false,
                mcr: MCR_RESET,
                ctrl1: 0,
                ctrl2: cfg.ctrl2_reset(),
                cbt: 0,
                esr1: 0,
                esr2: 0,
                fdctrl: FDCTRL_RESET,
                fdcbt: 0,
                crc: (0, Some(0)),
                rxfir: 0,
                iflag: 0,
                imask: 0,
                masks: [u32::MAX; 4],
                mecr: 0x800C_0080,
                injection: [0; 3],
                ram: vec![0; RAM_WORDS],
                timer: 0,
                timer_clock: None,
                stamp: 0,
                locked: None,
                serviced: 0,
                moving: None,
                waiting: None,
                fifo: Vec::new(),
                offered: None,
                flight: None,
                engine: BitEngine::default(),
                fast_errors: Confinement::default(),
                engine_at: None,
                busy: None,
                synced: false,
                idle: false,
                quiet: None,
                recovery: 0,
                recovery_held: false,
                irq: 0,
                dma: 0,
                tx_level: true,
            },
        }
    }

    fn valid(&self, s: &State) -> bool {
        s.ram.len() == RAM_WORDS
            && s.fifo.len() <= FIFO_DEPTH
            && [
                s.offered.map(|o| o.0),
                s.locked,
                s.flight.map(|f| f.mailbox),
            ]
            .iter()
            .flatten()
            .all(|&mb| mb < self.cfg.mailboxes)
            && [s.moving, s.waiting]
                .iter()
                .flatten()
                .all(|m| !matches!(m.to, Destination::Mailbox(mb) if mb >= self.cfg.mailboxes))
    }

    // ----- configuration -----

    fn has(&self, bit: u32) -> bool {
        self.st.mcr & bit != 0
    }
    fn is_fd_family(&self) -> bool {
        matches!(self.cfg.family, Family::Mpc5748g { .. })
    }

    fn fd_enabled(&self) -> bool {
        self.has(FDEN)
    }

    /// Protocol engine clock.
    fn engine_clock(&self) -> Option<Rate> {
        if self.st.ctrl1 & CLKSRC != 0 {
            self.st.peripheral
        } else {
            self.st.oscillator
        }
    }

    /// Bit timing of the nominal bit rate.
    fn timing(&self) -> Option<BitTiming> {
        let s = &self.st;
        let (prescaler, jump, prop, seg1, seg2) = if s.cbt >> 31 != 0 {
            let c = s.cbt;
            (
                c >> 21 & 0x3FF,
                c >> 16 & 0x1F,
                c >> 10 & 0x3F,
                c >> 5 & 0x1F,
                c & 0x1F,
            )
        } else {
            let c = s.ctrl1;
            (c >> 24, c >> 22 & 3, c & 7, c >> 19 & 7, c >> 16 & 7)
        };
        Some(BitTiming {
            quantum: self.engine_clock()?.divided_by(u64::from(prescaler) + 1)?,
            segment1: prop + seg1 + 2,
            segment2: seg2 + 1,
            jump_width: jump + 1,
            triple_sampling: s.ctrl1 & SMP != 0,
        })
    }

    fn bit_rate(&self) -> Option<Rate> {
        self.timing()?.bit_rate()
    }

    /// Bit timing of both bit rates. `None` while CAN FD is off.
    fn fd_link(&self) -> Option<FdLink> {
        if !self.fd_enabled() {
            return None;
        }
        let nominal = self.timing()?;
        let cbt = self.st.cbt >> 31 != 0;
        let prescaler = if cbt {
            self.st.cbt >> 21 & 0x3FF
        } else {
            self.st.ctrl1 >> 24
        };
        let cycles = |prescaler: u32, before: u32, after: u32| BitCycles {
            bit: (prescaler + 1) * (before + after),
            sample: (prescaler + 1) * before,
        };
        let c = self.st.fdcbt;
        // Synchronization segment, FPROPSEG and FPSEG1. FPROPSEG counts without an offset.
        let before = 1 + (c >> 10 & 0x1F) + (c >> 5 & 7) + 1;
        Some(FdLink {
            timing: FdTiming {
                clock: self.engine_clock()?,
                nominal: cycles(prescaler, 1 + nominal.segment1, nominal.segment2),
                data: cycles(c >> 20 & 0x3FF, before, (c & 7) + 1),
            },
            iso: self.st.ctrl2 & ISOCANFDEN != 0,
        })
    }

    /// Times of the bits of a frame that starts at `sof`.
    fn frame_clock(&self, sof: SimTime, frame: &CanFrame) -> Option<FrameClock> {
        let fd = self.fd_link().map(|l| l.timing);
        Some(FrameClock::new(sof, self.bit_rate()?, fd, frame))
    }

    fn after_bits(&self, from: SimTime, bits: u64) -> SimTime {
        self.bit_rate()
            .and_then(|r| TickClock::new(from, r).edge(bits).ok())
            .unwrap_or(SimTime::MAX)
    }

    fn bits_between(&self, from: SimTime, to: SimTime) -> u64 {
        self.bit_rate()
            .map_or(0, |r| TickClock::new(from, r).ticks_at(to))
    }

    fn first_mailbox(&self) -> u16 {
        if self.has(RFEN) {
            8 + 2 * self.filter_setting()
        } else {
            0
        }
    }
    fn filter_setting(&self) -> u16 {
        (self.st.ctrl2 >> 24 & 0xF) as u16
    }
    fn end_mailbox(&self) -> u16 {
        ((self.st.mcr & 0x7F) as u16 + 1).min(self.buffer_count())
    }
    fn mailboxes(&self) -> std::ops::Range<u16> {
        self.first_mailbox()..self.end_mailbox()
    }

    // ----- message buffer memory -----

    /// Payload bytes of a message buffer in each RAM block, and buffers per block.
    fn blocks(&self) -> [(u32, u16); BLOCKS as usize] {
        [16, 19, 22].map(|shift| {
            let payload = if self.fd_enabled() {
                8 << (self.st.fdctrl >> shift & 3)
            } else {
                8
            };
            (payload, (BLOCK_SIZE / (payload + 8)) as u16)
        })
    }
    fn buffer_count(&self) -> u16 {
        let in_blocks = self.blocks().iter().map(|b| b.1).sum();
        self.cfg.mailboxes.min(in_blocks)
    }

    /// Index of the first word of a message buffer in the RAM array, and its payload in bytes.
    /// A buffer that does not exist lies behind the array and has no payload.
    ///
    /// Reference: MPC5748G Reference Manual Rev. 7.1, 43.4.41 and 43.4.42
    fn place(&self, mb: u16) -> (usize, usize) {
        let mut left = mb;
        for (block, (payload, count)) in self.blocks().into_iter().enumerate() {
            if left < count {
                let base = block * BLOCK_SIZE as usize + usize::from(left) * (payload as usize + 8);
                return (base / 4, payload as usize);
            }
            left -= count;
        }
        (RAM_WORDS, 0)
    }
    fn base(&self, mb: u16) -> usize {
        self.place(mb).0
    }

    fn word(&self, index: usize) -> u32 {
        self.st.ram.get(index).copied().unwrap_or(0)
    }
    fn set_word(&mut self, index: usize, value: u32) {
        if let Some(w) = self.st.ram.get_mut(index) {
            *w = value;
        }
    }
    fn cs(&self, mb: u16) -> u32 {
        self.word(self.base(mb))
    }
    fn code(&self, mb: u16) -> u32 {
        self.cs(mb) >> 24 & 0xF
    }
    fn set_code(&mut self, mb: u16, code: u32) {
        let cs = merge(self.cs(mb), code << 24, 0x0F00_0000);
        self.set_word(self.base(mb), cs);
    }
    fn individual_mask(&self, i: usize) -> u32 {
        self.word((RXIMR_BASE - RAM_BASE) as usize / 4 + i)
    }

    /// The frame that a transmit mailbox describes. A remote frame is always classic.
    fn frame_in(&self, mb: u16) -> CanFrame {
        let (base, payload) = self.place(mb);
        let (cs, id) = (self.word(base), self.word(base + 1));
        let extended = cs & CS_IDE != 0;
        let mut data = [PADDING; 64];
        for (i, bytes) in data[..payload]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .enumerate()
        {
            *bytes = self.word(base + 2 + i).to_be_bytes();
        }
        let mut frame = CanFrame {
            id: if extended {
                id & 0x1FFF_FFFF
            } else {
                id >> 18 & 0x7FF
            },
            extended,
            remote: cs & CS_RTR != 0,
            format: if self.fd_enabled() && cs & CS_EDL != 0 && cs & CS_RTR == 0 {
                CanFormat::Fd {
                    iso: self.st.ctrl2 & ISOCANFDEN != 0,
                    brs: cs & CS_BRS != 0 && self.st.fdctrl & FDRATE != 0,
                    esi: cs & CS_ESI != 0 || self.st.engine.errors.passive(),
                }
            } else {
                CanFormat::Classic
            },
            dlc: (cs >> 16 & 0xF) as u8,
            data,
        };
        // Bytes after the data field are not part of the frame.
        let sent = if frame.is_fd() { frame.data_len() } else { 8 };
        frame.data[sent..].fill(0);
        frame
    }

    /// Stores a received frame. Data bytes that do not fit are lost.
    fn store(&mut self, (base, payload): (usize, usize), frame: &CanFrame, stamp: u16, code: u32) {
        let mut cs = code << 24 | u32::from(frame.dlc) << 16 | u32::from(stamp);
        if frame.extended {
            cs |= CS_IDE | CS_SRR;
        }
        if frame.remote {
            cs |= CS_RTR;
        }
        if let CanFormat::Fd { brs, esi, .. } = frame.format {
            cs |= CS_EDL;
            for (on, bit) in [(brs, CS_BRS), (esi, CS_ESI)] {
                if on {
                    cs |= bit;
                }
            }
        }
        self.set_word(base, cs);
        self.set_word(base + 1, id_field(frame));
        if !frame.remote {
            let stored = frame.data_len().max(8).min(payload);
            for (i, bytes) in frame.data[..stored].as_chunks::<4>().0.iter().enumerate() {
                self.set_word(base + 2 + i, u32::from_be_bytes(*bytes));
            }
        }
    }

    // ----- free-running timer -----

    fn timer_at(&self, now: SimTime) -> u16 {
        let ticks = self.st.timer_clock.map_or(0, |c| c.ticks_at(now));
        self.st.timer.wrapping_add(ticks as u16)
    }
    fn set_timer(&mut self, now: SimTime, value: u16) {
        self.st.timer = value;
        self.st.timer_clock = if self.st.mode == Mode::Running {
            self.bit_rate().map(|r| TickClock::new(now, r))
        } else {
            None
        };
    }

    // ----- mode handshakes -----

    fn target(&self) -> Mode {
        if self.has(MDIS) {
            Mode::Disabled
        } else if self.has(FRZ) && (self.has(HALT) || self.st.debug) {
            Mode::Frozen
        } else {
            Mode::Running
        }
    }

    fn in_frame(&self) -> bool {
        self.st.mode == Mode::Running
            && match self.cfg.fidelity {
                CanFidelity::Frame => self.st.busy.is_some(),
                CanFidelity::Bit => !self.st.engine.is_quiet(),
            }
    }

    /// Starts, keeps or drops the acknowledge delay for the requested mode.
    fn negotiate(&mut self, ctx: &mut Ctx) {
        let wanted = self.target() != self.st.mode && !self.in_frame() && self.bit_rate().is_some();
        if wanted && !self.st.handshake {
            let bits = if self.st.mode == Mode::Running { 1 } else { 2 };
            ctx.schedule(self.after_bits(ctx.now(), bits), T_HANDSHAKE);
        } else if !wanted && self.st.handshake {
            ctx.cancel(T_HANDSHAKE);
        }
        self.st.handshake = wanted;
    }

    fn switch_mode(&mut self, ctx: &mut Ctx) {
        self.st.handshake = false;
        let target = self.target();
        if target == self.st.mode || self.in_frame() {
            return;
        }
        self.leave_bus(ctx);
        self.st.mode = target;
        if self.st.soft_reset && target != Mode::Disabled {
            self.soft_reset(ctx);
        }
        if self.st.mode == Mode::Running {
            self.join_bus(ctx);
        }
        self.flush_waiting(ctx);
    }

    fn leave_bus(&mut self, ctx: &mut Ctx) {
        if self.st.mode != Mode::Running {
            return;
        }
        self.st.timer = self.timer_at(ctx.now());
        self.st.timer_clock = None;
        for t in [T_SYNC, T_RECOVER, T_LOCAL_END, T_ENGINE] {
            ctx.cancel(t);
        }
        if self.on_frame_bus() {
            send(CanRequest::Detach, ctx);
        }
        if let Some(m) = self.st.moving.take() {
            ctx.cancel(T_MOVE);
            self.move_in(m, ctx);
        }
        self.st.engine.stop();
        self.st.engine_at = None;
        self.st.offered = None;
        self.st.busy = None;
        self.st.synced = false;
        self.st.idle = false;
        self.st.quiet = None;
        self.release_flight(ctx);
        self.drive(ctx);
    }

    fn on_frame_bus(&self) -> bool {
        self.cfg.fidelity == CanFidelity::Frame && self.st.ctrl1 & LPB == 0
    }

    fn join_bus(&mut self, ctx: &mut Ctx) {
        let now = ctx.now();
        self.set_timer(now, self.st.timer);
        let Some(timing) = self.timing() else { return };
        match self.cfg.fidelity {
            CanFidelity::Bit => {
                let mode = EngineMode {
                    listen_only: self.st.ctrl1 & LOM != 0,
                    loopback: self.st.ctrl1 & LPB != 0,
                    manual_recovery: self.st.ctrl1 & BOFFREC != 0,
                };
                self.st.engine.start(now, timing, mode);
                self.run_engine(ctx);
            }
            CanFidelity::Frame => {
                self.st.quiet = Some(now);
                self.attach(false, ctx);
                if self.st.engine.errors.bus_off {
                    self.begin_recovery(ctx);
                } else {
                    ctx.schedule(self.after_bits(now, 11), T_SYNC);
                }
            }
        }
    }

    fn attach(&self, synced: bool, ctx: &mut Ctx) {
        if let (true, Some(bit_rate)) = (self.on_frame_bus(), self.bit_rate()) {
            let link = CanLink {
                bit_rate,
                acknowledge: synced && self.st.ctrl1 & LOM == 0,
                fd: self.fd_link(),
            };
            send(CanRequest::Attach(link), ctx);
        }
    }

    fn soft_reset(&mut self, ctx: &mut Ctx) {
        self.leave_bus(ctx);
        let s = &mut self.st;
        s.mcr = s.mcr & MDIS | MCR_RESET & !MDIS;
        s.mode = Mode::Frozen;
        s.engine.errors = Default::default();
        s.fast_errors = Default::default();
        s.timer = 0;
        (s.esr1, s.esr2, s.crc) = (0, 0, (0, Some(0)));
        (s.iflag, s.imask) = (0, 0);
        (s.mecr, s.injection) = (0x800C_0080, [0; 3]);
        s.fifo.clear();
        s.locked = None;
        s.waiting = None;
        s.soft_reset = true;
        ctx.schedule(self.after_bits(ctx.now(), 2), T_SOFT_RESET);
        self.update_lines(ctx);
    }

    // ----- transmission -----

    /// The mailbox to send next, with the ESR2 status of this arbitration.
    fn arbitrate(&mut self) -> Option<u16> {
        let in_flight = self.st.flight.map(|f| f.mailbox);
        let lowest_buffer = self.st.ctrl1 & LBUF != 0;
        let mut best: Option<(u64, u16)> = None;
        let mut worst: Option<(u64, u16)> = None;
        let mut inactive = None;
        for mb in self.mailboxes() {
            match self.code(mb) {
                TX_DATA | TANSWER if in_flight != Some(mb) => {
                    let value = if lowest_buffer {
                        u64::from(mb)
                    } else {
                        self.arbitration_value(mb)
                    };
                    if best.is_none_or(|(v, _)| value < v) {
                        best = Some((value, mb));
                    }
                    if worst.is_none_or(|(v, _)| value > v) {
                        worst = Some((value, mb));
                    }
                }
                RX_INACTIVE | TX_INACTIVE => inactive = inactive.or(Some(mb)),
                _ => {}
            }
        }
        // VPS, IMB and LPTM
        self.st.esr2 = match (inactive, worst) {
            (Some(mb), _) => 0x6000 | u32::from(mb) << 16,
            (None, Some((_, mb))) => 0x4000 | u32::from(mb) << 16,
            (None, None) => 0,
        };
        best.map(|(_, mb)| mb)
    }

    fn arbitration_value(&self, mb: u16) -> u64 {
        let f = self.frame_in(mb);
        let rtr = u32::from(f.remote);
        let value = if f.extended {
            (f.id >> 18) << 21 | 0b11 << 19 | (f.id & 0x3_FFFF) << 1 | rtr
        } else {
            f.id << 21 | rtr << 20
        };
        let priority = if self.has(LPRIOEN) {
            self.word(self.base(mb) + 1) >> 29
        } else {
            0
        };
        u64::from(priority) << 32 | u64::from(value)
    }

    /// Offers the arbitration winner to the bus. Called whenever the choice may have changed.
    fn offer_next(&mut self, ctx: &mut Ctx) {
        if self.st.mode != Mode::Running {
            return;
        }
        let winner = self.arbitrate();
        if self.st.flight.is_some() || self.st.engine.errors.bus_off || self.st.ctrl1 & LOM != 0 {
            return;
        }
        let offer = winner.map(|mb| (mb, self.frame_in(mb)));
        let frame = offer.map(|(_, frame)| frame);
        if self.cfg.fidelity == CanFidelity::Bit {
            self.st.offered = offer;
            self.st.engine.offer(frame);
            self.st.engine.wake(ctx.now());
            return;
        }
        if !self.st.synced {
            return;
        }
        let had_offer = self.st.offered.is_some();
        self.st.offered = offer;
        if self.st.ctrl1 & LPB != 0 {
            if let (Some(f), true) = (frame, self.st.idle && self.st.busy.is_none()) {
                // Loopback acknowledges itself, so the frame always completes.
                self.frame_started(true, ctx.now());
                let clock = self.frame_clock(ctx.now(), &f);
                let end = clock.map_or(SimTime::MAX, |c| c.after(f.wire_bits()));
                ctx.schedule(end, T_LOCAL_END);
            }
            return;
        }
        match frame {
            Some(frame) => {
                let error_passive = self.st.engine.errors.passive();
                send(
                    CanRequest::Transmit {
                        frame,
                        error_passive,
                    },
                    ctx,
                );
            }
            None if had_offer => send(CanRequest::Withdraw, ctx),
            None => {}
        }
    }

    fn frame_started(&mut self, transmitter: bool, sof: SimTime) {
        // The timer is captured in the second identifier bit, two bits after SOF began.
        self.st.stamp = self.timer_at(sof).wrapping_add(2);
        self.st.idle = false;
        self.st.busy = Some(transmitter);
        if transmitter && let Some((mailbox, frame)) = self.st.offered.take() {
            self.st.flight = Some(Flight {
                mailbox,
                frame,
                orphaned: false,
                abort: false,
            });
            // No transceiver delays the frame-level bus, so the measured loop delay is zero.
            let compensated = self.st.fdctrl & TDCEN != 0 && self.on_frame_bus();
            if frame.switches_rate() && compensated {
                let offset = self.st.fdctrl >> 8 & 0x1F;
                self.st.fdctrl = merge(self.st.fdctrl, offset, TDCVAL);
            }
        }
    }

    /// The frame in flight failed or lost arbitration. A pending abort takes effect now.
    fn release_flight(&mut self, ctx: &mut Ctx) {
        if let Some(f) = self.st.flight.take()
            && f.abort
        {
            self.set_code(f.mailbox, ABORT);
            self.raise(f.mailbox, ctx);
        }
    }

    fn transmitted(&mut self, ctx: &mut Ctx) {
        let Some(f) = self.st.flight.take() else {
            return;
        };
        self.st.crc = (f.mailbox, f.frame.sent_crc());
        if f.orphaned {
            return;
        }
        let code = match (self.code(f.mailbox), f.frame.remote) {
            (TANSWER, _) => RANSWER,
            (_, true) => EMPTY,
            _ => TX_INACTIVE,
        };
        self.set_code(f.mailbox, code);
        let base = self.base(f.mailbox);
        let cs = merge(self.word(base), u32::from(self.st.stamp), 0xFFFF);
        self.set_word(base, cs);
        self.raise(f.mailbox, ctx);
    }

    fn raise(&mut self, mb: u16, ctx: &mut Ctx) {
        self.st.iflag |= 1u128 << (mb & 127);
        self.update_lines(ctx);
    }

    // ----- reception -----

    fn received(&mut self, frame: CanFrame, own: bool, move_in: SimTime, ctx: &mut Ctx) {
        if own && self.has(SRXDIS) {
            return;
        }
        let Some(to) = self.find_destination(&frame) else {
            return;
        };
        // A move that has not happened yet is older and goes first.
        if let Some(m) = self.st.moving.take() {
            self.move_in(m, ctx);
        }
        self.st.moving = Some(Move {
            to,
            frame,
            stamp: self.st.stamp,
        });
        ctx.schedule(move_in, T_MOVE);
    }

    fn mailbox_matches(&self, mb: u16, frame: &CanFrame) -> bool {
        let (cs, code) = (self.cs(mb), self.code(mb));
        let ide = cs & CS_IDE != 0;
        let id_bits = if frame.extended {
            0x1FFF_FFFF
        } else {
            0x1FFC_0000
        };
        let id_diff = (self.word(self.base(mb) + 1) ^ id_field(frame)) & id_bits;
        let answer = frame.remote && self.st.ctrl2 & RRS == 0;
        if answer {
            return code == RANSWER && ide == frame.extended && id_diff == 0;
        }
        if !matches!(code, EMPTY | FULL | OVERRUN) {
            return false;
        }
        let mask = if self.has(IRMQ) {
            self.individual_mask(usize::from(mb))
        } else {
            match mb {
                14 => self.st.masks[1],
                15 => self.st.masks[2],
                _ => self.st.masks[0],
            }
        };
        let ide_differs = ide != frame.extended;
        let rtr_differs = (cs & CS_RTR != 0) != frame.remote;
        let control = if self.st.ctrl2 & EACEN != 0 {
            rtr_differs && mask >> 31 != 0 || ide_differs && mask >> 30 & 1 != 0
        } else {
            ide_differs
        };
        !control && id_diff & mask == 0
    }

    fn is_free(&self, mb: u16) -> bool {
        matches!(self.code(mb), EMPTY | RANSWER) || self.st.serviced >> (mb & 127) & 1 != 0
    }

    /// The first filter the frame passes, numbered as in RXFIR[IDHIT].
    fn fifo_match(&self, frame: &CanFrame) -> Option<u16> {
        if !self.has(RFEN) {
            return None;
        }
        let format = self.st.mcr >> 8 & 3;
        let elements = 8 * (self.filter_setting() + 1);
        let individual = (8 + 2 * self.filter_setting()).min(32);
        let id = id_field(frame);
        let flags = u32::from(frame.remote) << 1 | u32::from(frame.extended);
        // Filter word that this frame would match, and the bits its format compares.
        let (parts, bits, value, compared) = match format {
            0 => {
                let ids = if frame.extended {
                    0x3FFF_FFFE
                } else {
                    0x3FF8_0000
                };
                (1, 32, flags << 30 | id << 1, 0xC000_0000 | ids)
            }
            1 => {
                let ids = if frame.extended { 0x3FFF } else { 0x3FF8 };
                (2, 16, flags << 14 | id >> 15, 0xC000 | ids)
            }
            2 => (4, 8, id >> 21, 0xFF),
            _ => return None,
        };
        let available = self.end_mailbox().saturating_sub(6) * 4;
        (0..elements.min(available)).find_map(|e| {
            let filter = self.word(24 + usize::from(e));
            let mask = if self.has(IRMQ) && e < individual {
                self.individual_mask(usize::from(e))
            } else {
                self.st.masks[3]
            };
            (0..parts).find_map(|p| {
                let shift = 32 - bits * (u32::from(p) + 1);
                let differs = (filter >> shift ^ value) & (mask >> shift) & compared;
                (differs == 0).then_some(e * parts + p)
            })
        })
    }

    /// Picks the receiving structure (manual table "Matching possibilities").
    fn find_destination(&mut self, frame: &CanFrame) -> Option<Destination> {
        let mut first = None;
        let mut free = None;
        let mut last_used = None;
        for mb in self
            .mailboxes()
            .filter(|&mb| self.mailbox_matches(mb, frame))
        {
            first = first.or(Some(mb));
            if self.is_free(mb) {
                free = free.or(Some(mb));
            } else {
                last_used = Some(mb);
            }
        }
        let queue = self.has(IRMQ);
        let mailbox = if queue { free.or(last_used) } else { first };
        let mailbox_free = mailbox.is_some_and(|mb| self.is_free(mb));
        let hit = self.fifo_match(frame);
        let room = self.st.fifo.len() < FIFO_DEPTH;
        let fifo = hit.filter(|_| room).map(|hit| Destination::Fifo { hit });
        let to_mailbox = mailbox.map(Destination::Mailbox);
        let found = if self.st.ctrl2 & MRP == 0 || queue && !mailbox_free {
            fifo.or(to_mailbox)
        } else {
            to_mailbox.or(fifo)
        };
        if found.is_none() && hit.is_some() && !self.fifo_uses_dma() {
            self.st.iflag |= FIFO_OVERFLOW;
        }
        found
    }

    fn move_in(&mut self, m: Move, ctx: &mut Ctx) {
        match m.to {
            Destination::Fifo { hit } => {
                self.st.fifo.push((m.frame, m.stamp, hit));
                if self.st.fifo.len() == 1 {
                    self.show_fifo_head();
                }
                if self.st.fifo.len() == 5 && !self.fifo_uses_dma() {
                    self.st.iflag |= FIFO_WARNING;
                }
                self.update_lines(ctx);
            }
            Destination::Mailbox(mb) if self.st.locked == Some(mb) => self.st.waiting = Some(m),
            Destination::Mailbox(mb) => {
                let bit = 1u128 << (mb & 127);
                let code = match self.code(mb) {
                    RANSWER => {
                        self.set_code(mb, TANSWER);
                        return self.offer_next(ctx);
                    }
                    FULL | OVERRUN if self.st.serviced & bit == 0 => OVERRUN,
                    FULL | OVERRUN | EMPTY => FULL,
                    _ => return,
                };
                self.store(self.place(mb), &m.frame, m.stamp, code);
                self.st.serviced &= !bit;
                if self.st.ctrl1 & TSYN != 0 && mb == self.first_mailbox() {
                    self.set_timer(ctx.now(), 0);
                }
                self.raise(mb, ctx);
            }
        }
    }

    fn fifo_uses_dma(&self) -> bool {
        self.has(DMA) && self.has(RFEN)
    }

    fn show_fifo_head(&mut self) {
        if let Some(&(frame, stamp, hit)) = self.st.fifo.first() {
            self.store((0, 8), &frame, stamp, 0);
            if self.is_fd_family() {
                let cs = self.word(0) | u32::from(hit) << 23;
                self.set_word(0, cs);
            }
            self.st.rxfir = u32::from(hit);
            self.st.iflag |= FIFO_AVAILABLE;
        }
    }

    fn pop_fifo(&mut self) {
        self.st.iflag &= !FIFO_AVAILABLE;
        if !self.st.fifo.is_empty() {
            self.st.fifo.remove(0);
        }
        self.show_fifo_head();
    }

    // ----- mailbox locks -----

    fn unlock(&mut self, ctx: &mut Ctx) {
        if let Some(mb) = self.st.locked.take()
            && matches!(self.code(mb), FULL | OVERRUN)
        {
            self.st.serviced |= 1u128 << (mb & 127);
        }
        self.flush_waiting(ctx);
    }

    fn flush_waiting(&mut self, ctx: &mut Ctx) {
        if self.st.locked.is_none()
            && self.st.mode != Mode::Disabled
            && let Some(m) = self.st.waiting.take()
        {
            self.move_in(m, ctx);
        }
    }

    fn read_cs(&mut self, mb: u16, ctx: &mut Ctx) {
        if self.st.locked != Some(mb) {
            self.unlock(ctx);
        }
        let lockable = match self.code(mb) {
            FULL | OVERRUN => true,
            EMPTY => !self.has(IRMQ),
            _ => false,
        };
        if lockable && mb >= self.first_mailbox() {
            self.st.locked = Some(mb);
        }
    }

    fn write_cs(&mut self, mb: u16, value: u32, mask: u32, ctx: &mut Ctx) {
        let old = self.cs(mb);
        let new = merge(old, value, mask);
        let code = new >> 24 & 0xF;
        let was_tx = old >> 27 & 1 != 0;
        let flagged = self.st.iflag >> (mb & 127) & 1 != 0;
        let aborts = self.has(AEN);
        let in_flight = self.st.flight.filter(|f| f.mailbox == mb).is_some();
        if aborts && in_flight {
            if let Some(f) = &mut self.st.flight {
                f.abort |= code == ABORT;
            }
            return;
        }
        if aborts && was_tx && flagged {
            return;
        }
        if in_flight
            && mask & 0x0F00_0000 != 0
            && let Some(f) = &mut self.st.flight
        {
            f.orphaned = true;
        }
        let here = |m: &Move| m.to == Destination::Mailbox(mb);
        if self.st.moving.as_ref().is_some_and(here) {
            self.st.moving = None;
            ctx.cancel(T_MOVE);
        }
        if self.st.waiting.as_ref().is_some_and(here) {
            self.st.waiting = None;
        }
        if self.st.locked == Some(mb) {
            self.st.locked = None;
        }
        self.set_word(self.base(mb), new);
        self.st.serviced &= !(1u128 << (mb & 127));
        if aborts && was_tx && code == ABORT {
            self.raise(mb, ctx);
        }
        self.offer_next(ctx);
        self.run_engine(ctx);
    }

    // ----- errors -----

    /// Sets the error flags. `fast` marks the data phase of a CAN FD frame with BRS, which has
    /// flags of its own beside the common ones.
    fn error_seen(&mut self, error: CanError, transmitter: bool, fast: bool, ctx: &mut Ctx) {
        if self.st.esr1 & ERROR_BITS != 0 && self.is_fd_family() {
            self.st.esr1 |= ERROVR;
        }
        let flag = match error {
            CanError::Bit1 => 1 << 15,
            CanError::Bit0 => 1 << 14,
            CanError::Ack => 1 << 13,
            CanError::Crc => 1 << 12,
            CanError::Form => 1 << 11,
            CanError::Stuff => 1 << 10,
        };
        self.st.esr1 |= ERRINT | flag;
        if fast {
            self.st.esr1 |= ERRINT_FAST | flag << 16;
        }
        if transmitter {
            self.release_flight(ctx);
        }
    }

    fn went_bus_off(&mut self) {
        self.st.esr1 |= BOFFINT;
        self.st.synced = false;
        self.st.idle = false;
    }

    /// Sets the warning flags when a counter crosses 96, and refreshes the outputs.
    fn counters_changed(&mut self, before: (u16, u16), ctx: &mut Ctx) {
        let e = self.st.engine.errors;
        if self.has(WRNEN) {
            if before.0 < 96 && e.tec >= 96 {
                self.st.esr1 |= TWRNINT;
            }
            if before.1 < 96 && e.rec >= 96 {
                self.st.esr1 |= RWRNINT;
            }
        }
        self.update_lines(ctx);
    }

    // ----- frame-level bus -----

    fn indication(&mut self, message: CanIndication, ctx: &mut Ctx) {
        if self.st.mode != Mode::Running {
            return;
        }
        let now = ctx.now();
        match message {
            CanIndication::Start { transmitter } => {
                if self.st.engine.errors.bus_off {
                    self.st.recovery = self.recovery_at(now);
                    ctx.cancel(T_RECOVER);
                } else if self.st.synced {
                    self.frame_started(transmitter, now);
                }
                self.st.quiet = None;
                ctx.cancel(T_SYNC);
            }
            CanIndication::End {
                frame,
                transmitter,
                error,
                fast,
            } => {
                if frame.is_fd() && !self.fd_enabled() && self.st.ctrl2 & PREXCEN != 0 {
                    ctx.unsupported("FlexCAN protocol exception (CTRL2[PREXCEN]) without CAN FD");
                }
                self.frame_ended(frame, transmitter, error, fast, ctx);
            }
        }
    }

    fn frame_ended(
        &mut self,
        frame: CanFrame,
        transmitter: bool,
        error: Option<CanError>,
        fast: bool,
        ctx: &mut Ctx,
    ) {
        let now = ctx.now();
        let took_part = self.st.busy.take().is_some();
        let listen_only = self.st.ctrl1 & LOM != 0;
        let e = self.st.engine.errors;
        let before = (e.tec, e.rec);
        // ACK delimiter and EOF, or the error delimiter: 8 recessive bits have passed.
        let eight_bits = self.after_bits(SimTime::ZERO, 8).as_ps().min(now.as_ps());
        let quiet = SimTime::from_ps(now.as_ps() - eight_bits);
        self.st.quiet = Some(quiet);
        if took_part {
            match error {
                None => {
                    self.count_data_phase(&frame, now);
                    let fast_errors = &mut self.st.fast_errors;
                    match (transmitter, frame.switches_rate()) {
                        (true, true) => fast_errors.tx_ok(),
                        (false, true) if !listen_only => fast_errors.rx_ok(),
                        _ => {}
                    }
                    if transmitter {
                        self.st.engine.errors.tx_ok();
                        self.transmitted(ctx);
                    } else if !listen_only {
                        self.st.engine.errors.rx_ok();
                    }
                    let move_in = self.after_bits(now, 1);
                    self.received(frame, transmitter, move_in, ctx);
                }
                Some(error) => self.frame_failed(error, transmitter, listen_only, fast, ctx),
            }
            self.counters_changed(before, ctx);
        }
        if self.st.engine.errors.bus_off {
            if took_part {
                self.begin_recovery(ctx);
            } else {
                self.schedule_recovery(ctx);
            }
        } else {
            ctx.schedule(self.after_bits(now, INTERMISSION_BITS), T_SYNC);
            self.offer_next(ctx);
        }
        self.negotiate(ctx);
    }

    /// The timer counts every bit of a frame, also the short ones of a data phase. It is
    /// corrected at the end of the frame.
    fn count_data_phase(&mut self, frame: &CanFrame, end: SimTime) {
        if !frame.switches_rate() {
            return;
        }
        let bits = frame.wire_bits();
        let length = self
            .frame_clock(SimTime::ZERO, frame)
            .map(|c| c.after(bits));
        // A timer that software set during the frame keeps its value.
        let started = self.st.timer_clock.map(|c| c.epoch());
        if let (Some(length), Some(started)) = (length, started)
            && started.as_ps().saturating_add(length.as_ps()) <= end.as_ps()
        {
            let at_start = self.st.stamp.wrapping_sub(2);
            self.set_timer(end, at_start.wrapping_add(bits as u16));
        }
    }

    fn frame_failed(
        &mut self,
        error: CanError,
        transmitter: bool,
        listen_only: bool,
        fast: bool,
        ctx: &mut Ctx,
    ) {
        // Receivers do not see ACK errors, but listen-only reports the missing dominant bit.
        let seen = match (error, transmitter) {
            (CanError::Ack | CanError::Bit0 | CanError::Bit1, false) if listen_only => {
                Some(CanError::Bit0)
            }
            (CanError::Ack, false) => None,
            (CanError::Bit0 | CanError::Bit1, false) => Some(CanError::Stuff),
            _ => Some(error),
        };
        if let Some(seen) = seen {
            self.error_seen(seen, transmitter, fast, ctx);
        }
        if fast && transmitter {
            let tec = &mut self.st.fast_errors.tec;
            *tec = (*tec + 8).min(255);
        } else if fast && !listen_only && seen.is_some() {
            self.st.fast_errors.rx_error(1);
        }
        let errors = &mut self.st.engine.errors;
        if transmitter {
            let exempt = error == CanError::Ack && errors.passive();
            if !exempt && errors.tx_error(8) {
                self.went_bus_off();
            }
        } else if !listen_only && seen.is_some() {
            errors.rx_error(1);
        }
    }

    fn begin_recovery(&mut self, ctx: &mut Ctx) {
        self.st.recovery = 0;
        self.st.recovery_held = self.st.ctrl1 & BOFFREC != 0;
        self.attach(false, ctx);
        self.schedule_recovery(ctx);
    }

    fn recovery_at(&self, now: SimTime) -> u16 {
        let seen = self.st.quiet.map_or(0, |q| self.bits_between(q, now) / 11);
        (u64::from(self.st.recovery) + seen).min(128) as u16
    }

    fn schedule_recovery(&mut self, ctx: &mut Ctx) {
        let left = u64::from(128 - self.st.recovery.min(128));
        if let (Some(q), true) = (self.st.quiet, left > 0) {
            ctx.schedule(self.after_bits(q, left * 11), T_RECOVER);
        }
    }

    fn recovery_counted(&mut self, ctx: &mut Ctx) {
        self.st.recovery = 128;
        self.st.esr1 |= self.done_flag();
        if !self.st.recovery_held {
            self.recovered(ctx);
            self.synchronized(ctx);
        }
        self.update_lines(ctx);
    }

    fn done_flag(&self) -> u32 {
        if self.is_fd_family() { BOFFDONEINT } else { 0 }
    }

    fn recovered(&mut self, ctx: &mut Ctx) {
        self.st.engine.errors = Default::default();
        self.st.fast_errors = Default::default();
        self.st.recovery = 0;
        self.st.recovery_held = false;
        self.update_lines(ctx);
    }

    /// 11 recessive bits have passed: the bus is idle and this node takes part.
    fn synchronized(&mut self, ctx: &mut Ctx) {
        self.st.idle = true;
        if !self.st.synced {
            self.st.synced = true;
            self.attach(true, ctx);
            self.offer_next(ctx);
        } else if self.st.ctrl1 & LPB != 0 {
            self.offer_next(ctx);
        }
    }

    // ----- bit-level bus -----

    /// Applies engine events, drives the pin and keeps the engine timer scheduled.
    fn run_engine(&mut self, ctx: &mut Ctx) {
        if self.cfg.fidelity != CanFidelity::Bit {
            return;
        }
        loop {
            let events = self.st.engine.take_events();
            if events.is_empty() {
                break;
            }
            for e in events {
                self.engine_event(e, ctx);
            }
        }
        self.drive(ctx);
        let next = self.st.engine.next_timer().map(|(t, _)| t.max(ctx.now()));
        if next != self.st.engine_at {
            match next {
                Some(t) => ctx.schedule(t, T_ENGINE),
                None => ctx.cancel(T_ENGINE),
            }
            self.st.engine_at = next;
        }
        if self.target() != self.st.mode {
            self.negotiate(ctx);
        }
    }

    fn engine_event(&mut self, event: EngineEvent, ctx: &mut Ctx) {
        match event {
            EngineEvent::Started { transmitter, sof } => self.frame_started(transmitter, sof),
            EngineEvent::ArbitrationLost => {
                self.st.busy = Some(false);
                self.release_flight(ctx);
                self.offer_next(ctx);
            }
            EngineEvent::Transmitted => {
                self.transmitted(ctx);
                self.st.busy = None;
                self.offer_next(ctx);
            }
            EngineEvent::Received { frame, move_in } => {
                let own = self.st.busy == Some(true) || self.st.busy.is_none();
                self.received(frame, own, move_in, ctx);
                if !own {
                    self.st.busy = None;
                }
                self.offer_next(ctx);
            }
            EngineEvent::Error { error, transmitter } => {
                self.st.busy = None;
                self.error_seen(error, transmitter, false, ctx);
                self.offer_next(ctx);
            }
            EngineEvent::BusOff => {
                self.went_bus_off();
                self.st.engine.offer(None);
                self.st.offered = None;
            }
            EngineEvent::BusOffDone => self.st.esr1 |= self.done_flag(),
            EngineEvent::Recovered | EngineEvent::Synchronized => self.offer_next(ctx),
            EngineEvent::Overload | EngineEvent::Idle => {}
        }
    }

    fn with_engine(&mut self, ctx: &mut Ctx, act: impl FnOnce(&mut BitEngine, SimTime)) {
        let e = self.st.engine.errors;
        act(&mut self.st.engine, ctx.now());
        self.run_engine(ctx);
        self.counters_changed((e.tec, e.rec), ctx);
    }

    fn drive(&mut self, ctx: &mut Ctx) {
        let level = self.st.engine.output();
        if level != self.st.tx_level {
            self.st.tx_level = level;
            ctx.output(PORT_TX, Drive::strong(level));
        }
    }

    // ----- registers -----

    fn update_lines(&mut self, ctx: &mut Ctx) {
        let mut pending = self.st.iflag & self.st.imask;
        let dma = self.fifo_uses_dma();
        if dma {
            pending &= !0xFF;
        }
        let request = dma && self.st.iflag & FIFO_AVAILABLE != 0;
        let (esr, c1, c2) = (self.st.esr1, self.st.ctrl1, self.st.ctrl2);
        let warn = self.has(WRNEN);
        let s = &mut self.st;
        for group in 0..self.cfg.mailboxes / 4 {
            let level = pending >> (group * 4) & 0xF != 0;
            set_irq(&mut s.irq, IRQ_BUFFERS.0 + group, level, ctx);
        }
        for (line, level) in [
            (
                IRQ_ERROR,
                esr & ERRINT != 0 && c1 & ERRMSK != 0
                    || esr & ERRINT_FAST != 0 && c2 & ERRMSK_FAST != 0,
            ),
            (IRQ_BUS_OFF, esr & BOFFINT != 0 && c1 & BOFFMSK != 0),
            (
                IRQ_TX_WARNING,
                warn && esr & TWRNINT != 0 && c1 & TWRNMSK != 0,
            ),
            (
                IRQ_RX_WARNING,
                warn && esr & RWRNINT != 0 && c1 & RWRNMSK != 0,
            ),
            (
                IRQ_BUS_OFF_DONE,
                esr & BOFFDONEINT != 0 && c2 & BOFFDONEMSK != 0,
            ),
        ] {
            set_irq(&mut s.irq, line.0, level, ctx);
        }
        set_dma(&mut s.dma, DMA_FIFO.0, request, ctx);
    }

    fn mcr_value(&self) -> u32 {
        let mut v = self.st.mcr;
        v |= match self.st.mode {
            Mode::Disabled => LPMACK | NOTRDY,
            Mode::Frozen => FRZACK | NOTRDY,
            Mode::Running => 0,
        };
        if self.st.soft_reset {
            v |= SOFTRST;
        }
        v
    }

    fn esr1_value(&self) -> u32 {
        let s = &self.st;
        let e = s.engine.errors;
        let mut v = s.esr1;
        if !self.has(WRNEN) {
            v &= !(TWRNINT | RWRNINT);
        }
        let (synced, idle, busy) = match self.cfg.fidelity {
            CanFidelity::Frame => (s.synced, s.idle, s.busy),
            CanFidelity::Bit => (s.engine.is_synchronized(), s.engine.is_idle(), s.busy),
        };
        let passive = e.passive() || s.ctrl1 & LOM != 0 && s.mode == Mode::Running;
        for (on, bits) in [
            (synced, SYNCH),
            (synced && idle, IDLE),
            (synced && busy == Some(true), TX),
            (synced && busy == Some(false), RX),
            (e.tec >= 96, TXWRN),
            (e.rec >= 96, RXWRN),
            (e.bus_off, 0x20),
            (passive && !e.bus_off, 0x10),
        ] {
            if on {
                v |= bits;
            }
        }
        v
    }

    fn ecr_value(&self, recovery: u16) -> u32 {
        let e = self.st.engine.errors;
        let tec = if e.bus_off { recovery } else { e.tec };
        let fast = self.st.fast_errors;
        u32::from(fast.rec) << 24
            | u32::from(fast.tec) << 16
            | u32::from(e.rec.min(255)) << 8
            | u32::from(tec.min(255))
    }

    /// The message buffer at a memory offset, and the byte offset in it.
    fn buffer_at(&self, word: u32) -> Option<(u16, u32)> {
        let offset = word.checked_sub(RAM_BASE)?;
        let (block, inside) = (offset / BLOCK_SIZE, offset % BLOCK_SIZE);
        let blocks = self.blocks();
        let (payload, count) = *blocks.get(block as usize)?;
        let before: u16 = blocks[..block as usize].iter().map(|b| b.1).sum();
        let in_block = (inside / (payload + 8)) as u16;
        let mb = before + in_block;
        (in_block < count && mb < self.cfg.mailboxes).then_some((mb, inside % (payload + 8)))
    }

    /// Whether a memory offset is behind the last message buffer of a CAN FD block.
    fn is_gap(&self, word: u32) -> bool {
        self.fd_enabled()
            && (RAM_BASE..BLOCKS_END).contains(&word)
            && self.buffer_at(word).is_none()
    }

    /// Index into the RAM array of a memory offset that software may use.
    fn ram_index(&self, word: u32) -> Option<usize> {
        let masks = RXIMR_BASE..RXIMR_BASE + 4 * u32::from(self.cfg.mailboxes);
        let open = self.st.ctrl2 & WRMFRZ != 0
            && self.st.mode == Mode::Frozen
            && self.cfg.family == Family::Mpc5744p
            && (RAM_BASE..0xAE0).contains(&word);
        (self.buffer_at(word).is_some() || masks.contains(&word) || open)
            .then_some((word.checked_sub(RAM_BASE)? / 4) as usize)
    }

    fn peek_word(&self, word: u32, recovery: u16) -> Result<u32, Fault> {
        let s = &self.st;
        let ecc = self.cfg.family == Family::Mpc5744p;
        let fd = !ecc;
        let in_ram = matches!(word, 0x10..=0x18 | 0x48 | 0x4C | 0x80..=0xADF);
        if in_ram && s.mode == Mode::Disabled {
            return Err(Fault::Denied);
        }
        Ok(match word {
            0x00 => self.mcr_value(),
            0x04 if self.has(WRNEN) => s.ctrl1,
            0x04 => s.ctrl1 & !(TWRNMSK | RWRNMSK),
            0x10 => s.masks[0],
            0x14 => s.masks[1],
            0x18 => s.masks[2],
            0x1C => self.ecr_value(recovery),
            0x20 => self.esr1_value(),
            0x24 => (s.imask >> 32) as u32,
            0x28 => s.imask as u32,
            0x2C => (s.iflag >> 32) as u32,
            0x30 => s.iflag as u32,
            0x34 => s.ctrl2,
            0x38 => s.esr2,
            0x44 | 0xC08 if fd || word == 0x44 => {
                let (mb, Some(crc)) = s.crc else {
                    return unsupported("FlexCAN CRC of an ISO CAN FD frame");
                };
                if word == 0x44 {
                    u32::from(mb) << 16 | crc & 0x7FFF
                } else {
                    u32::from(mb) << 24 | crc
                }
            }
            0x48 => s.masks[3],
            0x4C => s.rxfir,
            0x50 if fd => s.cbt,
            0x6C if fd => (s.imask >> 64) as u32,
            0x74 if fd => (s.iflag >> 64) as u32,
            0xAE0 if ecc => s.mecr,
            0xAE4 if ecc => s.injection[0],
            0xAE8 if ecc => s.injection[1],
            0xAEC if ecc => s.injection[2],
            // No memory error is ever detected, so the report registers stay clear.
            0xAF0..=0xAFC if ecc => 0,
            0xB00..=0xB7C if self.has_pretended_networking() => {
                return unsupported("FlexCAN pretended networking registers");
            }
            0xC00 if fd => s.fdctrl,
            0xC04 if fd => s.fdcbt,
            _ if self.is_gap(word) => return unsupported(GAP),
            _ => match self.ram_index(word) {
                Some(i) => self.word(i),
                None => return Err(Fault::Denied),
            },
        })
    }

    fn has_pretended_networking(&self) -> bool {
        self.cfg.family
            == Family::Mpc5748g {
                pretended_networking: true,
            }
    }

    fn pk(&self, word: u32) -> Option<u32> {
        // TIMER depends on the current time, which a peek does not have.
        self.peek_word(word, self.st.recovery).ok()
    }

    fn rd(&mut self, word: u32, mask: u32, ctx: &mut Ctx) -> Result<u32, Fault> {
        if word == 0x08 {
            self.unlock(ctx);
            return Ok(u32::from(self.timer_at(ctx.now())));
        }
        let recovery = match self.cfg.fidelity {
            CanFidelity::Frame => self.recovery_at(ctx.now()),
            CanFidelity::Bit => self.st.engine.recovery_count(),
        };
        if let Some((mb, 0)) = self.buffer_at(word)
            && self.st.mode != Mode::Disabled
        {
            self.read_cs(mb, ctx);
        }
        let value = self.peek_word(word, recovery)?;
        match word {
            0x20 => self.st.esr1 &= !(ERROR_BITS & mask),
            0x8C if self.fifo_uses_dma() => {
                self.pop_fifo();
                self.update_lines(ctx);
            }
            _ => {}
        }
        Ok(value)
    }

    fn wr(&mut self, word: u32, value: u32, mask: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let frozen = self.st.mode == Mode::Frozen;
        let fd = self.is_fd_family();
        let upper = |x: u32, by: u32| u128::from(x) << by;
        match word {
            0x00 => return self.write_mcr(value, mask, ctx),
            0x04 => self.write_ctrl1(value, mask, ctx),
            0x08 => {
                let v = merge(u32::from(self.timer_at(ctx.now())), value, mask);
                self.set_timer(ctx.now(), v as u16);
            }
            0x10 | 0x14 | 0x18 | 0x48 if frozen => {
                let i = if word == 0x48 {
                    3
                } else {
                    (word - 0x10) as usize / 4
                };
                self.st.masks[i] = merge(self.st.masks[i], value, mask);
            }
            0x1C if frozen => {
                let v = merge(self.ecr_value(0), value, mask);
                self.st.engine.errors.tec = (v & 0xFF) as u16;
                self.st.engine.errors.rec = (v >> 8 & 0xFF) as u16;
                // Software can only clear the counters of the data phase.
                if v >> 24 == 0 {
                    self.st.fast_errors.rec = 0;
                }
                if v >> 16 & 0xFF == 0 {
                    self.st.fast_errors.tec = 0;
                }
            }
            0x20 => {
                let mut flags = TWRNINT | RWRNINT | BOFFINT | ERRINT;
                if fd {
                    flags |= BOFFDONEINT | ERROVR | ERRINT_FAST;
                }
                self.st.esr1 &= !(value & flags);
                self.update_lines(ctx);
            }
            0x24 | 0x28 | 0x6C if word != 0x6C || fd => {
                let by = bank(word);
                let kept = self.st.imask & !upper(mask, by);
                self.st.imask = kept | upper(value & mask, by);
                self.update_lines(ctx);
            }
            0x2C | 0x30 | 0x74 if word != 0x74 || fd => {
                self.clear_flags(upper(value, bank(word)), ctx);
            }
            0x34 => {
                self.write_ctrl2(value, mask)?;
                self.update_lines(ctx);
            }
            0x50 if fd => {
                if frozen {
                    self.st.cbt = merge(self.st.cbt, value, mask);
                }
            }
            0xC00 if fd => self.write_fdctrl(value, mask, ctx),
            0xC04 if fd => {
                if frozen {
                    self.st.fdcbt = merge(self.st.fdcbt, value, mask & FDCBT_FIELDS);
                }
            }
            // Read-only.
            0xC08 if fd => {}
            0xAE0..=0xAFC if !fd => return self.write_ecc(word, value, mask),
            0xB00..=0xB7C => return self.peek_word(word, 0).map(|_| ()),
            _ => return self.write_ram(word, value, mask, ctx),
        }
        Ok(())
    }

    fn clear_flags(&mut self, flags: u128, ctx: &mut Ctx) {
        let set = self.st.iflag;
        self.st.iflag &= !flags;
        if self.has(RFEN) {
            if flags & set & FIFO_AVAILABLE != 0 {
                self.pop_fifo();
            }
            // Clear FIFO operation, MPC5748G 43.5.8.2.
            if flags & 1 != 0 && self.is_fd_family() && self.st.mode == Mode::Frozen {
                self.st.fifo.clear();
                if self.has(DMA) {
                    self.st.iflag &= !FIFO_AVAILABLE;
                }
            }
        }
        self.update_lines(ctx);
    }

    fn write_mcr(&mut self, value: u32, mask: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let mut writable = MDIS | FRZ | HALT;
        if self.st.mode == Mode::Frozen {
            writable |= MCR_FREEZE_ONLY;
            if self.is_fd_family() {
                writable |= DMA | FDEN;
                if value & mask & FDEN != 0 && self.cfg.fidelity == CanFidelity::Bit {
                    return unsupported("FlexCAN CAN FD operation (MCR[FDEN]) at bit level");
                }
                if value & PNET_EN != 0 {
                    return unsupported("FlexCAN pretended networking (MCR[PNET_EN])");
                }
            }
        }
        let old = self.st.mcr;
        self.st.mcr = merge(old, value, mask & writable);
        if self.fd_enabled() {
            // Neither the FIFO nor triple sampling can be on together with CAN FD.
            self.st.mcr &= !RFEN;
            self.st.ctrl1 &= !SMP;
        }
        if (old ^ self.st.mcr) & RFEN != 0 {
            self.st.fifo.clear();
        }
        if value & SOFTRST != 0 {
            if self.st.mode == Mode::Disabled {
                self.st.soft_reset = true;
            } else {
                self.soft_reset(ctx);
            }
        }
        self.negotiate(ctx);
        self.update_lines(ctx);
        Ok(())
    }

    fn write_ctrl1(&mut self, value: u32, mask: u32, ctx: &mut Ctx) {
        let mut writable = BOFFMSK | ERRMSK | BOFFREC;
        match self.st.mode {
            Mode::Frozen => {
                writable |= LPB | SMP | TSYN | LBUF | LOM;
                if self.st.cbt >> 31 == 0 {
                    writable |= CTRL1_TIMING;
                }
            }
            Mode::Disabled => writable |= CLKSRC,
            Mode::Running => {}
        }
        if self.has(WRNEN) {
            writable |= TWRNMSK | RWRNMSK;
        }
        let old = self.st.ctrl1;
        self.st.ctrl1 = merge(old, value, mask & writable);
        if self.fd_enabled() {
            self.st.ctrl1 &= !SMP;
        }
        let manual = self.st.ctrl1 & BOFFREC != 0;
        if old & BOFFREC != 0 && !manual {
            self.release_bus_off(ctx);
        }
        self.st.engine.set_manual_recovery(manual);
        self.negotiate(ctx);
        self.update_lines(ctx);
    }

    fn release_bus_off(&mut self, ctx: &mut Ctx) {
        if self.cfg.fidelity == CanFidelity::Bit {
            self.st.engine.allow_recovery();
            self.run_engine(ctx);
        } else if self.st.engine.errors.bus_off {
            self.st.recovery_held = false;
            if self.st.recovery >= 128 {
                self.recovered(ctx);
                self.st.quiet = self.st.quiet.map(|_| ctx.now());
                if self.st.quiet.is_some() {
                    ctx.schedule(self.after_bits(ctx.now(), 11), T_SYNC);
                }
            }
        }
    }

    fn write_ctrl2(&mut self, value: u32, mask: u32) -> Result<(), Fault> {
        let frozen = self.st.mode == Mode::Frozen;
        let common = 0x0FFF_0000;
        let writable = match self.cfg.family {
            Family::Mpc5744p => ECRWRE | if frozen { WRMFRZ | common } else { 0 },
            Family::Mpc5748g { .. } => {
                if frozen && value & TIMER_SRC != 0 {
                    return unsupported("FlexCAN external time tick (CTRL2[TIMER_SRC])");
                }
                // EDFLTDIS acts on single dominant pulses, which no bus model here has.
                0xC000_0000 | if frozen { common | 0x5800 } else { 0 }
            }
        };
        self.st.ctrl2 = merge(self.st.ctrl2, value, mask & writable);
        Ok(())
    }

    /// FDRATE takes effect with the next frame. The other fields need freeze mode.
    fn write_fdctrl(&mut self, value: u32, mask: u32, ctx: &mut Ctx) {
        let frozen = self.st.mode == Mode::Frozen;
        let writable = FDRATE | if frozen { FDCTRL_FREEZE_ONLY } else { 0 };
        // TDCFAIL never sets, because no loop delay is out of range.
        self.st.fdctrl = merge(self.st.fdctrl, value, mask & writable);
        self.offer_next(ctx);
    }

    /// ECC control. Errors cannot be injected and never occur.
    fn write_ecc(&mut self, word: u32, value: u32, mask: u32) -> Result<(), Fault> {
        const ECRWRDIS: u32 = 1 << 31;
        match word {
            0xAE0 => {
                if self.st.ctrl2 & ECRWRE == 0 {
                    return Err(Fault::Denied);
                }
                if value & 0xC000 != 0 {
                    return unsupported("FlexCAN memory error injection (MECR)");
                }
                let writable = if self.st.mecr & ECRWRDIS != 0 {
                    ECRWRDIS
                } else {
                    0x8001_E380
                };
                self.st.mecr = merge(self.st.mecr, value, mask & writable);
            }
            0xAE4..=0xAEC => {
                let r = &mut self.st.injection[(word - 0xAE4) as usize / 4];
                *r = merge(*r, value, mask);
            }
            0xAFC => {}
            _ => return Err(Fault::Denied),
        }
        Ok(())
    }

    fn write_ram(&mut self, word: u32, value: u32, mask: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let Some(index) = self
            .ram_index(word)
            .filter(|_| self.st.mode != Mode::Disabled)
        else {
            return if self.is_gap(word) {
                unsupported(GAP)
            } else {
                Err(Fault::Denied)
            };
        };
        let Some((mb, offset)) = self.buffer_at(word) else {
            if self.st.mode != Mode::Frozen {
                return Err(Fault::Denied);
            }
            self.set_word(index, merge(self.word(index), value, mask));
            return Ok(());
        };
        if mb >= self.first_mailbox() {
            if offset == 0 {
                self.write_cs(mb, value, mask, ctx);
                return Ok(());
            }
            let sending = self.st.flight.is_some_and(|f| f.mailbox == mb);
            let done = self.st.iflag >> (mb & 127) & 1 != 0 && self.code(mb) & 8 != 0;
            if self.has(AEN) && (sending || done) {
                return Ok(());
            }
        }
        self.set_word(index, merge(self.word(index), value, mask));
        Ok(())
    }
}

/// What the CAN FD model leaves open.
const FD_CAPABILITIES: [(&str, CapabilityStatus, &str); 6] = [
    (
        "CAN FD",
        CapabilityStatus::Modeled,
        "MPC5748G RM 43.4.37 to 43.4.42 and 43.5.9.2, on the frame-level bus",
    ),
    (
        "CAN FD stuff count of the ISO format",
        CapabilityStatus::Partial,
        "Assumed: its 4 bits open the CRC sequence and one more fixed stuff bit follows them. RM 43.5.9.1 names the bits but not their place",
    ),
    (
        "CAN FD CRC value",
        CapabilityStatus::Partial,
        "The ISO calculation is in no manual, so CRCR and FDCRC refuse a read after such a frame. The original format is assumed to start at zero",
    ),
    (
        "CAN FD transceiver delay compensation",
        CapabilityStatus::Partial,
        "The frame-level bus has no loop delay: TDCVAL shows TDCOFF and TDCFAIL never sets",
    ),
    (
        "CAN FD frame at a classic node",
        CapabilityStatus::Partial,
        "Assumed: the node sends an error flag 6 bits after the EDL bit. MPC5777C RM 41.5.1.3 describes this for another controller",
    ),
    (
        "FlexCAN protocol exception (CTRL2[PREXCEN])",
        CapabilityStatus::Unsupported,
        "The manual does not define it. A CAN FD frame at a node with PREXCEN and without FDEN is reported",
    ),
];

/// Bit position of a 32-buffer register bank in the 128-bit flag words.
fn bank(word: u32) -> u32 {
    match word {
        0x24 | 0x2C => 32,
        0x6C | 0x74 => 64,
        _ => 0,
    }
}

/// Identifier as it stands in the ID word of a message buffer.
fn id_field(frame: &CanFrame) -> u32 {
    if frame.extended {
        frame.id & 0x1FFF_FFFF
    } else {
        (frame.id & 0x7FF) << 18
    }
}

fn send(request: CanRequest, ctx: &mut Ctx) {
    ctx.push(Effect::Frame {
        channel: 0,
        bytes: request.encode(),
    });
}

impl Peripheral for FlexCan {
    word_registers!();

    fn steady(&self, offset: u32, _: Width) -> bool {
        // MCR, the interrupt masks and the interrupt flags.
        matches!(offset & !3, 0x00 | 0x24..=0x30)
    }

    fn reset(&mut self, kind: ResetKind, ctx: &mut Ctx) {
        self.leave_bus(ctx);
        for t in [T_HANDSHAKE, T_SOFT_RESET, T_MOVE] {
            ctx.cancel(t);
        }
        let old = &mut self.st;
        let (ram, masks, rxfir) = (std::mem::take(&mut old.ram), old.masks, old.rxfir);
        let (oscillator, peripheral, debug) = (old.oscillator, old.peripheral, old.debug);
        let (irq, dma) = (old.irq, old.dma);
        self.st = FlexCan::new(self.cfg).st;
        let s = &mut self.st;
        (s.oscillator, s.peripheral, s.debug) = (oscillator, peripheral, debug);
        (s.irq, s.dma) = (irq, dma);
        // Memory keeps its content over a reset. Its power-on content is undefined; this model
        // starts it at zero, and the global masks at ones as the MPC5744P memory map lists.
        if kind != ResetKind::PowerOn {
            (s.ram, s.masks, s.rxfir) = (ram, masks, rxfir);
        }
        ctx.output(PORT_TX, Drive::strong(true));
        self.update_lines(ctx);
    }

    fn event(&mut self, token: Token, ctx: &mut Ctx) {
        match token {
            T_HANDSHAKE => self.switch_mode(ctx),
            T_SOFT_RESET => self.st.soft_reset = false,
            T_SYNC => self.synchronized(ctx),
            T_RECOVER => self.recovery_counted(ctx),
            T_LOCAL_END => {
                if let Some(f) = self.st.flight {
                    self.frame_ended(f.frame, true, None, false, ctx);
                }
            }
            T_MOVE => {
                if let Some(m) = self.st.moving.take() {
                    self.move_in(m, ctx);
                    self.run_engine(ctx);
                }
            }
            T_ENGINE => {
                self.st.engine_at = None;
                self.with_engine(ctx, |e, now| e.timer(now));
            }
            _ => {}
        }
    }

    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        let before = self.timing();
        let timer = self.timer_at(ctx.now());
        match input {
            CLOCK_OSCILLATOR => self.st.oscillator = rate,
            CLOCK_PERIPHERAL => self.st.peripheral = rate,
            _ => return,
        }
        if self.timing() == before {
            return;
        }
        if self.st.handshake {
            ctx.cancel(T_HANDSHAKE);
            self.st.handshake = false;
        }
        if self.st.mode == Mode::Running {
            // The bit clock changed under a running node: it loses the bus and joins again.
            self.leave_bus(ctx);
            self.st.timer = timer;
            self.join_bus(ctx);
        }
        self.negotiate(ctx);
    }

    fn input(&mut self, port: Port, level: Logic, ctx: &mut Ctx) {
        if port == PORT_RX && self.cfg.fidelity == CanFidelity::Bit {
            // An undriven or unknown receive pin reads as recessive.
            let recessive = level.known().unwrap_or(true);
            self.with_engine(ctx, |e, now| e.input(now, recessive));
        }
    }

    fn frame(&mut self, _channel: u16, bytes: &[u8], ctx: &mut Ctx) {
        if self.cfg.fidelity != CanFidelity::Frame {
            return;
        }
        match CanIndication::decode(bytes) {
            Ok(message) => self.indication(message, ctx),
            Err(e) => ctx.unsupported(format!("malformed CAN bus message: {e}")),
        }
    }

    fn freeze(&mut self, frozen: bool, ctx: &mut Ctx) {
        self.st.debug = frozen;
        self.negotiate(ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        use CapabilityStatus::*;
        let mut list = vec![
            ("FlexCAN mailboxes", Modeled, "RM 45.4.1 to 45.4.6"),
            ("FlexCAN receive FIFO", Modeled, "RM 45.4.7"),
            (
                "FlexCAN supervisor access (MCR[SUPV])",
                Unsupported,
                "The register interface does not carry the privilege level",
            ),
            (
                "FlexCAN arbitration and matching time (CTRL2[TASD])",
                Partial,
                "Arbitration, matching and move-in take no time",
            ),
        ];
        if self.cfg.fidelity == CanFidelity::Frame {
            list.push((
                "CAN bit rate mismatch",
                Partial,
                "Assumed: a receiver destroys a frame when its bit rate differs by more than 0.5 %",
            ));
            list.push((
                "CAN FD flags in recorded frames",
                Partial,
                "The bus log has the bit rate switch and the error state. The record of a front end only says that a frame is CAN FD",
            ));
        }
        list.push(match self.cfg.fidelity {
            CanFidelity::Frame => ("CAN bus", Partial, super::can::CanBus::FIDELITY_NOTE),
            CanFidelity::Bit => ("CAN bus", Modeled, "bit level through the TX and RX ports"),
        });
        match self.cfg.family {
            Family::Mpc5744p => list.push((
                "FlexCAN memory error injection and reporting",
                Unsupported,
                "RM 45.4.13; no memory error ever occurs",
            )),
            Family::Mpc5748g {
                pretended_networking,
            } => {
                if self.cfg.fidelity == CanFidelity::Bit {
                    list.push((
                        "CAN FD",
                        Unsupported,
                        "Only the frame-level bus carries CAN FD",
                    ));
                } else {
                    list.extend(FD_CAPABILITIES);
                }
                list.push((
                    "FlexCAN external time tick",
                    Unsupported,
                    "MPC5748G RM 43.1.4",
                ));
                if pretended_networking {
                    list.push((
                        "FlexCAN pretended networking",
                        Unsupported,
                        "MPC5748G RM 43.5.5",
                    ));
                }
            }
        }
        list.into_iter()
            .map(|(feature, status, note)| Capability {
                feature: feature.into(),
                status,
                note: note.into(),
            })
            .collect()
    }
}
