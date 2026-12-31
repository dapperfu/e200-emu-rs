//! A SPICE netlist whose element values can be changed.

use spice_rs::runner::{run_netlist, run_netlist_tran_waveform};
use std::collections::HashMap;

const OPERATING_POINT: &str = ".OP";

/// The voltage of one node over time, in seconds and volts.
pub type Waveform = Vec<(f64, f64)>;

/// Purpose: Keep the circuit as the text that any SPICE program reads.
/// Constraints: The value of an element that is changed must be the last word of its line.
#[derive(Clone, Debug)]
pub struct Netlist {
    lines: Vec<String>,
}

impl Netlist {
    pub fn new(text: &str) -> Result<Self, String> {
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        if !lines.iter().any(|l| l == OPERATING_POINT) {
            return Err(format!("the netlist has no line {OPERATING_POINT}"));
        }
        Ok(Netlist { lines })
    }

    pub fn text(&self) -> String {
        self.lines.join("\n") + "\n"
    }

    fn element(&self, name: &str) -> Result<usize, String> {
        // The first line is the title.
        let mut lines = self.lines.iter().skip(1);
        let found = lines.position(|l| {
            let first = l.split_whitespace().next();
            first.is_some_and(|n| n.eq_ignore_ascii_case(name))
        });
        Ok(found.ok_or_else(|| format!("the netlist has no element {name}"))? + 1)
    }

    /// Names of the elements that start with `prefix`, without it.
    pub fn names(&self, prefix: &str) -> Vec<String> {
        let words = self.lines.iter().skip(1);
        let words = words.filter_map(|l| l.split_whitespace().next());
        let names = words.filter_map(|n| n.strip_prefix(prefix));
        names.map(str::to_owned).collect()
    }

    pub fn set(&mut self, name: &str, value: f64) -> Result<(), String> {
        let line = self.element(name)?;
        let line = &mut self.lines[line];
        let end = line.trim_end().rfind(char::is_whitespace);
        let end = end.ok_or_else(|| format!("{name} has no value"))?;
        line.truncate(end + 1);
        line.push_str(&format!("{value:E}"));
        Ok(())
    }

    /// Node voltages as `v(node)` and source currents as `source#branch`, in lower case.
    pub fn operating_point(&self) -> Result<HashMap<String, f64>, String> {
        Ok(run_netlist(&self.text())?.0)
    }

    /// Purpose: Follow one node from given start voltages to `stop`, both in seconds.
    /// Rationale: The solver applies start voltages only with UIC, and takes a node without one as
    /// 0 V. So the caller names every node that has a capacitor.
    pub fn transient(
        &self,
        start: &[(&str, f64)],
        step: f64,
        stop: f64,
        node: &str,
    ) -> Result<Waveform, String> {
        let start: String = start
            .iter()
            .map(|(n, v)| format!(" V({n})={v:E}"))
            .collect();
        let run = format!(".IC{start}\n.TRAN {step:E} {stop:E} UIC");
        let lines = self.lines.iter().map(|l| match l.as_str() {
            OPERATING_POINT => run.as_str(),
            l => l,
        });
        let text = lines.collect::<Vec<_>>().join("\n") + "\n";
        let (names, result) = run_netlist_tran_waveform(&text)?;
        let wanted = format!("v({})", node.to_lowercase());
        let i = names.iter().position(|n| *n == wanted);
        let i = i.ok_or_else(|| format!("the netlist has no node {node}"))?;
        let values = result.values.iter().map(|v| v[i]);
        Ok(result.times.iter().copied().zip(values).collect())
    }
}
