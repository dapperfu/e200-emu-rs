//! Runs a scenario against any simulation behind `SimControl`.

use crate::check::{Record, evaluate};
use crate::format::{Check, Scenario};
use crate::plan::{Action, Plan};
use crate::report::{
    Completion, Contention, CoreFaultResult, FaultyCell, Report, Resets, Verdict, result,
};
use sim_kernel::SimTime;
use sim_mcu::control::{
    Control, ControlError, EdgeBatch, Fidelity, Image, SimConfig, SimControl, StopReason,
    TraceSelect,
};
use sim_trace::{
    Channel, DeviceRecord, Evidence, FirmwareRecord, Point, State, Trace, Wave, hex, sha256,
};
use std::collections::BTreeMap;

/// Longest advance between two reads of the captured edges.
const CHUNK_PS: u64 = 100_000_000_000;
/// Most actions queued in the simulator at once, unless more share one time.
const CHUNK_ACTIONS: usize = 1024;
const BATCH: usize = 1 << 16;

/// Supplies the bytes of a file that a scenario names.
pub trait Resolver {
    fn read(&mut self, path: &str) -> Result<Vec<u8>, String>;
}

impl<F: FnMut(&str) -> Result<Vec<u8>, String>> Resolver for F {
    fn read(&mut self, path: &str) -> Result<Vec<u8>, String> {
        self(path)
    }
}

/// Builds the simulation that a scenario asks for.
pub trait Factory {
    /// The highest fidelity that is available for this configuration (MODE-011).
    fn fidelity(&self, config: &SimConfig) -> Fidelity;
    /// Turns a firmware file into a loadable image.
    fn image(&mut self, file: &[u8]) -> Result<Image, String>;
    fn build(&mut self, config: &SimConfig) -> Result<Box<dyn SimControl>, String>;
}

fn rank(f: Fidelity) -> u8 {
    match f {
        Fidelity::Functional => 0,
        Fidelity::InstructionTimed => 1,
        Fidelity::CycleAccurate => 2,
    }
}

/// Purpose: Read, check and run a scenario, and evaluate its assertions.
///
/// `name` stands for the scenario in the report when its text cannot be read. Every problem
/// ends up in the report, so a caller has one place to look.
///
/// Reference: Req: SCN-001, SCN-014, SCN-017, MODE-011, CFG-008, FILE-005, SAFE-005, SAFE-009, plans/20261230_215228_e200-sim-parallel-build.md
pub fn run(name: &str, text: &str, files: &mut dyn Resolver, factory: &mut dyn Factory) -> Report {
    let scenario = match Scenario::parse(text) {
        Ok(s) => s,
        Err(e) => return Report::invalid(name, None, &[e]),
    };
    let plan = match scenario.plan() {
        Ok(p) => p,
        Err(e) => return Report::invalid(name, Some(&scenario), &e),
    };
    match prepare(&plan, files, factory) {
        Ok((sim, firmware)) => finish(&plan, text, sim, firmware),
        Err(reason) => Report::refused(name, Some(&scenario), reason),
    }
}

type Prepared = (Box<dyn SimControl>, Vec<FirmwareRecord>);

fn prepare(
    plan: &Plan,
    files: &mut dyn Resolver,
    factory: &mut dyn Factory,
) -> Result<Prepared, String> {
    let (asked, available) = (plan.config.fidelity, factory.fidelity(&plan.config));
    if rank(asked) > rank(available) {
        return Err(format!(
            "the scenario asks for {asked:?} timing and only {available:?} is available"
        ));
    }
    let mut images = vec![];
    let mut records = vec![];
    for (device, file, boot) in &plan.firmware {
        let context = |e: String| format!("firmware {} of {device}: {e}", file.path);
        let bytes = files.read(&file.path).map_err(context)?;
        let digest = sha256(&bytes);
        let found = hex(&digest);
        if let Some(wanted) = &file.sha256
            && !wanted.eq_ignore_ascii_case(&found)
        {
            return Err(context(format!("SHA-256 is {found}, not {wanted}")));
        }
        let mut image = factory.image(&bytes).map_err(context)?;
        image.sha256 = digest;
        images.push((device, image, *boot));
        records.push(FirmwareRecord {
            device: device.clone(),
            path: file.path.clone(),
            sha256: found,
        });
    }
    let mut sim = factory.build(&plan.config)?;
    if sim.config() != &plan.config {
        return Err("the simulation was built with another configuration".into());
    }
    for (device, image, boot) in images {
        let loaded = sim.load(device, &image, boot);
        loaded.map_err(|e| format!("loading {device}: {e}"))?;
    }
    Ok((sim, records))
}

fn finish(
    plan: &Plan,
    text: &str,
    mut sim: Box<dyn SimControl>,
    firmware: Vec<FirmwareRecord>,
) -> Report {
    let mut recorder = Recorder::default();
    let stop = recorder.execute(plan, sim.as_mut());
    let lost = recorder.lost;
    let complete = matches!(stop, Ok(StopReason::TimeReached));
    let record = recorder.record(plan, sim.as_ref(), complete);
    let assertions: Vec<_> = plan
        .assertions
        .iter()
        .map(|a| {
            let outcome = evaluate(&a.kind, &record);
            result(&a.id, &a.requirements, &a.kind, outcome)
        })
        .collect();

    let (mut verdict, reason) = match stop {
        Ok(StopReason::TimeReached) => (Verdict::Pass, "the duration was reached".into()),
        Ok(StopReason::Unsupported { message }) => {
            (Verdict::Error, format!("unsupported: {message}"))
        }
        Ok(StopReason::Internal { message }) => {
            (Verdict::Error, format!("simulator fault: {message}"))
        }
        Ok(StopReason::ResourceLimit { message }) => {
            (Verdict::Inconclusive, format!("resource limit: {message}"))
        }
        Ok(other) => (
            Verdict::Inconclusive,
            format!("the run stopped early: {other:?}"),
        ),
        Err(message) => (Verdict::Error, message),
    };
    let mut reasons: Vec<String> = vec![reason];
    for flaw in sim.flaws() {
        verdict = verdict.max(Verdict::Inconclusive);
        reasons.push(format!("the run does not qualify: {flaw}"));
    }
    let mut overall = assertions
        .iter()
        .map(|a| a.verdict)
        .fold(verdict, Verdict::max);
    if assertions.is_empty() {
        overall = overall.max(Verdict::Inconclusive);
        reasons.push("the scenario has no assertion".into());
    }
    Report {
        format: "e200-sim-result",
        schema: 1,
        name: plan.name.clone(),
        verdict: overall,
        completion: Completion {
            verdict,
            reason: reasons.join(". "),
            end_time_ps: sim.now().0.to_string(),
        },
        assertions,
        contention: contention(&record.trace),
        lost_edges: lost.to_string(),
        resets: record.resets.iter().map(Resets::from).collect(),
        memory_cell_faults: record.cells.iter().map(FaultyCell::from).collect(),
        core_faults: (record.core_faults.iter())
            .map(CoreFaultResult::from)
            .collect(),
        evidence: Some(evidence(plan, text, firmware, sim.qualifying())),
        trace: record.trace,
    }
}

fn contention(trace: &Trace) -> Vec<Contention> {
    let mut out = vec![];
    for c in &trace.channels {
        let fights = |s: Option<State>| s.is_some_and(|s| s.contention);
        let mut before = false;
        let initial = (c.wave.start, c.wave.initial);
        let points = c.wave.points.iter().map(|p| (p.time, p.state));
        for (time, state) in std::iter::once(initial).chain(points) {
            if fights(state) && !before {
                out.push(Contention {
                    channel: c.name.clone(),
                    time_ps: time.0.to_string(),
                });
            }
            before = fights(state);
        }
    }
    out
}

fn evidence(plan: &Plan, text: &str, firmware: Vec<FirmwareRecord>, qualifying: bool) -> Evidence {
    let fidelity = plan.config.fidelity;
    let mut limitations = vec![
        "This is a simulation. It does not show equivalence to hardware or tool qualification."
            .into(),
        format!("{fidelity:?} timing is not measured against hardware."),
    ];
    limitations.push(
        "A pad function that is present from reset does not count as used, also when it has no model."
            .into(),
    );
    if !plan.config.strict {
        limitations.push("The run was not strict, so some registers may be unmodeled.".into());
    }
    Evidence {
        simulator: "e200-sim".into(),
        simulator_version: env!("CARGO_PKG_VERSION").into(),
        scenario: plan.name.clone(),
        scenario_sha256: hex(&sha256(text.as_bytes())),
        devices: plan
            .config
            .devices
            .iter()
            .map(|d| DeviceRecord {
                name: d.name.clone(),
                device: d.device.clone(),
                revision: d.revision.clone(),
                package: d.package.clone(),
                board: d.board.clone(),
            })
            .collect(),
        firmware,
        fidelity: format!("{fidelity:?}"),
        strict: plan.config.strict,
        qualifying,
        settings: plan.settings.clone(),
        limitations,
    }
}

/// Collects what the simulation shows while it runs.
#[derive(Default)]
struct Recorder {
    /// Simulator channel number of each captured endpoint.
    numbers: Vec<u32>,
    initial: Vec<State>,
    points: Vec<Vec<Point>>,
    start: SimTime,
    cursor: u64,
    last: SimTime,
    lost: u64,
    frames: BTreeMap<String, (u64, Vec<sim_mcu::control::CanFrame>)>,
}

impl Recorder {
    /// Drives the simulation through the plan. A refused call ends the run.
    fn execute(&mut self, plan: &Plan, sim: &mut dyn SimControl) -> Result<StopReason, String> {
        sim.set_trace(TraceSelect::default());
        for (net, endpoints) in &plan.nets {
            let joined = sim.connect(net, endpoints);
            joined.map_err(|e| format!("net {net}: {e}"))?;
        }
        self.start = sim.now();
        self.last = self.start;
        let captured = sim.capture(&plan.capture);
        self.numbers = captured.map_err(|e| format!("capture: {e}"))?;
        self.cursor = 0;
        for endpoint in &plan.capture {
            let seen = sim.observe(endpoint);
            let seen = seen.map_err(|e| format!("signal {endpoint}: {e}"))?;
            self.initial.push(State {
                logic: seen.logic,
                microvolts: seen.microvolts,
                contention: seen.contention,
            });
            self.points.push(vec![]);
        }
        for a in &plan.assertions {
            if let Check::CanFrames(c) = &a.kind {
                self.frames.insert(c.network.clone(), (0, vec![]));
            }
        }
        self.collect(sim).map_err(|e| e.to_string())?;

        let mut rest = plan.actions.as_slice();
        loop {
            let mut until = SimTime(sim.now().0.saturating_add(CHUNK_PS)).min(plan.duration);
            if let Some(a) = rest.get(CHUNK_ACTIONS) {
                until = until.min(a.at);
            }
            let (now, later) = rest.split_at(rest.partition_point(|a| a.at <= until));
            rest = later;
            for a in now {
                let done = act(sim, a.at, &a.action);
                done.map_err(|e| format!("stimulus at {}: {e}", crate::Time(a.at.0)))?;
            }
            let reason = sim.run_until(until).map_err(|e| e.to_string())?;
            self.collect(sim).map_err(|e| e.to_string())?;
            if reason != StopReason::TimeReached || until == plan.duration {
                return Ok(reason);
            }
        }
    }

    fn collect(&mut self, sim: &dyn SimControl) -> Control<()> {
        loop {
            let batch = sim.edges(self.cursor, BATCH);
            self.absorb(&batch);
            if batch.edges.is_empty() {
                break;
            }
        }
        for (network, (cursor, frames)) in &mut self.frames {
            loop {
                let batch = sim.can_frames(network, *cursor, BATCH)?;
                if batch.lost > 0 {
                    return Err(ControlError::Invalid {
                        message: format!("{} frames of {network} were lost", batch.lost),
                    });
                }
                *cursor = batch.next;
                if batch.frames.is_empty() {
                    break;
                }
                frames.extend(batch.frames);
            }
        }
        Ok(())
    }

    /// Purpose: Record new edges, and a gap in every channel where edges were lost.
    /// Reference: Req: SCN-014, plans/20261230_215228_e200-sim-parallel-build.md
    fn absorb(&mut self, batch: &EdgeBatch) {
        if batch.lost > 0 {
            // The lost changes may belong to any channel, from the last one that was read.
            self.lost += batch.lost;
            for points in &mut self.points {
                points.push(Point {
                    time: self.last,
                    seq: self.cursor,
                    state: None,
                });
            }
        }
        for e in &batch.edges {
            self.last = e.time;
            let point = Point {
                time: e.time,
                seq: e.seq,
                state: Some(State {
                    logic: e.logic,
                    microvolts: e.microvolts,
                    contention: e.contention,
                }),
            };
            // Two names of one node may share a channel.
            for (number, points) in self.numbers.iter().zip(&mut self.points) {
                if *number == e.channel {
                    points.push(point);
                }
            }
        }
        self.cursor = batch.next;
    }

    /// Closes the recording. After an early stop, events at the stop time may be missing, so
    /// that time does not count as observed.
    fn record(self, plan: &Plan, sim: &dyn SimControl, complete: bool) -> Record {
        let end = SimTime(sim.now().0.saturating_add(u64::from(complete)));
        let states = self.initial.into_iter().zip(self.points);
        let channel = |(name, (initial, points)): (&String, (State, Vec<Point>))| Channel {
            name: name.clone(),
            wave: Wave {
                start: self.start,
                end,
                initial: Some(initial),
                points,
            },
        };
        Record {
            trace: Trace {
                channels: plan.capture.iter().zip(states).map(channel).collect(),
            },
            frames: self.frames.into_iter().map(|(n, f)| (n, f.1)).collect(),
            end,
            resets: sim.resets().to_vec(),
            cells: sim.cell_faults().to_vec(),
            core_faults: sim.core_faults(),
            complete,
        }
    }
}

fn act(sim: &mut dyn SimControl, at: SimTime, action: &Action) -> Control<()> {
    match action {
        Action::Drive {
            source,
            endpoint,
            drive,
        } => sim.drive(source, endpoint, *drive, Some(at)),
        Action::Fault { name, fault } => sim.fault(name, fault.clone(), Some(at)),
        Action::Can { network, frame } => sim.can_send(network, frame.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_mcu::control::Edge;
    use sim_nets::Logic;

    fn edge(seq: u64, time: u64, channel: u32) -> Edge {
        Edge {
            seq,
            time: SimTime(time),
            channel,
            logic: Logic::High,
            microvolts: None,
            contention: false,
        }
    }

    #[test]
    fn lost_edges_leave_a_gap_in_every_channel() {
        let mut r = Recorder {
            numbers: vec![4, 7],
            points: vec![vec![], vec![]],
            ..Recorder::default()
        };
        r.absorb(&EdgeBatch {
            edges: vec![edge(0, 10, 4)],
            next: 1,
            lost: 0,
        });
        r.absorb(&EdgeBatch {
            edges: vec![edge(6, 50, 4)],
            next: 7,
            lost: 5,
        });
        let times = |i: usize| -> Vec<_> {
            let points = r.points[i].iter();
            points
                .map(|p| (p.time.0, p.seq, p.state.is_some()))
                .collect()
        };
        assert_eq!(times(0), [(10, 0, true), (10, 1, false), (50, 6, true)]);
        assert_eq!(times(1), [(10, 1, false)]);
        assert_eq!((r.lost, r.cursor), (5, 7));
    }

    #[test]
    fn names_that_share_a_channel_both_record_it() {
        let mut r = Recorder {
            numbers: vec![0, 0],
            points: vec![vec![], vec![]],
            ..Recorder::default()
        };
        r.absorb(&EdgeBatch {
            edges: vec![edge(0, 10, 0)],
            next: 1,
            lost: 0,
        });
        assert_eq!(r.points[0], r.points[1]);
        assert_eq!(r.points[0].len(), 1);
    }
}
