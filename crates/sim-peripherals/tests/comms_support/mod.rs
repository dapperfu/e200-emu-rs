//! A minimal device for tests: event queue, port wires, a RAM and the two CAN buses.
#![allow(dead_code)]

use e200_memory::{Access, BusError, BusErrorKind, Width};
use sim_kernel::{Rate, SimTime};
use sim_nets::{Drive, Level, Logic};
use sim_peripherals::comms::can::{CanBus, CanIndication, CanRequest, CanWire};
use sim_peripherals::{
    ClockInput, Ctx, DmaLine, Effect, IrqLine, Peripheral, Port, ResetKind, Token,
};
use std::collections::VecDeque;

pub const NS: u64 = 1_000;
pub const US: u64 = 1_000_000;
pub const MS: u64 = 1_000_000_000;

/// Where an output of a model goes.
#[derive(Clone, Copy)]
pub struct Link {
    pub from: (usize, Port),
    pub to: (usize, Port),
}

/// Routes `Effect::Trigger { source }` to `trigger(sink)` of another model.
#[derive(Clone, Copy)]
pub struct Route {
    pub from: (usize, u16),
    pub to: (usize, u16),
}

/// An open-drain wire with a pull-up: (model, output port, input port, driven level).
pub struct OpenDrain {
    pub nodes: Vec<(usize, Port, Port, bool)>,
    /// Level of an external device that the test controls.
    pub external: bool,
}

#[derive(Default)]
pub struct Rig {
    pub now: SimTime,
    pub models: Vec<Box<dyn Peripheral>>,
    pub queue: Vec<(SimTime, u64, usize, Token)>,
    pub seq: u64,
    pub events: u64,
    pub links: Vec<Link>,
    pub routes: Vec<Route>,
    /// (requesting model, line) to (DMA model, sink).
    pub dma: Vec<(usize, DmaLine, usize, u16)>,
    /// Register windows: base, size, model.
    pub map: Vec<(u32, u32, usize)>,
    pub ram_base: u32,
    pub ram: Vec<u8>,
    pub bus_log: Vec<(SimTime, bool, u32, Width, u64)>,
    pub can: Option<CanBus>,
    pub wire: Option<CanWire>,
    /// Wired-AND LIN bus of the first two models: their driven levels.
    pub lin: Option<[bool; 2]>,
    pub wires: Vec<OpenDrain>,
    /// Ethernet cable between two models.
    pub cable: Option<[usize; 2]>,
    pub outputs: Vec<(SimTime, usize, Port, bool)>,
    pub drives: Vec<(SimTime, usize, Port, Drive)>,
    pub irqs: Vec<(SimTime, usize, IrqLine, bool)>,
    pub dma_log: Vec<(usize, DmaLine, bool)>,
    pub frames: Vec<(SimTime, usize, Vec<u8>)>,
    pub unsupported: Vec<String>,
}

pub fn ps(v: u64) -> SimTime {
    SimTime::from_ps(v)
}

impl Rig {
    pub fn add(&mut self, model: Box<dyn Peripheral>) -> usize {
        self.models.push(model);
        let i = self.models.len() - 1;
        self.call(i, |m, c| m.reset(ResetKind::PowerOn, c));
        i
    }
    pub fn clock(&mut self, i: usize, input: ClockInput, hz: u64) {
        self.call(i, |m, c| m.clock_changed(input, Rate::hz(hz), c));
    }
    pub fn link(&mut self, a: usize, from: Port, b: usize, to: Port) {
        self.links.push(Link {
            from: (a, from),
            to: (b, to),
        });
    }

    /// Calls a model and applies its effects in order.
    pub fn call<R>(&mut self, i: usize, f: impl FnOnce(&mut dyn Peripheral, &mut Ctx) -> R) -> R {
        let mut ctx = Ctx::new(self.now);
        let r = f(self.models[i].as_mut(), &mut ctx);
        let mut work: VecDeque<(usize, Effect)> =
            ctx.into_effects().into_iter().map(|e| (i, e)).collect();
        while let Some((i, e)) = work.pop_front() {
            self.apply(i, e, &mut work);
        }
        r
    }

    fn nested(
        &mut self,
        i: usize,
        work: &mut VecDeque<(usize, Effect)>,
        f: impl FnOnce(&mut dyn Peripheral, &mut Ctx),
    ) {
        let mut ctx = Ctx::new(self.now);
        f(self.models[i].as_mut(), &mut ctx);
        work.extend(ctx.into_effects().into_iter().map(|e| (i, e)));
    }

    fn apply(&mut self, i: usize, e: Effect, work: &mut VecDeque<(usize, Effect)>) {
        match e {
            Effect::Schedule { at, token } => {
                assert!(at >= self.now, "event in the past: {at} < {}", self.now);
                self.queue.retain(|q| (q.2, q.3) != (i, token));
                self.seq += 1;
                self.queue.push((at, self.seq, i, token));
            }
            Effect::Cancel { token } => self.queue.retain(|q| (q.2, q.3) != (i, token)),
            Effect::Output { port, drive } => {
                self.drives.push((self.now, i, port, drive));
                let level = match drive {
                    Drive::Active {
                        level: Level::Low, ..
                    } => Logic::Low,
                    Drive::Active {
                        level: Level::High, ..
                    } => Logic::High,
                    _ => Logic::HighZ,
                };
                self.outputs.push((self.now, i, port, level != Logic::Low));
                if let (Some(w), true) = (&mut self.wire, port == Port(0)) {
                    w.set_txd(self.now, i, level != Logic::Low);
                }
                if let (Some(l), true) = (&mut self.lin, port == Port(0)) {
                    l[i] = level != Logic::Low;
                    let bus = Logic::from_bool(l[0] && l[1]);
                    for k in 0..self.models.len() {
                        self.nested(k, work, |m, c| m.input(Port(1), bus, c));
                    }
                }
                for w in 0..self.wires.len() {
                    let nodes = self.wires[w].nodes.iter_mut();
                    let mut own = nodes.filter(|n| (n.0, n.1) == (i, port));
                    if let Some(node) = own.next() {
                        node.3 = level != Logic::Low;
                        self.spread(w, work);
                    }
                }
                let links: Vec<Link> = self.links.clone();
                for l in links.iter().filter(|l| l.from == (i, port)) {
                    self.nested(l.to.0, work, |m, c| m.input(l.to.1, level, c));
                }
            }
            Effect::Irq { line, asserted } => self.irqs.push((self.now, i, line, asserted)),
            Effect::DmaRequest { line, asserted } => {
                self.dma_log.push((i, line, asserted));
                let to = self.dma.clone();
                for (_, _, d, sink) in to.iter().filter(|d| d.0 == i && d.1 == line) {
                    self.nested(*d, work, |m, c| m.trigger(*sink, asserted, c));
                }
            }
            Effect::Trigger { source, level } => {
                let routes = self.routes.clone();
                for r in routes.iter().filter(|r| r.from == (i, source)) {
                    self.nested(r.to.0, work, |m, c| m.trigger(r.to.1, level, c));
                }
            }
            Effect::BusRead { id, addr, width } => {
                let r = self.bus(addr, width, None, work);
                if let Ok(v) = r {
                    self.bus_log.push((self.now, false, addr, width, v));
                }
                self.nested(i, work, |m, c| m.bus_complete(id, r, c));
            }
            Effect::BusWrite {
                id,
                addr,
                width,
                data,
            } => {
                let r = self.bus(addr, width, Some(data), work);
                self.bus_log.push((self.now, true, addr, width, data));
                self.nested(i, work, |m, c| m.bus_complete(id, r, c));
            }
            Effect::Frame { bytes, .. } => {
                if let Some(b) = &mut self.can {
                    b.request(self.now, i, CanRequest::decode(&bytes).unwrap());
                }
                if let Some([a, b]) = self.cable {
                    let peer = if i == a { b } else { a };
                    self.nested(peer, work, |m, c| m.frame(0, &bytes, c));
                }
                self.frames.push((self.now, i, bytes));
            }
            Effect::Unsupported { what } => self.unsupported.push(what),
            _ => {}
        }
    }

    fn spread(&mut self, w: usize, work: &mut VecDeque<(usize, Effect)>) {
        let wire = &self.wires[w];
        let level = Logic::from_bool(wire.external && wire.nodes.iter().all(|n| n.3));
        for (i, _, input, _) in wire.nodes.clone() {
            self.nested(i, work, |m, c| m.input(input, level, c));
        }
    }
    /// Lets the external device of an open-drain wire drive low or release.
    pub fn pull(&mut self, w: usize, level: bool) {
        self.wires[w].external = level;
        let mut work = VecDeque::new();
        self.spread(w, &mut work);
        while let Some((i, e)) = work.pop_front() {
            self.apply(i, e, &mut work);
        }
    }

    fn bus(
        &mut self,
        addr: u32,
        width: Width,
        data: Option<u64>,
        work: &mut VecDeque<(usize, Effect)>,
    ) -> Result<u64, BusError> {
        let n = width.bytes() as usize;
        for (base, size, i) in self.map.clone() {
            if addr >= base && addr < base + size {
                let mut ctx = Ctx::new(self.now);
                let m = &mut self.models[i];
                let r = match data {
                    Some(d) => m.write(addr - base, width, d as u32, &mut ctx).map(|_| 0),
                    None => m.read(addr - base, width, &mut ctx).map(u64::from),
                };
                work.extend(ctx.into_effects().into_iter().map(|e| (i, e)));
                return r;
            }
        }
        let at = addr.wrapping_sub(self.ram_base) as usize;
        let Some(slice) = self.ram.get_mut(at..at.saturating_add(n)) else {
            return Err(BusError {
                addr,
                access: if data.is_some() {
                    Access::Write
                } else {
                    Access::Read
                },
                width,
                kind: BusErrorKind::Unmapped,
            });
        };
        if let Some(d) = data {
            slice.copy_from_slice(&d.to_be_bytes()[8 - n..]);
        }
        Ok(slice.iter().fold(0, |v, b| v << 8 | u64::from(*b)))
    }

    pub fn next_time(&self) -> Option<SimTime> {
        let models = self.queue.iter().map(|q| q.0).min();
        let can = self.can.as_ref().and_then(|c| c.next_event());
        let wire = self.wire.as_ref().and_then(|w| w.next_event());
        [models, can, wire].into_iter().flatten().min()
    }

    /// Runs to `t` and includes events at exactly `t`.
    pub fn run_to(&mut self, t: SimTime) {
        while let Some(at) = self.next_time().filter(|&at| at <= t) {
            assert!(self.events < 5_000_000, "event storm at {at}");
            assert!(at >= self.now, "time runs backwards: {at} < {}", self.now);
            self.now = at;
            let next = self
                .queue
                .iter()
                .enumerate()
                .filter(|(_, q)| q.0 <= at)
                .min_by_key(|(_, q)| (q.0, q.1))
                .map(|(k, _)| k);
            self.events += 1;
            if let Some(k) = next {
                let (_, _, i, token) = self.queue.remove(k);
                self.call(i, |m, c| m.event(token, c));
                continue;
            }
            if self.wire.as_ref().and_then(|w| w.next_event()) == Some(at) {
                for (node, level) in self.wire.as_mut().unwrap().advance(at) {
                    if node < self.models.len() {
                        self.call(node, |m, c| m.input(Port(1), Logic::from_bool(level), c));
                    }
                }
                continue;
            }
            let deliveries: Vec<(usize, CanIndication)> = self.can.as_mut().unwrap().advance(at);
            for (node, message) in deliveries {
                if node < self.models.len() {
                    self.call(node, |m, c| m.frame(0, &message.encode(), c));
                }
            }
        }
        self.now = t;
    }
    pub fn run(&mut self, d: u64) {
        self.run_to(ps(self.now.as_ps() + d));
    }

    pub fn rd(&mut self, i: usize, offset: u32) -> u32 {
        self.call(i, |m, c| m.read(offset, Width::Word, c)).unwrap()
    }
    pub fn wr(&mut self, i: usize, offset: u32, v: u32) {
        self.call(i, |m, c| m.write(offset, Width::Word, v, c))
            .unwrap()
    }
    pub fn rd_w(&mut self, i: usize, offset: u32, w: Width) -> u32 {
        self.call(i, |m, c| m.read(offset, w, c)).unwrap()
    }
    pub fn wr_w(&mut self, i: usize, offset: u32, w: Width, v: u32) {
        self.call(i, |m, c| m.write(offset, w, v, c)).unwrap()
    }
    pub fn irq_level(&self, i: usize, line: IrqLine) -> bool {
        self.irqs
            .iter()
            .rev()
            .find(|e| e.1 == i && e.2 == line)
            .is_some_and(|e| e.3)
    }
    /// Level changes of an output port since `from`.
    pub fn edges(&self, i: usize, port: Port) -> Vec<(u64, bool)> {
        self.outputs
            .iter()
            .filter(|e| e.1 == i && e.2 == port)
            .map(|e| (e.0.as_ps(), e.3))
            .collect()
    }
}
