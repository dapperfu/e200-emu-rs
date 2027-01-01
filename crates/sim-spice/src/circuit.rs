//! What the elements of the netlist mean on the board.

use crate::netlist::{Netlist, Waveform};
use std::collections::BTreeMap;

const DEVKIT_MPC5744P: &str = include_str!("../../../definitions/spice/devkit-mpc5744p-rev-e1.cir");

const SUPPLY: f64 = 3.3;
const POT_OHMS: f64 = 5000.0;
/// Estimate: what is left at the end of the travel. SPICE has no resistor of 0 ohm.
const POT_END_OHMS: f64 = 1.0;
/// C57, at the wiper.
const WIPER_FARAD: f64 = 0.1e-6;
/// The nodes that C57 holds, up to the sampling capacitor of the ADC.
const WIPER_NODES: [&str; 4] = ["WIPER", "PE12", "MUX", "SAMPLE"];
/// Time constants until a turn has settled. The rest is less than a tenth of an ADC count.
const SETTLED: f64 = 12.0;
/// Solver steps in one time constant. A step moves the voltage by at most 2 % of the turn.
const STEPS: f64 = 50.0;

/// Ohm above and below the wiper.
fn parts(position: f64) -> (f64, f64) {
    let part = |share: f64| (POT_OHMS * share).max(POT_END_OHMS);
    (part(1.0 - position), part(position))
}

/// What the MCU does at a pad.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PadState {
    /// Output driver. `full` is the drive strength MSCR[SRC] bit 0.
    Driven {
        high: bool,
        full: bool,
    },
    /// Only the pull inside the pad.
    Pulled {
        high: bool,
    },
    Released,
}

impl PadState {
    /// Purpose: Replace the pad with a voltage in series with a resistance.
    /// Rationale: Drivers are estimated from the slowest edges into 200 pF, 12 and 30 ns, over
    /// 2.2 C. A pull carries 10 to 80 uA over the whole supply, and 45 uA stand for it.
    /// Constraints: A released pad may leak 2.5 uA. It is taken as open.
    /// Reference: MPC5744P Data Sheet Rev. 6.1, Tables 20 and 39
    /// Reference: Req: BOARD-017, plans/20261231_181420_spice-board-circuit.md
    fn source(self) -> (f64, f64) {
        let volts = |high| if high { SUPPLY } else { 0.0 };
        match self {
            PadState::Driven { high, full: true } => (volts(high), 27.0),
            PadState::Driven { high, full: false } => (volts(high), 68.0),
            PadState::Pulled { high } => (volts(high), SUPPLY / 45e-6),
            PadState::Released => (SUPPLY, 1e9),
        }
    }
}

/// The circuit of one board.
///
/// Reference: Req: BOARD-016, plans/20261231_181420_spice-board-circuit.md
#[derive(Clone, Debug)]
pub struct Circuit {
    netlist: Netlist,
    reference: f64,
    /// Results by pad states. An LED that is dimmed goes through few states very often.
    solved: BTreeMap<Vec<PadState>, Vec<f64>>,
}

impl Circuit {
    /// `reference` is the voltage that J19 selects, 3.3 or 5.
    pub fn devkit_mpc5744p(reference: f64) -> Result<Self, String> {
        let mut c = Circuit {
            netlist: Netlist::new(DEVKIT_MPC5744P)?,
            reference,
            solved: BTreeMap::new(),
        };
        c.netlist.set("VAREF", reference)?;
        // MPC5744P Data Sheet Rev. 6.1, Table 27.
        c.netlist
            .set("RSW1", if reference > 4.0 { 300.0 } else { 875.0 })?;
        c.turn(0.5)?;
        Ok(c)
    }

    pub fn netlist(&self) -> &Netlist {
        &self.netlist
    }

    pub fn reference(&self) -> f64 {
        self.reference
    }

    /// The LEDs by their names on the board, in the order of [`Circuit::currents`].
    pub fn leds(&self) -> Vec<String> {
        self.netlist.names("V_")
    }

    /// Purpose: Set the pads and return the current of each LED in ampere.
    /// Rationale: The circuit is taken as settled. An edge of a pad lasts 50 ns at most, and
    /// the light follows within 0.15 us by the estimate of [`crate::Edge`].
    pub fn currents(&mut self, pads: &[(String, PadState)]) -> Result<Vec<f64>, String> {
        for (pad, state) in pads {
            let (volts, ohms) = state.source();
            self.netlist.set(&format!("V{pad}"), volts)?;
            self.netlist.set(&format!("R{pad}"), ohms)?;
        }
        let key: Vec<PadState> = pads.iter().map(|(_, s)| *s).collect();
        if let Some(found) = self.solved.get(&key) {
            return Ok(found.clone());
        }
        let point = self.netlist.operating_point()?;
        let current = |led: String| {
            let name = format!("v_{}#branch", led.to_lowercase());
            let found = point.get(&name).copied();
            found.ok_or_else(|| format!("the solver gave no {name}"))
        };
        let currents: Vec<f64> =
            (self.leds().into_iter().map(current)).collect::<Result<_, _>>()?;
        self.solved.insert(key, currents.clone());
        Ok(currents)
    }

    /// Turns the knob: 0 is at ground, 1 at the reference.
    pub fn turn(&mut self, position: f64) -> Result<(), String> {
        if !(0.0..=1.0).contains(&position) {
            return Err(format!("the knob turns from 0 to 1, not to {position}"));
        }
        let (top, bottom) = parts(position);
        self.netlist.set("RTOP_RV1", top)?;
        self.netlist.set("RBOT_RV1", bottom)
    }

    /// The settled voltage at the ADC pad.
    pub fn pin(&self) -> Result<f64, String> {
        let point = self.netlist.operating_point()?;
        let pin = point.get("v(pe12)").copied();
        pin.ok_or_else(|| "the solver gave no voltage at PE12".into())
    }

    /// The voltage at the ADC pad from `from` volts to its settled value, after [`Circuit::turn`]
    /// to `position`.
    pub fn settle(&self, from: f64, position: f64) -> Result<Waveform, String> {
        let (top, bottom) = parts(position);
        let tau = WIPER_FARAD * top * bottom / (top + bottom);
        let start = WIPER_NODES.map(|n| (n, from));
        let (step, stop) = (tau / STEPS, tau * SETTLED);
        let mut wave = self.netlist.transient(&start, step, stop, "PE12")?;
        wave.push((stop * (1.0 + 1.0 / STEPS), self.pin()?));
        Ok(wave)
    }
}
