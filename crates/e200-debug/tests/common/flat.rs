//! One MPC5744P core on 8 KiB of plain memory, to debug compiled code without a device model.
use e200_core::{Core, CoreConfig, FlatRam, StopReason as CoreStop, Watchpoint};
use e200_isa::CoreProfile;
use e200_memory::{Bus, Width};
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_mcu::fake::FakeSim;
use sim_nets::Drive;

pub const BASE: u32 = 0x00FF_F000;
const PROFILE: &str = "e200z4251n3";

pub struct Flat {
    config: SimConfig,
    entry: u32,
    core: Core,
    ram: FlatRam,
    now: SimTime,
    stop: Option<StopReason>,
}

fn none<T>(what: &str) -> Control<T> {
    Err(ControlError::Unsupported {
        message: format!("{what} is not part of this double"),
    })
}

fn new_core(entry: u32) -> Core {
    let config = CoreConfig {
        reset_vector: entry,
        ..Default::default()
    };
    Core::new(CoreProfile::by_name(PROFILE).unwrap(), config).unwrap()
}

impl Flat {
    /// Panics when the program does not fit the memory.
    pub fn new(image: &Image, strict: bool) -> Self {
        let mut ram = FlatRam::new(BASE, 0x2000).unwrap();
        for s in &image.segments {
            ram.load(s.address, &s.data).unwrap();
        }
        Flat {
            config: FakeSim::config(strict),
            entry: image.entry,
            core: new_core(image.entry),
            ram,
            now: SimTime(0),
            stop: None,
        }
    }

    fn writable(&self, what: &str) -> Control<()> {
        match self.config.strict {
            true => Err(ControlError::Strict {
                operation: what.into(),
            }),
            false => Ok(()),
        }
    }

    /// One instruction takes 5 ns.
    fn advance(&mut self, c: &CoreRef) -> Option<StopReason> {
        self.now.0 += 5000;
        let r = self.core.step(&mut self.ram);
        let stop = r.stop?;
        Some(match stop.reason {
            CoreStop::Breakpoint => StopReason::Breakpoint {
                core: c.clone(),
                pc: stop.pc,
            },
            CoreStop::Watchpoint { ea } => StopReason::Watchpoint {
                core: c.clone(),
                address: ea,
                write: self.core.debugger.watchpoints.iter().any(|w| w.store),
            },
            _ => StopReason::Unsupported {
                message: stop.to_string(),
            },
        })
    }
}

impl SimControl for Flat {
    fn config(&self) -> &SimConfig {
        &self.config
    }
    fn describe(&self) -> Description {
        Description {
            cores: vec![(super::core(0), PROFILE.into())],
            ..Default::default()
        }
    }
    fn state(&self) -> SimState {
        match &self.stop {
            None => SimState::Ready,
            Some(StopReason::Unsupported { .. }) => SimState::Error,
            Some(StopReason::Breakpoint { .. } | StopReason::Watchpoint { .. }) => SimState::Halted,
            _ => SimState::Paused,
        }
    }
    fn stop_reason(&self) -> Option<&StopReason> {
        self.stop.as_ref()
    }
    fn now(&self) -> SimTime {
        self.now
    }
    fn retired(&self, _: &CoreRef) -> Control<u64> {
        Ok(self.core.retired())
    }
    fn pending_events(&self) -> usize {
        0
    }
    fn flaws(&self) -> Vec<Flaw> {
        vec![]
    }
    fn load(&mut self, _: &str, _: &Image, _: BootMode) -> Control<()> {
        none("loading")
    }
    fn reset(&mut self, _: Option<&str>) -> Control<()> {
        self.core = new_core(self.entry);
        self.stop = None;
        Ok(())
    }
    fn run_until(&mut self, until: SimTime) -> Control<StopReason> {
        self.run_instructions(&super::core(0), u64::MAX, until)
    }
    fn step(&mut self, c: &CoreRef) -> Control<StopReason> {
        self.run_instructions(c, 1, SimTime(u64::MAX))
    }
    fn run_instructions(&mut self, c: &CoreRef, n: u64, until: SimTime) -> Control<StopReason> {
        let end = self.core.retired().saturating_add(n);
        let reason = loop {
            if self.core.retired() >= end {
                break StopReason::InstructionLimit;
            }
            if self.now >= until {
                break StopReason::TimeReached;
            }
            if let Some(r) = self.advance(c) {
                break r;
            }
        };
        self.stop = Some(reason.clone());
        Ok(reason)
    }
    fn connect(&mut self, _: &str, _: &[String]) -> Control<()> {
        none("a net")
    }
    fn disconnect(&mut self, _: &str) -> Control<()> {
        none("a net")
    }
    fn drive(&mut self, _: &str, _: &str, _: Drive, _: Option<SimTime>) -> Control<()> {
        none("a net")
    }
    fn fault(&mut self, _: &str, _: Option<FaultSpec>, _: Option<SimTime>) -> Control<()> {
        none("a fault")
    }
    fn observe(&self, _: &str) -> Control<Observation> {
        none("a net")
    }
    fn capture(&mut self, _: &[String]) -> Control<Vec<u32>> {
        none("a capture")
    }
    fn channels(&self) -> &[String] {
        &[]
    }
    fn edges(&self, _: u64, _: usize) -> EdgeBatch {
        EdgeBatch::default()
    }
    fn can_send(&mut self, _: &str, _: CanFrame) -> Control<()> {
        none("CAN")
    }
    fn can_frames(&self, _: &str, _: u64, _: usize) -> Control<CanBatch> {
        none("CAN")
    }
    fn snapshot(&self) -> Control<Vec<u8>> {
        none("a snapshot")
    }
    fn restore(&mut self, _: &[u8]) -> Control<()> {
        none("a snapshot")
    }
    fn coverage(&self) -> Coverage {
        Coverage::default()
    }
    fn set_trace(&mut self, _: TraceSelect) {}
    fn trace(&self, cursor: u64, _: usize) -> TraceBatch {
        TraceBatch {
            next: cursor,
            ..TraceBatch::default()
        }
    }
    fn read_register(&self, _: &CoreRef, r: Register) -> Control<u64> {
        let c = &self.core.cpu;
        Ok(match r {
            Register::Gpr(n) => c.gpr64(n.into()),
            Register::Acc => c.acc,
            Register::Pc => c.pc.into(),
            Register::Lr => c.lr.into(),
            Register::Ctr => c.ctr.into(),
            Register::Cr => c.cr.into(),
            Register::Xer => c.xer.into(),
            Register::Msr => c.msr.into(),
            Register::Spefscr => c.spefscr.into(),
            Register::Spr(n) => match self.core.debug_read_spr(n) {
                Some(v) => v.into(),
                None => return none("this SPR"),
            },
        })
    }
    fn write_register(&mut self, _: &CoreRef, r: Register, v: u64) -> Control<()> {
        self.writable("a register write")?;
        let c = &mut self.core.cpu;
        let word = v as u32;
        match r {
            Register::Gpr(n) => c.set_gpr64(n.into(), v),
            Register::Acc => c.acc = v,
            Register::Pc => c.pc = word,
            Register::Lr => c.lr = word,
            Register::Ctr => c.ctr = word,
            Register::Cr => c.cr = word,
            Register::Xer => c.xer = word,
            Register::Msr => c.msr = word,
            Register::Spefscr => c.spefscr = word,
            Register::Spr(n) if self.core.debug_write_spr(n, word) => {}
            Register::Spr(_) => return none("this SPR"),
        }
        Ok(())
    }
    fn read_memory(&self, _: &CoreRef, address: u32, len: usize) -> Control<Vec<u8>> {
        (0..len as u32)
            .map(|i| {
                let b = self
                    .core
                    .debug_read_byte(&self.ram, address.wrapping_add(i));
                b.map_or_else(|| none("this address"), Ok)
            })
            .collect()
    }
    fn write_memory(&mut self, _: &CoreRef, address: u32, data: &[u8]) -> Control<()> {
        self.writable("a memory write")?;
        let end = address.wrapping_add(data.len() as u32).wrapping_sub(1);
        if data.is_empty() || self.ram.peek(end, Width::Byte).is_none() {
            return none("this address");
        }
        self.core.clear_decoded();
        self.ram
            .load(address, data)
            .or_else(|_| none("this address"))
    }
    fn set_breakpoint(&mut self, _: &CoreRef, k: BreakKind, addr: u32, len: u32) -> Control<()> {
        let d = &mut self.core.debugger;
        match k {
            BreakKind::Execute => d.breakpoints.push(addr),
            _ => d.watchpoints.push(Watchpoint {
                addr,
                len,
                load: k != BreakKind::Write,
                store: k != BreakKind::Read,
            }),
        }
        Ok(())
    }
    fn clear_breakpoint(&mut self, _: &CoreRef, kind: BreakKind, address: u32) -> Control<()> {
        let d = &mut self.core.debugger;
        match kind {
            BreakKind::Execute => d.breakpoints.retain(|a| *a != address),
            _ => d.watchpoints.retain(|w| w.addr != address),
        }
        Ok(())
    }
}
