use super::{GdbStub, Refusal};
use sim_mcu::control::{CoreFault, CoreFaultMode, CoreSide, FaultSpec, Observation, SimControl};
use std::fmt::Write as _;

const HELP: &str = "\
time          virtual time and pending events
state         state, reason of the last stop and retired instructions
reset [all]   power-on reset of this device, or of all devices
pads [text]   level of every endpoint whose name contains the text
inject CORE TARGET MASK [MODE]
              put wrong bits into core 'main' or 'checker', as a hardware fault.
              TARGET is a register such as r3, or address, write_data or
              read_data of the next access. MODE is flip (default), stuck_high
              or stuck_low
inject clear  end the faults that stick
lockstep      state of the checker core, and what became of the faults
help          this list
After a reset, GDB needs 'maintenance flush register-cache'.
";

fn level(o: &Observation) -> String {
    let mut s = format!("{:?}", o.logic);
    // Writing to a String cannot fail.
    if let Some(v) = o.microvolts {
        let _ = write!(s, "  {v} uV");
    }
    if let Some(d) = o.pad_drive {
        let _ = write!(s, "  pad {d:?}");
    }
    if o.contention {
        s.push_str("  contention");
    }
    s
}

/// Faults of this debugger have names that start so.
const INJECTED: &str = "gdb ";

fn core_fault(words: &[&str]) -> Result<CoreFault, String> {
    let [core, target, mask, mode @ ..] = words else {
        return Err("use 'monitor inject CORE TARGET MASK [MODE]'".into());
    };
    let digits = mask.strip_prefix("0x").map(|h| u64::from_str_radix(h, 16));
    Ok(CoreFault {
        side: match *core {
            "main" => CoreSide::Main,
            "checker" => CoreSide::Checker,
            _ => return Err(format!("no core '{core}', only main and checker")),
        },
        target: target.parse()?,
        mask: digits
            .unwrap_or_else(|| mask.parse())
            .map_err(|_| format!("'{mask}' is no mask"))?,
        mode: match mode {
            [] | ["flip"] => CoreFaultMode::Flip,
            ["stuck_high"] => CoreFaultMode::StuckHigh,
            ["stuck_low"] => CoreFaultMode::StuckLow,
            _ => return Err("the mode is flip, stuck_high or stuck_low".into()),
        },
        after: None,
    })
}

impl GdbStub {
    /// Purpose: Put a fault into a core, or end the faults that stick.
    /// Constraints: This is no write of guest state, so a strict run allows it. A refusal is text
    /// for the console, as GDB shows only a number for an error.
    /// Reference: Req: DBG-006, SAFE-012, plans/20261231_155226_lockstep-and-fault-injection.md
    fn inject(&self, sim: &mut dyn SimControl, words: &[&str]) -> Result<String, String> {
        let known = sim.core_faults();
        if words == ["clear"] {
            for f in known.iter().filter(|f| f.name.starts_with(INJECTED)) {
                sim.fault(&f.name, None, None).map_err(|e| e.to_string())?;
            }
            return Ok("no fault sticks any more".into());
        }
        let fault = core_fault(words)?;
        let name = format!("{INJECTED}{}", known.len() + 1);
        let device = self.device.clone();
        let spec = FaultSpec::Core { device, fault };
        sim.fault(&name, Some(spec), None)
            .map_err(|e| e.to_string())?;
        Ok(format!("injected as '{name}'"))
    }

    /// Runs a `monitor` command and returns the text for the console.
    pub(super) fn monitor(
        &mut self,
        sim: &mut dyn SimControl,
        line: &str,
    ) -> Result<String, Refusal> {
        let words: Vec<_> = line.split_whitespace().collect();
        let mut out = String::new();
        match words.as_slice() {
            [] | ["help"] => out.push_str(HELP),
            ["time"] => {
                let (now, events) = (sim.now().0, sim.pending_events());
                let _ = writeln!(out, "{now} ps, {events} events pending");
            }
            ["state"] => {
                let _ = writeln!(out, "{:?}", sim.state());
                if let Some(r) = sim.stop_reason() {
                    let _ = writeln!(out, "last stop: {r:?}");
                }
                for (i, t) in self.threads.iter().enumerate() {
                    let _ = match sim.retired(&t.core) {
                        Ok(n) => writeln!(out, "{}: {n} instructions", self.title(i)),
                        Err(e) => writeln!(out, "{}: {e}", self.title(i)),
                    };
                }
                if !sim.qualifying() {
                    out.push_str("guest state was changed, so this run is no evidence\n");
                }
            }
            ["reset"] => self.reset(sim, false).map(|()| out.push_str("reset\n"))?,
            ["reset", "all"] => self
                .reset(sim, true)
                .map(|()| out.push_str("reset of all devices\n"))?,
            ["inject", rest @ ..] => {
                let text = self.inject(sim, rest).unwrap_or_else(|e| e);
                let _ = writeln!(out, "{text}");
            }
            ["lockstep"] => {
                let states = sim.lockstep();
                match states.iter().find(|l| l.device == self.device) {
                    Some(l) => writeln!(out, "{l}"),
                    None => writeln!(out, "{}: the checker core is not simulated", self.device),
                }
                .ok();
                for f in sim.core_faults() {
                    let _ = writeln!(out, "{f}");
                }
            }
            ["pads"] | ["pads", _] => {
                let filter = words.get(1).copied().unwrap_or("");
                for e in sim.describe().endpoints {
                    if !e.name.contains(filter) {
                        continue;
                    }
                    let _ = match sim.observe(&e.name) {
                        Ok(o) => writeln!(out, "{:24} {}", e.name, level(&o)),
                        Err(e2) => writeln!(out, "{:24} {e2}", e.name),
                    };
                }
                if out.is_empty() {
                    out.push_str("no endpoint has this name\n");
                }
            }
            _ => {
                let _ = writeln!(out, "unknown command '{line}'. Try 'monitor help'.");
            }
        }
        Ok(out)
    }
}
