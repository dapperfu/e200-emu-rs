//! A minimal device around one peripheral: it runs scheduled events and records effects.
#![allow(dead_code)]
use e200_memory::{BusError, BusErrorKind, Width};
use sim_kernel::{Rate, SimTime};
use sim_peripherals::{ClockInput, Ctx, Effect, IrqLine, Peripheral, ResetKind, Token};
use std::collections::BTreeMap;

pub struct Bench<P> {
    pub dut: P,
    pub now: SimTime,
    pub queue: BTreeMap<Token, SimTime>,
    pub irqs: BTreeMap<IrqLine, bool>,
    /// Effects other than scheduling and interrupts, with their time.
    pub log: Vec<(SimTime, Effect)>,
    pub events: u32,
}

impl<P: Peripheral> Bench<P> {
    pub fn new(dut: P) -> Self {
        let mut b = Bench {
            dut,
            now: SimTime::ZERO,
            queue: BTreeMap::new(),
            irqs: BTreeMap::new(),
            log: Vec::new(),
            events: 0,
        };
        b.call(|d, c| d.reset(ResetKind::PowerOn, c));
        b
    }
    pub fn call<R>(&mut self, f: impl FnOnce(&mut P, &mut Ctx) -> R) -> R {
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
                Effect::Irq { line, asserted } => {
                    self.irqs.insert(line, asserted);
                }
                other => self.log.push((self.now, other)),
            }
        }
        r
    }
    pub fn irq(&self, line: u16) -> bool {
        self.irqs.get(&IrqLine(line)).copied().unwrap_or(false)
    }
    /// Runs events up to and including `to`.
    pub fn run_to(&mut self, to: SimTime) {
        while let Some((&token, &at)) = self.queue.iter().min_by_key(|(t, at)| (**at, **t)) {
            if at > to {
                break;
            }
            self.queue.remove(&token);
            self.now = at;
            self.events += 1;
            self.call(|d, c| d.event(token, c));
        }
        self.now = to;
    }
    pub fn run_ns(&mut self, ns: u64) {
        self.run_to(SimTime(self.now.0 + ns * 1000));
    }
    pub fn clock(&mut self, input: ClockInput, hz: u64) {
        self.call(|d, c| d.clock_changed(input, Rate::hz(hz), c));
    }
    pub fn try_read(&mut self, off: u32, width: Width) -> Result<u32, BusError> {
        self.call(|d, c| d.read(off, width, c))
    }
    pub fn try_write(&mut self, off: u32, width: Width, v: u32) -> Result<(), BusError> {
        self.call(|d, c| d.write(off, width, v, c))
    }
    pub fn r(&mut self, off: u32) -> u32 {
        self.try_read(off, Width::Word).unwrap()
    }
    pub fn w(&mut self, off: u32, v: u32) {
        self.try_write(off, Width::Word, v).unwrap()
    }
    pub fn r8(&mut self, off: u32) -> u32 {
        self.try_read(off, Width::Byte).unwrap()
    }
    pub fn w8(&mut self, off: u32, v: u32) {
        self.try_write(off, Width::Byte, v).unwrap()
    }
    pub fn r16(&mut self, off: u32) -> u32 {
        self.try_read(off, Width::Half).unwrap()
    }
    pub fn w16(&mut self, off: u32, v: u32) {
        self.try_write(off, Width::Half, v).unwrap()
    }
    pub fn denied(&mut self, off: u32, width: Width) -> bool {
        self.try_read(off, width)
            .is_err_and(|e| e.kind == BusErrorKind::Denied)
    }
    pub fn write_denied(&mut self, off: u32, width: Width, v: u32) -> bool {
        self.try_write(off, width, v)
            .is_err_and(|e| e.kind == BusErrorKind::Denied)
    }
    pub fn write_unsupported(&mut self, off: u32, v: u32) -> bool {
        self.try_write(off, Width::Word, v)
            .is_err_and(|e| matches!(e.kind, BusErrorKind::Unsupported { .. }))
    }
    /// Moves the state into a fresh model, which must then behave the same. Malformed
    /// snapshots must be rejected without a change.
    pub fn reload(&mut self, fresh: P) {
        let state = self.dut.save();
        self.dut = fresh;
        let before = self.dut.save();
        assert!(self.dut.load(&state[..state.len() - 1]).is_err());
        let mut long = state.clone();
        long.push(0);
        assert!(self.dut.load(&long).is_err());
        assert_eq!(self.dut.save(), before);
        self.dut.load(&state).unwrap();
        assert_eq!(self.dut.save(), state);
    }
}
