use super::{GdbStub, Refusal};
use sim_mcu::control::{Observation, SimControl};
use std::fmt::Write as _;

const HELP: &str = "\
time          virtual time and pending events
state         state, reason of the last stop and retired instructions
reset [all]   power-on reset of this device, or of all devices
pads [text]   level of every endpoint whose name contains the text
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

impl GdbStub {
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
