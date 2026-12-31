//! LINFlexD controller of the MPC5744P and MPC5748G: UART and LIN on real pins.

use super::regs::{Fault, merge, set_dma, set_irq, unsupported, word_registers};
use crate::{
    Capability, CapabilityStatus, ClockInput, Ctx, DmaLine, IrqLine, Peripheral, Port, ResetKind,
    Token,
};
use e200_memory::Width;
use serde::{Deserialize, Serialize};
use sim_kernel::{Rate, SimTime, TickClock};
use sim_nets::{Drive, Logic};

/// LINTX output.
pub const PORT_TX: Port = Port(0);
/// LINRX input.
pub const PORT_RX: Port = Port(1);
/// LIN_CLK, the baud clock.
pub const CLOCK_LIN: ClockInput = ClockInput(0);
pub const IRQ_RX: IrqLine = IrqLine(0);
pub const IRQ_TX: IrqLine = IrqLine(1);
pub const IRQ_ERROR: IrqLine = IrqLine(2);
pub const DMA_TX: DmaLine = DmaLine(0);
pub const DMA_RX: DmaLine = DmaLine(1);

const T_TX: Token = Token(0);
const T_RX: Token = Token(1);
const T_BREAK: Token = Token(2);
const T_STUCK: Token = Token(3);
const T_UART_TIMEOUT: Token = Token(4);
const T_LIN_TIMEOUT: Token = Token(5);
const T_COMPARE: Token = Token(6);

// LINCR1
const CCD: u32 = 1 << 15;
const CFD: u32 = 1 << 14;
const LASE: u32 = 1 << 13;
const AUTOWU: u32 = 1 << 12;
const BF: u32 = 1 << 7;
const LBKM: u32 = 1 << 5;
const MME: u32 = 1 << 4;
const SSBL: u32 = 1 << 3;
const RBLM: u32 = 1 << 2;
const SLEEP: u32 = 1 << 1;
const INIT: u32 = 1;

// LINSR. DTF, DRF, WUF and RMB have the same places in UARTSR.
const AUTOSYNC_COMP: u32 = 1 << 19;
const RMB: u32 = 1 << 9;
const DRBNE: u32 = 1 << 8;
const RXBUSY: u32 = 1 << 7;
const RDI: u32 = 1 << 6;
const WUF: u32 = 1 << 5;
const DBFF: u32 = 1 << 4;
const DBEF: u32 = 1 << 3;
const DRF: u32 = 1 << 2;
const DTF: u32 = 1 << 1;
const HRF: u32 = 1;
const LINSR_W1C: u32 = AUTOSYNC_COMP | RMB | DRBNE | WUF | DBFF | DBEF | DRF | DTF | HRF;

// LINESR. SZF, OCF, FEF, BOF and NF have the same places in UARTSR.
const SZF: u32 = 1 << 15;
const OCF: u32 = 1 << 14;
const BEF: u32 = 1 << 13;
const CEF: u32 = 1 << 12;
const SFEF: u32 = 1 << 11;
const SDEF: u32 = 1 << 10;
const IDPEF: u32 = 1 << 9;
const FEF: u32 = 1 << 8;
const BOF: u32 = 1 << 7;
const NF: u32 = 1;
const UART_ERRORS: u32 = SZF | OCF | FEF | BOF | NF;
/// UARTSR[PE0]. PE1 to PE3 follow upwards.
const PE0: u32 = 1 << 10;
const RFNE: u32 = 1 << 4;
const TO: u32 = 1 << 3;

// UARTCR
const MIS: u32 = 1 << 31;
const ROSE: u32 = 1 << 23;
const DTU: u32 = 1 << 19;
const WLS: u32 = 1 << 16;
const RFBM: u32 = 1 << 9;
const TFBM: u32 = 1 << 8;
const WL1: u32 = 1 << 7;
const PC1: u32 = 1 << 6;
const RXEN: u32 = 1 << 5;
const TXEN: u32 = 1 << 4;
const PC0: u32 = 1 << 3;
const PCE: u32 = 1 << 2;
const WL0: u32 = 1 << 1;
const UART: u32 = 1;

// LINTCSR
const MODE: u32 = 1 << 10;
const IOT: u32 = 1 << 9;
const TOCE: u32 = 1 << 8;

// LINCR2
const TBDE: u32 = 1 << 15;
const IOBE: u32 = 1 << 14;
const IOPE: u32 = 1 << 13;
const WURQ: u32 = 1 << 12;
const DDRQ: u32 = 1 << 11;
const DTRQ: u32 = 1 << 10;
const ABRQ: u32 = 1 << 9;
const HTRQ: u32 = 1 << 8;

// BIDR and IFCR
const DIR: u32 = 1 << 9;
const CCS: u32 = 1 << 8;

// GCR
const TDFBM: u32 = 1 << 5;
const RDFBM: u32 = 1 << 4;
const TDLIS: u32 = 1 << 3;
const RDLIS: u32 = 1 << 2;
const STOP: u32 = 1 << 1;
const SR: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinflexConfig {
    /// False for a master-only instance, which has no filters and a shorter register map.
    slave: bool,
    dma: bool,
    /// The UARTCR fields MIS, CSP, OSR and ROSE exist.
    reduced_sampling: bool,
    special_word: bool,
}

impl LinflexConfig {
    /// Both instances. MPC5744P Reference Manual Rev. 6, addendum 2.4.10.
    pub fn mpc5744p() -> Self {
        LinflexConfig {
            slave: true,
            dma: true,
            reduced_sampling: false,
            special_word: true,
        }
    }
    /// MPC5748G Reference Manual Rev. 7.1, 45.1.
    pub fn mpc5748g(instance: u8) -> Self {
        LinflexConfig {
            slave: instance == 0,
            dma: instance <= 1,
            reduced_sampling: true,
            special_word: false,
        }
    }
}

/// State of the LIN frame, numbered as LINSR[LINS].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Lin {
    Idle = 2,
    Break = 3,
    Delimiter = 4,
    Sync = 5,
    Identifier = 6,
    Header = 7,
    Data = 8,
    Checksum = 9,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum TxKind {
    Uart,
    Wakeup,
    Break,
    Sync,
    Identifier,
    Data,
    Checksum,
}

/// Bits on their way out, first bit in bit 0.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Shift {
    kind: TxKind,
    bits: u64,
    len: u32,
    index: u32,
    clock: TickClock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Rx {
    Search,
    /// Waits for the 7th sample of a possible start bit. `first` is the number of sample 1.
    Verify {
        first: u64,
    },
    /// Waits for the 10th sample of bit `index`, where the start bit is 0.
    Bit {
        first: u64,
        index: u32,
        data: u32,
        framing: bool,
    },
}

/// Payload of one character, without start and stop bits.
#[derive(Clone, Copy)]
struct Format {
    data: u32,
    parity: bool,
    stop: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    clock: Option<Rate>,
    cr1: u32,
    ier: u32,
    sr: u32,
    esr: u32,
    uartcr: u32,
    /// Parity error bits and TO of UARTSR.
    uart_flags: u32,
    tcsr: u32,
    ocr: u32,
    tocr: u32,
    fbr: u32,
    ibr: u32,
    cfr: u32,
    cr2: u32,
    bidr: u32,
    bdr: [u8; 8],
    ifer: u32,
    ifmi: u32,
    ifmr: u32,
    ifcr: [u32; 16],
    gcr: u32,
    pto: u32,
    dma_enable: [bool; 2],

    pin: bool,
    tx_level: bool,
    /// Level changes of the receive line that samples may still refer to.
    history: Vec<(SimTime, bool)>,
    low_since: Option<SimTime>,
    /// Receive sample clock, 16 per bit.
    sampler: Option<TickClock>,
    rx: Rx,
    tx: Option<Shift>,

    armed: bool,
    sent: u8,
    received: u8,
    discard: bool,
    frames: u8,
    tx_fifo: Vec<u16>,
    rx_fifo: Vec<u16>,
    timeout_clock: Option<TickClock>,

    lin: Lin,
    lin_event: bool,
    filtered: bool,
    /// End of the identifier's stop bit. A response starts no earlier.
    response_from: SimTime,
    sum: u8,
    sync_edges: Vec<SimTime>,
    lin_timer: Option<TickClock>,
    /// Bit count of `lin_timer` at which the current phase times out.
    deadline: u64,
    dma_token: bool,
    irq: u64,
    dma: u64,
}

/// Purpose: LINFlexD in UART mode and as LIN master or slave, bit by bit on its ports.
/// Constraints: The receiver takes the samples the manual names from a uniform 16-fold clock.
/// A fractional divider makes the real sample distance vary by one clock.
/// Constraints: Transmission starts at the register write, not at the next baud tick. A slave
/// response waits for the end of the identifier's stop bit.
/// Reference: Req: MCU-008, MCU-010, MCU-025, MCU-026, plans/20261230_215228_e200-sim-parallel-build.md
/// Reference: MPC5744P Reference Manual Rev. 6, chapter 52
/// Reference: MPC5748G Reference Manual Rev. 7.1, chapter 45
pub struct Linflexd {
    cfg: LinflexConfig,
    st: State,
}

impl Linflexd {
    pub fn new(cfg: LinflexConfig) -> Self {
        let (cr1, tocr, cr2) = if cfg.slave {
            (0x82, 0x0E2C, 0x6000)
        } else {
            (0x92, 0x0E1C, 0x4000)
        };
        Linflexd {
            cfg,
            st: State {
                clock: None,
                cr1,
                ier: 0,
                sr: 0,
                esr: 0,
                uartcr: 0,
                uart_flags: 0,
                tcsr: IOT,
                ocr: 0xFFFF,
                tocr,
                fbr: 0,
                ibr: 0,
                cfr: 0,
                cr2,
                bidr: 0,
                bdr: [0; 8],
                ifer: 0,
                ifmi: 0,
                ifmr: 0,
                ifcr: [0; 16],
                gcr: 0,
                pto: 0xFFF,
                dma_enable: [false; 2],
                pin: true,
                tx_level: true,
                history: Vec::new(),
                low_since: None,
                sampler: None,
                rx: Rx::Search,
                tx: None,
                armed: false,
                sent: 0,
                received: 0,
                discard: false,
                frames: 0,
                tx_fifo: Vec::new(),
                rx_fifo: Vec::new(),
                timeout_clock: None,
                lin: Lin::Idle,
                lin_event: false,
                filtered: false,
                response_from: SimTime::ZERO,
                sum: 0,
                sync_edges: Vec::new(),
                lin_timer: None,
                deadline: 0,
                dma_token: false,
                irq: 0,
                dma: 0,
            },
        }
    }

    fn valid(&self, s: &State) -> bool {
        s.received < 65 && s.sent < 65 && s.tx.as_ref().is_none_or(|t| t.len <= 64)
    }

    fn cr1(&self, bit: u32) -> bool {
        self.st.cr1 & bit != 0
    }
    fn uart(&self, bit: u32) -> bool {
        self.st.uartcr & bit != 0
    }
    fn is_uart(&self) -> bool {
        self.uart(UART)
    }
    fn is_master(&self) -> bool {
        self.cr1(MME)
    }
    fn is_init(&self) -> bool {
        self.cr1(INIT) && !self.cr1(SLEEP)
    }
    fn is_normal(&self) -> bool {
        !self.cr1(INIT) && !self.cr1(SLEEP) && self.st.gcr & SR == 0
    }

    // ----- time -----

    /// LIN_CLK periods per bit: 16 times LDIV.
    fn divider(&self) -> Option<u64> {
        let d = u64::from(self.st.ibr) * 16 + u64::from(self.st.fbr);
        (self.st.ibr != 0).then_some(d)
    }
    fn bit_rate(&self) -> Option<Rate> {
        self.st.clock?.divided_by(self.divider()?)
    }
    fn bits_after(&self, from: SimTime, bits: u64) -> SimTime {
        self.bit_rate()
            .map_or(SimTime::MAX, |r| edge(&TickClock::new(from, r), bits))
    }
    fn restart_sampler(&mut self, now: SimTime) {
        self.st.sampler = self
            .st
            .clock
            .zip(self.divider())
            .and_then(|(c, d)| c.scale(16, d))
            .map(|r| TickClock::new(now, r));
    }

    // ----- receive line -----

    fn line(&self) -> bool {
        if self.cr1(LBKM) {
            self.st.tx_level
        } else {
            self.st.pin
        }
    }

    fn level_at(&self, t: SimTime) -> bool {
        self.st
            .history
            .iter()
            .rev()
            .find(|h| h.0 <= t)
            .is_none_or(|h| h.1)
    }

    fn line_changed(&mut self, ctx: &mut Ctx) {
        let (now, level) = (ctx.now(), self.line());
        if self.st.history.last().is_some_and(|h| h.1 == level) {
            return;
        }
        self.st.history.push((now, level));
        // Samples look back at most 10 of 16 parts of a bit.
        let old = match self.bit_rate() {
            Some(_) => now
                .as_ps()
                .saturating_sub(self.bits_after(SimTime::ZERO, 2).as_ps()),
            None => now.as_ps(),
        };
        let keep = self
            .st
            .history
            .iter()
            .rposition(|h| h.0.as_ps() <= old)
            .unwrap_or(0);
        self.st.history.drain(..keep);

        self.st.low_since = (!level).then_some(now);
        if self.cr1(SLEEP) {
            if !level {
                self.wake_up(ctx);
            }
            return;
        }
        if !self.is_normal() {
            return;
        }
        if level {
            ctx.cancel(T_STUCK);
        } else {
            ctx.schedule(self.bits_after(now, 100), T_STUCK);
        }
        if self.is_uart() {
            if !level && self.uart(RXEN) {
                self.start_character(ctx);
            }
        } else if self.st.tx.is_none() {
            self.lin_edge(level, ctx);
        }
        self.update_lines(ctx);
    }

    fn wake_up(&mut self, ctx: &mut Ctx) {
        self.st.sr |= WUF;
        if self.cr1(AUTOWU) {
            self.st.cr1 &= !SLEEP;
            self.enter_normal(ctx);
        }
        self.update_lines(ctx);
    }

    fn sample(&self, index: u64) -> bool {
        self.st
            .sampler
            .is_none_or(|s| self.level_at(edge(&s, index)))
    }

    fn at_sample(&self, index: u64, ctx: &mut Ctx) {
        if let Some(s) = &self.st.sampler {
            ctx.schedule(edge(s, index), T_RX);
        }
    }

    fn start_character(&mut self, ctx: &mut Ctx) {
        let Some(s) = self.st.sampler else { return };
        if self.st.rx != Rx::Search {
            return;
        }
        let tick = s.ticks_at(ctx.now());
        let first = if edge(&s, tick) == ctx.now() {
            tick
        } else {
            tick + 1
        };
        self.st.rx = Rx::Verify { first };
        self.at_sample(first + 6, ctx);
    }

    fn format(&self) -> Format {
        if !self.is_uart() {
            return Format {
                data: 8,
                parity: false,
                stop: 1,
            };
        }
        let stop = (self.st.uartcr >> 17 & 3) + 1;
        let (data, parity) = if self.uart(WLS) {
            (12, true)
        } else {
            let wide = if self.uart(WL1) { 8 } else { 0 };
            if self.uart(WL0) {
                (wide + 8, self.uart(PCE))
            } else {
                (wide + 7, true)
            }
        };
        Format { data, parity, stop }
    }

    fn parity(&self, data: u32) -> bool {
        match (self.uart(PC1), self.uart(PC0)) {
            (false, odd) => (data.count_ones() % 2 == 1) != odd,
            (true, one) => one,
        }
    }

    fn receive_tick(&mut self, ctx: &mut Ctx) {
        match self.st.rx {
            Rx::Search => self.try_lin_transmit(ctx),
            Rx::Verify { first } => {
                // Three high samples, then a low one that two of samples 3, 5 and 7 confirm.
                let before = first.min(3);
                let qualified = (1..=before).all(|k| self.sample(first - k)) && !self.sample(first);
                let low = [2, 4, 6]
                    .iter()
                    .filter(|&&k| !self.sample(first + k))
                    .count();
                if !qualified || low < 2 {
                    self.st.rx = Rx::Search;
                    return;
                }
                if low == 2 {
                    self.st.esr |= NF;
                }
                self.st.rx = Rx::Bit {
                    first,
                    index: 0,
                    data: 0,
                    framing: false,
                };
                if !self.is_uart() && self.st.lin == Lin::Header {
                    self.st.lin = Lin::Data;
                    self.st.sr |= RXBUSY;
                }
                self.at_sample(first + 9, ctx);
            }
            Rx::Bit {
                first,
                index,
                data,
                framing,
            } => self.receive_bit(first, index, data, framing, ctx),
        }
        self.update_lines(ctx);
    }

    fn receive_bit(&mut self, first: u64, index: u32, data: u32, framing: bool, ctx: &mut Ctx) {
        let base = first + 16 * u64::from(index);
        let high = (7..=9).filter(|k| self.sample(base + k)).count();
        if high == 1 || high == 2 || index == 0 && high != 0 {
            self.st.esr |= NF;
        }
        let bit = high >= 2;
        let f = self.format();
        let payload = f.data + u32::from(f.parity);
        let mut data = data;
        let mut framing = framing;
        if (1..=payload).contains(&index) {
            data |= u32::from(bit) << (index - 1);
        } else if index > payload {
            framing |= !bit;
        }
        if index < payload + f.stop {
            self.st.rx = Rx::Bit {
                first,
                index: index + 1,
                data,
                framing,
            };
            self.at_sample(base + 16 + 9, ctx);
            return;
        }
        self.st.rx = Rx::Search;
        if let Some(s) = &self.st.sampler {
            self.st.response_from = edge(s, base + 16);
        }
        if framing {
            self.st.esr |= FEF;
        }
        let word = data & ((1 << f.data) - 1);
        if self.is_uart() {
            let word = self.arrange(word, f.data, RDFBM, RDLIS);
            let parity_error = f.parity && (data >> f.data & 1 != 0) != self.parity(word);
            self.uart_received(word as u16, parity_error, ctx);
        } else {
            self.lin_received(word as u8, framing, ctx);
        }
    }

    /// Applies the bit order and inversion options of GCR to payload bits.
    fn arrange(&self, word: u32, bits: u32, msb_first: u32, inverted: u32) -> u32 {
        let mut v = word;
        if self.st.gcr & msb_first != 0 {
            v = v.reverse_bits() >> (32 - bits);
        }
        if self.st.gcr & inverted != 0 {
            v = !v & ((1 << bits) - 1);
        }
        v
    }

    // ----- transmitter -----

    fn drive(&mut self, level: bool, ctx: &mut Ctx) {
        if level != self.st.tx_level {
            self.st.tx_level = level;
            ctx.output(PORT_TX, Drive::strong(level));
            if self.cr1(LBKM) {
                self.line_changed(ctx);
            }
        }
    }

    fn shift_out(&mut self, kind: TxKind, bits: u64, len: u32, ctx: &mut Ctx) {
        let Some(rate) = self.bit_rate() else {
            ctx.unsupported("LINFlexD transmission without a baud clock");
            return;
        };
        let clock = TickClock::new(ctx.now(), rate);
        self.st.tx = Some(Shift {
            kind,
            bits,
            len,
            index: 0,
            clock,
        });
        self.drive(bits & 1 != 0, ctx);
        ctx.schedule(edge(&clock, 1), T_TX);
    }

    fn shift_character(&mut self, kind: TxKind, data: u32, bits: u32, ctx: &mut Ctx) {
        let stop = if self.st.gcr & STOP != 0 { 2 } else { 1 };
        let ones = (1u64 << stop) - 1;
        let word = u64::from(data) << 1 | ones << (bits + 1);
        self.shift_out(kind, word, bits + 1 + stop, ctx);
    }

    fn transmit_tick(&mut self, ctx: &mut Ctx) {
        let Some(mut t) = self.st.tx.take() else {
            return;
        };
        let checked = !matches!(t.kind, TxKind::Uart | TxKind::Break | TxKind::Wakeup);
        if checked {
            // The last moment at which the line still counts is 6 clocks before the bit ends.
            let margin = self
                .st
                .clock
                .map_or(0, |c| edge(&TickClock::new(SimTime::ZERO, c), 6).as_ps());
            let at = SimTime(ctx.now().as_ps().saturating_sub(margin));
            if self.level_at(at) != (t.bits >> t.index & 1 != 0) {
                self.st.esr |= BEF;
                if self.st.cr2 & IOBE != 0 {
                    self.end_transfer(ctx);
                    return;
                }
            }
        }
        if self.st.cr2 & ABRQ != 0 {
            self.abort(ctx);
            return;
        }
        t.index += 1;
        if t.index < t.len {
            let (level, next) = (
                t.bits >> t.index & 1 != 0,
                edge(&t.clock, u64::from(t.index) + 1),
            );
            self.st.tx = Some(t);
            self.drive(level, ctx);
            ctx.schedule(next, T_TX);
        } else {
            match t.kind {
                TxKind::Uart => self.uart_sent(ctx),
                TxKind::Wakeup => {
                    self.st.cr2 &= !WURQ;
                    self.end_transfer(ctx);
                }
                kind => self.lin_sent(kind, ctx),
            }
        }
        self.update_lines(ctx);
    }

    /// Ends all activity on the line and returns to Idle.
    fn end_transfer(&mut self, ctx: &mut Ctx) {
        self.st.tx = None;
        ctx.cancel(T_TX);
        self.drive(true, ctx);
        if self.is_uart() {
            self.st.sent = 0;
        } else {
            self.lin_idle(ctx);
        }
        self.update_lines(ctx);
    }

    fn abort(&mut self, ctx: &mut Ctx) {
        self.st.cr2 &= !(ABRQ | WURQ | HTRQ | DTRQ);
        self.end_transfer(ctx);
    }

    // ----- UART -----

    fn is_wide(&self) -> bool {
        self.uart(WL1)
    }

    fn try_uart_transmit(&mut self, ctx: &mut Ctx) {
        if self.st.tx.is_some() || !self.is_normal() || !self.is_uart() || !self.uart(TXEN) {
            return;
        }
        let data = if self.uart(TFBM) {
            if self.st.tx_fifo.is_empty() {
                return;
            }
            self.st.tx_fifo.remove(0)
        } else {
            if !self.st.armed && self.st.sent == 0 {
                return;
            }
            self.st.armed = false;
            let i = usize::from(self.st.sent & 3);
            if self.is_wide() {
                u16::from_le_bytes([self.st.bdr[i & 2], self.st.bdr[i & 2 | 1]])
            } else {
                u16::from(self.st.bdr[i])
            }
        };
        let mut f = self.format();
        if self.uart(WLS) {
            // The special length exists in reception only.
            f = Format {
                data: 16,
                parity: self.uart(PCE),
                stop: 0,
            };
        }
        let word = u32::from(data) & ((1 << f.data) - 1);
        let mut bits = self.arrange(word, f.data, TDFBM, TDLIS);
        let mut len = f.data;
        if f.parity {
            bits |= u32::from(self.parity(word)) << len;
            len += 1;
        }
        self.shift_character(TxKind::Uart, bits, len, ctx);
    }

    fn uart_sent(&mut self, ctx: &mut Ctx) {
        if !self.uart(TFBM) {
            self.st.sent += if self.is_wide() { 2 } else { 1 };
            let wanted = (self.st.uartcr >> 13 & 3) as u8 + 1;
            if self.st.sent >= wanted || !self.uart(TXEN) {
                self.st.sent = 0;
                self.st.sr |= DTF;
            }
        }
        self.try_uart_transmit(ctx);
    }

    fn uart_received(&mut self, word: u16, parity_error: bool, ctx: &mut Ctx) {
        let step = if self.is_wide() { 2 } else { 1 };
        if self.uart(RFBM) {
            if self.st.rx_fifo.len() * step >= 4 {
                self.st.esr |= BOF;
            } else {
                let at = self.st.rx_fifo.len() * step;
                self.note_parity(at, parity_error);
                self.st.rx_fifo.push(word);
            }
            self.count_frame(false, ctx);
            return;
        }
        let at = usize::from(self.st.received & 3);
        if at == 0 {
            self.st.discard = false;
            if self.st.sr & RMB != 0 {
                self.st.esr |= BOF;
                self.st.discard = self.cr1(RBLM);
            }
        }
        if !self.st.discard {
            self.note_parity(at, parity_error);
            let [low, high] = word.to_le_bytes();
            self.st.bdr[4 + at] = low;
            if step == 2 {
                self.st.bdr[4 + (at | 1)] = high;
            }
        }
        self.st.received += step as u8;
        let complete = self.st.received > (self.st.uartcr >> 10 & 3) as u8;
        if complete {
            self.st.received = 0;
            self.st.sr |= DRF | RMB;
        }
        self.count_frame(complete, ctx);
    }

    fn note_parity(&mut self, at: usize, error: bool) {
        if error {
            self.st.uart_flags |= PE0 << at;
        }
    }

    /// Restarts the timeout counter after the expected number of frames (UARTCR[DTU]).
    fn count_frame(&mut self, complete: bool, ctx: &mut Ctx) {
        if !self.uart(DTU) {
            return;
        }
        self.st.frames += 1;
        let expected = (self.st.uartcr >> 20 & 7) as u8;
        if complete || self.st.frames >= expected {
            self.st.frames = 0;
            self.restart_timeout(ctx);
        }
    }

    fn restart_timeout(&mut self, ctx: &mut Ctx) {
        let on = self.is_uart() && self.uart(RXEN) && self.is_normal();
        self.st.timeout_clock = self
            .bit_rate()
            .filter(|_| on)
            .map(|r| TickClock::new(ctx.now(), r));
        match &self.st.timeout_clock {
            Some(c) if self.st.pto != 0 => {
                ctx.schedule(edge(c, u64::from(self.st.pto)), T_UART_TIMEOUT);
            }
            _ => ctx.cancel(T_UART_TIMEOUT),
        }
        if on && self.st.pto == 0 {
            self.st.uart_flags |= TO;
        }
    }

    // ----- LIN frame -----

    fn lin_enter(&mut self, state: Lin) {
        self.st.lin = state;
        if matches!(
            state,
            Lin::Delimiter | Lin::Sync | Lin::Identifier | Lin::Checksum
        ) {
            self.st.lin_event = true;
        }
    }

    fn lin_idle(&mut self, ctx: &mut Ctx) {
        self.st.lin = Lin::Idle;
        self.st.rx = Rx::Search;
        self.st.filtered = false;
        self.st.lin_timer = None;
        for t in [T_RX, T_BREAK, T_LIN_TIMEOUT] {
            ctx.cancel(t);
        }
        self.st.sr &= !(HRF | RXBUSY);
        self.st.cr2 &= !(DTRQ | DDRQ);
        if let (Some(since), false, true) = (self.st.low_since, self.is_master(), self.is_normal())
        {
            self.track_break(since, ctx);
            self.st.lin = Lin::Break;
        }
    }

    fn track_break(&self, since: SimTime, ctx: &mut Ctx) {
        let bits = if self.cr1(SSBL) { 10 } else { 11 };
        ctx.schedule(self.bits_after(since, bits).max(ctx.now()), T_BREAK);
    }

    fn lin_edge(&mut self, level: bool, ctx: &mut Ctx) {
        let now = ctx.now();
        match self.st.lin {
            Lin::Idle if !level && self.is_master() => self.st.sr |= WUF,
            Lin::Idle if !level => {
                self.st.lin = Lin::Break;
                self.track_break(now, ctx);
            }
            Lin::Break if level => self.lin_idle(ctx),
            Lin::Delimiter if level => ctx.schedule(self.bits_after(now, 1), T_BREAK),
            Lin::Delimiter if self.delimiter_long_enough() => {
                self.break_tick(ctx);
                self.lin_edge(false, ctx);
            }
            Lin::Delimiter => {
                self.st.esr |= SDEF;
                self.lin_idle(ctx);
            }
            Lin::Sync if !level && self.cr1(LASE) => self.sync_edge(ctx),
            Lin::Sync | Lin::Identifier | Lin::Data | Lin::Checksum if !level => {
                self.start_character(ctx);
            }
            Lin::Header if self.st.bidr & DIR == 0 => {
                if !level {
                    self.start_character(ctx);
                }
            }
            // No response was requested, and the next frame may begin.
            Lin::Header if self.is_master() => {}
            Lin::Header if level => ctx.cancel(T_BREAK),
            Lin::Header => self.track_break(now, ctx),
            _ => {}
        }
    }

    /// The receiver sees the delimiter through its samples, so 15 of 16 parts are enough.
    fn delimiter_long_enough(&self) -> bool {
        match (&self.st.history[..], &self.st.sampler) {
            ([.., (rise, _), (fall, _)], Some(s)) => {
                fall.as_ps() - rise.as_ps()
                    >= edge(&TickClock::new(SimTime::ZERO, s.rate()), 15).as_ps()
            }
            _ => false,
        }
    }

    fn break_tick(&mut self, ctx: &mut Ctx) {
        match self.st.lin {
            Lin::Break | Lin::Header => {
                self.st.sr &= !HRF;
                self.lin_enter(Lin::Delimiter);
                self.start_lin_timer(u64::from(self.st.tocr & 0x7F), ctx);
                self.st.ocr = merge(self.st.ocr, self.st.tocr & 0x7F, 0xFF);
            }
            Lin::Delimiter => {
                self.st.sync_edges.clear();
                self.lin_enter(Lin::Sync);
            }
            _ => {}
        }
        self.update_lines(ctx);
    }

    /// Measures the sync field between its first and fifth falling edge, 8 bits apart.
    fn sync_edge(&mut self, ctx: &mut Ctx) {
        self.st.sync_edges.push(ctx.now());
        if self.st.sync_edges.len() < 5 {
            return;
        }
        let span = ctx.now().since(self.st.sync_edges[0]).unwrap_or(0);
        let clocks = self.st.clock.map_or(0, |c| {
            TickClock::new(SimTime::ZERO, c).ticks_at(SimTime(span))
        });
        let measured = (clocks + 4) / 8;
        let old = self.divider().unwrap_or(0);
        // 14.0625 % is 9 / 64.
        if measured.abs_diff(old) * 64 > old * 9 {
            self.st.esr |= SFEF;
            self.lin_idle(ctx);
            return;
        }
        self.st.ibr = (measured / 16) as u32 & 0xF_FFFF;
        self.st.fbr = (measured % 16) as u32;
        self.st.sr |= AUTOSYNC_COMP;
        self.restart_sampler(ctx.now());
        self.lin_enter(Lin::Identifier);
    }

    fn start_lin_timer(&mut self, deadline: u64, ctx: &mut Ctx) {
        if self.st.tcsr & MODE != 0 {
            return;
        }
        self.st.lin_timer = self.bit_rate().map(|r| TickClock::new(ctx.now(), r));
        self.st.deadline = deadline;
        self.watch_deadline(ctx);
    }

    fn watch_deadline(&self, ctx: &mut Ctx) {
        if let Some(c) = &self.st.lin_timer {
            ctx.schedule(edge(c, self.st.deadline).max(ctx.now()), T_LIN_TIMEOUT);
        }
    }

    /// Longest response in bits, for the configured length and LINTOCR[RTO].
    fn response_limit(&self) -> u64 {
        let fields = u64::from(self.st.bidr >> 10 & 0x3F) + if self.cr1(CFD) { 1 } else { 2 };
        u64::from(self.st.tocr >> 8 & 0xF) * fields
    }

    fn lin_timeout(&mut self, ctx: &mut Ctx) {
        self.st.esr |= OCF;
        if self.st.tcsr & IOT != 0 {
            self.lin_idle(ctx);
        }
        self.update_lines(ctx);
    }

    fn lin_received(&mut self, byte: u8, framing: bool, ctx: &mut Ctx) {
        match self.st.lin {
            Lin::Sync if framing || byte != 0x55 => {
                self.st.esr |= SFEF;
                self.lin_idle(ctx);
            }
            Lin::Sync => self.lin_enter(Lin::Identifier),
            Lin::Identifier if framing => self.lin_idle(ctx),
            Lin::Identifier => self.header_received(byte, ctx),
            Lin::Data => self.data_received(byte, framing, ctx),
            Lin::Checksum if framing => self.lin_idle(ctx),
            Lin::Checksum => {
                if self.cr1(CCD) {
                    self.st.cfr = u32::from(byte);
                } else if byte != !self.st.sum {
                    self.st.esr |= CEF;
                    self.lin_idle(ctx);
                    return;
                }
                self.response_received(ctx);
            }
            _ => {}
        }
    }

    fn header_received(&mut self, byte: u8, ctx: &mut Ctx) {
        let id = byte & 0x3F;
        if byte != protected(id) {
            self.st.esr |= IDPEF;
            if self.st.cr2 & IOPE != 0 {
                self.lin_idle(ctx);
                return;
            }
        }
        if self.st.sr & RMB != 0 && self.cr1(RBLM) {
            self.st.esr |= BOF;
            self.lin_idle(ctx);
            return;
        }
        self.st.bidr = merge(self.st.bidr, u32::from(id), 0x3F);
        let hit = self.filter(u32::from(id));
        self.st.ifmi = hit.map_or(0, |n| n as u32 + 1);
        self.st.filtered = hit.is_some();
        match hit {
            Some(n) => {
                self.st.bidr = merge(self.st.bidr, self.st.ifcr[n], 0xFF00);
                if self.st.bidr & DIR != 0 {
                    self.st.sr |= HRF;
                }
            }
            None if self.cr1(BF) => self.st.sr |= HRF,
            None => {
                self.lin_idle(ctx);
                return;
            }
        }
        self.await_response(hit.is_some(), ctx);
    }

    fn filter(&self, id: u32) -> Option<usize> {
        let active = |n: usize| self.st.ifer >> n & 1 != 0;
        let mask_mode = |n: usize| self.st.ifmr >> (n / 2) & 1 != 0;
        let list =
            (0..16).find(|&n| active(n) && !mask_mode(n) && (self.st.ifcr[n] ^ id) & 0x3F == 0);
        list.or_else(|| {
            (0..16).step_by(2).find(|&n| {
                active(n)
                    && mask_mode(n)
                    && (self.st.ifcr[n] ^ id) & self.st.ifcr[n + 1] & 0x3F == 0
            })
        })
    }

    fn await_response(&mut self, length_known: bool, ctx: &mut Ctx) {
        self.st.lin = Lin::Header;
        self.st.received = 0;
        self.st.sent = 0;
        self.st.sum = 0;
        ctx.cancel(T_LIN_TIMEOUT);
        self.st.lin_timer = None;
        if self.st.bidr & DIR == 0 {
            let limit = if length_known {
                self.response_limit()
            } else {
                36
            };
            self.start_lin_timer(limit, ctx);
            self.st.ocr = merge(self.st.ocr, (limit as u32 & 0xFF) << 8, 0xFF00);
        }
    }

    fn add_to_sum(&mut self, byte: u8) {
        if self.st.received == 0 && self.st.sent == 0 && self.st.bidr & CCS == 0 {
            self.st.sum = protected((self.st.bidr & 0x3F) as u8);
        }
        let (sum, carry) = self.st.sum.overflowing_add(byte);
        self.st.sum = sum + u8::from(carry);
        if !self.cr1(CCD) {
            self.st.cfr = u32::from(!self.st.sum);
        }
    }

    fn data_length(&self) -> u8 {
        (self.st.bidr >> 10 & 0x3F) as u8 + 1
    }

    fn data_received(&mut self, byte: u8, framing: bool, ctx: &mut Ctx) {
        let at = usize::from(self.st.received & 7);
        if at == 0 {
            self.st.discard = false;
            if self.st.sr & RMB != 0 {
                self.st.esr |= BOF;
                self.st.discard = self.cr1(RBLM);
            }
        }
        let data = self.arrange(u32::from(byte), 8, RDFBM, RDLIS) as u8;
        if !self.st.discard {
            self.st.bdr[at] = data;
            self.st.sr |= DRBNE;
        }
        if framing {
            self.lin_idle(ctx);
            return;
        }
        self.add_to_sum(byte);
        self.st.received += 1;
        if self.st.received == 1 && !self.st.filtered && !self.is_master() {
            self.st.deadline = self.response_limit();
            self.watch_deadline(ctx);
        }
        if self.st.received >= self.data_length() {
            if self.cr1(CFD) {
                self.response_received(ctx);
            } else {
                self.lin_enter(Lin::Checksum);
            }
        } else if at == 7 {
            self.st.sr |= DBFF | RMB;
        }
    }

    fn response_received(&mut self, ctx: &mut Ctx) {
        self.st.sr |= DRF | RMB;
        self.lin_idle(ctx);
    }

    fn try_lin_transmit(&mut self, ctx: &mut Ctx) {
        if self.st.tx.is_some() || self.is_uart() || !self.is_normal() {
            return;
        }
        let requests = self.st.cr2;
        match self.st.lin {
            Lin::Idle | Lin::Break if requests & WURQ != 0 => {
                self.shift_character(TxKind::Wakeup, u32::from(self.st.bdr[0]), 8, ctx);
            }
            Lin::Idle if self.is_master() && requests & HTRQ != 0 => {
                let low = match self.st.cr1 >> 8 & 0xF {
                    15 => 50,
                    14 => 36,
                    n => n + 10,
                };
                let high = if requests & TBDE != 0 { 2 } else { 1 };
                self.st.lin = Lin::Break;
                self.shift_out(TxKind::Break, ((1 << high) - 1) << low, low + high, ctx);
            }
            Lin::Header if self.st.bidr & DIR != 0 && requests & DTRQ != 0 => {
                if ctx.now() < self.st.response_from {
                    ctx.schedule(self.st.response_from, T_RX);
                } else {
                    self.send_data(ctx);
                }
            }
            _ => {}
        }
    }

    fn send_data(&mut self, ctx: &mut Ctx) {
        ctx.cancel(T_BREAK);
        self.st.lin = Lin::Data;
        let byte = self.st.bdr[usize::from(self.st.sent & 7)];
        let wire = self.arrange(u32::from(byte), 8, TDFBM, TDLIS);
        self.add_to_sum(wire as u8);
        self.shift_character(TxKind::Data, wire, 8, ctx);
    }

    fn lin_sent(&mut self, kind: TxKind, ctx: &mut Ctx) {
        match kind {
            TxKind::Break => {
                self.lin_enter(Lin::Sync);
                self.shift_character(TxKind::Sync, 0x55, 8, ctx);
            }
            TxKind::Sync => {
                self.lin_enter(Lin::Identifier);
                let id = protected((self.st.bidr & 0x3F) as u8);
                self.shift_character(TxKind::Identifier, u32::from(id), 8, ctx);
            }
            TxKind::Identifier => {
                self.st.cr2 &= !HTRQ;
                if self.st.bidr & DIR != 0 {
                    self.st.cr2 |= DTRQ;
                } else if self.st.cr2 & DDRQ != 0 {
                    self.lin_idle(ctx);
                    return;
                }
                self.await_response(true, ctx);
                if !self.line() {
                    // The response began in the same instant as the header ended.
                    self.lin_edge(false, ctx);
                }
                self.try_lin_transmit(ctx);
            }
            TxKind::Data => {
                self.st.sent += 1;
                if self.st.sent >= self.data_length() {
                    if self.cr1(CFD) {
                        self.response_sent(ctx);
                    } else {
                        self.lin_enter(Lin::Checksum);
                        self.shift_character(TxKind::Checksum, self.st.cfr & 0xFF, 8, ctx);
                    }
                } else if self.st.sent & 7 == 0 {
                    self.st.sr |= DBEF;
                } else {
                    self.send_data(ctx);
                }
            }
            _ => self.response_sent(ctx),
        }
    }

    fn response_sent(&mut self, ctx: &mut Ctx) {
        self.st.sr |= DTF;
        self.lin_idle(ctx);
        // The DMA interface clears the flag itself and then asks for the next frame.
        if self.st.dma_enable[0] {
            self.st.sr &= !DTF;
        }
        self.try_lin_transmit(ctx);
    }

    // ----- modes -----

    fn enter_normal(&mut self, ctx: &mut Ctx) {
        let now = ctx.now();
        self.restart_sampler(now);
        self.st.history = vec![(now, self.line())];
        // A line that is already low counts as low from now on.
        self.st.low_since = (!self.line()).then_some(now);
        if !self.line() {
            ctx.schedule(self.bits_after(now, 100), T_STUCK);
        }
        self.restart_timeout(ctx);
        if self.is_uart() {
            self.try_uart_transmit(ctx);
        } else {
            self.lin_idle(ctx);
            self.try_lin_transmit(ctx);
        }
    }

    fn stop_activity(&mut self, ctx: &mut Ctx) {
        for t in [T_TX, T_RX, T_BREAK, T_STUCK, T_UART_TIMEOUT, T_LIN_TIMEOUT] {
            ctx.cancel(t);
        }
        let s = &mut self.st;
        s.tx = None;
        s.rx = Rx::Search;
        s.lin = Lin::Idle;
        s.lin_event = false;
        s.lin_timer = None;
        s.timeout_clock = None;
        s.filtered = false;
        (s.sent, s.received, s.frames) = (0, 0, 0);
        s.dma_token = false;
        s.cr2 &= !(WURQ | DDRQ | DTRQ | ABRQ | HTRQ);
        self.drive(true, ctx);
    }

    fn mode_changed(&mut self, was_normal: bool, was_init: bool, ctx: &mut Ctx) {
        if was_normal && !self.is_normal() {
            self.stop_activity(ctx);
        }
        if self.is_init() && !was_init {
            self.st.sr = 0;
            let keep = if self.st.tcsr & MODE != 0 { OCF } else { 0 };
            self.st.esr &= keep | SZF;
        }
        if !was_normal && self.is_normal() {
            self.enter_normal(ctx);
        }
        self.restart_compare(ctx);
    }

    /// Schedules the next output compare match of the free-running mode.
    fn restart_compare(&mut self, ctx: &mut Ctx) {
        if self.st.tcsr & MODE == 0 {
            ctx.cancel(T_COMPARE);
            return;
        }
        let rate = self.bit_rate();
        if self.st.lin_timer.map(|c| c.rate()) != rate {
            self.st.lin_timer = rate.map(|r| TickClock::new(ctx.now(), r));
        }
        match self.st.lin_timer {
            Some(c) if self.st.tcsr & TOCE != 0 => {
                let n = c.ticks_at(ctx.now());
                let ahead = |oc: u32| u64::from((oc as u8).wrapping_sub((n as u8).wrapping_add(1)));
                let next = ahead(self.st.ocr).min(ahead(self.st.ocr >> 8));
                ctx.schedule(edge(&c, n + 1 + next), T_COMPARE);
            }
            _ => ctx.cancel(T_COMPARE),
        }
    }

    // ----- outputs -----

    fn dma_levels(&self) -> (bool, bool) {
        let s = &self.st;
        let on = |i: usize| self.cfg.dma && s.dma_enable[i] && self.is_normal();
        if self.is_uart() {
            let tx = self.uart(TFBM) && !self.tx_fifo_full();
            let rx = self.uart(RFBM) && !s.rx_fifo.is_empty();
            return (on(0) && tx, on(1) && rx);
        }
        let received = s.sr & DRF != 0 || s.sr & (DBFF | RMB) == DBFF | RMB;
        if self.is_master() {
            let ready = s.lin == Lin::Idle
                && s.sr & (DTF | DRF | DBEF) == 0
                && s.cr2 & HTRQ == 0
                && !s.dma_token;
            let refill = s.sr & DBEF != 0;
            return (on(0) && (ready || refill), on(1) && received && s.dma_token);
        }
        let refill = s.sr & (DBEF | HRF) != 0 && s.sr & (DTF | DRF) == 0;
        let matched = s.ifmi != 0;
        (
            on(0) && matched && refill && s.bidr & DIR != 0 && s.cr2 & DTRQ == 0
                || on(0) && matched && s.sr & DBEF != 0,
            on(1) && matched && received && s.sr & DTF == 0,
        )
    }

    fn update_lines(&mut self, ctx: &mut Ctx) {
        let s = &self.st;
        let on = |flag: bool, enable: u32| flag && s.ier >> enable & 1 != 0;
        let uart = self.is_uart();
        let done = |fifo: u32| !(uart && self.uart(fifo));
        let transmit_filter = s.filtered && s.bidr & DIR != 0;
        let header = on(s.sr & HRF != 0, 0);
        let rx = on(s.lin_event, 6)
            || on(s.sr & WUF != 0, 5)
            || on(s.sr & DBFF != 0, 4)
            || on(s.sr & DRF != 0 && done(RFBM), 2)
            || header && !transmit_filter;
        let tx = on(s.sr & DTF != 0 && done(TFBM), 1)
            || on(s.sr & DBEF != 0 && !uart, 3)
            || header && transmit_filter;
        let error = on(s.esr & SZF != 0, 15)
            || on(s.esr & OCF != 0, 14)
            || on(s.esr & BEF != 0, 13)
            || on(s.esr & CEF != 0, 12)
            || on(s.esr & (SFEF | SDEF | IDPEF) != 0, 11)
            || on(s.esr & FEF != 0, 8)
            || on(s.esr & BOF != 0, 7)
            || on(uart && s.uart_flags & TO != 0, 3);
        let (dma_tx, dma_rx) = self.dma_levels();
        let s = &mut self.st;
        set_irq(&mut s.irq, IRQ_RX.0, rx, ctx);
        set_irq(&mut s.irq, IRQ_TX.0, tx, ctx);
        set_irq(&mut s.irq, IRQ_ERROR.0, error, ctx);
        set_dma(&mut s.dma, DMA_TX.0, dma_tx, ctx);
        set_dma(&mut s.dma, DMA_RX.0, dma_rx, ctx);
    }

    // ----- registers -----

    fn tx_fifo_full(&self) -> bool {
        self.st.tx_fifo.len() >= if self.is_wide() { 2 } else { 4 }
    }

    fn fifo_bytes(&self, fifo: &[u16]) -> u32 {
        (fifo.len() * if self.is_wide() { 2 } else { 1 }) as u32
    }

    fn buffer_word(&self, at: usize) -> u32 {
        let b = &self.st.bdr[at..at + 4];
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    }

    fn linsr(&self) -> u32 {
        let s = &self.st;
        let state = if self.cr1(SLEEP) {
            0
        } else if self.cr1(INIT) {
            1
        } else if self.is_uart() {
            if s.tx.is_some() || s.rx != Rx::Search {
                8
            } else {
                2
            }
        } else {
            s.lin as u32
        };
        let count = if self.is_uart() || s.received == 0 {
            0
        } else {
            u32::from((s.received - 1) & 7)
        };
        let rdi = if s.pin { RDI } else { 0 };
        s.sr | count << 16 | state << 12 | rdi
    }

    fn uartsr(&self) -> u32 {
        let s = &self.st;
        let mut v = s.esr & UART_ERRORS | s.uart_flags | s.sr & (RMB | WUF | DRF | DTF);
        if s.pin {
            v |= RDI;
        }
        if self.uart(RFBM) {
            v &= !DRF;
            v |= if s.rx_fifo.is_empty() { DRF } else { RFNE };
        }
        if self.uart(TFBM) {
            v &= !DTF;
            if self.tx_fifo_full() {
                v |= DTF;
            }
        }
        v
    }

    fn uartcr(&self) -> u32 {
        let mut v = self.st.uartcr;
        if self.uart(TFBM) {
            v = merge(v, self.fifo_bytes(&self.st.tx_fifo) << 13, 7 << 13);
        }
        if self.uart(RFBM) {
            v = merge(v, self.fifo_bytes(&self.st.rx_fifo) << 10, 7 << 10);
        }
        v
    }

    /// Maps the shorter layout of a master-only instance onto the full one.
    fn canonical(&self, word: u32) -> Option<u32> {
        match word {
            0x40..=0x48 if !self.cfg.slave => None,
            0x4C..=0x60 if !self.cfg.slave => Some(word + 0x40),
            _ if word <= 0xA0 && self.cfg.slave || word < 0x40 => Some(word),
            _ => None,
        }
    }

    /// Reads a register. `now` is `None` for a peek, which then sees no running counters.
    fn value(&self, word: u32, now: Option<SimTime>) -> Option<u32> {
        let s = &self.st;
        let count = |c: &Option<TickClock>| match (c, now) {
            (Some(c), Some(now)) => c.ticks_at(now),
            _ => 0,
        };
        Some(match self.canonical(word)? {
            0x00 => s.cr1,
            0x04 => s.ier,
            0x08 => self.linsr(),
            0x0C => s.esr,
            0x10 => self.uartcr(),
            0x14 => self.uartsr(),
            0x18 => s.tcsr | (count(&s.lin_timer) & 0xFF) as u32,
            0x1C => s.ocr,
            0x20 => s.tocr,
            0x24 => s.fbr,
            0x28 => s.ibr,
            0x2C => s.cfr,
            0x30 => s.cr2,
            0x34 => s.bidr,
            0x38 => self.buffer_word(0),
            0x3C if self.is_uart() && self.uart(RFBM) => {
                s.rx_fifo.first().copied().unwrap_or(0).into()
            }
            0x3C => self.buffer_word(4),
            0x40 => s.ifer,
            0x44 => s.ifmi,
            0x48 => s.ifmr,
            0x4C..=0x88 => s.ifcr[(word - 0x4C) as usize / 4],
            0x8C => s.gcr & !SR,
            0x90 => s.pto,
            0x94 => (count(&s.timeout_clock) & 0xFFF) as u32,
            0x98 => s.dma_enable[0].into(),
            0x9C => s.dma_enable[1].into(),
            _ => 0,
        })
    }

    fn pk(&self, word: u32) -> Option<u32> {
        self.value(word, None)
    }

    fn rd(&mut self, word: u32, mask: u32, ctx: &mut Ctx) -> Result<u32, Fault> {
        let value = self.value(word, Some(ctx.now())).ok_or(Fault::Denied)?;
        if self.is_uart() {
            if word == 0x38 && self.uart(TFBM) {
                return Err(Fault::Denied);
            }
            if word == 0x3C && self.uart(RFBM) {
                if mask != if self.is_wide() { 0xFFFF } else { 0xFF } {
                    return Err(Fault::Denied);
                }
                if self.st.rx_fifo.is_empty() {
                    return unsupported("LINFlexD read of an empty receive FIFO");
                }
                self.st.rx_fifo.remove(0);
                self.update_lines(ctx);
            }
        }
        Ok(value)
    }

    fn wr(&mut self, word: u32, value: u32, mask: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let init = self.is_init();
        let word = self.canonical(word).ok_or(Fault::Denied)?;
        let set = |field: &mut u32, writable: u32| *field = merge(*field, value, mask & writable);
        let config = if init { u32::MAX } else { 0 };
        match word {
            0x00 => self.write_cr1(value, mask, ctx),
            0x04 => set(&mut self.st.ier, 0xF9FF),
            0x08 => {
                self.st.sr &= !(value & LINSR_W1C);
                if value >> 12 & 0xF == 0xF {
                    self.st.lin_event = false;
                }
                if value & DBEF != 0 {
                    self.refilled(ctx);
                }
            }
            0x0C => self.st.esr &= !value,
            0x10 => return self.write_uartcr(value, mask, ctx),
            0x14 => {
                self.st.esr &= !(value & UART_ERRORS);
                self.st.uart_flags &= !value;
                self.st.sr &= !(value & (RMB | WUF | DRF | DTF));
            }
            0x18 => {
                let old = self.st.tcsr;
                set(&mut self.st.tcsr, config & (MODE | IOT | TOCE));
                if (old ^ self.st.tcsr) & MODE != 0 {
                    self.st.lin_timer = None;
                }
                self.restart_compare(ctx);
            }
            0x1C => {
                if self.st.tcsr & MODE != 0 {
                    set(&mut self.st.ocr, 0xFFFF);
                    self.restart_compare(ctx);
                }
            }
            0x20 => {
                let timeout = if self.cfg.slave && !self.is_master() {
                    0xF7F
                } else {
                    0xF00
                };
                set(&mut self.st.tocr, timeout);
            }
            0x24 => {
                set(&mut self.st.fbr, config & 0xF);
                self.restart_compare(ctx);
            }
            0x28 => {
                set(&mut self.st.ibr, config & 0xF_FFFF);
                self.restart_compare(ctx);
            }
            0x2C => {
                if self.cr1(CCD) {
                    set(&mut self.st.cfr, 0xFF);
                }
            }
            0x30 => self.write_cr2(value, mask, ctx),
            0x34 => {
                if !(self.st.filtered && self.st.lin != Lin::Idle) {
                    let id = if self.is_master() { 0x3F } else { 0 };
                    set(&mut self.st.bidr, 0xFF00 | id);
                }
            }
            0x38 => return self.write_data(value, mask, ctx),
            0x3C => {
                if self.is_uart() {
                    return Err(Fault::Denied);
                }
                self.fill_buffer(4, value, mask);
            }
            0x40 => set(&mut self.st.ifer, config & 0xFFFF),
            0x48 => set(&mut self.st.ifmr, config & 0xFF),
            0x4C..=0x88 => set(
                &mut self.st.ifcr[(word - 0x4C) as usize / 4],
                config & 0xFF3F,
            ),
            0x8C => {
                if init {
                    set(&mut self.st.gcr, 0x3F);
                    if value & SR != 0 {
                        self.soft_reset(ctx);
                    }
                }
            }
            0x90 => {
                set(&mut self.st.pto, 0xFFF);
                self.restart_timeout(ctx);
            }
            0x98 | 0x9C if self.cfg.dma => {
                let i = usize::from(word == 0x9C);
                if mask & 1 != 0 {
                    self.st.dma_enable[i] = value & 1 != 0;
                    self.st.dma_token &= self.st.dma_enable[i];
                }
            }
            0x98 | 0x9C if value != 0 => {
                return unsupported("LINFlexD DMA on an instance without DMA channels");
            }
            0x98 | 0x9C | 0xA0 => {}
            // IFMI and UARTCTO are read-only.
            _ => return Err(Fault::Denied),
        }
        self.update_lines(ctx);
        Ok(())
    }

    fn write_cr1(&mut self, value: u32, mask: u32, ctx: &mut Ctx) {
        let (was_normal, was_init) = (self.is_normal(), self.is_init());
        let requested = merge(self.st.cr1, value, mask);
        let mut writable = SLEEP | INIT;
        // One write may leave sleep mode, enter initialization mode and configure.
        if was_init || requested & (SLEEP | INIT) == INIT {
            writable |= 0xDF2C;
            if self.cfg.slave {
                writable |= BF | MME | LASE;
            }
        }
        self.st.cr1 = merge(self.st.cr1, value, mask & writable);
        if self.cfg.slave {
            // LINTOCR[HTO] reads 28 in master mode.
            if self.is_master() {
                self.st.tocr = merge(self.st.tocr, 28, 0x7F);
            }
        }
        self.mode_changed(was_normal, was_init, ctx);
    }

    fn write_uartcr(&mut self, value: u32, mask: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        if self.cfg.reduced_sampling && value & (ROSE | MIS) != 0 {
            return unsupported("LINFlexD reduced oversampling and idle monitoring (UARTCR)");
        }
        if value & WLS != 0 && !self.cfg.special_word {
            return unsupported("LINFlexD special word length (UARTCR[WLS])");
        }
        let was_receiving = self.uart(RXEN);
        let mut writable = 0;
        if self.is_uart() {
            writable |= RXEN | TXEN;
        }
        if self.is_init() {
            writable |= UART;
            if self.is_uart() {
                writable |= 0x007F_FFFF;
            }
        }
        self.st.uartcr = merge(self.st.uartcr, value, mask & writable);
        if was_receiving && !self.uart(RXEN) && self.is_uart() {
            self.st.rx = Rx::Search;
            self.st.received = 0;
            ctx.cancel(T_RX);
        }
        if was_receiving != self.uart(RXEN) {
            self.restart_timeout(ctx);
        }
        self.try_uart_transmit(ctx);
        self.update_lines(ctx);
        Ok(())
    }

    fn write_cr2(&mut self, value: u32, mask: u32, ctx: &mut Ctx) {
        if self.is_init() {
            let parity = if self.cfg.slave { IOPE } else { 0 };
            self.st.cr2 = merge(self.st.cr2, value, mask & (TBDE | IOBE | parity));
        }
        if !self.is_normal() {
            return;
        }
        let mut requests = value & (WURQ | DDRQ | DTRQ | ABRQ | HTRQ);
        let header_done = self.st.sr & HRF != 0;
        if self.is_uart() {
            requests &= ABRQ;
        } else if self.is_master() {
            requests &= !DTRQ;
        } else {
            requests &= !HTRQ;
            if !header_done || self.st.sr & RXBUSY != 0 {
                requests &= !(DTRQ | DDRQ);
            }
        }
        if requests & (HTRQ | DTRQ) != 0 {
            requests &= !ABRQ;
        }
        self.st.cr2 |= requests;
        if requests & ABRQ != 0 && self.st.tx.is_none() {
            self.abort(ctx);
        }
        if requests & DDRQ != 0 && !self.is_master() {
            self.lin_idle(ctx);
        }
        self.try_lin_transmit(ctx);
    }

    fn fill_buffer(&mut self, at: usize, value: u32, mask: u32) {
        let word = merge(self.buffer_word(at), value, mask);
        self.st.bdr[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }

    fn write_data(&mut self, value: u32, mask: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        if !self.is_uart() {
            self.fill_buffer(0, value, mask);
            return Ok(());
        }
        if self.uart(TFBM) {
            if mask != if self.is_wide() { 0xFFFF } else { 0xFF } {
                return Err(Fault::Denied);
            }
            if self.tx_fifo_full() {
                return unsupported("LINFlexD write to a full transmit FIFO");
            }
            self.st.tx_fifo.push(value as u16);
        } else {
            self.fill_buffer(0, value, mask);
            if mask & 0xFF != 0 {
                if self.st.tx.is_some() {
                    return unsupported("LINFlexD BDRL write during a buffer-mode transmission");
                }
                self.st.armed = true;
            }
        }
        self.try_uart_transmit(ctx);
        self.update_lines(ctx);
        Ok(())
    }

    /// Software or DMA refilled the buffer of an extended frame.
    fn refilled(&mut self, ctx: &mut Ctx) {
        let waits = self.st.lin == Lin::Data && self.st.sent > 0 && self.st.sent & 7 == 0;
        if waits && self.st.tx.is_none() && self.is_normal() {
            self.send_data(ctx);
        }
    }

    fn soft_reset(&mut self, ctx: &mut Ctx) {
        self.stop_activity(ctx);
        let s = &mut self.st;
        s.sr &= AUTOSYNC_COMP;
        s.esr = 0;
        s.uart_flags = 0;
        s.tx_fifo.clear();
        s.rx_fifo.clear();
        s.armed = false;
        self.restart_compare(ctx);
    }
}

fn edge(clock: &TickClock, n: u64) -> SimTime {
    clock.edge(n).unwrap_or(SimTime::MAX)
}

/// Identifier with its two parity bits.
fn protected(id: u8) -> u8 {
    let bit = |n: u8| id >> n & 1;
    let p0 = bit(0) ^ bit(1) ^ bit(2) ^ bit(4);
    let p1 = 1 ^ bit(1) ^ bit(3) ^ bit(4) ^ bit(5);
    id & 0x3F | p0 << 6 | p1 << 7
}

impl Peripheral for Linflexd {
    word_registers!();

    fn steady(&self, offset: u32, _: Width) -> bool {
        // Two registers show counters, and BDRM can take a byte from the receive FIFO.
        !matches!(offset & !3, 0x18 | 0x3C | 0x94)
    }

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        self.stop_activity(ctx);
        ctx.cancel(T_COMPARE);
        let old = &self.st;
        let (clock, pin, irq, dma) = (old.clock, old.pin, old.irq, old.dma);
        self.st = Linflexd::new(self.cfg).st;
        (self.st.clock, self.st.pin) = (clock, pin);
        (self.st.irq, self.st.dma) = (irq, dma);
        self.st.history = vec![(ctx.now(), pin)];
        ctx.output(PORT_TX, Drive::strong(true));
        self.update_lines(ctx);
    }

    fn event(&mut self, token: Token, ctx: &mut Ctx) {
        match token {
            T_TX => self.transmit_tick(ctx),
            T_RX => self.receive_tick(ctx),
            T_BREAK => self.break_tick(ctx),
            T_STUCK => {
                self.st.esr |= SZF;
                ctx.schedule(self.bits_after(ctx.now(), 87), T_STUCK);
                self.update_lines(ctx);
            }
            T_UART_TIMEOUT => {
                self.st.uart_flags |= TO;
                self.restart_timeout(ctx);
                self.update_lines(ctx);
            }
            T_LIN_TIMEOUT => self.lin_timeout(ctx),
            T_COMPARE => {
                self.st.esr |= OCF;
                self.restart_compare(ctx);
                self.update_lines(ctx);
            }
            _ => {}
        }
    }

    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        if input != CLOCK_LIN || rate == self.st.clock {
            return;
        }
        // A transfer in progress is lost when its clock changes.
        if self.is_normal() {
            self.stop_activity(ctx);
        }
        self.st.clock = rate;
        if self.is_normal() {
            self.enter_normal(ctx);
        }
        self.restart_compare(ctx);
        self.update_lines(ctx);
    }

    fn input(&mut self, port: Port, level: Logic, ctx: &mut Ctx) {
        if port == PORT_RX {
            // An undriven or unknown receive pin reads as recessive.
            self.st.pin = level.known().unwrap_or(true);
            self.line_changed(ctx);
        }
    }

    fn dma_done(&mut self, line: DmaLine, ctx: &mut Ctx) {
        if !self.is_uart() {
            if line == DMA_TX {
                if self.st.sr & DBEF != 0 {
                    self.st.sr &= !DBEF;
                    self.refilled(ctx);
                } else {
                    let rx = self.st.bidr & DIR == 0 && self.st.cr2 & DDRQ == 0;
                    self.st.dma_token = self.is_master() && rx;
                    self.st.cr2 |= if self.is_master() { HTRQ } else { DTRQ };
                    self.try_lin_transmit(ctx);
                }
            } else if line == DMA_RX {
                if self.st.sr & DRF != 0 {
                    self.st.dma_token = false;
                }
                self.st.sr &= !(DRF | DBFF | RMB | DRBNE);
            }
        }
        self.update_lines(ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        use CapabilityStatus::*;
        let mut list = vec![
            ("LINFlexD UART mode", Modeled, "RM 52.3.4"),
            ("LINFlexD LIN master", Modeled, "RM 52.3.2.3"),
            (
                "LINFlexD transmit pin in idle state",
                Partial,
                "Driven high; the MPC5748G manual describes high impedance",
            ),
            (
                "LINFlexD timeout of extended frames",
                Partial,
                "Counted without the 8-bit wrap of LINTCSR[CNT]",
            ),
        ];
        if self.cfg.slave {
            list.push(("LINFlexD LIN slave", Modeled, "RM 52.3.2.4 to 52.3.2.9"));
        }
        if self.cfg.reduced_sampling {
            list.push((
                "LINFlexD reduced oversampling and idle monitoring",
                Unsupported,
                "MPC5748G RM 45.5.5",
            ));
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
