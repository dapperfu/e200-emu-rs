//! I2C module of the MPC5748G on open-drain pins.

use super::regs::{Fault, Pace, set_dma, set_irq, unsupported, word_registers};
use crate::{
    Capability, CapabilityStatus, ClockInput, Ctx, DmaLine, IrqLine, Peripheral, Port, ResetKind,
    Token,
};
use e200_memory::Width;
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;
use sim_nets::{Drive, Logic};

pub const PORT_SCL: Port = Port(0);
pub const PORT_SDA: Port = Port(1);
/// Levels of the two bus wires, which the device feeds back from the nets.
pub const PORT_SCL_IN: Port = Port(2);
pub const PORT_SDA_IN: Port = Port(3);
/// Module clock.
pub const CLOCK_MODULE: ClockInput = ClockInput(0);
pub const IRQ_I2C: IrqLine = IrqLine(0);
pub const DMA_TX: DmaLine = DmaLine(0);
pub const DMA_RX: DmaLine = DmaLine(1);

const T_SCL: Token = Token(0);
const T_SDA: Token = Token(1);

// IBCR
const MDIS: u8 = 0x80;
const IBIE: u8 = 0x40;
const MSSL: u8 = 0x20;
const TXRX: u8 = 0x10;
const NOACK: u8 = 0x08;
const RSTA: u8 = 0x04;
const DMAEN: u8 = 0x02;

// IBSR
const TCF: u8 = 0x80;
const IAAS: u8 = 0x40;
const IBB: u8 = 0x20;
const IBAL: u8 = 0x10;
const SRW: u8 = 0x04;
const IBIF: u8 = 0x02;
const RXAK: u8 = 0x01;

// IBIC and IBDBG
const BIIE: u8 = 0x80;
const BYTERXIE: u8 = 0x40;
const BYTE_RX: u8 = 0x04;

/// MPC5748G Reference Manual Rev. 7.1, table 44-9 for MUL = 1: SCL divider, SDA hold,
/// SCL hold at START and at STOP. The other rows are two and four times these values.
#[rustfmt::skip]
const DIVIDERS: [[u16; 4]; 64] = [
    [20, 7, 6, 11], [22, 7, 7, 12], [24, 8, 8, 13], [26, 8, 9, 14],
    [28, 9, 10, 15], [30, 9, 11, 16], [34, 10, 13, 18], [40, 10, 16, 21],
    [28, 7, 10, 15], [32, 7, 12, 17], [36, 9, 14, 19], [40, 9, 16, 21],
    [44, 11, 18, 23], [48, 11, 20, 25], [56, 13, 24, 29], [68, 13, 30, 35],
    [48, 9, 18, 25], [56, 9, 22, 29], [64, 13, 26, 33], [72, 13, 30, 37],
    [80, 17, 34, 41], [88, 17, 38, 45], [104, 21, 46, 53], [128, 21, 58, 65],
    [80, 9, 38, 41], [96, 9, 46, 49], [112, 17, 54, 57], [128, 17, 62, 65],
    [144, 25, 70, 73], [160, 25, 78, 81], [192, 33, 94, 97], [240, 33, 118, 121],
    [160, 17, 78, 81], [192, 17, 94, 97], [224, 33, 110, 113], [256, 33, 126, 129],
    [288, 49, 142, 145], [320, 49, 158, 161], [384, 65, 190, 193], [480, 65, 238, 241],
    [320, 33, 158, 161], [384, 33, 190, 193], [448, 65, 222, 225], [512, 65, 254, 257],
    [576, 97, 286, 289], [640, 97, 318, 321], [768, 129, 382, 385], [960, 129, 478, 481],
    [640, 65, 318, 321], [768, 65, 382, 385], [896, 129, 446, 449], [1024, 129, 510, 513],
    [1152, 193, 574, 577], [1280, 193, 638, 641], [1536, 257, 766, 769], [1920, 257, 958, 961],
    [1280, 129, 638, 641], [1536, 129, 766, 769], [1792, 257, 894, 897], [2048, 257, 1022, 1025],
    [2304, 385, 1150, 1153], [2560, 385, 1278, 1281], [3072, 513, 1534, 1537], [3840, 513, 1918, 1921],
];

struct Timing {
    half: u64,
    sda_hold: u64,
    start_hold: u64,
    stop_hold: u64,
}

impl Timing {
    fn new(ibfd: u8) -> Self {
        let row = DIVIDERS[usize::from(ibfd & 0x3F)].map(|v| u64::from(v) << (ibfd >> 6));
        Timing {
            half: row[0] / 2,
            sda_hold: row[1],
            start_hold: row[2],
            stop_hold: row[3],
        }
    }
}

/// State of the SCL generator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Scl {
    /// This module does not generate the clock.
    Off,
    /// START when the bus free time is over.
    Free,
    /// SDA is low; SCL goes low after the hold time.
    Start,
    /// Between two bytes: SCL stays low until software acts.
    Held,
    /// SCL low; the timer or, for `Rise`, the end of clock stretching ends it.
    Low(After),
    Rise(After),
    High(After),
    /// A slave releases SCL after it has set up SDA.
    Release,
}

/// What follows the high phase of SCL.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum After {
    Bit,
    Restart,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Role {
    /// Not part of the transfer on the bus.
    None,
    Master,
    /// Compares the address byte.
    Candidate,
    Slave,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct State {
    ibad: u8,
    ibfd: u8,
    ibcr: u8,
    ibsr: u8,
    ibdr: u8,
    ibic: u8,
    ibdbg: u8,
    scl_pace: Pace,
    sda_pace: Pace,
    scl: Scl,
    role: Role,
    /// SCL pulses of the current byte, 9 with the acknowledge.
    bit: u8,
    in_byte: bool,
    /// The current byte is an address.
    address: bool,
    /// This module sends the current byte.
    sending: bool,
    out: u8,
    shift: u8,
    ack: bool,
    /// Byte written before the bus was ready for it.
    pending: Option<u8>,
    restart: bool,
    lost: bool,
    /// A received byte waits in IBDR.
    full: bool,
    /// SDA level after the hold time.
    next_sda: bool,
    /// Earliest tick of the next START.
    free_at: u64,
    scl_in: bool,
    sda_in: bool,
    scl_out: bool,
    sda_out: bool,
    irqs: u64,
    dma: u64,
}

impl State {
    fn new() -> Self {
        State {
            ibad: 0,
            ibfd: 0,
            ibcr: MDIS,
            ibsr: TCF,
            ibdr: 0,
            ibic: 0,
            ibdbg: 0,
            scl_pace: Pace::default(),
            sda_pace: Pace::default(),
            scl: Scl::Off,
            role: Role::None,
            bit: 0,
            in_byte: false,
            address: false,
            sending: false,
            out: 0,
            shift: 0,
            ack: true,
            pending: None,
            restart: false,
            lost: false,
            full: false,
            next_sda: true,
            free_at: 0,
            scl_in: true,
            sda_in: true,
            scl_out: true,
            sda_out: true,
            irqs: 0,
            dma: 0,
        }
    }
}

/// Purpose: I2C master and slave with arbitration and clock stretching.
/// Rationale: MPC5748G boards use I2C between controllers and to memories.
/// Assumptions: SCL is low and high for half of the divider each; the bus free time and the
/// setup time of a repeated START are half a divider; a floating wire reads low.
/// Constraints: general call and the debug mode are not modeled.
/// Reference: Req: MCU-028, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Debug)]
pub struct I2c {
    st: State,
}

impl Default for I2c {
    fn default() -> Self {
        Self::new()
    }
}

impl I2c {
    pub fn new() -> Self {
        I2c { st: State::new() }
    }

    fn valid(&self, s: &State) -> bool {
        s.bit <= 9 && s.ibfd < 0xC0
    }

    fn cr(&self, bit: u8) -> bool {
        self.st.ibcr & bit != 0
    }
    fn timing(&self) -> Timing {
        Timing::new(self.st.ibfd)
    }

    fn drive(old: &mut bool, port: Port, level: bool, ctx: &mut Ctx) {
        if *old != level {
            *old = level;
            let drive = if level {
                Drive::Released
            } else {
                Drive::strong(false)
            };
            ctx.output(port, drive);
        }
    }
    fn set_scl(&mut self, level: bool, ctx: &mut Ctx) {
        Self::drive(&mut self.st.scl_out, PORT_SCL, level, ctx);
    }
    fn set_sda(&mut self, level: bool, ctx: &mut Ctx) {
        self.st.sda_pace.stop(T_SDA, ctx);
        Self::drive(&mut self.st.sda_out, PORT_SDA, level, ctx);
    }
    fn set_sda_later(&mut self, level: bool, ctx: &mut Ctx) {
        self.st.next_sda = level;
        let hold = self.timing().sda_hold;
        self.st.sda_pace.after(hold, T_SDA, ctx);
    }

    fn clock(&mut self, scl: Scl, cycles: u64, ctx: &mut Ctx) {
        self.st.scl = scl;
        self.st.scl_pace.after(cycles, T_SCL, ctx);
    }
    fn stop_clock(&mut self, scl: Scl, ctx: &mut Ctx) {
        self.st.scl = scl;
        self.st.scl_pace.stop(T_SCL, ctx);
    }

    /// Leaves the bus. Registers stay.
    fn release(&mut self, ctx: &mut Ctx) {
        self.stop_clock(Scl::Off, ctx);
        self.st.role = Role::None;
        self.st.in_byte = false;
        self.st.bit = 0;
        self.st.lost = false;
        self.st.restart = false;
        self.st.pending = None;
        self.set_scl(true, ctx);
        self.set_sda(true, ctx);
    }

    fn update(&mut self, ctx: &mut Ctx) {
        let s = &mut self.st;
        let byte = s.ibdbg & BYTE_RX != 0 && s.ibic & BYTERXIE != 0;
        let irq = (s.ibsr & IBIF != 0 && s.ibcr & IBIE != 0) || byte;
        set_irq(&mut s.irqs, IRQ_I2C.0, irq, ctx);
        let on = s.ibcr & DMAEN != 0 && s.role == Role::Master && s.ibcr & MSSL != 0;
        let sent = s.scl == Scl::Held && !s.address && s.ibsr & (TCF | RXAK) == TCF;
        let tx = on && s.ibcr & TXRX != 0 && sent;
        let rx = on && s.ibcr & TXRX == 0 && s.full;
        set_dma(&mut s.dma, DMA_TX.0, tx, ctx);
        set_dma(&mut s.dma, DMA_RX.0, rx, ctx);
    }

    fn arbitration_lost(&mut self) {
        self.st.ibsr |= IBAL;
        self.st.ibcr &= !MSSL;
    }

    /// Starts the next byte. SCL is low.
    fn begin_byte(&mut self, send: Option<u8>, ctx: &mut Ctx) {
        self.st.in_byte = true;
        self.st.bit = 0;
        self.st.sending = send.is_some();
        self.st.out = send.unwrap_or(0xFF);
        self.st.ibsr &= !TCF;
        let first = self.st.out & 0x80 != 0;
        let t = self.timing();
        if self.st.role == Role::Master {
            self.set_sda_later(first, ctx);
            self.clock(Scl::Low(After::Bit), t.half, ctx);
        } else {
            self.set_sda(first, ctx);
            self.clock(Scl::Release, t.sda_hold, ctx);
        }
    }

    /// The master sits between two bytes. Does what software has asked for meanwhile.
    fn held(&mut self, ctx: &mut Ctx) {
        self.stop_clock(Scl::Held, ctx);
        let half = self.timing().half;
        if !self.cr(MSSL) {
            self.set_sda_later(false, ctx);
            self.clock(Scl::Low(After::Stop), half, ctx);
        } else if self.st.restart {
            self.set_sda_later(true, ctx);
            self.clock(Scl::Low(After::Restart), half, ctx);
        } else if let Some(byte) = self.st.pending.take() {
            self.begin_byte(Some(byte), ctx);
        }
    }

    fn scl_step(&mut self, ctx: &mut Ctx) {
        self.st.scl_pace.done();
        let t = self.timing();
        match self.st.scl {
            Scl::Off | Scl::Held | Scl::Rise(_) => {}
            Scl::Free | Scl::High(After::Restart) => {
                self.st.restart = false;
                self.clock(Scl::Start, t.start_hold, ctx);
                self.set_sda(false, ctx);
            }
            Scl::Start | Scl::High(After::Bit) => self.set_scl(false, ctx),
            Scl::Low(after) => {
                self.st.scl = Scl::Rise(after);
                self.set_scl(true, ctx);
                if self.st.scl_in {
                    self.high_phase(after, ctx);
                }
            }
            Scl::High(After::Stop) => {
                self.st.scl = Scl::Off;
                self.st.role = Role::None;
                self.set_sda(true, ctx);
            }
            Scl::Release => {
                self.st.scl = Scl::Off;
                self.set_scl(true, ctx);
            }
        }
    }

    fn high_phase(&mut self, after: After, ctx: &mut Ctx) {
        let t = self.timing();
        let cycles = if after == After::Stop {
            t.stop_hold
        } else {
            t.half
        };
        self.clock(Scl::High(after), cycles, ctx);
    }

    fn scl_rises(&mut self, ctx: &mut Ctx) {
        if let Scl::Rise(after) = self.st.scl {
            self.high_phase(after, ctx);
        }
        if !self.st.in_byte || self.st.bit >= 9 {
            return;
        }
        let sda = self.st.sda_in;
        let sends_high = if self.st.bit < 8 {
            self.st.shift = self.st.shift << 1 | u8::from(sda);
            self.st.sending && self.st.sda_out
        } else {
            self.st.ack = sda;
            !self.st.sending && self.st.sda_out
        };
        self.st.bit += 1;
        if self.st.role == Role::Master && !self.st.lost && sends_high && !sda {
            // The clock goes on to the end of the byte.
            self.st.lost = true;
            self.st.sending = false;
            self.arbitration_lost();
        }
    }

    fn scl_falls(&mut self, ctx: &mut Ctx) {
        let half = self.timing().half;
        match self.st.scl {
            // SCL of another master went low first: follow it.
            Scl::High(After::Bit) | Scl::Rise(After::Bit) => {
                self.clock(Scl::Low(After::Bit), half, ctx);
                self.set_scl(false, ctx);
            }
            Scl::Start => {
                self.set_scl(false, ctx);
                self.st.address = true;
                return self.held(ctx);
            }
            _ => {}
        }
        if !self.st.in_byte {
            return;
        }
        match self.st.bit {
            0 => {}
            9 => self.byte_ends(ctx),
            8 => {
                let accept = match self.st.role {
                    Role::Candidate => self.address_matches(),
                    Role::Master if self.st.lost => self.st.address && self.address_matches(),
                    Role::None => false,
                    _ => !self.st.sending && !self.cr(NOACK),
                };
                self.set_sda_later(!accept, ctx);
            }
            n => {
                let level = !self.st.sending || self.st.out << n & 0x80 != 0;
                self.set_sda_later(level, ctx);
            }
        }
    }

    fn address_matches(&self) -> bool {
        self.st.shift >> 1 == self.st.ibad >> 1
    }

    fn received(&mut self) {
        self.st.ibdr = self.st.shift;
        self.st.full = true;
        self.st.ibdbg |= BYTE_RX;
    }

    fn byte_ends(&mut self, ctx: &mut Ctx) {
        self.st.in_byte = false;
        self.st.bit = 0;
        self.set_sda_later(true, ctx);
        let address = std::mem::replace(&mut self.st.address, false);
        if self.st.role == Role::Master && !self.st.lost {
            self.st.ibsr |= TCF;
            let mut refused = false;
            if self.st.sending {
                refused = self.st.ack;
                self.acknowledged();
            } else {
                self.received();
            }
            if !self.cr(DMAEN) || refused {
                self.st.ibsr |= IBIF;
            }
            return self.held(ctx);
        }
        if self.st.role == Role::Master {
            self.st.lost = false;
            self.st.ibsr |= IBIF;
            self.st.role = Role::Candidate;
            self.st.pending = None;
            self.st.restart = false;
            self.stop_clock(Scl::Off, ctx);
        }
        match self.st.role {
            Role::Candidate if address && self.address_matches() => {
                self.st.role = Role::Slave;
                self.st.ibsr = self.st.ibsr & !SRW | IAAS;
                if self.st.shift & 1 != 0 {
                    self.st.ibsr |= SRW;
                }
                self.received();
            }
            Role::Slave if self.st.sending => self.acknowledged(),
            Role::Slave => self.received(),
            _ => {
                self.st.role = Role::None;
                return self.set_scl(true, ctx);
            }
        }
        self.st.ibsr |= TCF | IBIF;
        // SCL stays low until software accesses IBDR.
        self.stop_clock(Scl::Held, ctx);
        self.set_scl(false, ctx);
    }

    fn acknowledged(&mut self) {
        self.st.ibsr = self.st.ibsr & !RXAK | u8::from(self.st.ack);
    }

    fn start_seen(&mut self, ctx: &mut Ctx) {
        self.st.ibsr |= IBB;
        self.st.bit = 0;
        self.st.shift = 0;
        self.st.address = true;
        self.st.sending = false;
        match self.st.scl {
            // Our own START, or one of another master at the same clock edge.
            Scl::Start => {}
            Scl::Free if self.st.scl_pace.is_due(ctx) => {
                self.scl_step(ctx);
            }
            Scl::Off => {
                self.st.role = Role::Candidate;
                self.st.in_byte = true;
            }
            _ => {
                self.release(ctx);
                self.arbitration_lost();
                self.st.ibsr |= IBIF;
                self.st.role = Role::Candidate;
                self.st.in_byte = true;
            }
        }
    }

    fn stop_seen(&mut self, ctx: &mut Ctx) {
        self.st.ibsr &= !IBB;
        if self.st.role == Role::Master {
            self.arbitration_lost();
            self.st.ibsr |= IBIF;
        }
        if self.st.ibic & BIIE != 0 {
            self.st.ibsr |= IBIF;
        }
        self.release(ctx);
        self.st.free_at = self.st.scl_pace.tick(ctx) + self.timing().half;
    }

    // Registers

    fn byte(&self, index: u32) -> u8 {
        let s = &self.st;
        match index {
            0 => s.ibad,
            1 => s.ibfd,
            2 => s.ibcr,
            3 => s.ibsr,
            4 => s.ibdr,
            5 => s.ibic,
            6 => s.ibdbg,
            _ => 0,
        }
    }

    fn pk(&self, word: u32) -> Option<u32> {
        (word < 8).then(|| (0..4).fold(0, |v, i| v << 8 | u32::from(self.byte(word + i))))
    }

    fn rd(&mut self, word: u32, mask: u32, ctx: &mut Ctx) -> Result<u32, Fault> {
        let value = self.pk(word).ok_or(Fault::Denied)?;
        if word == 4 && mask >> 24 != 0 && !self.cr(MDIS | TXRX) {
            self.st.full = false;
            let ready = match self.st.role {
                Role::Master => self.cr(MSSL) && !self.st.address,
                role => role == Role::Slave,
            };
            if ready && self.st.scl == Scl::Held {
                self.begin_byte(None, ctx);
            }
            self.update(ctx);
        }
        Ok(value)
    }

    fn wr(&mut self, word: u32, value: u32, mask: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        if word >= 8 {
            return Err(Fault::Denied);
        }
        for lane in 0..4 {
            let shift = 24 - 8 * lane;
            if mask >> shift & 0xFF != 0 {
                self.write_byte(word + lane, (value >> shift) as u8, ctx)?;
            }
        }
        self.update(ctx);
        Ok(())
    }

    fn write_byte(&mut self, index: u32, value: u8, ctx: &mut Ctx) -> Result<(), Fault> {
        match index {
            0 => self.st.ibad = value & 0xFE,
            1 if value >= 0xC0 => {
                return unsupported("I2C IBFD value outside MPC5748G RM table 44-9");
            }
            1 => self.st.ibfd = value,
            2 => self.write_control(value, ctx),
            3 => self.st.ibsr &= !(value & (IBAL | IBIF)),
            4 if !self.cr(MDIS) => self.write_data(value, ctx),
            5 if !self.cr(MDIS) => self.st.ibic = value & (BIIE | BYTERXIE),
            6 => {
                if value & 1 != 0 {
                    return unsupported("I2C debug mode (IBDBG)");
                }
                self.st.ibdbg &= !(value & BYTE_RX);
            }
            _ => {}
        }
        Ok(())
    }

    fn write_control(&mut self, value: u8, ctx: &mut Ctx) {
        let was_master = self.cr(MSSL) && !self.cr(MDIS);
        self.st.ibcr = value & !(RSTA | 1);
        self.st.ibsr &= !IAAS;
        if value & MDIS != 0 {
            self.release(ctx);
            self.st.ibsr = TCF;
            self.st.full = false;
            return;
        }
        let master = value & MSSL != 0;
        if master && !was_master {
            if self.st.ibsr & IBB != 0 || self.st.role != Role::None {
                self.arbitration_lost();
                self.st.ibsr |= IBIF;
            } else {
                self.st.role = Role::Master;
                self.st.scl = Scl::Free;
                let at = self.st.free_at.max(self.st.scl_pace.tick(ctx));
                self.st.scl_pace.at(at, T_SCL, ctx);
            }
        }
        if value & RSTA != 0 {
            if master && was_master {
                self.st.restart = true;
            } else if !master {
                self.st.ibsr |= IBAL | IBIF;
            }
        }
        if self.st.role == Role::Master && self.st.scl == Scl::Held {
            self.held(ctx);
        }
    }

    fn write_data(&mut self, value: u8, ctx: &mut Ctx) {
        if !self.cr(TXRX) {
            return;
        }
        match (self.st.role, self.st.scl) {
            (Role::Slave, Scl::Held) => self.begin_byte(Some(value), ctx),
            (Role::Master, Scl::Held) if self.cr(MSSL) => {
                self.st.pending = Some(value);
                self.held(ctx);
            }
            (Role::Master, Scl::Free | Scl::Start) => self.st.pending = Some(value),
            (Role::Master, _) if self.st.restart => self.st.pending = Some(value),
            (Role::Master | Role::Slave, _) => {
                ctx.unsupported("I2C write to IBDR while a byte is on the bus");
            }
            _ => {}
        }
    }
}

impl Peripheral for I2c {
    word_registers!();

    fn steady(&self, offset: u32, _: Width) -> bool {
        // IBDR starts the next byte.
        offset < 4
    }

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        self.release(ctx);
        let old = std::mem::replace(&mut self.st, State::new());
        self.st.scl_pace = old.scl_pace;
        self.st.sda_pace = old.sda_pace;
        (self.st.scl_in, self.st.sda_in) = (old.scl_in, old.sda_in);
        (self.st.irqs, self.st.dma) = (old.irqs, old.dma);
        self.update(ctx);
    }

    fn event(&mut self, token: Token, ctx: &mut Ctx) {
        if token == T_SCL {
            self.scl_step(ctx);
        } else {
            let level = self.st.next_sda;
            self.set_sda(level, ctx);
        }
        self.update(ctx);
    }

    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        if input == CLOCK_MODULE {
            self.st.sda_pace.change(rate, T_SDA, ctx);
            if let Some(moved) = self.st.scl_pace.change(rate, T_SCL, ctx) {
                self.st.free_at = self.st.free_at.saturating_sub(moved);
            }
        }
    }

    fn input(&mut self, port: Port, level: Logic, ctx: &mut Ctx) {
        let level = level.known().unwrap_or(false);
        let active = !self.cr(MDIS);
        if port == PORT_SCL_IN && level != self.st.scl_in {
            self.st.scl_in = level;
            if active && level {
                self.scl_rises(ctx);
            } else if active {
                self.scl_falls(ctx);
            }
        } else if port == PORT_SDA_IN && level != self.st.sda_in {
            self.st.sda_in = level;
            if active && self.st.scl_in {
                if level {
                    self.stop_seen(ctx);
                } else {
                    self.start_seen(ctx);
                }
            }
        }
        self.update(ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        use CapabilityStatus::*;
        [
            (
                "I2C master and slave transfers",
                Modeled,
                "MPC5748G RM 44.6",
            ),
            (
                "I2C arbitration and clock synchronization",
                Modeled,
                "MPC5748G RM 44.6.3",
            ),
            (
                "I2C SCL duty cycle",
                Partial,
                "Assumed: low and high for half of the divider each",
            ),
            ("I2C DMA requests", Modeled, "MPC5748G RM 44.7.5"),
            ("I2C general call", Unsupported, "Not acknowledged"),
            ("I2C debug mode", Unsupported, "MPC5748G RM 44.6.7"),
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
