//! `e200-spice`: runs firmware on the DEVKIT-MPC5744P with the SPICE circuit of its LEDs and its
//! potentiometer. `docs/spice.html` describes it.
//!
//! Purpose: Keep the circuit and its solver out of `e200-sim`, which works without them.
//! Reference: Req: BOARD-016, plans/20261231_181420_spice-board-circuit.md
#![forbid(unsafe_code)]

use e200_debug::{Firmware, MAX_FILE};
use sim_board::Bench;
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_spice::Plant;
use std::fmt::Write;
use std::path::Path;
use std::process::ExitCode;

const HELP: &str = "\
Run firmware on the DEVKIT-MPC5744P with a SPICE circuit of its LEDs and potentiometer.

Usage: e200-spice FILE.elf --time TIME [OPTIONS]

Options:
  --time TIME          How long to run, as in 500ms.
  --turn TIME=PERCENT  Turn RV1 at this time, as in 200ms=25. It starts at 50. May be repeated.
  --adc-5v             Set J19 to 2-3: 5 V for the ADC reference and RV1.
  --csv FILE           Write every change: time in ps, part, and ampere or volt.
  --netlist FILE       Write the netlist as it is at the end, for ngspice.
";
const DEVICE: &str = "dut";

struct Options {
    file: String,
    time: SimTime,
    turns: Vec<(SimTime, f64)>,
    five: bool,
    csv: Option<String>,
    netlist: Option<String>,
}

fn time(text: &str) -> Result<SimTime, String> {
    let time = text.parse::<sim_scenario::Time>();
    time.map(|t| SimTime(t.0))
        .map_err(|_| format!("{text} is no time such as 200ms"))
}

fn options(mut words: impl Iterator<Item = String>) -> Result<Options, String> {
    let (mut file, mut end) = (None, None);
    let (mut turns, mut five, mut csv, mut netlist) = (vec![], false, None, None);
    while let Some(word) = words.next() {
        let mut value = || words.next().ok_or_else(|| format!("{word} needs a value"));
        match word.as_str() {
            "--time" => end = Some(time(&value()?)?),
            "--turn" => {
                let text = value()?;
                let turn = text.split_once('=').and_then(|(t, p)| {
                    let percent = p.trim_end_matches('%').parse::<f64>().ok()?;
                    let good = (0.0..=100.0).contains(&percent);
                    good.then_some((time(t).ok()?, percent / 100.0))
                });
                turns.push(turn.ok_or_else(|| format!("--turn {text}: expected 200ms=25"))?);
            }
            "--adc-5v" => five = true,
            "--csv" => csv = Some(value()?),
            "--netlist" => netlist = Some(value()?),
            w if w.starts_with('-') => return Err(format!("unknown option {w}")),
            _ if file.is_some() => return Err(format!("unexpected argument {word}")),
            _ => file = Some(word),
        }
    }
    turns.sort_by_key(|(t, _)| *t);
    let time = end.ok_or("--time is missing")?;
    if turns.last().is_some_and(|(t, _)| *t >= time) {
        return Err("a turn comes after the end of the run".into());
    }
    Ok(Options {
        file: file.ok_or("the firmware file is missing")?,
        time,
        turns,
        five,
        csv,
        netlist,
    })
}

fn config(five: bool) -> SimConfig {
    let jumper = ("J19".to_owned(), vec!["2-3".to_owned()]);
    SimConfig {
        devices: vec![DeviceConfig {
            name: DEVICE.into(),
            device: "MPC5744P".into(),
            revision: String::new(),
            package: None,
            board: Some("DEVKIT-MPC5744P-rev-E1".into()),
            jumpers: if five { vec![jumper] } else { vec![] },
            watchdog: true,
            crystals: vec![],
            environment: vec![],
            lockstep: Default::default(),
        }],
        fidelity: Fidelity::InstructionTimed,
        strict: false,
        allow_unmodeled: vec![],
        limits: Limits::default(),
    }
}

fn run(o: &Options) -> Result<String, String> {
    let bytes = sim_native::files::read(Path::new(&o.file), MAX_FILE as u64);
    let bytes = bytes.map_err(|e| format!("{}: {e}", o.file))?;
    let firmware = Firmware::parse(&bytes).map_err(|e| format!("{}: {e}", o.file))?;
    let mut sim = Bench::new(config(o.five)).map_err(|e| e.to_string())?;
    sim.load(DEVICE, &firmware.image, BootMode::BootHeader)
        .map_err(|e| e.to_string())?;
    let mut plant = Plant::new(&mut sim, DEVICE, o.csv.is_some())?;
    let mut stop = StopReason::TimeReached;
    for (at, position) in &o.turns {
        stop = plant.run_until(&mut sim, *at)?;
        if stop != StopReason::TimeReached {
            break;
        }
        plant.turn(&sim, *position)?;
    }
    if stop == StopReason::TimeReached {
        stop = plant.run_until(&mut sim, o.time)?;
    }
    if let Some(path) = &o.csv {
        let mut text = "time_ps,part,value\n".to_owned();
        for s in plant.samples() {
            let value = s.value.map_or(String::new(), |v| format!("{v:.6e}"));
            let _ = writeln!(text, "{},{},{value}", s.time.0, s.part);
        }
        write(path, &text)?;
    }
    if let Some(path) = &o.netlist {
        write(path, &plant.circuit().netlist().text())?;
    }
    if stop != StopReason::TimeReached {
        return Err(format!("stopped at {} ps: {stop:?}", sim.now().0));
    }
    let mut out = "LED          now        average\n".to_owned();
    let show = |a: Option<f64>| a.map_or("unknown".into(), |a| format!("{:.3} mA", a * 1e3));
    for l in plant.leds() {
        let _ = writeln!(out, "{:<12} {:<10} {}", l.led, show(l.now), show(l.average));
    }
    let (volts, reference) = (plant.volts(), plant.circuit().reference());
    let knob = plant.knob() * 100.0;
    let _ = writeln!(
        out,
        "RV1 at {knob} %: {volts:.4} V of {reference} V at PE12"
    );
    Ok(out)
}

fn write(path: &str, text: &str) -> Result<(), String> {
    sim_native::files::write_atomic(Path::new(path), text.as_bytes())
        .map_err(|e| format!("{path}: {e}"))
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    if words.is_empty() || words.iter().any(|w| w == "--help" || w == "-h") {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match options(words.into_iter()).and_then(|o| run(&o)) {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("e200-spice: {e}");
            ExitCode::FAILURE
        }
    }
}
