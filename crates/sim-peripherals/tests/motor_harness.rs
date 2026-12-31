//! A minimal device: applies effects, keeps time and records outputs.
#![allow(dead_code)]
use e200_memory::{BusError, Width};
use sim_kernel::{Rate, SimTime};
use sim_nets::{Drive, Level, Logic};
use sim_peripherals::{ClockInput, Ctx, DmaLine, Effect, IrqLine, Peripheral, Port, Token};
use std::collections::BTreeMap;

pub struct Bench<P> {
    pub dut: P,
    pub now: SimTime,
    pub queue: BTreeMap<Token, SimTime>,
    pub log: Vec<(u64, Effect)>,
    /// Number of timed events delivered.
    pub events: usize,
}

impl<P: Peripheral> Bench<P> {
    pub fn new(dut: P) -> Self {
        Bench {
            dut,
            now: SimTime::ZERO,
            queue: BTreeMap::new(),
            log: Vec::new(),
            events: 0,
        }
    }
    pub fn clocked(dut: P, hz: u64) -> Self {
        let mut b = Self::new(dut);
        b.clock(0, Some(hz));
        b
    }
    fn call<R>(&mut self, f: impl FnOnce(&mut P, &mut Ctx) -> R) -> R {
        let mut ctx = Ctx::new(self.now);
        let r = f(&mut self.dut, &mut ctx);
        for e in ctx.into_effects() {
            match e {
                Effect::Schedule { at, token } => {
                    assert!(at >= self.now, "event in the past");
                    self.queue.insert(token, at);
                }
                Effect::Cancel { token } => {
                    self.queue.remove(&token);
                }
                e => self.log.push((self.now.as_ps(), e)),
            }
        }
        r
    }
    pub fn clock(&mut self, input: u8, hz: Option<u64>) {
        let rate = hz.and_then(Rate::hz);
        self.call(|d, c| d.clock_changed(ClockInput(input), rate, c));
    }
    /// Delivers every event up to and including `ps`.
    pub fn run_to(&mut self, ps: u64) {
        let end = SimTime::from_ps(ps);
        while let Some((&token, &at)) = self.queue.iter().min_by_key(|(t, at)| (**at, **t)) {
            if at > end {
                break;
            }
            self.queue.remove(&token);
            self.now = at;
            self.events += 1;
            assert!(self.events < 2_000_000, "event storm");
            self.call(|d, c| d.event(token, c));
        }
        self.now = end;
    }
    pub fn try_write(&mut self, off: u32, w: Width, v: u32) -> Result<(), BusError> {
        self.call(|d, c| d.write(off, w, v, c))
    }
    pub fn try_read(&mut self, off: u32, w: Width) -> Result<u32, BusError> {
        self.call(|d, c| d.read(off, w, c))
    }
    pub fn w16(&mut self, off: u32, v: u32) {
        self.try_write(off, Width::Half, v).unwrap();
    }
    pub fn r16(&mut self, off: u32) -> u32 {
        self.try_read(off, Width::Half).unwrap()
    }
    pub fn w32(&mut self, off: u32, v: u32) {
        self.try_write(off, Width::Word, v).unwrap();
    }
    pub fn r32(&mut self, off: u32) -> u32 {
        self.try_read(off, Width::Word).unwrap()
    }
    pub fn pin(&mut self, port: Port, level: Logic) {
        self.call(|d, c| d.input(port, level, c));
    }
    pub fn analog(&mut self, port: Port, uv: Option<i64>) {
        self.call(|d, c| d.analog_input(port, uv, c));
    }
    pub fn trigger(&mut self, sink: u16, level: bool) {
        self.call(|d, c| d.trigger(sink, level, c));
    }
    pub fn frame(&mut self, channel: u16, bytes: &[u8]) {
        self.call(|d, c| d.frame(channel, bytes, c));
    }
    /// `(time, bytes)` of every frame sent on a channel.
    pub fn frames(&self, channel: u16) -> Vec<(u64, Vec<u8>)> {
        self.log
            .iter()
            .filter_map(|(t, e)| match e {
                Effect::Frame { channel: c, bytes } if *c == channel => Some((*t, bytes.clone())),
                _ => None,
            })
            .collect()
    }
    pub fn dma_done(&mut self, line: DmaLine) {
        self.call(|d, c| d.dma_done(line, c));
    }
    pub fn freeze(&mut self, on: bool) {
        self.call(|d, c| d.freeze(on, c));
    }
    pub fn reset(&mut self) {
        self.call(|d, c| d.reset(sim_peripherals::ResetKind::Functional, c));
    }
    /// `(time, level)` of every change of a digital output; `None` is released.
    pub fn edges(&self, port: Port) -> Vec<(u64, Option<bool>)> {
        self.log
            .iter()
            .filter_map(|(t, e)| match e {
                Effect::Output { port: p, drive } if *p == port => Some((*t, level(*drive))),
                _ => None,
            })
            .collect()
    }
    pub fn triggers(&self, source: u16) -> Vec<(u64, bool)> {
        self.log
            .iter()
            .filter_map(|(t, e)| match e {
                Effect::Trigger { source: s, level } if *s == source => Some((*t, *level)),
                _ => None,
            })
            .collect()
    }
    pub fn irqs(&self, line: IrqLine) -> Vec<(u64, bool)> {
        self.log
            .iter()
            .filter_map(|(t, e)| match e {
                Effect::Irq { line: l, asserted } if *l == line => Some((*t, *asserted)),
                _ => None,
            })
            .collect()
    }
    pub fn dma(&self, line: DmaLine) -> Vec<(u64, bool)> {
        self.log
            .iter()
            .filter_map(|(t, e)| match e {
                Effect::DmaRequest { line: l, asserted } if *l == line => Some((*t, *asserted)),
                _ => None,
            })
            .collect()
    }
    pub fn unsupported(&self) -> bool {
        self.log
            .iter()
            .any(|(_, e)| matches!(e, Effect::Unsupported { .. }))
    }
}

pub fn level(drive: Drive) -> Option<bool> {
    match drive {
        Drive::Released => None,
        Drive::Active { level, .. } => Some(level == Level::High),
    }
}
