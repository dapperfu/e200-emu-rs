//! The parts of the browser build that other crates provide.
//!
//! Purpose: Keep every connection to the device model, the ELF reader, the scenario engine and
//! the trace writer in one place, so that swapping one in changes only this file.
//! Reference: Req: WEB-001, API-002, plans/20261230_215228_e200-sim-parallel-build.md

use e200_debug::Firmware;
use serde::Serialize;
use sim_board::Bench;
use sim_board::definition::PACKAGES;
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_scenario::{Factory, Scenario, ScenarioError, Verdict};
use sim_trace::{Channel, Point, State, Trace, Wave, to_vcd};

/// A program with the debug information the views need.
#[derive(Clone, Debug, Default)]
pub struct Program {
    pub image: Image,
    /// A parsed ELF file and its bytes. The symbols and lines below belong to a scripted program.
    pub elf: Option<(Firmware, Vec<u8>)>,
    pub symbols: Vec<Symbol>,
    /// Rows of a line table, sorted by address.
    pub lines: Vec<Line>,
    /// Source text by file name, where it comes with the program.
    pub sources: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Symbol {
    pub address: u32,
    pub size: u32,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Line {
    pub address: u32,
    pub file: String,
    pub line: u32,
}

impl Program {
    /// The symbol that covers an address.
    pub fn symbol(&self, address: u32) -> Option<Symbol> {
        if let Some((f, _)) = &self.elf {
            let (s, _) = f.symbol_at(address)?;
            return Some(Symbol {
                address: s.address,
                size: s.size,
                name: s.name.clone(),
            });
        }
        let covers = |s: &&Symbol| address.wrapping_sub(s.address) < s.size;
        self.symbols.iter().find(covers).cloned()
    }

    /// The source lines of several addresses, so that debug information is opened only once.
    pub fn source_lines(&self, addresses: &[u32]) -> Vec<Option<Line>> {
        if let Some((f, _)) = &self.elf {
            let debug = f.debug_info().ok();
            let one = |a: &u32| {
                let l = debug.as_ref()?.line(*a).ok()??;
                Some(Line {
                    address: *a,
                    file: l.file,
                    line: l.line,
                })
            };
            return addresses.iter().map(one).collect();
        }
        let one = |a: &u32| {
            let after = self.lines.partition_point(|l| l.address <= *a);
            self.lines.get(after.checked_sub(1)?).cloned()
        };
        addresses.iter().map(one).collect()
    }

    pub fn has_lines(&self) -> bool {
        !self.lines.is_empty() || self.elf.as_ref().is_some_and(|e| e.0.has_debug_info())
    }

    pub fn source_text(&self, file: &str) -> Option<&str> {
        let found = self.sources.iter().find(|s| s.0 == file);
        found.map(|s| s.1.as_str())
    }
}

/// A finding of the scenario checker. `line` counts from 1 and is 0 when it is not known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub line: usize,
    pub message: String,
}

/// The result of a scenario or of one of its assertions. `verdict` is `pass`, `fail`,
/// `inconclusive` or `error`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Outcome {
    pub name: String,
    pub verdict: String,
    pub detail: String,
}

/// What this build lacks, for the page to show before a user tries it.
pub fn gaps() -> Vec<&'static str> {
    vec![]
}

/// Creates a simulation of a real device.
pub fn build(config: SimConfig) -> Control<Box<dyn SimControl>> {
    Ok(Box::new(Bench::new(config)?))
}

fn invalid<T>(message: impl ToString) -> Control<T> {
    Err(ControlError::Invalid {
        message: message.to_string(),
    })
}

/// Constraints: Damaged debug information is no reason to refuse a program that runs without it.
pub fn load_elf(bytes: &[u8]) -> Control<Program> {
    let firmware = Firmware::parse(bytes).or_else(invalid)?;
    Ok(Program {
        image: firmware.image.clone(),
        elf: Some((firmware, bytes.to_vec())),
        ..Program::default()
    })
}

pub fn check_scenario(text: &str) -> Control<Vec<Problem>> {
    let errors = match Scenario::parse(text) {
        Ok(s) => s.plan().err().unwrap_or_default(),
        Err(e) => vec![e],
    };
    let problem = |e: &ScenarioError| Problem {
        line: e.position.map_or(0, |p| p.0 as usize),
        message: match e.path.as_str() {
            "" => e.message.clone(),
            path => format!("{path}: {}", e.message),
        },
    };
    Ok(errors.iter().map(problem).collect())
}

struct Devices;

impl Factory for Devices {
    fn fidelity(&self, _: &SimConfig) -> Fidelity {
        Fidelity::InstructionTimed
    }
    fn image(&mut self, file: &[u8]) -> Result<Image, String> {
        Ok(Firmware::parse(file).map_err(|e| e.to_string())?.image)
    }
    fn build(&mut self, config: &SimConfig) -> Result<Box<dyn SimControl>, String> {
        build(config.clone()).map_err(|e| e.to_string())
    }
}

/// Purpose: Run a scenario on a simulation of its own, as the native tool does.
/// Rationale: A browser cannot open the firmware path of the scenario, so the loaded program
/// stands for it. The scenario gives its SHA-256, which the runner compares.
/// Reference: Req: WEB-013, SCN-001, plans/20261230_215228_e200-sim-parallel-build.md
pub fn run_scenario(program: Option<&Program>, text: &str) -> Control<Vec<Outcome>> {
    let file = program.and_then(|p| p.elf.as_ref());
    let mut read = |path: &str| match file {
        Some((_, bytes)) => Ok(bytes.clone()),
        None => Err(format!("load the program {path} first")),
    };
    let report = sim_scenario::run("scenario", text, &mut read, &mut Devices);
    let word = |v: Verdict| format!("{v:?}").to_lowercase();
    let mut all = vec![Outcome {
        name: report.name.clone(),
        verdict: word(report.verdict),
        detail: report.completion.reason.clone(),
    }];
    all.extend(report.assertions.iter().map(|a| Outcome {
        name: a.id.clone(),
        verdict: word(a.verdict),
        detail: format!("expected {}, observed {}", a.expected, a.observed),
    }));
    Ok(all)
}

pub fn packages() -> &'static [&'static str] {
    &PACKAGES
}

/// Writes the recording as a VCD file.
///
/// Constraints: A channel is unknown until its first change. One that never changed has its
/// present state at the end.
/// Reference: Req: WEB-014, plans/20261230_215228_e200-sim-parallel-build.md
pub fn vcd(sim: &dyn SimControl, edges: &[Edge]) -> String {
    let end = sim.now();
    let channel = |(i, name): (usize, &String)| {
        let mine = edges.iter().filter(|e| e.channel as usize == i);
        let mut points: Vec<Point> = mine
            .map(|e| Point {
                time: e.time,
                seq: e.seq,
                state: Some(State {
                    logic: e.logic,
                    microvolts: e.microvolts,
                    contention: e.contention,
                }),
            })
            .collect();
        if points.is_empty()
            && let Ok(o) = sim.observe(name)
        {
            points.push(Point {
                time: end,
                seq: u64::MAX,
                state: Some(State {
                    logic: o.logic,
                    microvolts: o.microvolts,
                    contention: o.contention,
                }),
            });
        }
        Channel {
            name: name.clone(),
            wave: Wave {
                start: SimTime::ZERO,
                end,
                initial: None,
                points,
            },
        }
    };
    let channels = sim.channels().iter().enumerate().map(channel).collect();
    to_vcd(&Trace { channels }, "e200-sim browser laboratory")
}
