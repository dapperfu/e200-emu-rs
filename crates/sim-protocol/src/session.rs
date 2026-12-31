use crate::VERSION;
use crate::error::{ErrorCode, Failure};
use crate::frame::Line;
use crate::ops::{self, OPERATIONS, Request};
use crate::target::Target;
use crate::wire::*;
use serde::{Deserialize, Serialize};
use serde_json::value::{RawValue, to_raw_value};
use sim_kernel::SimTime;
use sim_mcu::control::{self as c, CoreRef, SimControl, SimState, StopReason};
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

/// Reads a firmware file format. The server supplies it.
pub type Loader = Box<dyn Fn(&[u8]) -> Result<c::Image, String>>;

/// Settings of a protocol server. The limits are reported by HELLO and LIMITS.
pub struct Options {
    pub server: String,
    pub max_line: usize,
    pub max_reply: usize,
    pub max_queue: usize,
    pub max_batch: usize,
    pub max_points: usize,
    pub max_kept_snapshots: usize,
    /// Picoseconds of virtual time in one slice of a run.
    pub slice_time: u64,
    pub slice_instructions: u64,
    pub loader: Option<Loader>,
    pub live_interfaces: Vec<String>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            server: concat!("e200-sim ", env!("CARGO_PKG_VERSION")).into(),
            max_line: 16 << 20,
            max_reply: 16 << 20,
            max_queue: 64,
            max_batch: 1 << 14,
            max_points: 1 << 16,
            max_kept_snapshots: 16,
            slice_time: 1_000_000_000,
            slice_instructions: 100_000,
            loader: None,
            live_interfaces: vec![],
        }
    }
}

/// The queue is full. Read no more until `Session::accepts_input`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueFull;

/// How a connection ended.
pub type Disconnect = DisconnectInfo;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    v: u32,
    id: String,
    op: String,
    #[serde(default)]
    params: Option<Box<RawValue>>,
}

#[derive(Serialize)]
struct Reply<'a> {
    v: u32,
    id: Option<&'a str>,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Failure>,
}

/// A received line, ready to execute or to refuse.
struct Queued {
    id: Option<String>,
    op: Option<String>,
    params: Result<Option<Box<RawValue>>, Failure>,
}

struct Run {
    id: String,
    op: String,
    until: SimTime,
    /// Core and instructions left, for STEP.
    count: Option<(CoreRef, u64)>,
    /// A slice has run, so the simulation has changed.
    advanced: bool,
}

type Body = Result<Box<RawValue>, Failure>;

const MAX_ID: usize = 128;

fn body<T: Serialize>(v: T) -> Body {
    to_raw_value(&v).map_err(|e| Failure::new(ErrorCode::Internal, e.to_string()))
}

fn encode(id: Option<&str>, result: Body, max: usize) -> String {
    let line = |result: Body| {
        let (result, error) = match result {
            Ok(r) => (Some(r), None),
            Err(e) => (None, Some(e)),
        };
        serde_json::to_string(&Reply {
            v: VERSION,
            id,
            ok: error.is_none(),
            result,
            error,
        })
        .unwrap_or_default()
    };
    let out = line(result);
    if out.len() <= max {
        return out;
    }
    line(Err(Failure::new(
        ErrorCode::TooLarge,
        format!("the reply has {} bytes, the limit is {max}", out.len()),
    )))
}

/// The error line for a client that is refused because another one is connected.
pub fn busy_line() -> String {
    let e = Failure::new(ErrorCode::Busy, "another client controls the simulation");
    encode(None, Err(e), usize::MAX)
}

/// The protocol state of one connection.
///
/// Requests run one at a time in the order received. Only PAUSE overtakes others.
/// A long run is cut into slices of virtual time, so slices never depend on the host clock.
///
/// Purpose: Execute requests without knowing the transport.
/// Reference: Req: SIL-022, SIL-025, SIL-026, SIL-027, COMM-003, COMM-004, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Session {
    options: Rc<Options>,
    queue: VecDeque<Queued>,
    run: Option<Run>,
    replies: VecDeque<String>,
    greeted: bool,
    kept: BTreeMap<String, Vec<u8>>,
    edge_cursor: u64,
    previous: Option<Disconnect>,
    /// Kept because listing them needs a full `describe`.
    cores: Cores,
}

impl Session {
    /// `previous` is what the last connection left behind, for the HELLO reply.
    pub fn new(options: Rc<Options>, previous: Option<Disconnect>) -> Self {
        Session {
            options,
            queue: VecDeque::new(),
            run: None,
            replies: VecDeque::new(),
            greeted: false,
            kept: BTreeMap::new(),
            edge_cursor: 0,
            previous,
            cores: None,
        }
    }
    /// False when the transport has to stop reading (SIL-022).
    pub fn accepts_input(&self) -> bool {
        self.queue.len() < self.options.max_queue.max(1)
    }
    /// True while `poll` has work to do.
    pub fn busy(&self) -> bool {
        self.run.is_some() || !self.queue.is_empty() || !self.replies.is_empty()
    }
    /// True while a run is in progress.
    pub fn running(&self) -> bool {
        self.run.is_some()
    }

    /// Queues one input line.
    pub fn push(&mut self, line: Line) -> Result<(), QueueFull> {
        if !self.accepts_input() {
            return Err(QueueFull);
        }
        self.queue.push_back(match line {
            Line::Text(bytes) => parse(&bytes),
            Line::TooLong => Queued {
                id: None,
                op: None,
                params: Err(Failure::new(
                    ErrorCode::TooLarge,
                    format!("a request is limited to {} bytes", self.options.max_line),
                )),
            },
        });
        Ok(())
    }

    /// Does one piece of work: one request, or one slice of a run. Returns a reply line,
    /// without terminator, when one is ready.
    pub fn poll(&mut self, target: &mut dyn Target) -> Option<String> {
        if self.replies.is_empty() {
            if self.run.is_some() {
                self.slice(target);
            } else if let Some(q) = self.queue.pop_front() {
                self.start(q, target);
            }
        }
        self.replies.pop_front()
    }

    /// Executes one line to its end and returns all replies.
    pub fn request(&mut self, target: &mut dyn Target, line: &str) -> Vec<String> {
        let line = if line.len() > self.options.max_line {
            Line::TooLong
        } else {
            Line::Text(line.as_bytes().to_vec())
        };
        let mut out = vec![];
        let mut line = Some(line);
        while line.is_some() || self.busy() {
            if self.accepts_input()
                && let Some(l) = line.take()
            {
                let _ = self.push(l);
            }
            out.extend(self.poll(target));
        }
        out
    }

    /// Ends the session after the connection was lost. An unfinished run stays where its
    /// last slice ended.
    ///
    /// Reference: Req: COMM-003, SAFE-009, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn disconnect(self, target: &mut dyn Target, partial_line: bool) -> Disconnect {
        let sim = target.sim();
        Disconnect {
            time: sim.as_ref().map_or(Dec(0), |s| s.now().into()),
            interrupted: self.run.map(|r| Outstanding {
                id: Some(r.id),
                op: Some(r.op),
            }),
            discarded: self
                .queue
                .into_iter()
                .map(|q| Outstanding { id: q.id, op: q.op })
                .collect(),
            partial_line,
            edges_unread: sim.is_some_and(|s| !s.edges(self.edge_cursor, 1).edges.is_empty()),
            edge_cursor: Dec(self.edge_cursor),
        }
    }

    fn reply(&mut self, id: Option<&str>, result: Body) {
        self.replies
            .push_back(encode(id, result, self.options.max_reply));
    }

    fn start(&mut self, q: Queued, target: &mut dyn Target) {
        let op = q.op.unwrap_or_default();
        let request = q.params.and_then(|p| {
            let request = Request::parse(&op, p.as_deref())?;
            if !self.greeted && !matches!(request, Request::Hello(_)) {
                return Err(Failure::new(
                    ErrorCode::HelloRequired,
                    "the first request is HELLO",
                ));
            }
            Ok(request)
        });
        let done = request.and_then(|r| self.execute(r, target));
        match done {
            Ok(Outcome::Reply(b)) => self.reply(q.id.as_deref(), Ok(b)),
            Err(e) => self.reply(q.id.as_deref(), Err(e)),
            Ok(Outcome::Run { until, count }) => {
                self.run = Some(Run {
                    id: q.id.unwrap_or_default(),
                    op,
                    until,
                    count,
                    advanced: false,
                });
            }
        }
    }

    /// Advances the active run by one slice, or ends it for a waiting PAUSE.
    fn slice(&mut self, target: &mut dyn Target) {
        let Some(mut run) = self.run.take() else {
            return;
        };
        let Some(sim) = target.sim() else {
            self.reply(Some(&run.id), Err(unconfigured()));
            return;
        };
        let pause = self
            .queue
            .iter()
            .position(|q| {
                matches!((q.op.as_deref(), &q.params), (Some("PAUSE"), Ok(p))
                    if Request::parse("PAUSE", p.as_deref()).is_ok())
            })
            .and_then(|i| self.queue.remove(i));
        let step = if pause.is_some() {
            Ok(Some(StopReason::PauseRequested))
        } else {
            advance(&mut run, sim, &self.options)
        };
        let result = match step {
            Ok(None) => {
                run.advanced = true;
                self.run = Some(run);
                return;
            }
            Ok(Some(stop)) => run_result(sim, &stop, &mut self.cores),
            Err(mut e) => {
                e.time = run.advanced.then(|| sim.now().into());
                Err(e)
            }
        };
        let now = sim.now().into();
        self.reply(Some(&run.id), result);
        if let Some(q) = pause {
            let result = body(ops::PauseResult {
                time: now,
                interrupted: true,
            });
            self.reply(q.id.as_deref(), result);
        }
    }

    fn execute(&mut self, request: Request, target: &mut dyn Target) -> Result<Outcome, Failure> {
        use Request as R;
        let request = match request {
            R::Hello(p) => return self.hello(p).map(Outcome::Reply),
            R::Configure(p) => {
                target.configure(p.config.into())?;
                self.edge_cursor = 0;
                self.kept.clear();
                self.cores = None;
                let time = target.sim().map_or(Dec(0), |s| s.now().into());
                return body(ops::Done { time }).map(Outcome::Reply);
            }
            R::Limits(_) => {
                return body(ops::LimitsResult {
                    server: self.limits(),
                    simulation: target.sim().map(|s| (&s.config().limits).into()),
                })
                .map(Outcome::Reply);
            }
            other => other,
        };
        let sim = target.sim().ok_or_else(unconfigured)?;
        let o = &self.options;
        let result = match request {
            R::Hello(_) | R::Configure(_) | R::Limits(_) => Err(unconfigured()),
            R::Step(p) => return step(sim, p, &mut self.cores),
            R::RunUntil(p) => {
                let until = match (p.until, p.duration) {
                    (Some(t), None) => t.time(),
                    (None, Some(d)) => sim
                        .now()
                        .after(d.0)
                        .map_err(|e| Failure::params(e.to_string()))?,
                    _ => return Err(Failure::params("give either 'until' or 'for'")),
                };
                runnable(sim)?;
                not_past(sim, Some(until))?;
                return Ok(Outcome::Run { until, count: None });
            }
            R::Pause(_) => {
                return body(ops::PauseResult {
                    time: sim.now().into(),
                    interrupted: false,
                })
                .map(Outcome::Reply);
            }
            R::Describe(_) => body(describe(sim)),
            R::Ready(_) => body(ops::ReadyResult {
                time: sim.now().into(),
                state: sim.state().into(),
                stop: sim.stop_reason().map(Into::into),
                qualifying: sim.qualifying(),
                reproducible: o.live_interfaces.is_empty(),
                pending_events: sim.pending_events().into(),
                instructions: counts(sim, &mut self.cores)?,
                resets: sim.resets().iter().map(Into::into).collect(),
                memory_cell_faults: sim.cell_faults().iter().map(Into::into).collect(),
                core_faults: sim.core_faults().iter().map(Into::into).collect(),
                lockstep: sim.lockstep().iter().map(Into::into).collect(),
            }),
            R::Load(p) => load(sim, p, o),
            R::Reset(p) => {
                sim.reset(p.device.as_deref())?;
                done(sim)
            }
            R::Connect(p) => {
                named("net", &p.net)?;
                if p.endpoints.is_empty() {
                    return Err(Failure::params("no endpoints"));
                }
                sim.connect(&p.net, &p.endpoints)?;
                done(sim)
            }
            R::Disconnect(p) => {
                sim.disconnect(&p.endpoint)?;
                done(sim)
            }
            R::Drive(p) => drive(sim, &p.source, &p.endpoint, p.drive, p.at),
            R::Release(p) => drive(sim, &p.source, &p.endpoint, Drive::Released {}, p.at),
            R::Wave(p) => wave(sim, p, o),
            R::Fault(p) => {
                named("name", &p.name)?;
                let at = p.at.map(Dec::time);
                not_past(sim, at)?;
                let fault = p.fault.spec()?;
                match &fault {
                    Some(c::FaultSpec::Short { a, b }) => {
                        sim.observe(a)?;
                        sim.observe(b)?;
                    }
                    Some(
                        c::FaultSpec::Disconnect { endpoint }
                        | c::FaultSpec::StuckHigh { endpoint }
                        | c::FaultSpec::StuckLow { endpoint },
                    ) => {
                        sim.observe(endpoint)?;
                    }
                    // The simulator checks the place before it takes the fault.
                    Some(c::FaultSpec::MemoryCell { .. } | c::FaultSpec::Core { .. }) | None => {}
                }
                sim.fault(&p.name, fault, at)?;
                done(sim)
            }
            R::Observe(p) => {
                batch("endpoints", p.endpoints.len(), o.max_batch)?;
                let observations = p
                    .endpoints
                    .iter()
                    .map(|e| Ok(Observed::new(e, sim.observe(e)?)))
                    .collect::<Result<_, Failure>>()?;
                body(ops::ObserveResult {
                    time: sim.now().into(),
                    observations,
                })
            }
            R::Capture(p) => {
                batch("endpoints", p.endpoints.len(), o.max_batch)?;
                let channels = sim.capture(&p.endpoints)?;
                body(ops::CaptureResult {
                    time: sim.now().into(),
                    channels: p
                        .endpoints
                        .into_iter()
                        .zip(channels)
                        .map(|(endpoint, channel)| ops::Channel { endpoint, channel })
                        .collect(),
                })
            }
            R::EdgeBatch(p) => {
                let max = asked(p.max, o.max_batch)?;
                let r = edges(sim, &p, max)?;
                self.edge_cursor = r.next.0;
                body(r)
            }
            R::CanSend(p) => {
                let at = p.at.map(Dec::time);
                not_past(sim, at)?;
                let frame = CanFrame {
                    time: at.unwrap_or(sim.now()).into(),
                    id: p.id,
                    extended: p.extended,
                    remote: p.remote,
                    fd: p.fd,
                    brs: p.brs,
                    esi: p.esi,
                    data: p.data,
                    source: "external".into(),
                };
                sim.can_send(&p.network, frame.checked()?)?;
                done(sim)
            }
            R::CanReceive(p) => {
                let max = asked(p.max, o.max_batch)?;
                let batch = sim.can_frames(&p.network, p.cursor.0, max)?;
                body(ops::CanResult {
                    frames: batch.frames.into_iter().map(Into::into).collect(),
                    next: Dec(batch.next),
                    lost: Dec(batch.lost),
                })
            }
            R::Snapshot(p) => {
                if let Some(name) = &p.keep {
                    named("keep", name)?;
                    if !self.kept.contains_key(name) && self.kept.len() >= o.max_kept_snapshots {
                        return Err(Failure::limit(
                            "kept snapshots",
                            self.kept.len() + 1,
                            o.max_kept_snapshots,
                        ));
                    }
                }
                let bytes = sim.snapshot()?;
                let size = bytes.len().into();
                let data = match &p.keep {
                    Some(name) => {
                        self.kept.insert(name.clone(), bytes);
                        None
                    }
                    None => Some(Base64(bytes)),
                };
                body(ops::SnapshotResult {
                    time: sim.now().into(),
                    size,
                    data,
                    kept: p.keep,
                })
            }
            R::Restore(p) => {
                match (&p.data, &p.kept) {
                    (Some(d), None) => sim.restore(&d.0)?,
                    (None, Some(name)) => {
                        let bytes = self.kept.get(name).ok_or_else(|| {
                            Failure::new(
                                ErrorCode::UnknownName,
                                format!("no kept snapshot '{name}'"),
                            )
                        })?;
                        sim.restore(bytes)?;
                    }
                    _ => return Err(Failure::params("give either 'data' or 'kept'")),
                }
                done(sim)
            }
            R::Coverage(p) => {
                let all = sim.coverage();
                let wants = |c| p.categories.contains(&c);
                body(ops::CoverageResult {
                    instructions: wants(ops::Category::Instructions).then(|| {
                        all.instructions
                            .into_iter()
                            .map(|(instruction, n)| InstructionCount {
                                instruction,
                                count: Dec(n),
                            })
                            .collect()
                    }),
                    registers: wants(ops::Category::Registers).then(|| {
                        all.registers
                            .into_iter()
                            .map(|(peripheral, offset, r, w)| RegisterCount {
                                peripheral,
                                offset,
                                reads: Dec(r),
                                writes: Dec(w),
                            })
                            .collect()
                    }),
                })
            }
            R::TraceSelect(p) => {
                sim.set_trace(c::TraceSelect {
                    instructions: p.instructions,
                    registers: p.registers,
                    interrupts: p.interrupts,
                });
                done(sim)
            }
            R::Trace(p) => {
                let batch = sim.trace(p.cursor.0, asked(p.max, o.max_batch)?);
                body(ops::TraceResult {
                    events: batch
                        .events
                        .into_iter()
                        .map(|e| TraceEvent {
                            seq: Dec(e.seq),
                            time: e.time.into(),
                            source: e.source,
                            text: e.text,
                        })
                        .collect(),
                    next: Dec(batch.next),
                    lost: Dec(batch.lost),
                })
            }
        };
        result.map(Outcome::Reply)
    }

    fn hello(&mut self, p: ops::Hello) -> Body {
        if !p.versions.contains(&VERSION) {
            return Err(Failure::new(
                ErrorCode::UnsupportedVersion,
                format!("this server speaks version {VERSION}"),
            ));
        }
        self.greeted = true;
        body(ops::HelloResult {
            version: VERSION,
            versions: vec![VERSION],
            server: self.options.server.clone(),
            operations: operations(),
            limits: self.limits(),
            load_file: self.options.loader.is_some(),
            live_interfaces: self.options.live_interfaces.clone(),
            previous: self.previous.clone(),
        })
    }

    fn limits(&self) -> ops::ServerLimits {
        let o = &self.options;
        ops::ServerLimits {
            max_line: o.max_line.into(),
            max_reply: o.max_reply.into(),
            max_queue: o.max_queue.into(),
            max_batch: o.max_batch.into(),
            max_points: o.max_points.into(),
            max_kept_snapshots: o.max_kept_snapshots.into(),
            slice_time: Dec(o.slice_time),
            slice_instructions: Dec(o.slice_instructions),
        }
    }
}

enum Outcome {
    Reply(Box<RawValue>),
    Run {
        until: SimTime,
        count: Option<(CoreRef, u64)>,
    },
}

fn parse(bytes: &[u8]) -> Queued {
    let refuse = |id, code, message: String| Queued {
        id,
        op: None,
        params: Err(Failure::new(code, message)),
    };
    let text = match std::str::from_utf8(bytes) {
        Ok(t) => t,
        Err(e) => return refuse(None, ErrorCode::Malformed, e.to_string()),
    };
    let e = match serde_json::from_str::<Envelope>(text) {
        // serde would also take an array of the members in order.
        Ok(_) if !text.trim_start().starts_with('{') => {
            return refuse(None, ErrorCode::InvalidRequest, "not an object".into());
        }
        Ok(e) => e,
        Err(e) => {
            let value = serde_json::from_str::<serde_json::Value>(text);
            let code = match value {
                Ok(_) => ErrorCode::InvalidRequest,
                Err(_) => ErrorCode::Malformed,
            };
            let id = value
                .ok()
                .and_then(|v| v.get("id")?.as_str().map(str::to_owned))
                .filter(|id| id.len() <= MAX_ID);
            return refuse(id, code, e.to_string());
        }
    };
    if e.id.is_empty() || e.id.len() > MAX_ID {
        return refuse(
            None,
            ErrorCode::InvalidRequest,
            format!("'id' has 1 to {MAX_ID} bytes"),
        );
    }
    if e.v != VERSION {
        return refuse(
            Some(e.id),
            ErrorCode::UnsupportedVersion,
            format!("this server speaks version {VERSION}"),
        );
    }
    Queued {
        id: Some(e.id),
        op: Some(e.op),
        params: Ok(e.params),
    }
}

/// Runs one slice. `None` means that the run goes on.
///
/// Rationale: Slices end at fixed distances in virtual time and instruction count, so the
/// same request is cut in the same places on every host.
/// Assumptions: `SimControl` gives the same result for one run and for the same run in parts.
fn advance(
    run: &mut Run,
    sim: &mut dyn SimControl,
    o: &Options,
) -> Result<Option<StopReason>, Failure> {
    let slice_end = SimTime(sim.now().0.saturating_add(o.slice_time.max(1)));
    let end = run.until.min(slice_end);
    let Some((core, left)) = &mut run.count else {
        let stop = sim.run_until(end)?;
        return Ok(after_slice(sim, stop, end, run.until));
    };
    let chunk = (*left).min(o.slice_instructions.max(1));
    let before = sim.retired(core)?;
    let stop = sim.run_instructions(core, chunk, end)?;
    let after = sim.retired(core)?;
    // The count restarts if the guest resets its device in this slice.
    let retired = after.checked_sub(before).unwrap_or(after);
    let finished = match stop {
        // Fewer instructions than asked: the run is over.
        StopReason::InstructionLimit if after >= before && retired < chunk => {
            return Ok(Some(stop));
        }
        StopReason::InstructionLimit => {
            *left -= chunk;
            *left == 0
        }
        stop => match after_slice(sim, stop, end, run.until) {
            None => {
                *left = left.saturating_sub(retired);
                *left == 0
            }
            some => return Ok(some),
        },
    };
    Ok(finished.then(|| StopReason::StepDone { core: core.clone() }))
}

/// The reason to end a run after a slice to `end`, or `None` to go on to `until`.
///
/// Reaching a time before `until` is a limit of the simulation. It must not look like a
/// completed run (SAFE-009).
fn after_slice(
    sim: &dyn SimControl,
    stop: StopReason,
    end: SimTime,
    until: SimTime,
) -> Option<StopReason> {
    let now = sim.now();
    if stop != StopReason::TimeReached || now >= until {
        return Some(stop);
    }
    if now >= end && runnable(sim).is_ok() {
        return None;
    }
    Some(StopReason::ResourceLimit {
        message: format!("the simulation stopped at {now}, before {until}"),
    })
}

fn unconfigured() -> Failure {
    Failure::new(ErrorCode::InvalidState, "no device is configured")
}

fn runnable(sim: &dyn SimControl) -> Result<(), Failure> {
    match sim.state() {
        SimState::Ready | SimState::Paused | SimState::Halted => Ok(()),
        state => Err(c::ControlError::State {
            state,
            operation: "a run".into(),
        }
        .into()),
    }
}

fn not_past(sim: &dyn SimControl, at: Option<SimTime>) -> Result<(), Failure> {
    match at {
        Some(t) if t < sim.now() => Err(Failure::new(
            ErrorCode::TimeInPast,
            format!("{t} is before the current time, {}", sim.now()),
        )),
        _ => Ok(()),
    }
}

fn named(what: &str, name: &str) -> Result<(), Failure> {
    if name.is_empty() {
        return Err(Failure::params(format!("'{what}' is empty")));
    }
    Ok(())
}

fn batch(what: &str, n: usize, max: usize) -> Result<(), Failure> {
    if n > max {
        return Err(Failure::limit(what, n, max));
    }
    Ok(())
}

fn asked(max: Option<Dec>, limit: usize) -> Result<usize, Failure> {
    let n = max.map_or(limit, Dec::size);
    if n == 0 {
        return Err(Failure::params("'max' is zero"));
    }
    batch("max", n, limit)?;
    Ok(n)
}

fn done(sim: &dyn SimControl) -> Body {
    body(ops::Done {
        time: sim.now().into(),
    })
}

fn operations() -> Vec<String> {
    OPERATIONS.iter().map(|s| s.to_string()).collect()
}

type Cores = Option<Vec<CoreRef>>;

fn counts(sim: &dyn SimControl, cores: &mut Cores) -> Result<Vec<CoreCount>, Failure> {
    cores
        .get_or_insert_with(|| sim.describe().cores.into_iter().map(|c| c.0).collect())
        .iter()
        .map(|core| {
            Ok(CoreCount {
                retired: Dec(sim.retired(core)?),
                device: core.device.clone(),
                core: core.core,
            })
        })
        .collect()
}

fn run_result(sim: &dyn SimControl, stop: &StopReason, cores: &mut Cores) -> Body {
    body(ops::RunResult {
        time: sim.now().into(),
        state: sim.state().into(),
        stop: stop.into(),
        instructions: counts(sim, cores)?,
    })
}

fn step(sim: &mut dyn SimControl, p: ops::Step, cores: &mut Cores) -> Result<Outcome, Failure> {
    let core = CoreRef {
        device: p.device,
        core: p.core,
    };
    sim.retired(&core)?;
    let until = p.until.map(Dec::time);
    not_past(sim, until)?;
    let count = p.count.map_or(1, |c| c.0);
    if count == 0 {
        return Err(Failure::params("'count' is zero"));
    }
    runnable(sim)?;
    if count == 1 && until.is_none() {
        let stop = sim.step(&core)?;
        return run_result(sim, &stop, cores).map(Outcome::Reply);
    }
    Ok(Outcome::Run {
        until: until.unwrap_or(SimTime::MAX),
        count: Some((core, count)),
    })
}

fn drive(
    sim: &mut dyn SimControl,
    source: &str,
    endpoint: &str,
    drive: Drive,
    at: Option<Dec>,
) -> Body {
    named("source", source)?;
    let at = at.map(Dec::time);
    not_past(sim, at)?;
    sim.drive(source, endpoint, drive.into(), at)?;
    done(sim)
}

/// Schedules a waveform. Every point is checked before the first one is scheduled.
///
/// Reference: Req: SIL-012, SIL-026, plans/20261230_215228_e200-sim-parallel-build.md
fn wave(sim: &mut dyn SimControl, p: ops::Wave, o: &Options) -> Body {
    named("source", &p.source)?;
    let points: usize = p.tracks.iter().map(|t| t.points.len()).sum();
    if points == 0 {
        return Err(Failure::params("no points"));
    }
    batch("points", points, o.max_points)?;
    let room = sim
        .config()
        .limits
        .queued_events
        .saturating_sub(sim.pending_events());
    batch("queued events", points, room)?;
    let known = sim.describe().endpoints;
    let drivable: BTreeMap<&str, &c::EndpointInfo> =
        known.iter().map(|e| (e.name.as_str(), e)).collect();
    let mut seen = std::collections::BTreeSet::new();
    for t in &p.tracks {
        let name = &t.endpoint;
        match drivable.get(name.as_str()) {
            None => {
                return Err(c::ControlError::UnknownName { name: name.clone() }.into());
            }
            Some(e) if !e.drivable => {
                return Err(Failure::params(format!("{name}: {}", e.detail)));
            }
            Some(_) => {}
        }
        if !seen.insert(name) {
            return Err(Failure::params(format!("{name} has two tracks")));
        }
        if !t.points.is_sorted_by(|a, b| a.at < b.at) {
            return Err(Failure::params(format!(
                "{name}: the times of the points do not increase"
            )));
        }
        not_past(sim, t.points.first().map(|w| w.at.time()))?;
    }
    let mut committed = 0;
    for t in &p.tracks {
        for w in &t.points {
            let at = Some(w.at.time());
            if let Err(e) = sim.drive(&p.source, &t.endpoint, w.drive.into(), at) {
                let mut f = Failure::from(e);
                f.committed = (committed > 0).then_some(Dec(committed));
                return Err(f);
            }
            committed += 1;
        }
    }
    done(sim)
}

/// Loads firmware. Only before the first run after power-on or RESET, because a later load
/// would change the memory of a running guest (SAFE-001).
fn load(sim: &mut dyn SimControl, p: ops::Load, o: &Options) -> Body {
    if !matches!(sim.state(), SimState::Unconfigured | SimState::Ready) {
        return Err(c::ControlError::State {
            state: sim.state(),
            operation: "LOAD".into(),
        }
        .into());
    }
    let image = match (p.image, p.file) {
        (Some(w), None) => c::Image {
            entry: w.entry,
            sha256: match w.sha256 {
                None => [0; 32],
                Some(h) => {
                    h.0.try_into()
                        .map_err(|_| Failure::params("'sha256' has 64 digits"))?
                }
            },
            segments: w
                .segments
                .into_iter()
                .map(|s| c::Segment {
                    address: s.address,
                    data: s.data.0,
                    zero_fill: s.zero_fill,
                })
                .collect(),
        },
        (None, Some(f)) => {
            let Some(loader) = &o.loader else {
                return Err(Failure::new(
                    ErrorCode::Unavailable,
                    "this server reads no firmware files, send 'image'",
                ));
            };
            loader(&f.0).map_err(Failure::params)?
        }
        _ => return Err(Failure::params("give either 'image' or 'file'")),
    };
    let mut total = 0u64;
    for s in &image.segments {
        let len = s.data.len() as u64 + u64::from(s.zero_fill);
        total = total.saturating_add(len);
        if u64::from(s.address) + len > 1 << 32 {
            return Err(Failure::params(format!(
                "the segment at {:#010x} leaves the 32-bit address space",
                s.address
            )));
        }
    }
    let max = sim.config().limits.guest_memory;
    if total > max {
        return Err(Failure::new(
            ErrorCode::LimitExceeded,
            format!("the image has {total} bytes, the limit is {max}"),
        ));
    }
    let boot = match p.boot {
        Boot::BootHeader => c::BootMode::BootHeader,
        Boot::Entry => c::BootMode::Entry,
    };
    sim.load(&p.device, &image, boot)?;
    done(sim)
}

/// Reads edges of a window. `next` never passes an edge that was not returned or skipped.
///
/// Reference: Req: SIL-011, SIL-024, plans/20261230_215228_e200-sim-parallel-build.md
fn edges(sim: &dyn SimControl, p: &ops::EdgeQuery, max: usize) -> Result<ops::EdgeResult, Failure> {
    let mut out = ops::EdgeResult {
        edges: vec![],
        next: p.cursor,
        lost: Dec(0),
        more: false,
    };
    let channels = sim.channels();
    loop {
        // One extra edge tells whether more are ready.
        let batch = sim.edges(out.next.0, max.saturating_add(1));
        let read = batch.edges.len();
        if batch.lost > 0 {
            // Move past the gap now, so that it is counted once.
            out.lost.0 = out.lost.0.saturating_add(batch.lost);
            out.next = Dec(batch.edges.first().map_or(batch.next, |e| e.seq));
        }
        for e in batch.edges {
            if p.to.is_some_and(|t| e.time.0 > t.0) {
                return Ok(out);
            }
            if out.edges.len() == max {
                out.more = true;
                return Ok(out);
            }
            out.next = Dec(e.seq.saturating_add(1));
            if p.from.is_some_and(|t| e.time.0 < t.0) {
                continue;
            }
            let endpoint = usize::try_from(e.channel)
                .ok()
                .and_then(|i| channels.get(i))
                .ok_or_else(|| Failure::new(ErrorCode::Internal, "edge without a channel"))?;
            out.edges.push(Edge {
                seq: Dec(e.seq),
                time: e.time.into(),
                endpoint: endpoint.clone(),
                state: e.logic.into(),
                microvolts: e.microvolts.map(SDec),
                contention: e.contention,
            });
        }
        if read <= max {
            return Ok(out);
        }
    }
}

fn describe(sim: &dyn SimControl) -> ops::DescribeResult {
    let d = sim.describe();
    ops::DescribeResult {
        config: sim.config().into(),
        cores: d
            .cores
            .into_iter()
            .map(|(r, model)| Core {
                device: r.device,
                core: r.core,
                model,
            })
            .collect(),
        endpoints: d
            .endpoints
            .into_iter()
            .map(|e| Endpoint {
                name: e.name,
                pad: e.pad,
                net: e.net,
                drivable: e.drivable,
                detail: e.detail,
            })
            .collect(),
        nets: d.nets,
        can_networks: d.can_networks,
        capabilities: d
            .capabilities
            .into_iter()
            .map(|(feature, status, note)| Capability {
                feature,
                status,
                note,
            })
            .collect(),
        operations: operations(),
    }
}
