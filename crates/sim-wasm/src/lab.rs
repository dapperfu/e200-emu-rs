//! The laboratory session: one simulation with the program and board it was set up from.
//!
//! Purpose: Hold everything the page needs in plain Rust, so it can be tested without a browser.
//! Rationale: Wide integers leave as decimal strings, because a JavaScript number is exact only
//! up to 2^53.
//! Reference: Req: WEB-001, API-002, API-004, API-005, plans/20261230_215228_e200-sim-parallel-build.md

use crate::backend::{self, Program};
use crate::board::{BoardView, targets};
use crate::demo;
use e200_isa::{CoreProfile, DecodeError, Decoder, Feature, disassemble};
use serde::Deserialize;
use serde_json::{Value, json};
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_nets::{Drive, Level, Logic, Strength};

/// Instance name of the one device in the laboratory.
pub const DEVICE: &str = "dut";
const MAX_ELF: usize = 64 << 20;
const MAX_SNAPSHOT: usize = 512 << 20;
const MAX_MEMORY: u32 = 64 << 10;
const MAX_LISTING: usize = 1024;
const MAX_BATCH: usize = 1 << 16;
const MAX_NAMES: usize = 4096;

/// Registers shown besides the 32 general registers. SPR numbers: Book E and e200 core manuals.
const REGISTERS: [(&str, Register); 22] = [
    ("PC", Register::Pc),
    ("LR", Register::Lr),
    ("CTR", Register::Ctr),
    ("CR", Register::Cr),
    ("XER", Register::Xer),
    ("MSR", Register::Msr),
    ("ACC", Register::Acc),
    ("SPEFSCR", Register::Spefscr),
    ("SRR0", Register::Spr(26)),
    ("SRR1", Register::Spr(27)),
    ("CSRR0", Register::Spr(58)),
    ("CSRR1", Register::Spr(59)),
    ("DSRR0", Register::Spr(574)),
    ("DSRR1", Register::Spr(575)),
    ("MCSRR0", Register::Spr(570)),
    ("MCSRR1", Register::Spr(571)),
    ("ESR", Register::Spr(62)),
    ("DEAR", Register::Spr(61)),
    ("IVPR", Register::Spr(63)),
    ("PIR", Register::Spr(286)),
    ("SPRG0", Register::Spr(272)),
    ("SPRG1", Register::Spr(273)),
];

/// What the page asks for. Exactly one of `board` and `package` is given.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    pub board: Option<String>,
    pub package: Option<String>,
    pub fidelity: Fidelity,
    pub strict: bool,
    #[serde(default)]
    pub jumpers: Vec<(String, Vec<String>)>,
    /// Off for a chip whose DCF record turns SWT_0 off.
    #[serde(default = "yes")]
    pub watchdog: bool,
    /// Clock source and Hz, such as `["XOSC", 20000000]`.
    #[serde(default)]
    pub crystals: Vec<(String, u32)>,
    /// Name and microvolts, such as `["adc_reference", 5000000]`.
    #[serde(default)]
    pub environment: Vec<(String, u32)>,
}

fn yes() -> bool {
    true
}

/// Captured edges as columns, which cross to JavaScript as typed arrays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Columns {
    pub times: Vec<u64>,
    pub channels: Vec<u32>,
    /// 0 low, 1 high, 2 high-Z, 3 unknown, 4 analog. 0x80 is added in contention.
    pub states: Vec<u8>,
    pub microvolts: Vec<i64>,
    pub next: u64,
    pub lost: u64,
}

pub struct Lab {
    sim: Box<dyn SimControl>,
    board: BoardView,
    program: Option<Program>,
    demo: bool,
    /// Set when the page paused a run between slices.
    paused: bool,
    breakpoints: Vec<(CoreRef, BreakKind, u32, u32)>,
    outcomes: Option<Value>,
}

fn invalid<T>(message: impl Into<String>) -> Control<T> {
    Err(ControlError::Invalid {
        message: message.into(),
    })
}

/// A decimal number of picoseconds, or any other count.
pub fn wide(text: &str) -> Control<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return invalid(format!("'{text}' is not a decimal count"));
    }
    text.parse().or_else(|_| {
        invalid(format!(
            "'{text}' is outside the 64-bit range of times and counts"
        ))
    })
}

/// The error as the page receives it.
pub fn error_json(e: &ControlError) -> String {
    let kind = match e {
        ControlError::State { .. } => "state",
        ControlError::UnknownName { .. } => "unknown-name",
        ControlError::Invalid { .. } => "invalid",
        ControlError::Strict { .. } => "strict",
        ControlError::Unsupported { .. } => "unsupported",
        ControlError::Snapshot { .. } => "snapshot",
    };
    json!({"kind": kind, "message": e.to_string()}).to_string()
}

fn logic_name(l: Logic) -> &'static str {
    match l {
        Logic::Low => "low",
        Logic::High => "high",
        Logic::HighZ => "high-z",
        Logic::Unknown => "unknown",
    }
}

fn drive_text(d: Drive) -> String {
    match d {
        Drive::Released => "released".into(),
        Drive::Active { level, strength } => {
            let strength = match strength {
                Strength::Weak => "weak",
                Strength::Resistor => "resistor",
                Strength::Strong => "strong",
            };
            match level {
                Level::Low => format!("{strength} low"),
                Level::High => format!("{strength} high"),
                Level::Unknown => format!("{strength} unknown"),
                Level::Analog(uv) => format!("{strength} {uv} uV"),
            }
        }
    }
}

fn stop_json(r: &StopReason) -> Value {
    let (kind, message) = match r {
        StopReason::TimeReached => ("time", "The requested time was reached.".into()),
        StopReason::InstructionLimit => {
            ("instructions", "The instruction count was reached.".into())
        }
        StopReason::Breakpoint { core, pc } => (
            "breakpoint",
            format!(
                "Breakpoint on {}.core{} at 0x{pc:08X}.",
                core.device, core.core
            ),
        ),
        StopReason::Watchpoint {
            core,
            address,
            write,
        } => (
            "watchpoint",
            format!(
                "Watchpoint on {}.core{}: {} of 0x{address:08X}.",
                core.device,
                core.core,
                if *write { "write" } else { "read" }
            ),
        ),
        StopReason::StepDone { core } => (
            "step",
            format!(
                "One instruction retired on {}.core{}.",
                core.device, core.core
            ),
        ),
        StopReason::PauseRequested => ("pause", "Paused on request.".into()),
        StopReason::Unsupported { message } => ("unsupported", message.clone()),
        StopReason::ResourceLimit { message } => ("limit", message.clone()),
        StopReason::Internal { message } => ("internal", message.clone()),
    };
    json!({"kind": kind, "message": message})
}

pub fn parse_kind(kind: &str) -> Control<BreakKind> {
    Ok(match kind {
        "execute" => BreakKind::Execute,
        "read" => BreakKind::Read,
        "write" => BreakKind::Write,
        "access" => BreakKind::Access,
        _ => return invalid(format!("unknown breakpoint kind '{kind}'")),
    })
}

/// `level` is `release`, `low`, `high`, a voltage such as `uv:1650000`, `resistor-low` or
/// `resistor-high` for a pull outside the chip, and `weak-low` or `weak-high` for one as in a pad.
fn parse_drive(level: &str) -> Control<Drive> {
    Ok(match level {
        "release" => Drive::Released,
        "low" => Drive::strong(false),
        "high" => Drive::strong(true),
        "resistor-low" => Drive::resistor(false),
        "resistor-high" => Drive::resistor(true),
        "weak-low" => Drive::weak(false),
        "weak-high" => Drive::weak(true),
        _ => match level.strip_prefix("uv:").map(str::parse) {
            Some(Ok(uv)) => Drive::analog(uv),
            _ => return invalid(format!("unknown drive '{level}'")),
        },
    })
}

/// What can be selected, before any simulation exists.
pub fn catalog() -> Value {
    // The definitions are part of the program and are tested, so they load.
    let (boards, packages) = targets().unwrap_or_default();
    json!({"boards": boards, "packages": packages, "gaps": backend::gaps()})
}

impl Lab {
    pub fn create(setup: &str) -> Control<Self> {
        let setup: Setup =
            serde_json::from_str(setup).or_else(|e| invalid(format!("set-up: {e}")))?;
        let board = match (&setup.board, &setup.package) {
            (Some(b), None) => BoardView::of_board(b)?,
            (None, Some(p)) => BoardView::of_package(p)?,
            _ => return invalid("select either a board or a package"),
        };
        let sim = backend::build(SimConfig {
            devices: vec![DeviceConfig {
                name: DEVICE.into(),
                device: board.device.clone(),
                revision: crate::board::revision(&board.package)?,
                package: Some(board.package.clone()),
                board: setup.board,
                jumpers: setup.jumpers,
                watchdog: setup.watchdog,
                crystals: setup.crystals,
                environment: (setup.environment.into_iter())
                    .map(|(name, uv)| (name, uv.into()))
                    .collect(),
                lockstep: Lockstep::default(),
            }],
            fidelity: setup.fidelity,
            strict: setup.strict,
            allow_unmodeled: vec![],
            limits: Limits::default(),
        })?;
        Ok(Self::with(sim, board, None, false))
    }

    /// The scripted demonstration.
    pub fn demo(strict: bool) -> Control<Self> {
        let (sim, program, board) = demo::create(strict)?;
        Ok(Self::with(Box::new(sim), board, Some(program), true))
    }

    pub fn with(
        sim: Box<dyn SimControl>,
        board: BoardView,
        program: Option<Program>,
        demo: bool,
    ) -> Self {
        Lab {
            sim,
            board,
            program,
            demo,
            paused: false,
            breakpoints: vec![],
            outcomes: None,
        }
    }

    fn core(&self, index: usize) -> Control<(CoreRef, String)> {
        let cores = self.sim.describe().cores;
        cores
            .into_iter()
            .nth(index)
            .ok_or_else(|| ControlError::UnknownName {
                name: format!("core number {index}"),
            })
    }

    /// Reference: Req: WEB-005, USER-002, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn status(&self) -> Value {
        let stop = if self.paused {
            Some(&StopReason::PauseRequested)
        } else {
            self.sim.stop_reason()
        };
        let cores: Vec<Value> = self
            .sim
            .describe()
            .cores
            .iter()
            .map(|(c, profile)| {
                json!({
                    "name": format!("{}.core{}", c.device, c.core),
                    "profile": profile,
                    "retired": self.sim.retired(c).ok().map(|n| n.to_string()),
                    "pc": self.sim.read_register(c, Register::Pc).ok().map(|v| format!("0x{v:08X}")),
                })
            })
            .collect();
        let config = self.sim.config();
        let resets = self.sim.resets().iter();
        let resets: Vec<Value> = resets
            .map(|r| json!({"device": r.device, "kind": r.kind, "cause": r.cause, "count": r.count.to_string()}))
            .collect();
        let cells = self.sim.cell_faults().iter();
        let cells: Vec<Value> = cells
            .map(|f| json!({"time": f.time.0.to_string(), "device": f.device, "address": f.address, "wrongBits": f.wrong_bits}))
            .collect();
        json!({
            "time": self.sim.now().0.to_string(),
            "state": format!("{:?}", self.sim.state()),
            "stop": stop.map(stop_json),
            "fidelity": match config.fidelity {
                Fidelity::Functional => "Functional",
                Fidelity::InstructionTimed => "Instruction-timed (unqualified)",
                Fidelity::CycleAccurate => "Cycle-accurate",
            },
            "strict": config.strict,
            "qualifying": self.sim.qualifying() && !self.demo,
            "flaws": self.sim.flaws().iter().map(ToString::to_string).collect::<Vec<_>>(),
            "resets": resets,
            "memoryCellFaults": cells,
            "pending": self.sim.pending_events(),
            "demo": self.demo,
            "cores": cores,
            "sha256": self.program.as_ref().filter(|_| !self.demo).map(|p| hex(&p.image.sha256)),
        })
    }

    pub fn board(&self) -> Value {
        json!(self.board)
    }

    pub fn describe(&self) -> Value {
        let d = self.sim.describe();
        let endpoints: Vec<Value> = d
            .endpoints
            .iter()
            .map(|e| {
                json!({"name": e.name, "pad": e.pad, "net": e.net, "drivable": e.drivable, "detail": e.detail})
            })
            .collect();
        json!({
            "endpoints": endpoints,
            "nets": d.nets,
            "can": d.can_networks,
            "capabilities": d.capabilities,
        })
    }

    /// Reference: Req: WEB-003, SEC-002, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn load_elf(&mut self, bytes: &[u8], from_entry: bool) -> Control<()> {
        if self.demo {
            return invalid("the demo is scripted and runs no firmware. Select a board first");
        }
        if bytes.len() > MAX_ELF {
            return invalid("the ELF file is larger than 64 MiB");
        }
        let program = backend::load_elf(bytes)?;
        let boot = if from_entry {
            BootMode::Entry
        } else {
            BootMode::BootHeader
        };
        self.sim.load(DEVICE, &program.image, boot)?;
        self.program = Some(program);
        self.paused = false;
        Ok(())
    }

    /// Runs one bounded part of a run to `until`. Returns true when the run is over.
    ///
    /// Purpose: Let the worker answer messages between the parts of a long run.
    /// Rationale: A run stops at the same events however it is divided, because every part
    /// includes the events at its end time.
    /// Reference: Req: WEB-004, WEB-015, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn run_slice(&mut self, until: &str, slice_ps: &str) -> Control<bool> {
        let until = SimTime(wide(until)?);
        let now = self.sim.now();
        let end = SimTime(now.0.saturating_add(wide(slice_ps)?.max(1))).min(until);
        let reason = self.sim.run_until(end)?;
        self.paused = false;
        // A configured time limit can end the run before `end`.
        let now = self.sim.now();
        Ok(reason != StopReason::TimeReached || now >= until || now < end)
    }

    /// Records that the page ended a run between slices.
    pub fn pause(&mut self) {
        self.paused = self.sim.state() == SimState::Paused;
    }

    pub fn step(&mut self, core: usize) -> Control<()> {
        let core = self.core(core)?.0;
        self.sim.step(&core)?;
        self.paused = false;
        Ok(())
    }

    pub fn reset(&mut self) -> Control<()> {
        self.sim.reset(None)?;
        self.paused = false;
        Ok(())
    }

    /// Reference: Req: WEB-006, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn registers(&self, core: usize) -> Control<Value> {
        let (core, profile) = self.core(core)?;
        let bits = CoreProfile::by_name(&profile).map_or(32, |p| p.gpr_bits);
        let gprs = (0..32).map(|n| (format!("r{n}"), Register::Gpr(n)));
        let named = REGISTERS.iter().map(|(n, r)| (n.to_string(), *r));
        let rows: Vec<Value> = gprs
            .chain(named)
            .map(|(name, reg)| {
                let wide = reg == Register::Acc || matches!(reg, Register::Gpr(_)) && bits == 64;
                match self.sim.read_register(&core, reg) {
                    Ok(v) if wide => json!({"name": name, "value": format!("0x{v:016X}")}),
                    Ok(v) => json!({"name": name, "value": format!("0x{v:08X}")}),
                    Err(e) => json!({"name": name, "error": e.to_string()}),
                }
            })
            .collect();
        Ok(json!(rows))
    }

    fn symbol(&self, address: u32) -> Option<backend::Symbol> {
        self.program.as_ref()?.symbol(address)
    }

    /// Disassembles from `address`, or around the PC when it is `None`.
    ///
    /// Rationale: VLE code cannot be decoded backwards, so earlier instructions are shown only
    /// when a symbol gives a known start.
    /// Reference: Req: WEB-006, WEB-007, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn disassembly(&self, core: usize, address: Option<u32>, count: usize) -> Control<Value> {
        let (core, profile) = self.core(core)?;
        let Some(profile) = CoreProfile::by_name(&profile) else {
            return invalid(format!("no instruction profile for core {profile}"));
        };
        let count = count.min(MAX_LISTING);
        let pc = self.sim.read_register(&core, Register::Pc)? as u32;
        let vle = !profile.has(Feature::Booke);
        let decoder = Decoder::new(profile, vle);
        let start = match address {
            Some(a) => a & !1,
            None => self
                .symbol(pc)
                .map(|s| s.address)
                .filter(|a| pc.wrapping_sub(*a) < 4096)
                .unwrap_or(pc & !1),
        };
        let mut rows: Vec<Value> = vec![];
        let mut at = start;
        let mut pc_row = 0;
        while rows.len() < count.saturating_add(pc_row) {
            let (size, bytes, text) = self.instruction(&core, &decoder, vle, at);
            let bytes_missing = bytes.is_empty();
            rows.push(json!({
                "address": at,
                "bytes": bytes,
                "text": text,
                "symbol": self.symbol(at).filter(|s| s.address == at).map(|s| s.name),
                "breakpoint": self.breakpoints.iter().any(|b| b.0 == core && b.1 == BreakKind::Execute && b.2 == at),
            }));
            // The scan from the symbol to the PC is bounded by the 4096 bytes allowed above.
            if address.is_none() && at < pc {
                pc_row = rows.len();
            }
            // Nothing can be said about what follows an address that cannot be read.
            match at.checked_add(size) {
                Some(next) if !bytes_missing => at = next,
                _ => break,
            }
        }
        let first = pc_row.saturating_sub(count / 3);
        rows.drain(..first);
        rows.truncate(count);
        if let Some(program) = &self.program {
            let at: Vec<u32> = rows
                .iter()
                .filter_map(|r| r["address"].as_u64()?.try_into().ok())
                .collect();
            for (row, line) in rows.iter_mut().zip(program.source_lines(&at)) {
                row["file"] = json!(line.as_ref().map(|l| &l.file));
                row["line"] = json!(line.as_ref().map(|l| l.line));
            }
        }
        Ok(json!({"pc": pc, "rows": rows}))
    }

    /// Size, bytes and text of the instruction at an address.
    fn instruction(
        &self,
        core: &CoreRef,
        decoder: &Decoder,
        vle: bool,
        at: u32,
    ) -> (u32, String, String) {
        let read = |len| self.sim.read_memory(core, at, len);
        let first = match read(2) {
            Ok(b) if b.len() == 2 => u16::from_be_bytes([b[0], b[1]]),
            Ok(_) => return (2, String::new(), "(short read)".into()),
            Err(e) => return (2, String::new(), format!("({e})")),
        };
        let (size, word) = if vle && Decoder::vle_length(first) == 2 {
            (2, u32::from(first))
        } else {
            match read(4).ok().and_then(|b| <[u8; 4]>::try_from(b).ok()) {
                Some(b) => (4, u32::from_be_bytes(b)),
                None => return (2, format!("{first:04X}"), "(cut off)".into()),
            }
        };
        let digits = size as usize * 2;
        let text = match decoder.decode(word, at) {
            Ok(op) => disassemble(&op),
            Err(DecodeError::Illegal { .. }) => "(illegal)".into(),
            Err(DecodeError::Unimplemented { id, .. }) => format!("(not implemented: {id})"),
        };
        (size, format!("{word:0digits$X}"), text)
    }

    /// The position in the source for the PC of a core.
    ///
    /// Reference: Req: WEB-007, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn source(&self, core: usize) -> Control<Value> {
        let core = self.core(core)?.0;
        let pc = self.sim.read_register(&core, Register::Pc)? as u32;
        let Some(program) = self.program.as_ref().filter(|p| p.has_lines()) else {
            return Ok(json!({"available": false}));
        };
        let at = program.source_lines(&[pc]).pop().flatten();
        let at = at.as_ref();
        let text = at.and_then(|l| program.source_text(&l.file));
        Ok(json!({
            "available": true,
            "file": at.map(|l| &l.file),
            "line": at.map(|l| l.line),
            "symbol": self.symbol(pc).map(|s| s.name),
            "text": text,
        }))
    }

    /// Memory in rows of 16 bytes. A row that cannot be read carries the reason.
    ///
    /// Reference: Req: WEB-013, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn memory(&self, core: usize, address: u32, len: u32) -> Control<Value> {
        let core = self.core(core)?.0;
        if len > MAX_MEMORY {
            return invalid("at most 64 KiB can be read at once");
        }
        let start = address & !15;
        let rows: Vec<Value> = (0..len.div_ceil(16))
            .map_while(|i| start.checked_add(i * 16))
            .map(|at| match self.sim.read_memory(&core, at, 16) {
                Ok(b) => json!({"address": at, "bytes": b}),
                Err(e) => json!({"address": at, "error": e.to_string()}),
            })
            .collect();
        Ok(json!(rows))
    }

    /// Refuses a debugger write that the user did not confirm.
    ///
    /// Reference: Req: USER-004, plans/20261230_215228_e200-sim-parallel-build.md
    fn confirmed(confirmed: bool) -> Control<()> {
        if confirmed {
            return Ok(());
        }
        invalid("a debugger write needs confirmation, because it invalidates strict evidence")
    }

    pub fn write_memory(
        &mut self,
        core: usize,
        address: u32,
        data: &[u8],
        confirmed: bool,
    ) -> Control<()> {
        Self::confirmed(confirmed)?;
        let core = self.core(core)?.0;
        self.sim.write_memory(&core, address, data)
    }

    /// `value` is hexadecimal with `0x`, or decimal.
    pub fn write_register(
        &mut self,
        core: usize,
        name: &str,
        value: &str,
        confirmed: bool,
    ) -> Control<()> {
        Self::confirmed(confirmed)?;
        let core = self.core(core)?.0;
        let gpr = name.strip_prefix('r').and_then(|n| n.parse::<u8>().ok());
        let named = REGISTERS.iter().find(|r| r.0 == name).map(|r| r.1);
        let Some(reg) = gpr.filter(|n| *n < 32).map(Register::Gpr).or(named) else {
            return Err(ControlError::UnknownName { name: name.into() });
        };
        let value = match value.strip_prefix("0x") {
            Some(h) => u64::from_str_radix(h, 16)
                .or_else(|_| invalid(format!("'{value}' is not a 64-bit number")))?,
            None => wide(value)?,
        };
        self.sim.write_register(&core, reg, value)
    }

    pub fn set_breakpoint(
        &mut self,
        core: usize,
        kind: &str,
        address: u32,
        len: u32,
    ) -> Control<()> {
        let kind = parse_kind(kind)?;
        let core = self.core(core)?.0;
        let same = |b: &(CoreRef, BreakKind, u32, u32)| (&b.0, b.1, b.2) == (&core, kind, address);
        if self.breakpoints.iter().any(same) {
            return Ok(());
        }
        self.sim.set_breakpoint(&core, kind, address, len)?;
        self.breakpoints.push((core, kind, address, len));
        Ok(())
    }

    pub fn clear_breakpoint(&mut self, core: usize, kind: &str, address: u32) -> Control<()> {
        let kind = parse_kind(kind)?;
        let core = self.core(core)?.0;
        self.sim.clear_breakpoint(&core, kind, address)?;
        self.breakpoints
            .retain(|b| (&b.0, b.1, b.2) != (&core, kind, address));
        Ok(())
    }

    /// The state of several endpoints. A name that cannot be observed carries the reason.
    ///
    /// Reference: Req: WEB-008, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn observe(&self, names: &[String]) -> Control<Value> {
        if names.len() > MAX_NAMES {
            return invalid("too many endpoints in one request");
        }
        let one = |n: &String| match self.sim.observe(n) {
            Ok(o) => json!({
                "name": n,
                "logic": logic_name(o.logic),
                "microvolts": o.microvolts.map(|v| v.to_string()),
                "pad_drive": o.pad_drive.map(drive_text),
                "contention": o.contention,
            }),
            Err(e) => json!({"name": n, "error": e.to_string()}),
        };
        Ok(json!(names.iter().map(one).collect::<Vec<_>>()))
    }

    /// Reference: Req: WEB-010, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn drive(&mut self, endpoint: &str, level: &str) -> Control<()> {
        let drive = parse_drive(level)?;
        self.sim.drive("browser", endpoint, drive, None)
    }

    /// Reference: Req: WEB-009, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn connect(&mut self, net: &str, endpoints: &[String]) -> Control<()> {
        if net.trim().is_empty() || endpoints.len() < 2 {
            return invalid("a connection needs a net name and at least two endpoints");
        }
        self.sim.connect(net, endpoints)
    }

    pub fn disconnect(&mut self, endpoint: &str) -> Control<()> {
        self.sim.disconnect(endpoint)
    }

    /// Applies a fault named after its kind and endpoint, or removes it again.
    pub fn fault(&mut self, kind: &str, endpoint: &str, other: &str, on: bool) -> Control<()> {
        let endpoint = endpoint.to_owned();
        let name = format!("browser {kind} {endpoint} {other}");
        let spec = match kind {
            "open" => FaultSpec::Disconnect { endpoint },
            "short" => FaultSpec::Short {
                a: endpoint,
                b: other.to_owned(),
            },
            "stuck-high" => FaultSpec::StuckHigh { endpoint },
            "stuck-low" => FaultSpec::StuckLow { endpoint },
            _ => return invalid(format!("unknown fault '{kind}'")),
        };
        self.sim.fault(&name, on.then_some(spec), None)
    }

    /// Makes one or two bits of a doubleword of SRAM or flash wrong. This is a faulty cell and
    /// not a write, so a strict simulation allows it.
    ///
    /// Reference: Req: MEM-012, SAFE-001, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn fault_memory_cell(&mut self, address: u32, wrong_bits: u8) -> Control<()> {
        let fault = FaultSpec::MemoryCell {
            device: DEVICE.into(),
            address,
            wrong_bits,
        };
        self.sim.fault("browser memory cell", Some(fault), None)
    }

    pub fn capture(&mut self, endpoints: &[String]) -> Control<Vec<u32>> {
        self.sim.capture(endpoints)
    }

    pub fn channels(&self) -> Vec<String> {
        self.sim.channels().to_vec()
    }

    /// Reference: Req: WEB-011, API-005, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn edges(&self, cursor: u64, max: usize) -> Columns {
        let batch = self.sim.edges(cursor, max.min(MAX_BATCH));
        let mut c = Columns {
            next: batch.next,
            lost: batch.lost,
            ..Columns::default()
        };
        for e in &batch.edges {
            let state = match (e.microvolts, e.logic) {
                (Some(_), _) => 4,
                (None, Logic::Low) => 0,
                (None, Logic::High) => 1,
                (None, Logic::HighZ) => 2,
                (None, Logic::Unknown) => 3,
            };
            c.times.push(e.time.0);
            c.channels.push(e.channel);
            c.states.push(state | if e.contention { 0x80 } else { 0 });
            c.microvolts.push(e.microvolts.unwrap_or(0));
        }
        c
    }

    /// Reference: Req: WEB-012, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn can_frames(&self, network: &str, cursor: &str) -> Control<Value> {
        let batch = self.sim.can_frames(network, wide(cursor)?, MAX_NAMES)?;
        let frames: Vec<Value> = batch
            .frames
            .iter()
            .map(|f| {
                json!({
                    "time": f.time.0.to_string(),
                    "id": f.id,
                    "extended": f.extended,
                    "remote": f.remote,
                    "fd": f.fd,
                    "brs": f.brs,
                    "esi": f.esi,
                    "data": f.data,
                    "source": f.source,
                })
            })
            .collect();
        Ok(json!({
            "frames": frames,
            "next": batch.next.to_string(),
            "lost": batch.lost.to_string(),
        }))
    }

    /// Sends a frame. The flags are `extended`, `remote`, `fd`, `brs` and `esi`.
    ///
    /// Reference: Req: BOARD-011, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn can_send(
        &mut self,
        network: &str,
        id: u32,
        data: &[u8],
        flags: &[String],
    ) -> Control<()> {
        const KNOWN: [&str; 5] = ["extended", "remote", "fd", "brs", "esi"];
        if let Some(f) = flags.iter().find(|f| !KNOWN.contains(&f.as_str())) {
            return invalid(format!("unknown flag '{f}' of a CAN frame"));
        }
        let [extended, remote, fd, brs, esi] = KNOWN.map(|k| flags.iter().any(|f| f == k));
        let top = if extended { 0x1FFF_FFFF } else { 0x7FF };
        if id > top {
            return invalid(format!("the identifier is above 0x{top:X}"));
        }
        if remote && (fd || !data.is_empty()) {
            return invalid("a remote frame has no data and does not exist in CAN FD");
        }
        match data.len() {
            0..=8 => {}
            12 | 16 | 20 | 24 | 32 | 48 | 64 if fd => {}
            n if fd => return invalid(format!("no CAN FD frame has {n} data bytes")),
            _ => return invalid("a classic frame has up to 8 data bytes"),
        }
        self.sim.can_send(
            network,
            CanFrame {
                time: SimTime::ZERO,
                id,
                extended,
                remote,
                fd,
                brs,
                esi,
                data: data.to_vec(),
                source: "external".into(),
            },
        )
    }

    pub fn snapshot(&self) -> Control<Vec<u8>> {
        self.sim.snapshot()
    }

    /// Restores a snapshot and puts the breakpoints of the page back.
    pub fn restore(&mut self, bytes: &[u8]) -> Control<()> {
        if bytes.len() > MAX_SNAPSHOT {
            return invalid("the snapshot is larger than 512 MiB");
        }
        self.sim.restore(bytes)?;
        self.paused = false;
        for (core, kind, address, len) in &self.breakpoints {
            self.sim.clear_breakpoint(core, *kind, *address)?;
            self.sim.set_breakpoint(core, *kind, *address, *len)?;
        }
        Ok(())
    }

    /// Reference: Req: WEB-013, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn check_scenario(&self, text: &str) -> Control<Value> {
        Ok(json!(backend::check_scenario(text)?))
    }

    pub fn run_scenario(&mut self, text: &str) -> Control<Value> {
        if self.demo {
            return invalid("the demo is scripted and cannot run a scenario");
        }
        let outcomes = json!(backend::run_scenario(self.program.as_ref(), text)?);
        self.outcomes = Some(outcomes.clone());
        Ok(outcomes)
    }

    /// Captured edges as VCD.
    pub fn vcd(&self) -> String {
        let mut edges = vec![];
        let mut cursor = 0;
        loop {
            let batch = self.sim.edges(cursor, MAX_BATCH);
            if batch.edges.is_empty() {
                break;
            }
            cursor = batch.next;
            edges.extend(batch.edges);
        }
        backend::vcd(self.sim.as_ref(), &edges)
    }

    /// Everything that describes this run, as JSON text.
    ///
    /// Reference: Req: WEB-014, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn results(&self) -> String {
        let coverage = self.sim.coverage();
        let instructions: Vec<Value> = coverage
            .instructions
            .iter()
            .map(|(id, n)| json!({"form": id, "count": n.to_string()}))
            .collect();
        let registers: Vec<Value> = coverage
            .registers
            .iter()
            .map(|(p, offset, r, w)| {
                json!({"peripheral": p, "offset": offset, "reads": r.to_string(), "writes": w.to_string()})
            })
            .collect();
        let report = json!({
            "scripted_demo": self.demo,
            "status": self.status(),
            "board": self.board.name,
            "scenario": self.outcomes,
            "capabilities": self.sim.describe().capabilities,
            "coverage": {"instructions": instructions, "registers": registers},
        });
        format!("{report:#}")
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
