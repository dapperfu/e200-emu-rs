//! Deterministic workloads that run natively and as WebAssembly, with a complete text record.
//!
//! Purpose: Give both builds the same input and a record in which any difference is visible.
//! Rationale: The record holds every step, every access and the whole final state, so equal
//! records mean equal runs. It has no host facts such as addresses, times or `usize` widths.
//! Reference: Req: QPV-002, QUAL-004, VFY-009, plans/20261230_215228_e200-sim-parallel-build.md

use crate::generate::{encoding, forms};
use crate::random::Random;
use e200_core::{Core, CoreConfig, FlatRam, ResetKind, RunState, StepResult};
use e200_isa::{CoreProfile, Decoder, PROFILES};
use e200_memory::{Access, Attrs, Bus, BusError, BusResponse, Width};
use std::fmt::Write;

const RAM: u32 = 0x1_0000;
const CODE: u32 = 0x1000;
const CODE_END: u32 = 0x4000;
const DATA: u32 = 0x8000;

/// How the instructions of a case follow each other.
const KINDS: [&str; 2] = ["single", "flow"];

/// Number of different cases. Each one is a core, an encoding and a kind.
pub fn cases() -> u32 {
    (PROFILES.len() * 2 * KINDS.len()) as u32
}

/// RAM that writes each data access into the record.
struct Recorded {
    ram: FlatRam,
    record: String,
}

impl Recorded {
    fn line(&mut self, text: std::fmt::Arguments) {
        // Writing to a string cannot fail.
        let _ = writeln!(self.record, "{text}");
    }
}

impl Bus for Recorded {
    fn read(&mut self, a: u32, w: Width, k: Access, t: Attrs) -> Result<BusResponse, BusError> {
        let r = self.ram.read(a, w, k, t);
        if k != Access::Fetch {
            self.line(format_args!("  read {a:08x} {w:?} {r:x?}"));
        }
        r
    }
    fn write(&mut self, a: u32, w: Width, d: u64, t: Attrs) -> Result<BusResponse, BusError> {
        let r = self.ram.write(a, w, d, t);
        self.line(format_args!("  write {a:08x} {w:?} {d:x} {r:x?}"));
        r
    }
    fn write_conditional(&mut self, a: u32, w: Width, d: u64, t: Attrs) -> Result<bool, BusError> {
        let r = self.ram.write_conditional(a, w, d, t);
        self.line(format_args!("  conditional {a:08x} {w:?} {d:x} {r:x?}"));
        r
    }
    fn peek(&self, a: u32, w: Width) -> Option<u64> {
        self.ram.peek(a, w)
    }
}

fn describe(step: &StepResult) -> String {
    let mut t = format!("{} cycles", step.cycles);
    if !step.retired {
        t += ", not retired";
    }
    if let Some(i) = &step.interrupt {
        let _ = write!(t, ", {i:x?}");
    }
    if step.state != RunState::Running {
        let _ = write!(t, ", {:?}", step.state);
    }
    if let Some(r) = &step.reset {
        let _ = write!(t, ", {r:?}");
    }
    if let Some(s) = &step.stop {
        let _ = write!(t, ", {s}");
    }
    t
}

/// Random register values. Half of them point into the RAM.
fn registers(core: &mut Core, random: &mut Random) {
    for r in 0..32 {
        let low = match random.below(2) {
            0 => DATA + (random.below(0x4000) & !7),
            _ => random.value(),
        };
        core.cpu
            .set_gpr64(r, u64::from(random.value()) << 32 | u64::from(low));
    }
    (core.cpu.cr, core.cpu.ctr) = (random.word(), random.value());
    core.cpu.lr = CODE + (random.below(CODE_END - CODE) & !3);
    core.cpu.acc = random.bits();
    core.cpu.spefscr = random.word();
}

/// One random valid instruction as bytes.
fn instruction(
    decoder: &Decoder,
    forms: &[&'static e200_isa::InsnDef],
    random: &mut Random,
) -> Vec<u8> {
    let def = forms[random.below(forms.len() as u32) as usize];
    let word = encoding(def, random);
    match decoder.decode(word, CODE) {
        Ok(op) if op.def.width == 16 => (op.word as u16).to_be_bytes().to_vec(),
        _ => word.to_be_bytes().to_vec(),
    }
}

/// Runs case `case` for `steps` steps and returns the record.
pub fn run(case: u32, seed: u32, steps: u32) -> Result<String, String> {
    let case = case as usize;
    let kind = KINDS[case % KINDS.len()];
    let vle = (case / KINDS.len()).is_multiple_of(2);
    let profile: &'static CoreProfile = PROFILES
        .get(case / KINDS.len() / 2)
        .ok_or_else(|| format!("no case {case}"))?;
    let forms = forms(profile, vle, &[]);
    if forms.is_empty() {
        return Ok(format!("{} {kind} vle={vle}: no forms\n", profile.name));
    }
    let config = CoreConfig {
        reset_vector: CODE,
        vle,
        ..Default::default()
    };
    let mut random = Random(u64::from(seed) << 32 | case as u64);
    let Ok(mut core) = Core::new(profile, config) else {
        return Ok(format!("{} has no core model\n", profile.name));
    };
    let decoder = Decoder::new(profile, vle);
    let mut bus = Recorded {
        ram: FlatRam::new(0, RAM).map_err(|e| format!("{e:?}"))?,
        record: format!("{} {kind} vle={vle} seed={seed}\n", profile.name),
    };
    let load = |bus: &mut Recorded, at: u32, bytes: &[u8]| {
        bus.ram.load(at, bytes).map_err(|e| format!("{e:?}"))
    };
    // Interrupt handlers and the code area hold instructions too, so any path meets some.
    let mut at = 0;
    while at < CODE_END {
        let bytes = instruction(&decoder, &forms, &mut random);
        load(&mut bus, at, &bytes)?;
        at += bytes.len() as u32;
    }
    for at in (DATA..DATA + 0x4000).step_by(4) {
        load(&mut bus, at, &random.word().to_be_bytes())?;
    }
    registers(&mut core, &mut random);
    for n in 0..steps {
        if kind == "single" {
            let bytes = instruction(&decoder, &forms, &mut random);
            load(&mut bus, CODE, &bytes)?;
            core.clear_decoded();
            core.cpu.pc = CODE;
            if random.one_in(8) {
                registers(&mut core, &mut random);
            }
        }
        let step = core.step(&mut bus);
        bus.line(format_args!(
            "{n} pc {:08x}: {}",
            core.cpu.pc,
            describe(&step)
        ));
        let stuck = step.stop.is_some() || step.state != RunState::Running;
        if stuck || step.reset.is_some() || kind == "flow" && core.cpu.pc >= CODE_END {
            core.reset(ResetKind::PowerOn);
            registers(&mut core, &mut random);
            core.cpu.pc = CODE + (random.below(CODE_END - CODE) & !3);
        }
    }
    let state = serde_json::to_string(&core).map_err(|e| e.to_string())?;
    bus.line(format_args!("core {state}"));
    for at in (0..RAM).step_by(32) {
        let words = (0..8).map(|i| bus.ram.peek(at + 4 * i, Width::Word).unwrap_or(0));
        let words: Vec<String> = words.map(|w| format!("{w:08x}")).collect();
        bus.line(format_args!("{at:08x} {}", words.join(" ")));
    }
    Ok(bus.record)
}
