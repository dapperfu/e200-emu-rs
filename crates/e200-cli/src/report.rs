//! What a run leaves behind: a few lines for people, or JSON for scripts.

use crate::execute::End;
use crate::exit::{Exit, Outcome};
use crate::firmware::{pretty, sha256};
use crate::select::Default;
use e200_debug::Firmware;
use serde_json::{Value, json};
use sim_mcu::control::{Fidelity, Flaw, Register, SimControl, StopReason};
use sim_protocol::wire;
use std::fmt::Write;

pub struct Run<'a> {
    pub command: &'static str,
    pub path: &'a str,
    pub firmware: &'a Firmware,
    pub boot: &'static str,
    pub defaults: Vec<Default>,
    /// Facts about the simulated machine beyond the configuration.
    pub machine: Value,
    pub limitation: Option<&'static str>,
    pub debugger: bool,
    pub live: Vec<String>,
    pub json: bool,
}

fn explain(reason: &StopReason) -> String {
    match reason {
        StopReason::TimeReached => "the requested time was reached".into(),
        StopReason::InstructionLimit => "the requested instruction count was reached".into(),
        StopReason::Breakpoint { pc, .. } => format!("breakpoint at 0x{pc:08x}"),
        StopReason::Watchpoint { address, .. } => format!("watchpoint at 0x{address:08x}"),
        StopReason::StepDone { .. } => "a step was done".into(),
        StopReason::PauseRequested => "a pause was requested".into(),
        StopReason::Unsupported { message } => format!("unsupported: {message}"),
        StopReason::ResourceLimit { message } => format!("limit: {message}"),
        StopReason::Internal { message } => format!("simulator fault: {message}"),
    }
}

impl Run<'_> {
    /// Purpose: Say what ran, how it ended and what the result is worth.
    /// Constraints: No date and no host data, so equal runs give equal reports.
    /// Reference: Req: CLI-007, MODE-005, MODE-013, CFG-008, FILE-005, SAFE-008, SAFE-009, SAFE-010, SAFE-011, SNAP-011, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn finish(self, sim: &dyn SimControl, end: &End) -> Outcome {
        let (outcome, reason, exit) = match end {
            End::Reached(r) => ("completed", explain(r), Exit::Success),
            End::Stopped(r) => ("stopped", explain(r), Exit::Simulation),
            End::Killed => (
                "stopped",
                "the debugger ended the run".into(),
                Exit::Simulation,
            ),
            End::Debugged => (
                "debugged",
                "the debugging session is over".into(),
                Exit::Success,
            ),
        };
        let text = if self.json {
            pretty(&self.json(sim, end, outcome, &reason))
        } else {
            self.lines(sim, outcome, &reason)
        };
        Outcome {
            text,
            exit,
            note: (exit != Exit::Success).then_some(reason),
        }
    }

    fn lines(&self, sim: &dyn SimControl, outcome: &str, reason: &str) -> String {
        let mut out = format!("{outcome}: {reason}\ntime {} ps\n", sim.now().0);
        for r in sim.resets() {
            let (n, first) = (r.count, r.first.0);
            let _ = writeln!(
                out,
                "{} {} resets: {n}, first at {first} ps, by {}",
                r.device, r.kind, r.cause
            );
        }
        for f in sim.cell_faults() {
            let _ = writeln!(out, "{f}");
        }
        for f in sim.core_faults() {
            let _ = writeln!(out, "{f}");
        }
        for l in sim.lockstep() {
            let _ = writeln!(out, "{l}");
        }
        for (core, profile) in sim.describe().cores {
            let _ = write!(out, "{}.{} {profile}", core.device, core.core);
            if let Ok(n) = sim.retired(&core) {
                let _ = write!(out, ", {n} instructions");
            }
            if let Ok(pc) = sim.read_register(&core, Register::Pc) {
                let name = self.firmware.describe(pc as u32);
                let name = name.map_or(String::new(), |n| format!(" <{n}>"));
                let _ = write!(out, ", pc 0x{pc:08x}{name}");
            }
            out.push('\n');
        }
        for flaw in sim.flaws() {
            let _ = writeln!(out, "not evidence: {flaw}");
        }
        if !self.live.is_empty() {
            let _ = writeln!(
                out,
                "not repeatable: live interface {}",
                self.live.join(", ")
            );
        }
        out
    }

    fn limits(&self, sim: &dyn SimControl) -> Vec<String> {
        let timing = match sim.config().fidelity {
            Fidelity::Functional => {
                "Functional timing is nominal. Times say nothing about hardware."
            }
            _ => "Timing comes from manuals and was not compared with hardware.",
        };
        let mut out = vec![
            "This is a simulation. It does not show equivalence to hardware or tool qualification.",
            timing,
            "A pad function that is present from reset does not count as used, also when it has \
             no model.",
        ];
        out.extend(self.limitation);
        if sim.describe().capabilities.iter().any(|c| c.1 != "modeled") {
            out.push("Some parts are not modeled completely. See capabilities.");
        }
        if !sim.config().strict {
            out.push("The run was not strict.");
        }
        if !self.live.is_empty() {
            out.push("A live interface took part, so the run cannot be repeated.");
        }
        let mut out: Vec<String> = out.into_iter().map(String::from).collect();
        let flaws = sim.flaws().into_iter();
        out.extend(flaws.map(|flaw| format!("The run is no evidence: {flaw}.")));
        out
    }

    fn json(&self, sim: &dyn SimControl, end: &End, outcome: &str, reason: &str) -> Value {
        let core = |(core, profile): &(_, String)| {
            let pc = sim.read_register(core, Register::Pc).ok().map(|v| v as u32);
            json!({
                "device": core.device,
                "core": core.core,
                "profile": profile,
                "retired": sim.retired(core).ok().map(|n| n.to_string()),
                "pc": pc,
                "symbol": pc.and_then(|pc| self.firmware.describe(pc)),
            })
        };
        let stop = match end {
            End::Reached(r) | End::Stopped(r) => json!(wire::Stop::from(r)),
            End::Killed | End::Debugged => json!({"reason": "debugger"}),
        };
        let default = |(name, value): &Default| json!({"setting": name, "value": value});
        let capability = |(feature, status, note): &(String, String, String)| json!({"feature": feature, "status": status, "note": note});
        let coverage = sim.coverage();
        let form = |(id, n): &(String, u64)| json!({"form": id, "count": n.to_string()});
        let register = |(name, offset, reads, writes): &(String, u32, u64, u64)| {
            json!({
                "peripheral": name,
                "offset": offset,
                "reads": reads.to_string(),
                "writes": writes.to_string(),
            })
        };
        // Null means that nothing was recorded, which is not the same as no coverage.
        let recorded = !coverage.instructions.is_empty() || !coverage.registers.is_empty();
        let coverage = recorded.then(|| {
            json!({
                "instructions": coverage.instructions.iter().map(form).collect::<Vec<_>>(),
                "registers": coverage.registers.iter().map(register).collect::<Vec<_>>(),
            })
        });
        let mut report = json!({
            "format": "e200-sim-run",
            "schema": 1,
            "simulator": "e200-sim",
            "simulator_version": env!("CARGO_PKG_VERSION"),
            "command": self.command,
            "outcome": outcome,
            "message": reason,
            "stop": stop,
            "state": wire::State::from(sim.state()),
            "time_ps": sim.now().0.to_string(),
            "cores": sim.describe().cores.iter().map(core).collect::<Vec<_>>(),
            "firmware": {
                "path": self.path,
                "sha256": sha256(self.firmware),
                "entry": self.firmware.image.entry,
                "boot": self.boot,
            },
            "configuration": wire::Config::from(sim.config()),
            "machine": self.machine,
            "defaults": self.defaults.iter().map(default).collect::<Vec<_>>(),
            "debugger": self.debugger,
            "qualifying": sim.qualifying(),
            "resets": sim.resets().iter().map(wire::ResetCount::from).collect::<Vec<_>>(),
            "live_interfaces": self.live,
            // A part without a model answers in the same way each time.
            "reproducible": self.live.is_empty() && !sim.flaws().contains(&Flaw::GuestChanged),
            "limitations": self.limits(sim),
            "coverage": coverage,
            "capabilities": sim.describe().capabilities.iter().map(capability).collect::<Vec<_>>(),
        });
        let cells: Vec<_> = sim
            .cell_faults()
            .iter()
            .map(wire::CellFault::from)
            .collect();
        if !cells.is_empty() {
            report["memory_cell_faults"] = json!(cells);
        }
        let faults = sim.core_faults();
        if !faults.is_empty() {
            let faults: Vec<_> = faults.iter().map(wire::CoreFault::from).collect();
            report["core_faults"] = json!(faults);
        }
        let states = sim.lockstep();
        if !states.is_empty() {
            let states: Vec<_> = states.iter().map(wire::Lockstep::from).collect();
            report["lockstep"] = json!(states);
        }
        report
    }
}
