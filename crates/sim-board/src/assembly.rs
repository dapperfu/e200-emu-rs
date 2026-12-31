//! Builds a device with its package and board from the configuration of a simulation.
use crate::definition::{self as defs, Active, Board, Endpoint, Package, Pin, package};
use sim_mcu::control::{Control, ControlError, DeviceConfig, Fidelity, SimConfig};
use sim_mcu::definition::{self as silicon, DefinitionError, Device, PadKind as Kind};
use sim_mcu::{DEAD, Mcu, McuOptions, SignalKey, Surroundings, constant, port_signal};
use sim_nets::{Drive, Level, Logic, Rails, Strength, Thresholds};
use sim_pads::{
    DriverMode, InputDef, InputId, InputSelect, InputSource, OutputSource, PadBank, PadConfig,
    PadDef, PadElectrical, PadId, PadKind, Pull, SignalId, UnresolvedPolicy,
};
use sim_peripherals::Port;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// A device with everything around it that does not change during a run.
pub struct Unit {
    pub name: String,
    pub mcu: Mcu,
    pub board: Option<Board>,
    pub package: Option<Package>,
    /// Pad of each MSCR and the reverse.
    pub pads: BTreeMap<u16, PadId>,
    pub mscrs: BTreeMap<PadId, u16>,
    pub inputs: BTreeMap<u16, InputId>,
    pub imcrs: BTreeMap<InputId, u16>,
    /// Settings that disable an input by documentation, not by mistake.
    pub disabled: BTreeSet<(InputId, u8)>,
    /// GPIO outputs, which are low after reset, and all other outputs, which are off.
    pub signals: Vec<(SignalKey, Drive)>,
    /// Output functions without a model, by MSCR and SSS.
    pub undriven: BTreeMap<(u16, u8), String>,
    /// Pads that can put out a clock: MSCR, SSS and signal.
    pub clocks: BTreeMap<(u16, u8), SignalKey>,
    /// Jumpers set as the configuration asks.
    pub jumpers: BTreeSet<String>,
    /// Constant drives of board parts, by pad.
    pub parts: Vec<(String, u16, Drive)>,
    /// CAN controllers with the name of their network.
    pub can: Vec<(String, usize)>,
}

fn invalid<T>(message: impl Into<String>) -> Control<T> {
    Err(ControlError::Invalid {
        message: message.into(),
    })
}
fn definition(errors: Vec<DefinitionError>) -> ControlError {
    let list: Vec<String> = errors.iter().map(|e| e.to_string()).collect();
    ControlError::Invalid {
        message: list.join("; "),
    }
}

fn boards() -> Control<Vec<Board>> {
    let all = [
        defs::devkit_mpc5744p,
        defs::devkit_mpc5748g_rev_b,
        defs::devkit_mpc5748g_rev_d,
    ];
    all.iter().map(|load| load().map_err(definition)).collect()
}

/// Every name that [`board`] accepts, with its revision.
pub fn board_names() -> Control<Vec<String>> {
    Ok(boards()?.iter().map(Board::full_name).collect())
}

/// Purpose: Find a board by the name `<name>-rev-<revision>`, such as `DEVKIT-MPC5744P-rev-E1`.
/// Constraints: Case does not count. The bare name is enough only when the board has one
/// revision: no revision is ever chosen silently.
/// Reference: Req: BOARD-003, BOARD-004, plans/20261230_215228_e200-sim-parallel-build.md
pub fn board(name: &str) -> Control<Board> {
    let mut boards = boards()?;
    let names: Vec<String> = boards.iter().map(Board::full_name).collect();
    if let Some(i) = names.iter().position(|n| n.eq_ignore_ascii_case(name)) {
        return Ok(boards.swap_remove(i));
    }
    boards.retain(|b| b.file.name.eq_ignore_ascii_case(name));
    match boards.len() {
        0 => invalid(format!(
            "no board '{name}'. The boards are {}",
            names.join(", ")
        )),
        1 => Ok(boards.swap_remove(0)),
        _ => {
            let revisions: Vec<&str> = boards.iter().map(|b| b.file.revision.as_str()).collect();
            invalid(format!(
                "the board '{name}' has the revisions {}. Name one as {name}-rev-{}",
                revisions.join(" and "),
                revisions[0]
            ))
        }
    }
}

/// Input and output levels of the pads.
///
/// Assumptions: The references hold no MPC5744P data sheet, so its pads take the 3.3 V values of
/// the MPC5748G. The capability list says so.
/// Reference: MPC5748G Data Sheet Rev. 6, Table 15
/// Reference: Req: PAD-007, PAD-017, plans/20261230_215228_e200-sim-parallel-build.md
fn electrical(analog: bool) -> Option<PadElectrical> {
    Some(PadElectrical {
        thresholds: Thresholds::new(1_320_000, 1_881_000)?,
        hysteresis: Thresholds::new(1_155_000, 2_211_000)?,
        rails: Rails {
            low: 0,
            high: 3_300_000,
        },
        analog,
        filter: 0,
        input_delay: 0,
        output_delay: 0,
        unresolved: UnresolvedPolicy::Unknown,
        disabled_level: Logic::Unknown,
    })
}

fn reset_config(r: &silicon::PadReset) -> PadConfig {
    PadConfig {
        select: r.sss,
        invert: false,
        output_enable: r.obe,
        input_enable: r.ibe,
        mode: if r.ode {
            DriverMode::OpenDrain
        } else {
            DriverMode::PushPull
        },
        pull_enable: r.pull != silicon::Pull::None,
        pull: if r.pull == silicon::Pull::Up {
            Pull::Up
        } else {
            Pull::Down
        },
        hysteresis: r.hys,
        analog_enable: r.apc,
        safe_mode_output: r.smc,
        drive_strength: 0,
        slew: r.slew,
    }
}

impl Unit {
    /// Purpose: Check one device entry and build the device with its pads.
    /// Reference: Req: BOARD-001, BOARD-002, PAD-005, PAD-006, MODE-002, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn new(c: &DeviceConfig, sim: &SimConfig) -> Control<(Self, PadBank)> {
        if c.name.is_empty() || c.name.contains(['.', ':']) {
            return invalid(format!(
                "device name '{}' is empty or has a dot or colon",
                c.name
            ));
        }
        let board = c.board.as_deref().map(board).transpose()?;
        let (device, pack) = match (&board, &c.package) {
            (Some(b), p) => {
                if p.as_ref().is_some_and(|p| *p != b.file.package) {
                    return invalid(format!("the board has the package {}", b.file.package));
                }
                (b.device.clone(), Some(b.package.clone()))
            }
            (None, Some(p)) => match package(p) {
                Some(r) => {
                    let (d, p) = r.map_err(definition)?;
                    (d, Some(p))
                }
                None => {
                    return invalid(format!(
                        "no package '{p}'. The packages are {}",
                        defs::PACKAGES.join(", ")
                    ));
                }
            },
            (None, None) => {
                let d = match c.device.as_str() {
                    "MPC5744P" => silicon::mpc5744p(),
                    "MPC5748G" => silicon::mpc5748g(),
                    other => return invalid(format!("no device '{other}'")),
                };
                (d.map_err(definition)?, None)
            }
        };
        if c.device != device.name() {
            return invalid(format!(
                "'{}' is an {}, not an {}",
                c.name,
                device.name(),
                c.device
            ));
        }
        if !c.revision.is_empty() && c.revision != device.silicon.revision {
            return invalid(format!(
                "no revision '{}' of the {}. The definition is for '{}'",
                c.revision, c.device, device.silicon.revision
            ));
        }
        let device = Arc::new(device);
        let (env, jumpers) = surroundings(&device, board.as_ref(), pack.as_ref(), c)?;
        let options = McuOptions {
            env: env.clone(),
            fidelity: sim.fidelity,
            queue_limit: sim.limits.queued_events,
            allow_unmodeled: sim.allow_unmodeled.clone(),
        };
        let mcu = Mcu::new(device.clone(), options).map_err(|message| {
            if sim.fidelity == Fidelity::CycleAccurate {
                ControlError::Unsupported { message }
            } else {
                ControlError::Invalid { message }
            }
        })?;
        let mut unit = Unit {
            name: c.name.clone(),
            mcu,
            package: pack,
            pads: BTreeMap::new(),
            mscrs: BTreeMap::new(),
            inputs: BTreeMap::new(),
            imcrs: BTreeMap::new(),
            disabled: BTreeSet::new(),
            signals: vec![],
            undriven: BTreeMap::new(),
            clocks: BTreeMap::new(),
            jumpers,
            parts: vec![],
            can: vec![],
            board,
        };
        let bank = unit.pads(&device, sim.fidelity != Fidelity::Functional)?;
        // J19 of the DEVKIT-MPC5744P feeds the potentiometer and the reference together.
        let knob_uv = match device.name() {
            "MPC5744P" => env.adc_reference_uv,
            _ => 3_300_000,
        };
        unit.board_parts(&device, knob_uv);
        Ok((unit, bank))
    }

    fn pads(&mut self, device: &Device, delays: bool) -> Control<PadBank> {
        let fail = |e: sim_pads::PadError| ControlError::Invalid {
            message: format!("pads of {}: {e:?}", device.name()),
        };
        let layout = self.mcu.sys.layout.clone();
        let siul2 = device.silicon.peripheral.iter();
        let siul2 = siul2.clone().position(|p| p.model == "siul2").unwrap_or(0);
        let mut bank = PadBank::new(delays);
        let mut outputs = BTreeSet::new();
        for p in &device.pads.pad {
            let gpio = port_signal(siul2, Port(p.mscr));
            let bonded = (self.package.as_ref()).is_none_or(|k| k.pin_of_pad(&p.name).is_some());
            let source = |signal| OutputSource {
                signal: SignalId(signal),
                needs_enable: true,
            };
            let mut sources = BTreeMap::from([(0, source(gpio))]);
            for o in &p.out {
                let key = layout.output(device, &o.module, &o.signal);
                if key == DEAD {
                    let function = format!("{}.{}", o.module, o.signal);
                    self.undriven.insert((p.mscr, o.sss), function);
                } else if layout.pad_clocks.values().any(|k| *k == key) {
                    self.clocks.insert((p.mscr, o.sss), key);
                }
                outputs.insert(key);
                sources.insert(o.sss, source(key));
            }
            let Some(electrical) = electrical(!p.analog.is_empty()) else {
                return invalid("pad thresholds");
            };
            let id = bank
                .add_pad(PadDef {
                    name: p.name.clone(),
                    kind: match p.kind {
                        _ if !bonded => PadKind::Unbonded,
                        Kind::Io => PadKind::Drivable,
                        Kind::Input => PadKind::InputOnly,
                    },
                    electrical,
                    reset: reset_config(&p.reset),
                    sources,
                    fault_drive: false,
                })
                .map_err(fail)?;
            self.signals.push((gpio, Drive::strong(false)));
            self.pads.insert(p.mscr, id);
            self.mscrs.insert(id, p.mscr);
        }
        for i in &device.pads.input {
            let mut sources = BTreeMap::new();
            let mut disabled = vec![];
            for s in &i.select {
                let source = if let Some(pad) = &s.pad {
                    let pad = device.pad(pad).and_then(|p| self.pads.get(&p.mscr));
                    pad.map(|p| InputSource::Pad(*p))
                } else if let Some(f) = &s.from {
                    let key = layout.internal(device, &f.module, &f.signal);
                    outputs.insert(key);
                    Some(InputSource::Signal(SignalId(key)))
                } else {
                    s.level.and_then(constant).map(InputSource::Constant)
                };
                match source {
                    Some(source) => {
                        sources.insert(s.sss, source);
                    }
                    None => disabled.push(s.sss),
                }
            }
            let id = bank
                .add_input(InputDef {
                    name: format!("IMCR{}", i.imcr),
                    reset: InputSelect {
                        select: 0,
                        invert: false,
                    },
                    sources,
                })
                .map_err(fail)?;
            self.disabled.extend(disabled.into_iter().map(|s| (id, s)));
            self.inputs.insert(i.imcr, id);
            self.imcrs.insert(id, i.imcr);
        }
        // The manuals give no level for a clock output while its clock is off.
        let clocks: BTreeSet<SignalKey> = layout.pad_clocks.values().copied().collect();
        self.signals.extend(outputs.into_iter().map(|k| {
            let drive = if clocks.contains(&k) {
                STOPPED
            } else {
                Drive::Released
            };
            (k, drive)
        }));
        Ok(bank)
    }

    /// Purpose: Connect the parts of the board that act on the pads by themselves.
    /// Rationale: A switch in rest leaves its pad to the board's pull resistor. A potentiometer
    /// always stands somewhere: it starts in the middle. Both drive weakly, so that a stimulus
    /// on `SW1` or `RV1` is the pressed switch or the turned knob.
    /// Reference: Req: BOARD-003, BOARD-006, plans/20261230_215228_e200-sim-parallel-build.md
    fn board_parts(&mut self, device: &Device, knob_uv: i64) {
        let slot = |name: &str| {
            let mut all = device.silicon.peripheral.iter();
            all.position(|p| p.name == name)
        };
        let mut named = BTreeSet::new();
        if let Some(b) = &self.board {
            let mscr = |pad: &str| device.pad(pad).map(|p| p.mscr);
            for s in &b.file.switch {
                let up = match s.pull {
                    silicon::Pull::Up => true,
                    silicon::Pull::Down => false,
                    silicon::Pull::None => s.active == Active::Low,
                };
                if let Some(m) = mscr(&s.pad) {
                    self.parts.push((s.name.clone(), m, Drive::resistor(up)));
                }
            }
            for p in &b.file.potentiometer {
                let top = if p.high_mv == 3300 {
                    knob_uv
                } else {
                    1000 * i64::from(p.high_mv)
                };
                let middle = Drive::Active {
                    level: Level::Analog((1000 * i64::from(p.low_mv) + top) / 2),
                    strength: Strength::Resistor,
                };
                if let Some(m) = mscr(&p.pad) {
                    self.parts.push((p.name.clone(), m, middle));
                }
            }
            for l in &b.file.can {
                if let Some(s) = slot(&l.module) {
                    named.insert(s);
                    self.can.push((l.name.clone(), s));
                }
            }
        }
        for (s, p) in device.silicon.peripheral.iter().enumerate() {
            if p.model == "flexcan" && !named.contains(&s) {
                self.can.push((p.name.clone(), s));
            }
        }
    }

    /// The pad behind a name of this device, without the device prefix.
    pub fn resolve(&self, alias: &str) -> Control<Place> {
        let unknown = || ControlError::UnknownName {
            name: format!("{}.{alias}", self.name),
        };
        let device = self.mcu.device();
        if let Some(b) = &self.board {
            if let Some(j) = b.open_jumper(alias).filter(|j| !self.jumpers.contains(*j)) {
                return Err(ControlError::Unsupported {
                    message: format!("jumper {j} disconnects {}.{alias} from the MCU", self.name),
                });
            }
            return match b.resolve(alias).map_err(|e| match e {
                defs::AliasError::Unknown(_) => unknown(),
                e => ControlError::Invalid {
                    message: e.to_string(),
                },
            })? {
                Endpoint::Pad(p) => Ok(Place::Pad(p.mscr)),
                Endpoint::Dedicated(d) => Ok(Place::Dedicated(d.name.clone())),
                Endpoint::Fixed(p) => invalid(format!("{alias} is {}, not a signal", p.signal())),
            };
        }
        if let (Some(k), Some(("MCU", n))) = (&self.package, alias.split_once('-')) {
            return match k.pin(n) {
                Some(Pin::Pad(p)) => device
                    .pad(p)
                    .map(|p| Place::Pad(p.mscr))
                    .ok_or_else(unknown),
                Some(Pin::Dedicated(d)) => Ok(Place::Dedicated(d.clone())),
                Some(p) => invalid(format!("{alias} is {}, not a signal", p.signal())),
                None => Err(unknown()),
            };
        }
        if let Some(p) = device.pad(alias) {
            return Ok(Place::Pad(p.mscr));
        }
        let d = device.dedicated(alias).ok_or_else(unknown)?;
        Ok(Place::Dedicated(d.name.clone()))
    }

    /// Every endpoint name without the device prefix.
    pub fn names(&self) -> Vec<String> {
        let device = self.mcu.device();
        let mut names = match (&self.board, &self.package) {
            (Some(b), _) => b.endpoint_names(),
            (None, p) => {
                let bonded = |n: &str| p.as_ref().is_none_or(|k| k.pin_of_pad(n).is_some());
                let pads = device.pads.pad.iter().filter(|x| bonded(&x.name));
                pads.map(|p| p.name.clone()).collect()
            }
        };
        if let Some(k) = &self.package {
            let pads = k.file.pin.iter().filter(|p| matches!(p.1, Pin::Pad(_)));
            names.extend(pads.map(|(n, _)| format!("MCU-{n}")));
        }
        if device.dedicated(RESET).is_some() {
            names.push(RESET.into());
        }
        names
    }
}

/// A clock output whose clock is off.
pub const STOPPED: Drive = Drive::Active {
    level: Level::Unknown,
    strength: Strength::Strong,
};

/// The reset pin, the only dedicated signal with a model.
pub const RESET: &str = "RESET_B";

pub enum Place {
    Pad(u16),
    Dedicated(String),
}

/// Crystals and supplies as the board and its jumpers set them, then as the configuration does.
///
/// Reference: Req: CFG-002, CFG-007, plans/20261230_215228_e200-sim-parallel-build.md
fn surroundings(
    device: &Device,
    board: Option<&Board>,
    package: Option<&Package>,
    c: &DeviceConfig,
) -> Control<(Surroundings, BTreeSet<String>)> {
    let (mut env, set) = delivered(board, package, c)?;
    let mut seen = BTreeSet::new();
    let mut once = |name: &str| match seen.insert(name.to_owned()) {
        true => Ok(()),
        false => invalid(format!("{}: {name} is set twice", c.name)),
    };
    let named = |e: String| ControlError::Invalid {
        message: format!("{}: {e}", c.name),
    };
    for (clock, hz) in &c.crystals {
        once(clock)?;
        device.check_crystal(clock, *hz).map_err(named)?;
        env.crystals.retain(|x| x.0 != *clock);
        env.crystals.push((clock.clone(), *hz));
    }
    for (name, uv) in &c.environment {
        once(name)?;
        device.check_environment(name, *uv).map_err(named)?;
        match name.as_str() {
            "adc_reference" => env.adc_reference_uv = *uv,
            "adc_supply" => env.adc_supply_uv = *uv,
            _ => return invalid(format!("{}: no model uses {name}", c.name)),
        }
    }
    Ok((env, set))
}

fn delivered(
    board: Option<&Board>,
    package: Option<&Package>,
    c: &DeviceConfig,
) -> Control<(Surroundings, BTreeSet<String>)> {
    let mut env = Surroundings {
        bga: package.is_some_and(|p| p.file.name.contains("BGA")),
        watchdog: c.watchdog,
        lockstep: c.lockstep,
        ..Surroundings::default()
    };
    let mut set = BTreeSet::new();
    let Some(b) = board else {
        return match c.jumpers.first() {
            Some((j, _)) => invalid(format!("no board carries the jumper {j}")),
            None => Ok((env, set)),
        };
    };
    env.crystals = (b.file.crystal.iter())
        .map(|x| (x.clock.clone(), x.hz))
        .collect();
    for (name, pins) in &c.jumpers {
        let Some(j) = b.file.jumper.iter().find(|j| j.name == *name) else {
            return invalid(format!("the {} has no jumper {name}", b.file.name));
        };
        if *pins == j.default {
            continue;
        }
        // J19 of the DEVKIT-MPC5744P, position 2-3: 5 V reference and potentiometer. The supply
        // VDD_HV_ADV stays at 3.3 V.
        if b.file.name == "DEVKIT-MPC5744P" && name == "J19" && pins == &["2-3"] {
            env.adc_reference_uv = 5_000_000;
        }
        set.insert(name.clone());
    }
    Ok((env, set))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Purpose: J19 moves the reference and leaves the supply of the ADC alone.
    /// Reference: DEVKIT-MPC5744P schematic SCH-29333 Rev E1: VDD_HV_ADV is 3.3 V, and only
    /// VDD_HV_ADRE0 and VDD_HV_ADRE1 can be set to 5 V.
    /// Verifies CFG-007.
    #[test]
    fn j19_changes_only_the_reference() {
        let name = "DEVKIT-MPC5744P-rev-E1";
        let mut c = DeviceConfig {
            name: "dut".into(),
            device: "MPC5744P".into(),
            revision: String::new(),
            package: None,
            board: Some(name.into()),
            jumpers: vec![],
            watchdog: true,
            crystals: vec![],
            environment: vec![],
            lockstep: Default::default(),
        };
        let board = board(name).unwrap();
        let voltages = |c: &DeviceConfig| {
            let (env, _) = delivered(Some(&board), Some(&board.package), c).unwrap();
            (env.adc_reference_uv, env.adc_supply_uv)
        };
        assert_eq!(voltages(&c), (3_300_000, 3_300_000));
        c.jumpers = vec![("J19".into(), vec!["2-3".into()])];
        assert_eq!(voltages(&c), (5_000_000, 3_300_000));
    }
}
