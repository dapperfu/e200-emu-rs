//! DSPI and SPI modules of the MPC5744P and MPC5748G in SPI configuration, on real pins.

use super::regs::{Fault, Pace, merge, set_dma, set_irq, unsupported, word_registers};
use crate::{
    Capability, CapabilityStatus, ClockInput, Ctx, DmaLine, IrqLine, Peripheral, Port, ResetKind,
    Token,
};
use e200_memory::Width;
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;
use sim_nets::{Drive, Logic};

/// SCK output in master mode.
pub const PORT_SCK: Port = Port(0);
pub const PORT_SOUT: Port = Port(1);
pub const PORT_SIN: Port = Port(2);
/// SCK input in slave mode.
pub const PORT_SCK_IN: Port = Port(3);
/// Slave select input, active low.
pub const PORT_SS: Port = Port(4);
/// PCS0 output. PCSn is this port plus n.
pub const PORT_PCS: Port = Port(8);
/// Protocol clock.
pub const CLOCK_PROTOCOL: ClockInput = ClockInput(0);
/// SR\[TFUF\] or SR\[RFOF\].
pub const IRQ_ERROR: IrqLine = IrqLine(0);
pub const IRQ_EOQF: IrqLine = IrqLine(1);
pub const IRQ_TFFF: IrqLine = IrqLine(2);
pub const IRQ_TCF: IrqLine = IrqLine(3);
pub const IRQ_RFDF: IrqLine = IrqLine(4);
pub const DMA_TX: DmaLine = DmaLine(0);
pub const DMA_RX: DmaLine = DmaLine(1);

const T_STEP: Token = Token(0);

// MCR
const MSTR: u32 = 1 << 31;
const CONT_SCKE: u32 = 1 << 30;
const FRZ: u32 = 1 << 27;
const MTFE: u32 = 1 << 26;
const PCSSE: u32 = 1 << 25;
const ROOE: u32 = 1 << 24;
const MDIS: u32 = 1 << 14;
const DIS_TXF: u32 = 1 << 13;
const DIS_RXF: u32 = 1 << 12;
const CLR_TXF: u32 = 1 << 11;
const CLR_RXF: u32 = 1 << 10;
const HALT: u32 = 1;
const MCR_STORED: u32 = MSTR | FRZ | ROOE | 0xFF << 16 | MDIS | DIS_TXF | DIS_RXF | 3 << 8 | HALT;

// SR and the matching enable bits of RSER
const TCF: u32 = 1 << 31;
const TXRXS: u32 = 1 << 30;
const EOQF: u32 = 1 << 28;
const TFUF: u32 = 1 << 27;
const TFFF: u32 = 1 << 25;
const TFFF_DIRS: u32 = 1 << 24;
const RFOF: u32 = 1 << 19;
const RFDF: u32 = 1 << 17;
const RFDF_DIRS: u32 = 1 << 16;
/// SR\[CMDFFF\] of the MPC5748G.
const CMDFFF: u32 = 1 << 16;
const RSER_MODELED: u32 = TCF | EOQF | TFUF | TFFF | TFFF_DIRS | RFOF | RFDF | RFDF_DIRS;

// PUSHR
const CONT: u32 = 1 << 31;
const EOQ: u32 = 1 << 27;
const CTCNT: u32 = 1 << 26;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DspiConfig {
    /// Entries of the TX and RX FIFO.
    pub fifo: u8,
    pub ctars: u8,
    pub chip_selects: u8,
    /// The module has the parity, extended SPI and command FIFO fields of the MPC5748G.
    pub extended: bool,
}

impl DspiConfig {
    /// MPC5744P Reference Manual Rev. 6, sections 7.10.3 and 49.4.2.4.
    pub fn mpc5744p(instance: u8) -> Self {
        DspiConfig {
            fifo: 5,
            ctars: 4,
            chip_selects: if instance < 2 { 8 } else { 4 },
            extended: false,
        }
    }
    /// DSPI_n of the MPC5748G Reference Manual Rev. 7.1, tables 40-1 and 40-2.
    pub fn mpc5748g_dspi(instance: u8) -> Self {
        Self::mpc5748g([6, 5, 4, 2], instance)
    }
    /// SPI_n of the MPC5748G Reference Manual Rev. 7.1, table 40-3.
    pub fn mpc5748g_spi(instance: u8) -> Self {
        Self::mpc5748g([4, 3, 4, 4, 1, 1], instance)
    }
    fn mpc5748g<const N: usize>(selects: [u8; N], instance: u8) -> Self {
        DspiConfig {
            fifo: 4,
            ctars: 6,
            chip_selects: selects.get(usize::from(instance)).copied().unwrap_or(0),
            extended: true,
        }
    }
}

/// A FIFO with the pointer and counter that SR shows.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Fifo {
    entries: [u32; 5],
    next: u8,
    count: u8,
}

impl Fifo {
    fn push(&mut self, value: u32, depth: u8) {
        let at = (self.next + self.count) % depth.max(1);
        if let Some(e) = self.entries.get_mut(usize::from(at)) {
            *e = value;
            self.count += 1;
        }
    }
    fn first(&self) -> u32 {
        self.entries
            .get(usize::from(self.next))
            .copied()
            .unwrap_or(0)
    }
    fn pop(&mut self, depth: u8) -> Option<u32> {
        let value = (self.count > 0).then(|| self.first())?;
        self.next = (self.next + 1) % depth.max(1);
        self.count -= 1;
        Some(value)
    }
}

/// Transfer attributes of one frame, decoded from a CTAR. Times are protocol clock cycles.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct Format {
    bits: u8,
    cpol: bool,
    cpha: bool,
    lsb_first: bool,
    /// Lengths of the SCK phase after odd and after even edges.
    phases: [u32; 2],
    csc: u32,
    asc: u32,
    dt: u32,
}

impl Format {
    fn new(ctar: u32) -> Self {
        let prescale = |shift: u32| 2 * (ctar >> shift & 3) + 1;
        let delay = |p: u32, s: u32| prescale(p) << ((ctar >> s & 15) + 1);
        let scaler = match ctar & 15 {
            0 => 2,
            1 => 4,
            2 => 6,
            br => 1 << br,
        };
        let pbr = match ctar >> 16 & 3 {
            0 => 2,
            p => 2 * p + 1,
        };
        let cpha = ctar >> 25 & 1 != 0;
        let half = pbr * scaler / 2;
        let phases = if ctar >> 31 == 0 {
            [half, half]
        } else {
            let (short, long) = (scaler / 2 * (pbr / 2), scaler / 2 * pbr.div_ceil(2));
            if cpha { [long, short] } else { [short, long] }
        };
        Format {
            bits: (ctar >> 27 & 15) as u8 + 1,
            cpol: ctar >> 26 & 1 != 0,
            cpha,
            lsb_first: ctar >> 24 & 1 != 0,
            phases,
            csc: delay(22, 12),
            asc: delay(20, 8),
            dt: delay(18, 4),
        }
    }
    fn bit(&self, data: u32, index: u8) -> bool {
        data >> self.position(index) & 1 != 0
    }
    fn position(&self, index: u8) -> u32 {
        let index = u32::from(index) & 15;
        if self.lsb_first {
            index
        } else {
            (u32::from(self.bits) - 1).saturating_sub(index)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    Idle,
    /// Assertion of PCS at the due time.
    Select,
    /// PCS to SCK delay, then SCK edges.
    Shift,
    AfterSck,
    AfterTransfer,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct State {
    pace: Pace,
    mcr: u32,
    ctar: [u32; 6],
    tcnt: u16,
    /// Latched flags of SR.
    flags: u32,
    rser: u32,
    pushr: u32,
    tx: Fifo,
    rx: Fifo,
    /// Received frame that waits in the shift register because the RX FIFO is full.
    held: Option<u32>,
    last_pop: u32,
    running: bool,
    frozen: bool,

    phase: Phase,
    format: Format,
    command: u32,
    /// Asserted chip selects.
    selected: u8,
    /// SCK edges done in the current frame.
    edges: u8,
    shift_out: u32,
    shift_in: u32,
    /// The current frame overflows and its data is dropped.
    drop: bool,

    /// Slave mode: the buffer in front of the shift register.
    next_out: Option<u32>,
    sin: bool,
    sck_in: bool,
    ss: bool,

    driven: Vec<Option<bool>>,
    irqs: u64,
    dma: u64,
}

impl State {
    fn new() -> Self {
        State {
            pace: Pace::default(),
            mcr: 0x4001,
            ctar: [0x7800_0000; 6],
            tcnt: 0,
            flags: TFFF,
            rser: 0,
            pushr: 0,
            tx: Fifo::default(),
            rx: Fifo::default(),
            held: None,
            last_pop: 0,
            running: false,
            frozen: false,
            phase: Phase::Idle,
            format: Format::new(0x7800_0000),
            command: 0,
            selected: 0,
            edges: 0,
            shift_out: 0,
            shift_in: 0,
            drop: false,
            next_out: None,
            sin: true,
            sck_in: false,
            ss: true,
            driven: vec![None; 16],
            irqs: 0,
            dma: 0,
        }
    }
}

/// Purpose: exchanges SPI frames on SCK, SOUT, SIN and chip selects.
/// Rationale: the boards connect sensors and system basis chips by SPI.
/// Assumptions: a transfer starts at the first protocol clock edge after its command is
/// available; TCF, EOQF and the RX FIFO change at the last SCK edge; the leading SCK phase is
/// the first figure of the duty cycle table; an undriven SIN reads as one.
/// Constraints: SPI configuration and classic transfer format only.
/// Reference: Req: MCU-027, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Debug)]
pub struct Dspi {
    cfg: DspiConfig,
    st: State,
}

impl Dspi {
    pub fn new(cfg: DspiConfig) -> Self {
        Dspi {
            cfg,
            st: State::new(),
        }
    }

    fn valid(&self, s: &State) -> bool {
        let ok = |f: &Fifo| f.next < self.cfg.fifo && f.count <= self.cfg.fifo;
        ok(&s.tx)
            && ok(&s.rx)
            && s.driven.len() == 16
            && (1..=16).contains(&s.format.bits)
            && s.edges <= 32
    }

    fn mcr(&self, bit: u32) -> bool {
        self.st.mcr & bit != 0
    }
    fn tx_depth(&self) -> u8 {
        if self.mcr(DIS_TXF) { 1 } else { self.cfg.fifo }
    }
    fn rx_depth(&self) -> u8 {
        if self.mcr(DIS_RXF) { 1 } else { self.cfg.fifo }
    }

    fn drive(&mut self, port: Port, level: Option<bool>, ctx: &mut Ctx) {
        if let Some(old) = self.st.driven.get_mut(usize::from(port.0))
            && *old != level
        {
            *old = level;
            ctx.output(port, level.map_or(Drive::Released, Drive::strong));
        }
    }

    fn drive_selects(&mut self, ctx: &mut Ctx) {
        let inactive = (self.st.mcr >> 16) as u8;
        for n in 0..self.cfg.chip_selects.min(8) {
            let level = (inactive ^ self.st.selected) >> n & 1 != 0;
            self.drive(Port(PORT_PCS.0 + u16::from(n)), Some(level), ctx);
        }
    }

    /// Pins outside a frame, after a change of MCR or CTAR0.
    fn idle_pins(&mut self, ctx: &mut Ctx) {
        if !self.mcr(MSTR) {
            self.drive(PORT_SCK, None, ctx);
            for n in 0..self.cfg.chip_selects.min(8) {
                self.drive(Port(PORT_PCS.0 + u16::from(n)), None, ctx);
            }
        } else if !self.mcr(MDIS) {
            self.drive_selects(ctx);
            if self.st.phase == Phase::Idle && self.st.selected == 0 {
                let cpol = Format::new(self.st.ctar[0]).cpol;
                self.drive(PORT_SCK, Some(cpol), ctx);
            }
        }
    }

    /// Updates everything that follows from the registers and FIFO levels.
    fn update(&mut self, ctx: &mut Ctx) {
        let s = &mut self.st;
        let go =
            s.mcr & (HALT | MDIS) == 0 && s.flags & EOQF == 0 && !(s.frozen && s.mcr & FRZ != 0);
        // A frame in progress ends before the module stops.
        let in_frame = if s.mcr & MSTR != 0 {
            matches!(s.phase, Phase::Select | Phase::Shift)
        } else {
            s.edges != 0
        };
        s.running = go || (s.running && in_frame);
        if self.st.running && self.mcr(MSTR) && self.st.phase == Phase::Idle {
            self.start_frame(ctx);
        }
        if self.st.running && !self.mcr(MSTR) && self.st.ss {
            self.load_slave();
        }
        let (tx_depth, rx_depth) = (self.tx_depth(), self.rx_depth());
        let s = &mut self.st;
        if s.rx.count < rx_depth
            && let Some(data) = s.held.take()
        {
            s.rx.push(data, rx_depth);
        }
        if s.tx.count < tx_depth {
            s.flags |= TFFF;
        }
        if s.rx.count > 0 {
            s.flags |= RFDF;
        }
        let on = |bit: u32| s.flags & s.rser & bit != 0;
        let dirs = |bit: u32| s.rser & bit != 0;
        let lines = [
            (IRQ_ERROR, on(TFUF | RFOF)),
            (IRQ_EOQF, on(EOQF)),
            (IRQ_TFFF, on(TFFF) && !dirs(TFFF_DIRS)),
            (IRQ_TCF, on(TCF)),
            (IRQ_RFDF, on(RFDF) && !dirs(RFDF_DIRS)),
        ];
        let tx = on(TFFF) && dirs(TFFF_DIRS);
        let rx = on(RFDF) && dirs(RFDF_DIRS);
        for (line, level) in lines {
            set_irq(&mut s.irqs, line.0, level, ctx);
        }
        set_dma(&mut s.dma, DMA_TX.0, tx, ctx);
        set_dma(&mut s.dma, DMA_RX.0, rx, ctx);
    }

    /// Clears a FIFO flag, which only holds when the FIFO is full or empty.
    fn acknowledge(&mut self, bits: u32) {
        self.st.flags &= !(bits & (TFFF | RFDF));
    }

    fn begin_receive(&mut self) {
        self.st.shift_in = 0;
        self.st.edges = 0;
        self.st.drop = false;
        if self.st.held.is_some() {
            self.st.flags |= RFOF;
            if self.mcr(ROOE) {
                self.st.held = None;
            } else {
                self.st.drop = true;
            }
        }
    }

    fn sample(&mut self, index: u8) {
        let position = self.st.format.position(index);
        self.st.shift_in |= u32::from(self.st.sin) << position;
    }

    fn end_receive(&mut self) {
        self.st.flags |= TCF;
        self.st.tcnt = self.st.tcnt.wrapping_add(1);
        self.st.edges = 0;
        if self.st.drop {
            return;
        }
        let depth = self.rx_depth();
        if self.st.rx.count < depth {
            self.st.rx.push(self.st.shift_in, depth);
        } else {
            self.st.held = Some(self.st.shift_in);
        }
    }

    // Master mode

    fn start_frame(&mut self, ctx: &mut Ctx) {
        let depth = self.tx_depth();
        let Some(entry) = self.st.tx.pop(depth) else {
            return;
        };
        let ctas = (entry >> 28 & 7) as usize;
        if ctas >= usize::from(self.cfg.ctars) {
            return ctx.unsupported(format!("DSPI PUSHR[CTAS] {ctas} is reserved"));
        }
        self.st.command = entry;
        self.st.format = Format::new(self.st.ctar[ctas]);
        self.st.shift_out = entry & 0xFFFF;
        self.st.phase = Phase::Select;
        if entry & CTCNT != 0 {
            self.st.tcnt = 0;
        }
        self.begin_receive();
        self.st.pace.after(0, T_STEP, ctx);
    }

    fn step(&mut self, ctx: &mut Ctx) {
        self.st.pace.done();
        let f = self.st.format;
        match self.st.phase {
            Phase::Idle => {}
            Phase::Select => {
                self.st.phase = Phase::Shift;
                self.drive(PORT_SCK, Some(f.cpol), ctx);
                if !f.cpha {
                    self.drive(PORT_SOUT, Some(f.bit(self.st.shift_out, 0)), ctx);
                }
                self.st.selected = (self.st.command >> 16) as u8;
                self.drive_selects(ctx);
                self.st.pace.after(f.csc.into(), T_STEP, ctx);
            }
            Phase::Shift => self.master_edge(f, ctx),
            Phase::AfterSck => {
                if self.st.command & CONT != 0 {
                    self.st.phase = Phase::Idle;
                } else {
                    self.st.selected = 0;
                    self.drive_selects(ctx);
                    self.st.phase = Phase::AfterTransfer;
                    self.st.pace.after(f.dt.into(), T_STEP, ctx);
                }
            }
            Phase::AfterTransfer => {
                self.st.phase = Phase::Idle;
                self.idle_pins(ctx);
            }
        }
        self.update(ctx);
    }

    fn master_edge(&mut self, f: Format, ctx: &mut Ctx) {
        let index = self.st.edges / 2;
        let leading = self.st.edges.is_multiple_of(2);
        if leading != f.cpha {
            self.sample(index);
        }
        self.drive(PORT_SCK, Some(f.cpol != leading), ctx);
        let changes = if f.cpha { index } else { index + 1 };
        if leading == f.cpha && changes < f.bits {
            self.drive(PORT_SOUT, Some(f.bit(self.st.shift_out, changes)), ctx);
        }
        self.st.edges += 1;
        if self.st.edges < 2 * f.bits {
            let phase = f.phases[usize::from(!leading)];
            return self.st.pace.after(phase.into(), T_STEP, ctx);
        }
        self.end_receive();
        if self.st.command & EOQ != 0 {
            self.st.flags |= EOQF;
        }
        self.st.phase = Phase::AfterSck;
        self.st.pace.after(f.asc.into(), T_STEP, ctx);
    }

    // Slave mode

    fn load_slave(&mut self) {
        let depth = self.tx_depth();
        if self.st.next_out.is_none() {
            self.st.next_out = self.st.tx.pop(depth).map(|e| e & 0xFFFF);
        }
    }

    /// With CPHA = 0 the first bit is on SOUT before the first SCK edge.
    fn show_slave(&mut self, ctx: &mut Ctx) {
        let f = self.slave_format();
        if let (false, 0, Some(data)) = (f.cpha, self.st.edges, self.st.next_out) {
            self.drive(PORT_SOUT, Some(f.bit(data, 0)), ctx);
        }
    }

    fn slave_format(&self) -> Format {
        // LSB first is not available in slave mode.
        Format::new(self.st.ctar[0] & !(1 << 24))
    }

    fn slave_edge(&mut self, ctx: &mut Ctx) {
        let f = self.slave_format();
        let leading = self.st.sck_in != f.cpol;
        if leading != self.st.edges.is_multiple_of(2) {
            return;
        }
        if self.st.edges == 0 {
            self.begin_receive();
            self.st.format = f;
            self.st.shift_out = self.st.next_out.take().unwrap_or_else(|| {
                self.st.flags |= TFUF;
                0
            });
        }
        let index = self.st.edges / 2;
        if leading != f.cpha {
            self.sample(index);
        }
        let changes = if f.cpha { index } else { index + 1 };
        if leading == f.cpha && changes < f.bits {
            self.drive(PORT_SOUT, Some(f.bit(self.st.shift_out, changes)), ctx);
        }
        self.st.edges += 1;
        if self.st.edges == 2 {
            let depth = self.tx_depth();
            self.st.next_out = self.st.tx.pop(depth).map(|e| e & 0xFFFF);
        }
        if self.st.edges >= 2 * f.bits {
            self.end_receive();
            self.show_slave(ctx);
        }
    }

    // Registers

    fn sr(&self) -> u32 {
        let s = &self.st;
        let mut v = s.flags;
        if s.running {
            v |= TXRXS;
        }
        // The command FIFO fills and drains together with the TX FIFO.
        if self.cfg.extended && s.flags & TFFF != 0 {
            v |= CMDFFF;
        }
        let fifo = |f: &Fifo| u32::from(f.count) << 4 | u32::from(f.next);
        v | fifo(&s.tx) << 8 | fifo(&s.rx)
    }

    fn rd(&mut self, word: u32, _mask: u32, ctx: &mut Ctx) -> Result<u32, Fault> {
        match word {
            0x38 if !self.mcr(MDIS) => {
                let depth = self.rx_depth();
                if let Some(data) = self.st.rx.pop(depth) {
                    self.st.last_pop = data;
                }
                self.update(ctx);
                Ok(self.st.last_pop)
            }
            0x7C..0x90 if !self.cfg.extended => {
                unsupported("SPI RXFR read, which upsets later register accesses (RM 49.3.11)")
            }
            _ => match self.pk(word) {
                Some(v) => Ok(v),
                None if self.cfg.extended && (0xBC..0x180).contains(&word) => unsupported(format!(
                    "DSPI register at {word:#x} (DSI or extended SPI mode)"
                )),
                None => Err(Fault::Denied),
            },
        }
    }

    fn pk(&self, word: u32) -> Option<u32> {
        let s = &self.st;
        let entry = |f: &Fifo, base: u32| {
            let i = (word - base) / 4;
            (i < u32::from(self.cfg.fifo)).then(|| f.entries[i as usize])
        };
        match word {
            0x00 => Some(s.mcr),
            0x08 => Some(u32::from(s.tcnt) << 16),
            0x0C..0x24 => {
                let i = (word - 0x0C) / 4;
                (i < u32::from(self.cfg.ctars)).then(|| s.ctar[i as usize])
            }
            0x2C => Some(self.sr()),
            0x30 => Some(s.rser),
            0x34 if self.mcr(MDIS) || s.tx.count == 0 => Some(s.pushr),
            0x34 => Some(s.tx.first()),
            0x38 if s.rx.count == 0 => Some(s.last_pop),
            0x38 => Some(s.rx.first()),
            0x3C..0x50 => entry(&s.tx, 0x3C),
            0x7C..0x90 => entry(&s.rx, 0x7C),
            _ => None,
        }
    }

    fn wr(&mut self, word: u32, value: u32, mask: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        match word {
            0x00 => self.write_mcr(value, mask, ctx)?,
            0x08 if !self.mcr(MDIS) => {
                self.st.tcnt = (merge(u32::from(self.st.tcnt) << 16, value, mask) >> 16) as u16;
            }
            0x08 => {}
            0x0C..0x24 => {
                let i = ((word - 0x0C) / 4) as usize;
                if i >= usize::from(self.cfg.ctars) {
                    return Err(Fault::Denied);
                }
                let new = merge(self.st.ctar[i], value, mask);
                if new >> 27 & 15 < 3 {
                    return unsupported("DSPI frame size below 4 bits");
                }
                self.st.ctar[i] = new;
                if i == 0 {
                    self.idle_pins(ctx);
                }
            }
            0x2C if !self.mcr(MDIS) => {
                self.st.flags &= !(value & (TCF | EOQF | TFUF | RFOF));
                self.acknowledge(value);
            }
            0x2C => {}
            0x30 => {
                if self.cfg.extended && value & !RSER_MODELED & 0xFFFF_C000 != 0 {
                    return unsupported("DSPI RSER enable of a DSI, parity or command FIFO flag");
                }
                self.st.rser = merge(self.st.rser, value, mask & RSER_MODELED);
            }
            0x34 => self.push(value, mask, ctx)?,
            0x38 => return Err(Fault::Denied),
            _ if self.cfg.extended && (0xBC..0x180).contains(&word) => {
                return unsupported(format!(
                    "DSPI register at {word:#x} (DSI or extended SPI mode)"
                ));
            }
            _ if self.pk(word).is_some_and(|_| word < 0x7C) => {}
            _ => return Err(Fault::Denied),
        }
        self.update(ctx);
        Ok(())
    }

    fn write_mcr(&mut self, value: u32, mask: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        let modes = [
            (CONT_SCKE, "MCR[CONT_SCKE] continuous SCK"),
            (3 << 28, "MCR[DCONF] DSI or CSI configuration"),
            (MTFE, "MCR[MTFE] modified transfer format"),
            (PCSSE, "MCR[PCSSE] chip select strobe"),
        ];
        let extended = [
            (1 << 3, "MCR[XSPI] extended SPI mode"),
            (1 << 2, "MCR[FCPCS] fast continuous PCS mode"),
            (1 << 1, "MCR[PES] parity error stop"),
        ];
        let extended = extended.into_iter().filter(|_| self.cfg.extended);
        for (bit, name) in modes.into_iter().chain(extended) {
            if value & bit != 0 {
                return unsupported(format!("DSPI {name}"));
            }
        }
        let was_disabled = self.mcr(MDIS);
        let mut writable = MCR_STORED;
        if was_disabled {
            writable &= !(DIS_TXF | DIS_RXF);
        }
        let old = self.st.mcr;
        self.st.mcr = merge(old, value, mask & writable);
        let changed = old ^ self.st.mcr;
        if !was_disabled {
            if value & CLR_TXF != 0 || changed & DIS_TXF != 0 {
                self.st.tx.count = 0;
                self.st.tx.next = 0;
            }
            if value & CLR_RXF != 0 || changed & DIS_RXF != 0 {
                self.st.rx.count = 0;
                self.st.rx.next = 0;
                self.st.held = None;
            }
        }
        if changed & MSTR != 0 {
            self.st.pace.stop(T_STEP, ctx);
            self.st.phase = Phase::Idle;
            self.st.selected = 0;
            self.st.edges = 0;
            self.st.next_out = None;
        }
        self.idle_pins(ctx);
        Ok(())
    }

    fn push(&mut self, value: u32, mask: u32, _ctx: &mut Ctx) -> Result<(), Fault> {
        if self.mcr(MDIS) {
            return Ok(());
        }
        let entry = merge(self.st.pushr, value, mask);
        if self.mcr(MSTR) && self.cfg.extended && entry & 3 << 24 != 0 {
            return unsupported("DSPI PUSHR[PE] and PUSHR[PP] parity");
        }
        self.st.pushr = entry;
        let depth = self.tx_depth();
        if self.st.tx.count < depth {
            self.st.tx.push(entry, depth);
        }
        Ok(())
    }
}

impl Peripheral for Dspi {
    word_registers!();

    fn steady(&self, offset: u32, _: Width) -> bool {
        // POPR takes a frame from the receive FIFO.
        offset & !3 != 0x38
    }

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        let old = std::mem::replace(&mut self.st, State::new());
        let st = &mut self.st;
        st.pace = old.pace;
        st.pace.stop(T_STEP, ctx);
        (st.sin, st.sck_in, st.ss) = (old.sin, old.sck_in, old.ss);
        (st.irqs, st.dma, st.frozen) = (old.irqs, old.dma, old.frozen);
        st.driven = old.driven;
        self.drive(PORT_SOUT, None, ctx);
        self.idle_pins(ctx);
        self.update(ctx);
    }

    fn event(&mut self, token: Token, ctx: &mut Ctx) {
        if token == T_STEP {
            self.step(ctx);
        }
    }

    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        if input == CLOCK_PROTOCOL {
            self.st.pace.change(rate, T_STEP, ctx);
        }
    }

    fn input(&mut self, port: Port, level: Logic, ctx: &mut Ctx) {
        let level = match (level.known(), port) {
            (Some(level), _) => level,
            // A floating clock line makes no edge.
            (None, PORT_SCK_IN) => self.st.sck_in,
            (None, _) => true,
        };
        match port {
            PORT_SIN => self.st.sin = level,
            PORT_SCK_IN if level != self.st.sck_in => {
                self.st.sck_in = level;
                if !self.mcr(MSTR) && self.st.running && !self.st.ss {
                    self.slave_edge(ctx);
                    self.update(ctx);
                }
            }
            PORT_SS if level != self.st.ss => {
                self.st.ss = level;
                if !self.mcr(MSTR) {
                    // A frame that SS cuts short is lost.
                    self.st.edges = 0;
                    if !level && self.st.running {
                        self.show_slave(ctx);
                    }
                    self.update(ctx);
                }
            }
            _ => {}
        }
    }

    fn dma_done(&mut self, line: DmaLine, ctx: &mut Ctx) {
        self.acknowledge(if line == DMA_TX { TFFF } else { RFDF });
        self.update(ctx);
    }

    fn freeze(&mut self, frozen: bool, ctx: &mut Ctx) {
        self.st.frozen = frozen;
        self.update(ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        use CapabilityStatus::*;
        let mut list = vec![
            (
                "DSPI master, classic transfer format",
                Modeled,
                "MPC5744P RM 49.4",
            ),
            ("DSPI slave", Modeled, "MPC5744P RM 49.4.2.2 and 49.4.6"),
            ("DSPI modified transfer format", Unsupported, "MCR[MTFE]"),
            ("DSPI continuous SCK", Unsupported, "MCR[CONT_SCKE]"),
            ("DSPI chip select strobe", Unsupported, "MCR[PCSSE]"),
        ];
        if self.cfg.extended {
            list.push((
                "DSPI DSI, CSI, parity and extended SPI modes",
                Unsupported,
                "MPC5748G RM chapter 40",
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
