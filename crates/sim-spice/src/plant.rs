//! Couples the circuit to a running simulation.

use crate::circuit::{Circuit, PadState};
use sim_board::definition::{Active, Endpoint};
use sim_kernel::SimTime;
use sim_mcu::control::{CoreRef, SimControl, StopReason};
use sim_nets::{Drive, Logic, Strength};
use std::collections::VecDeque;

/// The longest run between two looks at the configuration of the pads: 1 ms.
const SLICE: u64 = 1_000_000_000;
/// MPC5744P Reference Manual Rev. 6, 16.2.11: SIUL2_MSCR0. SRC is in bits 29 and 28.
const MSCR: u32 = 0xFFFC_0240;
const FULL_DRIVE: u32 = 1 << 28;
const SOURCE: &str = "spice";

/// One value of the circuit that holds from `time` on: ampere for an LED, volt for `RV1`.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub time: SimTime,
    pub part: String,
    /// `None` while the pad has no defined level.
    pub value: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LedCurrent {
    pub led: String,
    /// Ampere at this moment. `None` while a pad has no defined level.
    pub now: Option<f64>,
    /// Ampere on average over the time in which it was defined. `None` without such a time.
    pub average: Option<f64>,
}

struct Lamp {
    name: String,
    pad: String,
    mscr: u32,
    channel: u32,
    /// `None` when the net has no defined level, or something outside of the MCU drives it.
    state: Option<PadState>,
    pulled: bool,
    full: bool,
    /// The MCU has released the pad, and something else gives it a level.
    outside: bool,
    amps: Option<f64>,
    /// Ampere times picoseconds, and the picoseconds.
    charge: f64,
    known: f64,
}

impl Lamp {
    fn state(&self, logic: Logic) -> Option<PadState> {
        let high = match logic {
            Logic::HighZ => return Some(PadState::Released),
            Logic::Unknown => return None,
            _ if self.outside => return None,
            Logic::Low => false,
            Logic::High => true,
        };
        Some(if self.pulled {
            PadState::Pulled { high }
        } else {
            let full = self.full;
            PadState::Driven { high, full }
        })
    }
}

/// Purpose: Let the firmware see the potentiometer through its circuit, and measure the LEDs.
/// Rationale: It uses only [`SimControl`], as any front end does. The voltage goes to the board
/// part `RV1`, so the ADC samples it at the time and in the way it always does.
/// Assumptions: An LED does not change what the MCU reads back at its pad. At 5 mA the pad moves by
/// 0.35 V, and a low level reaches to 1.1 V.
/// Constraints: Whether a pad is pulled or driven, and its drive strength, are read once for each
/// slice of 1 ms and count for the whole slice. The levels have their exact times.
/// Reference: Req: BOARD-010, BOARD-016, plans/20261231_181420_spice-board-circuit.md
pub struct Plant {
    circuit: Circuit,
    device: String,
    lamps: Vec<Lamp>,
    cursor: u64,
    /// The end of what the averages cover.
    time: SimTime,
    knob: f64,
    volts: f64,
    /// Voltages at the ADC pad that are still to come.
    wave: VecDeque<(SimTime, f64)>,
    samples: Option<Vec<Sample>>,
}

impl Plant {
    /// `record` keeps every change for [`Plant::samples`].
    pub fn new(sim: &mut dyn SimControl, device: &str, record: bool) -> Result<Self, String> {
        let config = sim.config().devices.iter().find(|d| d.name == device);
        let config = config.ok_or_else(|| format!("there is no device {device}"))?;
        let name = config.board.as_deref().unwrap_or("none");
        if name != "DEVKIT-MPC5744P-rev-E1" {
            return Err(format!("there is no circuit for the board {name}"));
        }
        if !config.environment.is_empty() {
            return Err("the circuit takes the ADC reference from J19 only".into());
        }
        let five = |(name, pins): &(String, Vec<String>)| name == "J19" && *pins == ["2-3"];
        let reference = if config.jumpers.iter().any(five) {
            5.0
        } else {
            3.3
        };
        let board = sim_board::board(name).map_err(|e| e.to_string())?;
        let circuit = Circuit::devkit_mpc5744p(reference)?;
        let mut lamps = vec![];
        for led in circuit.leds() {
            let part = board.file.led.iter().find(|l| l.name == led);
            let part = part.filter(|l| l.active == Active::Low);
            let part =
                part.ok_or_else(|| format!("the board has no LED {led} that is low active"))?;
            let Ok(Endpoint::Pad(pad)) = board.resolve(&part.pad) else {
                return Err(format!("the board has no pad {}", part.pad));
            };
            let endpoint = format!("{device}.{led}");
            let channel = sim.capture(&[endpoint]).map_err(|e| e.to_string())?[0];
            lamps.push(Lamp {
                name: led,
                pad: part.pad.clone(),
                mscr: MSCR + 4 * u32::from(pad.mscr),
                channel,
                state: None,
                pulled: false,
                full: false,
                outside: false,
                amps: None,
                charge: 0.0,
                known: 0.0,
            });
        }
        let volts = circuit.pin()?;
        let mut plant = Plant {
            circuit,
            device: device.into(),
            lamps,
            cursor: 0,
            time: sim.now(),
            knob: 0.5,
            volts,
            wave: VecDeque::new(),
            samples: record.then(Vec::new),
        };
        while !plant.edges(sim)?.is_empty() {}
        plant.apply(sim, volts)?;
        plant.look(sim)?;
        for lamp in &mut plant.lamps {
            let seen = sim.observe(&format!("{device}.{}", lamp.name));
            lamp.state = lamp.state(seen.map_err(|e| e.to_string())?.logic);
        }
        plant.solve(sim.now())?;
        Ok(plant)
    }

    pub fn circuit(&self) -> &Circuit {
        &self.circuit
    }
    /// Position of the knob, from 0 at ground to 1 at the reference.
    pub fn knob(&self) -> f64 {
        self.knob
    }
    /// The voltage at the ADC pad now.
    pub fn volts(&self) -> f64 {
        self.volts
    }
    pub fn samples(&self) -> &[Sample] {
        self.samples.as_deref().unwrap_or_default()
    }
    pub fn leds(&self) -> Vec<LedCurrent> {
        let lamps = self.lamps.iter().map(|l| LedCurrent {
            led: l.name.clone(),
            now: l.amps,
            average: (l.known > 0.0).then(|| l.charge / l.known),
        });
        lamps.collect()
    }

    /// Purpose: Jump to another position now. The capacitor makes the voltage follow.
    /// Constraints: A turn before the last one has settled starts from the voltage at that moment.
    pub fn turn(&mut self, sim: &dyn SimControl, position: f64) -> Result<(), String> {
        self.circuit.turn(position)?;
        self.knob = position;
        self.wave.clear();
        for (seconds, volts) in self.circuit.settle(self.volts, position)? {
            let at = sim.now().after((seconds * 1e12).round() as u64);
            self.wave.push_back((at.map_err(|e| e.to_string())?, volts));
        }
        Ok(())
    }

    /// Runs like [`SimControl::run_until`], together with the circuit.
    pub fn run_until(
        &mut self,
        sim: &mut dyn SimControl,
        until: SimTime,
    ) -> Result<StopReason, String> {
        loop {
            let mut due = None;
            while self.wave.front().is_some_and(|(t, _)| *t <= sim.now()) {
                due = self.wave.pop_front();
            }
            if let Some((_, volts)) = due {
                self.apply(sim, volts)?;
            }
            let slice = SimTime(sim.now().0.saturating_add(SLICE));
            let wave = self.wave.front().map_or(SimTime::MAX, |(t, _)| *t);
            let next = until.min(slice).min(wave);
            let stop = sim.run_until(next).map_err(|e| e.to_string())?;
            self.follow(sim)?;
            if stop != StopReason::TimeReached || sim.now() >= until {
                return Ok(stop);
            }
        }
    }

    fn apply(&mut self, sim: &mut dyn SimControl, volts: f64) -> Result<(), String> {
        self.volts = volts;
        let drive = Drive::analog((volts * 1e6).round() as i64);
        let knob = format!("{}.RV1", self.device);
        sim.drive(SOURCE, &knob, drive, None)
            .map_err(|e| e.to_string())?;
        self.record(sim.now(), "RV1".into(), Some(volts));
        Ok(())
    }

    fn record(&mut self, time: SimTime, part: String, value: Option<f64>) {
        if let Some(samples) = &mut self.samples {
            samples.push(Sample { time, part, value });
        }
    }

    /// The next edges as time, lamp and level.
    fn edges(&mut self, sim: &dyn SimControl) -> Result<Vec<(SimTime, usize, Logic)>, String> {
        let mut found = vec![];
        loop {
            let batch = sim.edges(self.cursor, 4096);
            if batch.lost > 0 {
                return Err(format!(
                    "{} edges were dropped before they were read",
                    batch.lost
                ));
            }
            self.cursor = batch.next;
            if batch.edges.is_empty() {
                return Ok(found);
            }
            for e in batch.edges {
                let lamp = self.lamps.iter().position(|l| l.channel == e.channel);
                let logic = if e.contention {
                    Logic::Unknown
                } else {
                    e.logic
                };
                found.extend(lamp.map(|i| (e.time, i, logic)));
            }
        }
    }

    /// Reads how each LED pad is configured.
    fn look(&mut self, sim: &dyn SimControl) -> Result<(), String> {
        let core = CoreRef {
            device: self.device.clone(),
            core: 0,
        };
        for lamp in &mut self.lamps {
            let word = sim.read_memory(&core, lamp.mscr, 4);
            let word = word.map_err(|e| e.to_string())?;
            let word = word.iter().fold(0, |w, b| w << 8 | u32::from(*b));
            lamp.full = word & FULL_DRIVE != 0;
            let seen = sim.observe(&format!("{}.{}", self.device, lamp.name));
            let seen = seen.map_err(|e| e.to_string())?;
            let own = match seen.pad_drive {
                Some(Drive::Active { strength, .. }) => Some(strength),
                _ => None,
            };
            lamp.outside = own.is_none() && seen.logic.known().is_some();
            // A pad that is released now, such as an open drain, keeps what it had.
            lamp.pulled = own.map_or(lamp.pulled, |s| s == Strength::Weak);
        }
        Ok(())
    }

    /// Brings the currents and averages up to the present.
    fn follow(&mut self, sim: &dyn SimControl) -> Result<(), String> {
        self.look(sim)?;
        for (time, lamp, logic) in self.edges(sim)? {
            self.pass(time);
            self.lamps[lamp].state = self.lamps[lamp].state(logic);
            self.solve(time)?;
        }
        self.pass(sim.now());
        for lamp in &mut self.lamps {
            let logic = match lamp.state {
                Some(PadState::Driven { high, .. } | PadState::Pulled { high }) => {
                    Logic::from_bool(high)
                }
                _ => continue,
            };
            lamp.state = lamp.state(logic);
        }
        self.solve(sim.now())
    }

    fn pass(&mut self, time: SimTime) {
        let span = time.since(self.time).unwrap_or(0) as f64;
        for lamp in &mut self.lamps {
            if let Some(amps) = lamp.amps {
                lamp.charge += amps * span;
                lamp.known += span;
            }
        }
        self.time = time.max(self.time);
    }

    fn solve(&mut self, time: SimTime) -> Result<(), String> {
        // The LEDs share only the ideal supply, so an undefined pad does not touch the others.
        let pads = self.lamps.iter();
        let pads = pads.map(|l| (l.pad.clone(), l.state.unwrap_or(PadState::Released)));
        let currents = self.circuit.currents(&pads.collect::<Vec<_>>())?;
        for (i, amps) in currents.into_iter().enumerate() {
            let lamp = &mut self.lamps[i];
            let amps = lamp.state.map(|_| amps);
            if lamp.amps != amps {
                lamp.amps = amps;
                let name = lamp.name.clone();
                self.record(time, name, amps);
            }
        }
        Ok(())
    }
}
