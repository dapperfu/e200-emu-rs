//! One peripheral instance of a device: a model, with register protection where the chip has it.
use e200_memory::{BusError, BusErrorKind, Memory, Width};
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;
use sim_nets::Logic;
use sim_peripherals::system::{
    C55fmc, FlashArray, Intc, McMe, Memu, Protected, Sema42, Siul2, Smpu, Xbic,
};
use sim_peripherals::{
    Capability, ClockInput, Ctx, DmaLine, Peripheral, Port, ResetKind, StateError, Token,
};

/// The flash regions of a device. The flash controller owns them, because it programs them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlashStore(pub Vec<Memory>);

impl FlashStore {
    pub fn read(&self, addr: u32, width: Width) -> Result<u64, BusErrorKind> {
        let region = self.0.iter().find(|m| m.contains(addr, width.bytes()));
        region.map_or(Err(BusErrorKind::Unmapped), |m| m.read(addr, width))
    }
    /// The answer to a read that meets no error.
    pub fn read_clean(&self, addr: u32, width: Width) -> Option<u64> {
        let region = self.0.iter().find(|m| m.contains(addr, width.bytes()))?;
        if region.is_upset(addr, width) {
            return None;
        }
        region.read(addr, width).ok()
    }
    /// Whether a read meets an injected fault.
    pub fn is_upset(&self, addr: u32, width: Width) -> bool {
        self.0.iter().any(|m| m.is_upset(addr, width))
    }
    pub fn peek(&self, addr: u32, width: Width) -> Option<u64> {
        self.0.iter().find_map(|m| m.peek(addr, width))
    }
    pub fn region(&mut self, addr: u32, len: u32) -> Option<&mut Memory> {
        self.0.iter_mut().find(|m| m.contains(addr, len))
    }
}

impl FlashArray for FlashStore {
    fn read(&self, addr: u32) -> u64 {
        self.peek(addr, Width::Double).unwrap_or(u64::MAX)
    }
    fn program(&mut self, addr: u32, data: u64) -> bool {
        let region = self.region(addr, 8);
        region.is_some_and(|m| m.program(addr, data) == Ok(true))
    }
    fn erase(&mut self, addr: u32, len: u32) {
        if let Some(m) = self.region(addr, len) {
            let _ = m.erase(addr, len);
        }
    }
    /// Assumption: an aborted operation leaves the old contents. No manual gives a value, and
    /// the status bits of the controller report the abort.
    fn spoil(&mut self, _: u32, _: u32) {}
}

/// Models that the device talks to beyond the `Peripheral` contract, and all others.
pub enum Block {
    Intc(Intc),
    Siul2(Siul2),
    McMe(McMe),
    Flash(Box<C55fmc<FlashStore>>),
    Memu(Memu),
    Sema42(Sema42),
    Smpu(Smpu),
    Xbic(Xbic),
    Other(Box<dyn Peripheral>),
}

impl Block {
    pub fn other(p: impl Peripheral + 'static) -> Self {
        Block::Other(Box::new(p))
    }
    fn get(&self) -> &dyn Peripheral {
        match self {
            Block::Intc(p) => p,
            Block::Siul2(p) => p,
            Block::McMe(p) => p,
            Block::Flash(p) => &**p,
            Block::Memu(p) => p,
            Block::Sema42(p) => p,
            Block::Smpu(p) => p,
            Block::Xbic(p) => p,
            Block::Other(p) => &**p,
        }
    }
    fn get_mut(&mut self) -> &mut dyn Peripheral {
        match self {
            Block::Intc(p) => p,
            Block::Siul2(p) => p,
            Block::McMe(p) => p,
            Block::Flash(p) => &mut **p,
            Block::Memu(p) => p,
            Block::Sema42(p) => p,
            Block::Smpu(p) => p,
            Block::Xbic(p) => p,
            Block::Other(p) => &mut **p,
        }
    }
}

impl Peripheral for Block {
    fn reset(&mut self, kind: ResetKind, ctx: &mut Ctx) {
        self.get_mut().reset(kind, ctx);
    }
    fn read(&mut self, offset: u32, width: Width, ctx: &mut Ctx) -> Result<u32, BusError> {
        self.get_mut().read(offset, width, ctx)
    }
    fn write(&mut self, offset: u32, w: Width, data: u32, ctx: &mut Ctx) -> Result<(), BusError> {
        self.get_mut().write(offset, w, data, ctx)
    }
    fn peek(&self, offset: u32, width: Width) -> Option<u32> {
        self.get().peek(offset, width)
    }
    fn steady(&self, offset: u32, width: Width) -> bool {
        self.get().steady(offset, width)
    }
    fn event(&mut self, token: Token, ctx: &mut Ctx) {
        self.get_mut().event(token, ctx);
    }
    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        self.get_mut().clock_changed(input, rate, ctx);
    }
    fn input(&mut self, port: Port, level: Logic, ctx: &mut Ctx) {
        self.get_mut().input(port, level, ctx);
    }
    fn analog_input(&mut self, port: Port, microvolts: Option<i64>, ctx: &mut Ctx) {
        self.get_mut().analog_input(port, microvolts, ctx);
    }
    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        self.get_mut().trigger(sink, level, ctx);
    }
    fn bus_complete(&mut self, id: u32, result: Result<u64, BusError>, ctx: &mut Ctx) {
        self.get_mut().bus_complete(id, result, ctx);
    }
    fn dma_done(&mut self, line: DmaLine, ctx: &mut Ctx) {
        self.get_mut().dma_done(line, ctx);
    }
    fn frame(&mut self, channel: u16, bytes: &[u8], ctx: &mut Ctx) {
        self.get_mut().frame(channel, bytes, ctx);
    }
    fn freeze(&mut self, frozen: bool, ctx: &mut Ctx) {
        self.get_mut().freeze(frozen, ctx);
    }
    fn capabilities(&self) -> Vec<Capability> {
        self.get().capabilities()
    }
    fn save(&self) -> Vec<u8> {
        self.get().save()
    }
    fn load(&mut self, state: &[u8]) -> Result<(), StateError> {
        self.get_mut().load(state)
    }
}

/// A model, or the reason why the block has none.
#[allow(clippy::large_enum_variant)] // Most units are plain, and every access goes through them.
pub enum Unit {
    Plain(Block),
    Protected(Box<Protected<Block>>),
    Missing(String),
}

impl Unit {
    pub fn block(&self) -> Option<&Block> {
        match self {
            Unit::Plain(b) => Some(b),
            Unit::Protected(p) => Some(p.inner()),
            Unit::Missing(_) => None,
        }
    }
    pub fn block_mut(&mut self) -> Option<&mut Block> {
        match self {
            Unit::Plain(b) => Some(b),
            Unit::Protected(p) => Some(p.inner_mut()),
            Unit::Missing(_) => None,
        }
    }
    pub fn model(&self) -> Option<&dyn Peripheral> {
        match self {
            Unit::Plain(b) => Some(b),
            Unit::Protected(p) => Some(&**p),
            Unit::Missing(_) => None,
        }
    }
    pub fn model_mut(&mut self) -> Option<&mut dyn Peripheral> {
        match self {
            Unit::Plain(b) => Some(b),
            Unit::Protected(p) => Some(&mut **p),
            Unit::Missing(_) => None,
        }
    }
    /// Tells models that depend on it who makes the next access.
    pub fn set_access(&mut self, master: u8, supervisor: bool) {
        if let Unit::Protected(p) = self {
            p.set_user_mode(!supervisor);
        }
        match self.block_mut() {
            Some(Block::Sema42(s)) => s.set_master(master),
            Some(Block::Smpu(s)) => s.set_master(master),
            Some(Block::Xbic(x)) => x.set_supervisor(supervisor),
            _ => {}
        }
    }
}
