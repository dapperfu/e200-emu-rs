//! A device with several cores for the protocol tests. Its cores execute nothing.
#[allow(dead_code)]
pub mod flat;

use e200_debug::gdb::{GdbStub, Status};
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_mcu::fake::FakeSim;
use sim_nets::Drive;
use std::collections::BTreeMap;

pub fn core(n: u8) -> CoreRef {
    CoreRef {
        device: "dut".into(),
        core: n,
    }
}

/// Records what the stub asks for. Core `n` holds `n << 24 | number` in each register.
pub struct Cores {
    config: SimConfig,
    profiles: Vec<(CoreRef, String)>,
    pub registers: BTreeMap<(u8, String), u64>,
    pub breaks: Vec<(u8, BreakKind, u32, u32)>,
    /// The core on which setting a breakpoint fails.
    pub no_breaks: Option<u8>,
    pub steps: Vec<u8>,
    pub runs: usize,
    pub resets: Vec<Option<String>>,
    /// Slices that a step takes, as for a core that waits.
    pub waits: usize,
    pub next: Option<StopReason>,
    now: SimTime,
    state: SimState,
}

impl Cores {
    pub fn new(profiles: &[&str]) -> Self {
        Cores {
            config: FakeSim::config(false),
            profiles: (0..)
                .zip(profiles)
                .map(|(n, p)| (core(n), p.to_string()))
                .collect(),
            registers: BTreeMap::new(),
            breaks: vec![],
            no_breaks: None,
            steps: vec![],
            runs: 0,
            resets: vec![],
            waits: 0,
            next: None,
            now: SimTime(0),
            state: SimState::Paused,
        }
    }
}

fn none<T>() -> Control<T> {
    Err(ControlError::Unsupported {
        message: "not part of this double".into(),
    })
}

impl SimControl for Cores {
    fn config(&self) -> &SimConfig {
        &self.config
    }
    fn describe(&self) -> Description {
        Description {
            cores: self.profiles.clone(),
            ..Default::default()
        }
    }
    fn state(&self) -> SimState {
        self.state
    }
    fn stop_reason(&self) -> Option<&StopReason> {
        None
    }
    fn now(&self) -> SimTime {
        self.now
    }
    fn retired(&self, _: &CoreRef) -> Control<u64> {
        Ok(7)
    }
    fn pending_events(&self) -> usize {
        0
    }
    fn flaws(&self) -> Vec<Flaw> {
        (!self.registers.is_empty())
            .then_some(Flaw::GuestChanged)
            .into_iter()
            .collect()
    }
    fn load(&mut self, _: &str, _: &Image, _: BootMode) -> Control<()> {
        none()
    }
    fn reset(&mut self, device: Option<&str>) -> Control<()> {
        self.resets.push(device.map(str::to_string));
        self.breaks.clear();
        Ok(())
    }
    fn run_until(&mut self, until: SimTime) -> Control<StopReason> {
        self.runs += 1;
        self.now = until;
        Ok(self.next.take().unwrap_or(StopReason::TimeReached))
    }
    fn step(&mut self, _: &CoreRef) -> Control<StopReason> {
        none()
    }
    fn run_instructions(&mut self, c: &CoreRef, n: u64, until: SimTime) -> Control<StopReason> {
        assert_eq!(n, 1);
        if self.waits > 0 {
            self.waits -= 1;
            self.now = until;
            return Ok(StopReason::TimeReached);
        }
        self.steps.push(c.core);
        Ok(self.next.take().unwrap_or(StopReason::InstructionLimit))
    }
    fn connect(&mut self, _: &str, _: &[String]) -> Control<()> {
        none()
    }
    fn disconnect(&mut self, _: &str) -> Control<()> {
        none()
    }
    fn drive(&mut self, _: &str, _: &str, _: Drive, _: Option<SimTime>) -> Control<()> {
        none()
    }
    fn fault(&mut self, _: &str, _: Option<FaultSpec>, _: Option<SimTime>) -> Control<()> {
        none()
    }
    fn observe(&self, _: &str) -> Control<Observation> {
        none()
    }
    fn capture(&mut self, _: &[String]) -> Control<Vec<u32>> {
        none()
    }
    fn channels(&self) -> &[String] {
        &[]
    }
    fn edges(&self, _: u64, _: usize) -> EdgeBatch {
        EdgeBatch::default()
    }
    fn can_send(&mut self, _: &str, _: CanFrame) -> Control<()> {
        none()
    }
    fn can_frames(&self, _: &str, _: u64, _: usize) -> Control<CanBatch> {
        none()
    }
    fn snapshot(&self) -> Control<Vec<u8>> {
        none()
    }
    fn restore(&mut self, _: &[u8]) -> Control<()> {
        none()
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
    fn read_register(&self, c: &CoreRef, r: Register) -> Control<u64> {
        if let Some(v) = self.registers.get(&(c.core, format!("{r:?}"))) {
            return Ok(*v);
        }
        let number = match r {
            Register::Gpr(n) => u64::from(n),
            Register::Spr(n) => u64::from(n),
            Register::Pc => 0x1000,
            // This core has no accumulator.
            Register::Acc if c.core == 1 => return none(),
            _ => 0,
        };
        Ok(u64::from(c.core) << 24 | number)
    }
    fn write_register(&mut self, c: &CoreRef, r: Register, v: u64) -> Control<()> {
        self.registers.insert((c.core, format!("{r:?}")), v);
        Ok(())
    }
    fn read_memory(&self, c: &CoreRef, address: u32, len: usize) -> Control<Vec<u8>> {
        // Sixteen bytes at 0x100.
        match address.checked_sub(0x100) {
            Some(at) if at as usize + len <= 16 => Ok(vec![c.core; len]),
            _ => none(),
        }
    }
    fn write_memory(&mut self, _: &CoreRef, _: u32, _: &[u8]) -> Control<()> {
        none()
    }
    fn set_breakpoint(&mut self, c: &CoreRef, k: BreakKind, a: u32, len: u32) -> Control<()> {
        if self.no_breaks == Some(c.core) {
            return none();
        }
        self.breaks.push((c.core, k, a, len));
        Ok(())
    }
    fn clear_breakpoint(&mut self, c: &CoreRef, kind: BreakKind, address: u32) -> Control<()> {
        self.breaks
            .retain(|b| (b.0, b.1, b.2) != (c.core, kind, address));
        Ok(())
    }
}

/// `$body#checksum`
pub fn framed(body: &[u8]) -> Vec<u8> {
    let sum = body.iter().fold(0u8, |s, b| s.wrapping_add(*b));
    [b"$", body, format!("#{sum:02x}").as_bytes()].concat()
}

/// The bodies of the packets in `bytes`, after their checksums were compared.
pub fn bodies(mut bytes: &[u8]) -> Vec<String> {
    let mut out = vec![];
    while let Some(start) = bytes.iter().position(|b| *b == b'$') {
        let tail = &bytes[start + 1..];
        let end = tail
            .iter()
            .position(|b| *b == b'#')
            .expect("a complete packet");
        assert!(bytes[start..].starts_with(&framed(&tail[..end])));
        out.push(String::from_utf8_lossy(&tail[..end]).into_owned());
        bytes = &tail[end + 3..];
    }
    out
}

/// A debugger with one connection.
pub struct Session<S> {
    pub sim: S,
    pub stub: GdbStub,
}

impl<S: SimControl> Session<S> {
    pub fn new(sim: S) -> Self {
        let stub = GdbStub::new(&sim, "dut").unwrap();
        Session { sim, stub }
    }
    /// Sends a packet, and runs up to 100 slices when it starts the cores. Returns the replies.
    pub fn send(&mut self, body: &str) -> Vec<String> {
        let mut out = self.stub.receive(&mut self.sim, &framed(body.as_bytes()));
        for _ in 0..100 {
            if self.stub.status() != Status::Running {
                break;
            }
            out.extend(self.stub.poll(&mut self.sim));
        }
        bodies(&out)
    }
    /// Sends a packet that has exactly one reply.
    pub fn ask(&mut self, body: &str) -> String {
        let mut replies = self.send(body);
        assert_eq!(replies.len(), 1, "{body}: {replies:?}");
        replies.remove(0)
    }
}
