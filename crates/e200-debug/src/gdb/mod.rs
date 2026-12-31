//! The GDB remote serial protocol, without a transport.
//!
//! The owner of the connection passes received bytes to [`GdbStub::receive`] and sends what it
//! returns. While [`GdbStub::status`] is `Running` it also calls [`GdbStub::poll`], and reads its
//! input without blocking in between:
//!
//! ```text
//! loop {
//!     let bytes = if stub.status() == Status::Running { try_read() } else { read() };
//!     send(stub.receive(sim, &bytes));
//!     send(stub.poll(sim));
//! }
//! ```
//!
//! Each `poll` advances the simulation by at most one slice of virtual time, so an interrupt from
//! the debugger takes effect within one slice.

mod monitor;
mod packet;
mod registers;

pub use packet::MAX_PACKET;

use e200_isa::CoreProfile;
use packet::{Framer, Input, encode, from_hex, number, split, to_hex};
use registers::Registers;
use sim_kernel::SimTime;
use sim_mcu::control::*;
use std::collections::{BTreeMap, VecDeque};

/// Virtual time that one `poll` covers unless `slice` is changed: 100 microseconds.
pub const DEFAULT_SLICE: SimTime = SimTime(100_000_000);

/// Packets kept while the simulation runs. A debugger sends none, except to interrupt.
const MAX_QUEUE: usize = 16;

const SIGINT: u8 = 2;
const SIGTRAP: u8 = 5;
const SIGABRT: u8 = 6;
/// GDB's number for "CPU time limit exceeded".
const SIGXCPU: u8 = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Waiting for the debugger.
    Stopped,
    /// `poll` must be called.
    Running,
    /// The debugger left. The simulation may go on without it.
    Detached,
    /// The debugger asked to end the simulation.
    Killed,
}

#[derive(Clone, Debug)]
struct Thread {
    core: CoreRef,
    profile: String,
}

/// What the debugger said it understands.
#[derive(Clone, Copy, Debug, Default)]
struct Client {
    swbreak: bool,
    hwbreak: bool,
    /// Errors as `E.text`.
    error_text: bool,
    /// The debugger is LLDB. It takes errors as `Exx;text`, reads the `x` digits of an unavailable
    /// register as a number, and waits for a reply to `k`.
    lldb: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct Break {
    len: u32,
    /// Inserted with `Z0` and with `Z1`. Both use the same mechanism.
    software: bool,
    hardware: bool,
}

#[derive(Clone, Copy, Debug)]
enum Run {
    Continue,
    Step(usize),
}

/// An error code of the protocol and its explanation.
struct Refusal(u8, String);

impl From<ControlError> for Refusal {
    fn from(e: ControlError) -> Self {
        // Linux error numbers, as gdbserver uses them.
        let code = match e {
            ControlError::Strict { .. } => 1,
            ControlError::UnknownName { .. } => 2,
            ControlError::State { .. } => 16,
            ControlError::Invalid { .. } | ControlError::Snapshot { .. } => 22,
            ControlError::Unsupported { .. } => 95,
        };
        Refusal(code, e.to_string())
    }
}

fn malformed() -> Refusal {
    Refusal(22, "malformed packet".into())
}

/// The reply to a packet. `None` means that no reply is sent now.
type Reply = Result<Option<Vec<u8>>, Refusal>;

fn text(s: impl Into<String>) -> Reply {
    Ok(Some(s.into().into_bytes()))
}
fn ok() -> Reply {
    text("OK")
}

/// One debugging session with the cores of one device.
///
/// Purpose: Let GDB and LLDB control a simulation.
/// Rationale: Cores are threads, because GDB expects threads to share one address space. Devices
/// do not, so each device needs its own session.
/// Constraints: All cores stop together. A core cannot be held while another one runs.
/// Reference: Debugging with GDB, appendix "GDB Remote Serial Protocol"
/// Reference: Req: FW-009, FW-010, FW-011, FW-013, FW-014, plans/20261230_215228_e200-sim-parallel-build.md
pub struct GdbStub {
    device: String,
    threads: Vec<Thread>,
    registers: Registers,
    /// Virtual time per `poll`.
    pub slice: SimTime,
    framer: Framer,
    no_ack: bool,
    /// The last packet sent, for a retransmission.
    last: Vec<u8>,
    client: Client,
    /// Thread index for register and memory packets, and for `c` and `s`.
    general: usize,
    resume: usize,
    run: Option<Run>,
    queue: VecDeque<Vec<u8>>,
    breaks: BTreeMap<(BreakKind, u32), Break>,
    /// The user was told that no core can be held.
    told: bool,
    ended: Option<Status>,
}

impl GdbStub {
    pub fn new(sim: &dyn SimControl, device: &str) -> Control<Self> {
        let threads: Vec<_> = sim
            .describe()
            .cores
            .into_iter()
            .filter(|(core, _)| core.device == device)
            .map(|(core, profile)| Thread { core, profile })
            .collect();
        if threads.is_empty() {
            return Err(ControlError::UnknownName {
                name: device.into(),
            });
        }
        let profile = |t: &Thread| {
            CoreProfile::by_name(&t.profile).ok_or_else(|| ControlError::UnknownName {
                name: t.profile.clone(),
            })
        };
        let profiles = threads.iter().map(profile).collect::<Control<Vec<_>>>()?;
        Ok(GdbStub {
            device: device.into(),
            registers: Registers::new(&profiles),
            threads,
            slice: DEFAULT_SLICE,
            framer: Framer::default(),
            no_ack: false,
            last: vec![],
            client: Client::default(),
            general: 0,
            resume: 0,
            run: None,
            queue: VecDeque::new(),
            breaks: BTreeMap::new(),
            told: false,
            ended: None,
        })
    }

    pub fn status(&self) -> Status {
        match (self.ended, self.run) {
            (Some(s), _) => s,
            (None, Some(_)) => Status::Running,
            (None, None) => Status::Stopped,
        }
    }

    /// Handles received bytes and returns the bytes to send. The bytes may split packets anywhere.
    pub fn receive(&mut self, sim: &mut dyn SimControl, bytes: &[u8]) -> Vec<u8> {
        let mut out = vec![];
        // At most one per call, so that a flood of requests cannot multiply the output.
        let mut resend = false;
        for b in bytes {
            if self.ended.is_some() {
                break;
            }
            match self.framer.push(*b) {
                None | Some(Input::Ack) => {}
                Some(Input::Nak) => resend |= !self.no_ack,
                Some(Input::Damaged) if self.no_ack => {
                    self.refuse(Refusal(22, "damaged packet".into()), &mut out);
                }
                Some(Input::Damaged) => out.push(b'-'),
                Some(Input::Interrupt) => {
                    // After a stop the interrupt came too late and has no reply.
                    if let Some(run) = self.run.take() {
                        let at = self.stepped(run);
                        self.stop(sim, SIGINT, at, "", &mut out);
                        self.drain(sim, &mut out);
                    }
                }
                Some(Input::Packet(p)) => {
                    if !self.no_ack {
                        out.push(b'+');
                    }
                    if self.run.is_none() {
                        self.execute(sim, &p, &mut out);
                    } else if self.queue.len() < MAX_QUEUE {
                        self.queue.push_back(p);
                    }
                }
            }
        }
        if resend {
            out.extend(&self.last);
        }
        out
    }

    /// Runs one slice if the debugger let the cores run. Returns the bytes to send.
    ///
    /// Purpose: Keep every call short, so that an interrupt is noticed.
    pub fn poll(&mut self, sim: &mut dyn SimControl) -> Vec<u8> {
        let mut out = vec![];
        let (Some(run), None) = (self.run, self.ended) else {
            return out;
        };
        let now = sim.now();
        let until = SimTime(now.0.saturating_add(self.slice.0.max(1)));
        let result = match run {
            Run::Continue => sim.run_until(until),
            // A core that waits for an interrupt retires nothing, so a step needs a time limit.
            Run::Step(i) => match self.threads.get(i) {
                Some(t) => sim.run_instructions(&t.core, 1, until),
                None => return out,
            },
        };
        let limit = sim.config().limits.time;
        let at_end = until == now || limit.is_some_and(|t| sim.now() >= t);
        let live = matches!(
            sim.state(),
            SimState::Ready | SimState::Running | SimState::Paused
        );
        match result {
            Ok(StopReason::TimeReached) if live && !at_end => return out,
            Ok(reason) => {
                self.run = None;
                self.report(sim, &reason, run, &mut out);
            }
            Err(e) => {
                self.run = None;
                self.refuse(e.into(), &mut out);
            }
        }
        self.drain(sim, &mut out);
        out
    }

    /// Removes the breakpoints of this session. Call it when the connection is lost.
    pub fn release(&mut self, sim: &mut dyn SimControl) {
        for (kind, address) in std::mem::take(&mut self.breaks).into_keys() {
            for t in &self.threads {
                // A breakpoint that is gone already is no problem here.
                let _ = sim.clear_breakpoint(&t.core, kind, address);
            }
        }
        self.run = None;
        self.queue.clear();
    }

    fn end(&mut self, sim: &mut dyn SimControl, status: Status) {
        self.release(sim);
        self.ended = Some(status);
    }

    fn drain(&mut self, sim: &mut dyn SimControl, out: &mut Vec<u8>) {
        while self.run.is_none() && self.ended.is_none() {
            let Some(p) = self.queue.pop_front() else {
                return;
            };
            self.execute(sim, &p, out);
        }
    }

    fn send(&mut self, body: &[u8], out: &mut Vec<u8>) {
        self.last.clear();
        encode(body, &mut self.last);
        out.extend(&self.last);
    }

    fn refuse(&mut self, Refusal(code, why): Refusal, out: &mut Vec<u8>) {
        let body = if self.client.error_text {
            // GDB does not resolve escapes in this text.
            let plain = |c: char| (c.is_ascii_graphic() || c == ' ') && !"#$}*".contains(c);
            format!("E.{}", why.replace(|c| !plain(c), "_"))
        } else if self.client.lldb {
            format!("E{code:02x};{}", to_hex(why.as_bytes()))
        } else {
            format!("E{code:02x}")
        };
        self.send(body.as_bytes(), out);
    }

    /// Prints text on the debugger's console.
    fn print(&mut self, s: &str, out: &mut Vec<u8>) {
        for part in s.as_bytes().chunks(MAX_PACKET / 2 - 1) {
            self.send(format!("O{}", to_hex(part)).as_bytes(), out);
        }
    }

    fn execute(&mut self, sim: &mut dyn SimControl, p: &[u8], out: &mut Vec<u8>) {
        match self.dispatch(sim, p, out) {
            Ok(Some(reply)) => self.send(&reply, out),
            Ok(None) => {}
            Err(e) => self.refuse(e, out),
        }
    }

    /// Purpose: Answer one packet.
    /// Constraints: A packet that is not supported gets the empty reply, which tells the
    /// debugger to use something else.
    fn dispatch(&mut self, sim: &mut dyn SimControl, p: &[u8], out: &mut Vec<u8>) -> Reply {
        let Some((command, rest)) = p.split_first() else {
            return text("");
        };
        let core = self.core(self.general)?;
        match command {
            b'?' => {
                let (signal, details) = match (sim.stop_reason(), sim.state()) {
                    (Some(r), SimState::Halted | SimState::Error | SimState::Completed) => {
                        self.cause(&r.clone())
                    }
                    _ => (SIGTRAP, String::new()),
                };
                text(self.stop_reply(sim, signal, self.general, &details))
            }
            b'!' => ok(),
            b'g' => {
                let mut reply = String::new();
                for n in self.registers.general() {
                    reply += &self.register(sim, &core, n);
                }
                text(reply)
            }
            b'G' => {
                let new = from_hex(rest).ok_or_else(malformed)?;
                let sizes: Vec<_> = self
                    .registers
                    .general()
                    .filter_map(|n| self.registers.size(n))
                    .collect();
                if sizes.iter().sum::<usize>() != new.len() {
                    return Err(malformed());
                }
                let mut new = new.as_slice();
                for (n, size) in sizes.into_iter().enumerate() {
                    let (value, tail) = new.split_at_checked(size).ok_or_else(malformed)?;
                    new = tail;
                    // GDB sends all registers to change one of them.
                    if self.registers.read(sim, &core, n).as_deref() != Some(value) {
                        self.registers.write(sim, &core, n, value)?;
                    }
                }
                ok()
            }
            b'p' => {
                let n = number(rest).ok_or_else(malformed)? as usize;
                let Some(name) = self.registers.name(n) else {
                    return Err(Refusal(22, format!("no register has the number {n}")));
                };
                let value = self.register(sim, &core, n);
                if self.client.lldb && value.contains('x') {
                    return Err(Refusal(95, format!("the value of {name} is not known")));
                }
                text(value)
            }
            b'P' => {
                let (n, value) = split(rest, b'=').ok_or_else(malformed)?;
                let n = number(n).ok_or_else(malformed)? as usize;
                let value = from_hex(value).ok_or_else(malformed)?;
                if self.registers.size(n) != Some(value.len()) {
                    let name = self.registers.name(n).unwrap_or("that does not exist");
                    return Err(Refusal(22, format!("wrong size for register {name}")));
                }
                self.registers.write(sim, &core, n, &value)?;
                ok()
            }
            b'm' => {
                let (address, len) = range(rest)?;
                let len = (len as usize).min(MAX_PACKET / 2);
                text(to_hex(&read_available(sim, &core, address, len)?))
            }
            b'M' | b'X' => {
                let (place, data) = split(rest, b':').ok_or_else(malformed)?;
                let (address, len) = range(place)?;
                let data = match command {
                    b'M' => from_hex(data).ok_or_else(malformed)?,
                    _ => data.to_vec(),
                };
                if data.len() != len as usize {
                    return Err(malformed());
                }
                // GDB probes for `X` with an empty write.
                if !data.is_empty() {
                    sim.write_memory(&core, address, &data)?;
                }
                ok()
            }
            b'Z' => self.insert(sim, rest),
            b'z' => self.remove(sim, rest),
            b'c' | b's' => self.resume_at(sim, *command, rest),
            b'C' | b'S' => {
                let (signal, address) = split(rest, b';').unwrap_or((rest, b""));
                number(signal).ok_or_else(malformed)?;
                self.print("The signal was not passed on: a core has none.\n", out);
                self.resume_at(sim, command.to_ascii_lowercase(), address)
            }
            b'H' => {
                let (op, id) = rest.split_first().ok_or_else(malformed)?;
                let thread = self.thread(id)?;
                match op {
                    b'g' => self.general = thread.unwrap_or(self.general),
                    b'c' => self.resume = thread.unwrap_or(self.general),
                    _ => return text(""),
                }
                ok()
            }
            b'T' => match self.thread(rest)? {
                Some(_) => ok(),
                None => Err(malformed()),
            },
            b'k' => {
                self.end(sim, Status::Killed);
                Ok(self.client.lldb.then(|| b"X09".to_vec()))
            }
            b'D' => {
                self.end(sim, Status::Detached);
                ok()
            }
            // The protocol defines no reply to a restart.
            b'R' => {
                self.reset(sim, false)?;
                Ok(None)
            }
            b'v' => self.verbose(sim, rest, out),
            b'q' => self.query(sim, rest, out),
            b'Q' if rest == b"StartNoAckMode" => {
                self.no_ack = true;
                self.framer.ignore_checksum = true;
                ok()
            }
            b'Q' if rest == b"EnableErrorStrings" => {
                self.client.lldb = true;
                ok()
            }
            _ => text(""),
        }
    }

    fn verbose(&mut self, sim: &mut dyn SimControl, p: &[u8], out: &mut Vec<u8>) -> Reply {
        if p == b"Cont?" {
            return text("vCont;c;C;s;S");
        }
        if p.starts_with(b"Kill;") {
            self.end(sim, Status::Killed);
            return ok();
        }
        let Some(actions) = p.strip_prefix(b"Cont;") else {
            return text("");
        };
        // The first action that names a thread applies to it.
        let mut chosen: Vec<Option<u8>> = vec![None; self.threads.len()];
        for action in actions.split(|b| *b == b';') {
            let (what, id) = split(action, b':').unwrap_or((action, b"-1"));
            let (kind, signal) = what.split_first().ok_or_else(malformed)?;
            match kind {
                b'c' | b's' if signal.is_empty() => {}
                b'C' | b'S' => {
                    number(signal).ok_or_else(malformed)?;
                    self.print("The signal was not passed on: a core has none.\n", out);
                }
                _ => return Err(malformed()),
            }
            let only = self.thread(id)?;
            for (i, c) in chosen.iter_mut().enumerate() {
                if only.is_none_or(|t| t == i) {
                    c.get_or_insert(kind.to_ascii_lowercase());
                }
            }
        }
        if chosen.contains(&None) && !std::mem::replace(&mut self.told, true) {
            self.print(
                "The other cores run too: a single core cannot be held.\n",
                out,
            );
        }
        // One core steps and the others run on. When all may step, it is the selected one.
        let steps = |i: usize| chosen.get(i) == Some(&Some(b's'));
        let step = Some(self.general)
            .filter(|i| steps(*i))
            .or_else(|| (0..chosen.len()).find(|i| steps(*i)));
        self.run = match step {
            Some(i) => Some(Run::Step(i)),
            None if chosen.iter().any(Option::is_some) => Some(Run::Continue),
            None => return Err(malformed()),
        };
        Ok(None)
    }

    fn query(&mut self, sim: &mut dyn SimControl, p: &[u8], out: &mut Vec<u8>) -> Reply {
        let (name, rest) = split(p, b':').unwrap_or((p, b""));
        match name {
            b"Supported" => {
                let has = |f: &[u8]| rest.split(|b| *b == b';').any(|x| x == f);
                self.client.swbreak = has(b"swbreak+");
                self.client.hwbreak = has(b"hwbreak+");
                self.client.error_text = has(b"error-message+");
                let mut reply = format!(
                    "PacketSize={MAX_PACKET:x};QStartNoAckMode+;vContSupported+;swbreak+;hwbreak+;\
                     qXfer:features:read+;qXfer:threads:read+"
                );
                if self.client.error_text {
                    reply += ";error-message+";
                }
                text(reply)
            }
            b"C" => text(format!("QC{:x}", self.general + 1)),
            b"fThreadInfo" => {
                let ids: Vec<_> = (1..=self.threads.len()).map(|i| format!("{i:x}")).collect();
                text(format!("m{}", ids.join(",")))
            }
            b"sThreadInfo" => text("l"),
            b"Attached" => text("1"),
            // No symbol is needed.
            b"Symbol" => ok(),
            b"Xfer" => self.transfer(rest),
            _ => {
                if let Some(id) = p.strip_prefix(b"ThreadExtraInfo,") {
                    let i = self.thread(id)?.ok_or_else(malformed)?;
                    return text(to_hex(self.title(i).as_bytes()));
                }
                let Some(command) = p.strip_prefix(b"Rcmd,") else {
                    return text("");
                };
                let command = from_hex(command).ok_or_else(malformed)?;
                let answer = self.monitor(sim, &String::from_utf8_lossy(&command))?;
                self.print(&answer, out);
                ok()
            }
        }
    }

    /// Reads part of a document: `<object>:read:<name>:<offset>,<length>`.
    fn transfer(&self, p: &[u8]) -> Reply {
        let mut parts = p.split(|b| *b == b':');
        let document = match (parts.next(), parts.next(), parts.next()) {
            (Some(b"features"), Some(b"read"), Some(b"target.xml")) => self.registers.xml().into(),
            (Some(b"features"), Some(b"read"), _) => {
                return Err(Refusal(2, "only target.xml exists".into()));
            }
            (Some(b"threads"), Some(b"read"), Some(b"")) => {
                let list: String = (0..self.threads.len())
                    .map(|i| format!("<thread id=\"{:x}\" name=\"{}\"/>", i + 1, self.title(i)))
                    .collect();
                format!("<?xml version=\"1.0\"?><threads>{list}</threads>")
            }
            _ => return text(""),
        };
        let (offset, len) = range(parts.next().ok_or_else(malformed)?)?;
        // Escapes can double the size.
        let len = (len as usize).min(MAX_PACKET / 2 - 1);
        let rest = document.as_bytes().get(offset as usize..).unwrap_or(&[]);
        let part = rest.get(..len).unwrap_or(rest);
        let mark = if part.len() < rest.len() { b'm' } else { b'l' };
        Ok(Some([&[mark], part].concat()))
    }

    fn core(&self, thread: usize) -> Result<CoreRef, Refusal> {
        match self.threads.get(thread) {
            Some(t) => Ok(t.core.clone()),
            None => Err(malformed()),
        }
    }

    fn title(&self, thread: usize) -> String {
        self.threads.get(thread).map_or(String::new(), |t| {
            // The name goes into XML. Device names have no use for these characters.
            format!("{}.core{} {}", t.core.device, t.core.core, t.profile)
                .replace(['<', '>', '&', '"'], "_")
        })
    }

    /// A thread index, or `None` for "any" and "all".
    fn thread(&self, id: &[u8]) -> Result<Option<usize>, Refusal> {
        if matches!(id, b"-1" | b"0") {
            return Ok(None);
        }
        let n = number(id).ok_or_else(malformed)? as usize;
        match n.checked_sub(1).filter(|i| *i < self.threads.len()) {
            Some(i) => Ok(Some(i)),
            None => Err(Refusal(3, format!("no thread has the number {n}"))),
        }
    }

    fn register(&self, sim: &dyn SimControl, core: &CoreRef, n: usize) -> String {
        match self.registers.read(sim, core, n) {
            Some(v) => to_hex(&v),
            None => "xx".repeat(self.registers.size(n).unwrap_or(0)),
        }
    }

    fn resume_at(&mut self, sim: &mut dyn SimControl, command: u8, address: &[u8]) -> Reply {
        if !address.is_empty() {
            let pc = number(address).ok_or_else(malformed)?;
            sim.write_register(&self.core(self.resume)?, Register::Pc, pc.into())?;
        }
        self.run = Some(match command {
            b's' => Run::Step(self.resume),
            _ => Run::Continue,
        });
        Ok(None)
    }

    fn insert(&mut self, sim: &mut dyn SimControl, p: &[u8]) -> Reply {
        let Some((kind, address, len, hardware)) = breakpoint(p)? else {
            return text("");
        };
        let key = (kind, address);
        // The debugger may repeat a packet, so a second insertion changes nothing.
        if !self.breaks.contains_key(&key) {
            for (i, t) in self.threads.iter().enumerate() {
                let Err(e) = sim.set_breakpoint(&t.core, kind, address, len) else {
                    continue;
                };
                for t in self.threads.iter().take(i) {
                    let _ = sim.clear_breakpoint(&t.core, kind, address);
                }
                return Err(e.into());
            }
        }
        let b = self.breaks.entry(key).or_default();
        b.len = b.len.max(len);
        b.hardware |= hardware;
        b.software |= !hardware;
        ok()
    }

    fn remove(&mut self, sim: &mut dyn SimControl, p: &[u8]) -> Reply {
        let Some((kind, address, _, hardware)) = breakpoint(p)? else {
            return text("");
        };
        let Some(b) = self.breaks.get_mut(&(kind, address)) else {
            return ok();
        };
        match hardware {
            true => b.hardware = false,
            false => b.software = false,
        }
        if !b.hardware && !b.software {
            for t in &self.threads {
                sim.clear_breakpoint(&t.core, kind, address)?;
            }
            self.breaks.remove(&(kind, address));
        }
        ok()
    }

    /// Resets this device, or all of them, and keeps the breakpoints.
    fn reset(&mut self, sim: &mut dyn SimControl, all: bool) -> Result<(), Refusal> {
        sim.reset((!all).then_some(self.device.as_str()))?;
        // Whether a reset keeps breakpoints is up to the simulation. Setting them again after a
        // removal is right in both cases.
        for (&(kind, address), b) in &self.breaks {
            for t in &self.threads {
                let _ = sim.clear_breakpoint(&t.core, kind, address);
                sim.set_breakpoint(&t.core, kind, address, b.len)?;
            }
        }
        Ok(())
    }

    fn stepped(&self, run: Run) -> usize {
        match run {
            Run::Step(i) => i,
            Run::Continue => self.general,
        }
    }

    /// The signal for a stop reason, and the fields that explain it.
    fn cause(&self, reason: &StopReason) -> (u8, String) {
        let details = match reason {
            StopReason::Breakpoint { pc, .. } => {
                match self.breaks.get(&(BreakKind::Execute, *pc)) {
                    Some(b) if b.software && self.client.swbreak => "swbreak:;".into(),
                    Some(b) if b.hardware && self.client.hwbreak => "hwbreak:;".into(),
                    _ => String::new(),
                }
            }
            StopReason::Watchpoint { address, write, .. } => {
                let covers = |kind: BreakKind| {
                    self.breaks
                        .iter()
                        .any(|((k, a), b)| *k == kind && address.wrapping_sub(*a) < b.len.max(1))
                };
                let name = match write {
                    true if covers(BreakKind::Write) => "watch",
                    false if covers(BreakKind::Read) => "rwatch",
                    _ => "awatch",
                };
                format!("{name}:{address:x};")
            }
            StopReason::PauseRequested => return (SIGINT, String::new()),
            StopReason::StepDone { .. } => String::new(),
            StopReason::TimeReached
            | StopReason::InstructionLimit
            | StopReason::ResourceLimit { .. } => return (SIGXCPU, String::new()),
            StopReason::Unsupported { .. } | StopReason::Internal { .. } => {
                return (SIGABRT, String::new());
            }
        };
        (SIGTRAP, details)
    }

    fn report(&mut self, sim: &dyn SimControl, r: &StopReason, run: Run, out: &mut Vec<u8>) {
        let mut at = self.stepped(run);
        let (mut signal, mut details) = self.cause(r);
        match r {
            StopReason::Breakpoint { core, .. }
            | StopReason::Watchpoint { core, .. }
            | StopReason::StepDone { core } => {
                match self.threads.iter().position(|t| t.core == *core) {
                    Some(i) => at = i,
                    None => {
                        details.clear();
                        self.print(&format!("Stopped by device '{}'.\n", core.device), out);
                    }
                }
            }
            // The step asked for one instruction.
            StopReason::InstructionLimit if matches!(run, Run::Step(_)) => signal = SIGTRAP,
            StopReason::TimeReached => self.print("The time limit was reached.\n", out),
            StopReason::InstructionLimit => {
                self.print("The instruction limit was reached.\n", out);
            }
            StopReason::Unsupported { message } => {
                self.print(
                    &format!("Stopped at behavior that is not modeled: {message}\n"),
                    out,
                );
            }
            StopReason::ResourceLimit { message } => {
                self.print(&format!("A limit was reached: {message}\n"), out);
            }
            StopReason::Internal { message } => {
                self.print(&format!("Fault in the simulator: {message}\n"), out);
            }
            StopReason::PauseRequested => {}
        }
        self.stop(sim, signal, at, &details, out);
    }

    fn stop(
        &mut self,
        sim: &dyn SimControl,
        signal: u8,
        thread: usize,
        details: &str,
        out: &mut Vec<u8>,
    ) {
        self.general = thread;
        self.resume = thread;
        let reply = self.stop_reply(sim, signal, thread, details);
        self.send(reply.as_bytes(), out);
    }

    fn stop_reply(&self, sim: &dyn SimControl, signal: u8, i: usize, details: &str) -> String {
        let pc = self
            .threads
            .get(i)
            .and_then(|t| self.registers.read(sim, &t.core, registers::PC))
            .map_or(String::new(), |v| {
                format!("{:x}:{};", registers::PC, to_hex(&v))
            });
        format!("T{signal:02x}{details}{pc}thread:{:x};", i + 1)
    }
}

/// Parses `address,length`. The range must fit the address space.
fn range(p: &[u8]) -> Result<(u32, u32), Refusal> {
    let (address, len) = split(p, b',').ok_or_else(malformed)?;
    let pair = number(address).zip(number(len)).ok_or_else(malformed)?;
    if u64::from(pair.0) + u64::from(pair.1) > 1 << 32 {
        return Err(Refusal(14, "the range passes the end of memory".into()));
    }
    Ok(pair)
}

/// Parses `type,address,kind`. `None` means a type that does not exist here.
#[allow(clippy::type_complexity)]
fn breakpoint(p: &[u8]) -> Result<Option<(BreakKind, u32, u32, bool)>, Refusal> {
    let (kind, place) = split(p, b',').ok_or_else(malformed)?;
    let (kind, hardware) = match kind {
        b"0" => (BreakKind::Execute, false),
        b"1" => (BreakKind::Execute, true),
        b"2" => (BreakKind::Write, true),
        b"3" => (BreakKind::Read, true),
        b"4" => (BreakKind::Access, true),
        _ => return Ok(None),
    };
    // Conditions and commands would follow a semicolon. They are not offered, and `range`
    // rejects them.
    let (address, len) = range(place)?;
    let fits = match kind {
        // The size of the instruction.
        BreakKind::Execute => len == 2 || len == 4,
        _ => len > 0,
    };
    if !fits {
        return Err(Refusal(22, format!("no breakpoint has the size {len}")));
    }
    Ok(Some((kind, address, len, hardware)))
}

/// Reads as many bytes as exist from `address` on, up to `len`.
///
/// Purpose: Debuggers read ahead in blocks, which may pass the end of a memory.
fn read_available(
    sim: &dyn SimControl,
    core: &CoreRef,
    address: u32,
    len: usize,
) -> Result<Vec<u8>, Refusal> {
    let first = match sim.read_memory(core, address, len) {
        Err(e) if len > 1 => e,
        r => return Ok(r?),
    };
    let mut best = vec![];
    let mut fails = len;
    while fails - best.len() > 1 {
        let middle = best.len() + (fails - best.len()) / 2;
        match sim.read_memory(core, address, middle) {
            Ok(data) if data.len() == middle => best = data,
            _ => fails = middle,
        }
    }
    match best.is_empty() {
        true => Err(first.into()),
        false => Ok(best),
    }
}
