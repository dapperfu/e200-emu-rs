//! An LED while its pad changes, over some hundred nanoseconds.
//!
//! Purpose: Show what happens between the settled values that [`crate::Plant`] uses.
//! Reference: Req: BOARD-016, plans/20261231_200943_spice-writeup.md

use crate::netlist::Waves;

pub const NETLIST: &str = include_str!("../../../definitions/spice/led-edge-mpc5744p-rev-e1.cir");

/// k T / q at 27 C, in volt.
const THERMAL: f64 = 0.025_865;

/// One LED over time, in seconds, volts and amperes.
#[derive(Clone, Debug)]
pub struct Edge {
    pub times: Vec<f64>,
    pub pad: Vec<f64>,
    pub cathode: Vec<f64>,
    /// Through the wire. It also charges the capacitance of the LED.
    pub wire: Vec<f64>,
    /// Through the junction, which gives the light.
    pub junction: Vec<f64>,
}

impl Edge {
    /// `led` is a name in the netlist, such as `LED_RED`, and `pad` the pad it is at.
    pub fn of(waves: &Waves, led: &str, pad: &str) -> Result<Self, String> {
        let (series, saturation) = (parameter(led, "RS=")?, parameter(led, "IS=")?);
        let emission = parameter(led, "N=")? * THERMAL;
        let color = led.trim_start_matches("LED_").to_lowercase();
        let get = |name: String| waves.values(&name);
        let anode = get(format!("v(a_{color})"))?;
        let cathode = get(format!("v(k_{color})"))?;
        let wire = get(format!("v_{}#branch", led.to_lowercase()))?;
        let all = anode.iter().zip(&cathode).zip(&wire);
        let junction = all.map(|((a, k), i)| {
            let volts = a - k - i * series;
            saturation * ((volts / emission).exp() - 1.0)
        });
        Ok(Edge {
            junction: junction.collect(),
            times: waves.times.clone(),
            pad: get(format!("v({})", pad.to_lowercase()))?,
            cathode,
            wire,
        })
    }

    /// The first time from `from` on at which the junction current passes `amps`.
    pub fn crosses(&self, from: f64, amps: f64) -> Option<f64> {
        let points: Vec<(f64, f64)> = (self.times.iter().copied())
            .zip(self.junction.iter().copied())
            .filter(|(t, _)| *t >= from)
            .collect();
        points.windows(2).find_map(|w| {
            let ((t0, a), (t1, b)) = (w[0], w[1]);
            let inside = (a < amps) != (b < amps);
            inside.then(|| t0 + (t1 - t0) * (amps - a) / (b - a))
        })
    }
}

/// A parameter of the diode model of `led`.
fn parameter(led: &str, name: &str) -> Result<f64, String> {
    let start = format!(".MODEL {led} D(");
    let line = NETLIST.lines().find_map(|l| l.strip_prefix(&start));
    let mut words = line
        .into_iter()
        .flat_map(|l| l.trim_end_matches(')').split(' '));
    let value = words.find_map(|w| w.strip_prefix(name)?.parse().ok());
    value.ok_or_else(|| format!("the diode {led} has no {name}"))
}
