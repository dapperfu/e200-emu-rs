//! Fuzz targets, and a time-bounded runner that needs no special toolchain.
//!
//! Purpose: No input of a guest, a file or a client may panic or hang the simulator.
//! Rationale: `cargo fuzz` in `fuzz/` calls the same functions with coverage feedback. The runner
//! here mutates valid files instead, so it reaches past the first checks of a parser.
//! Reference: Req: QUAL-012, plans/20261230_215228_e200-sim-parallel-build.md

use crate::random::Random;
use crate::{Result, bench, repo};
use e200_core::{Core, CoreConfig, FlatRam, RunState};
use e200_debug::Firmware;
use e200_debug::gdb::GdbStub;
use e200_isa::{Decoder, PROFILES};
use sim_board::Bench;
use sim_board::definition::{Board, Package};
use sim_mcu::control::{BootMode, Image, Segment, SimControl};
use sim_mcu::definition::{Device, Text, mpc5744p};
use sim_mcu::fake::FakeSim;
use sim_protocol::{Configurable, Framer, Options, Session};
use sim_scenario::Scenario;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// A target takes any bytes. It fails by a panic.
pub struct Target {
    pub name: &'static str,
    pub run: fn(&[u8]),
    /// Valid inputs to start from, as paths below the repository or as text.
    seeds: &'static [Seed],
}

enum Seed {
    File(&'static str),
    Text(&'static str),
}

const TALK: &str = r#"{"v":1,"id":"1","op":"HELLO","params":{"versions":[1]}}
{"v":1,"id":"2","op":"LOAD","params":{"device":"dut","boot":"entry","image":{"entry":4096,"segments":[{"address":4096,"data":"AAAAAA=="}]}}}
{"v":1,"id":"3","op":"DESCRIBE"}
{"v":1,"id":"4","op":"DRIVE","params":{"source":"a","endpoint":"dut.PA0","drive":{"state":"high"},"at":"100"}}
{"v":1,"id":"5","op":"CONNECT","params":{"net":"a","endpoints":["dut.PA0","dut.PA1"]}}
{"v":1,"id":"6","op":"RUN_UNTIL","params":{"until":"5000000"}}
{"v":1,"id":"7","op":"OBSERVE","params":{"endpoints":["dut.PA0"]}}
{"v":1,"id":"8","op":"RELEASE","params":{"source":"a","endpoint":"dut.PA0"}}
{"v":1,"id":"9","op":"SNAPSHOT"}
{"v":1,"id":"10","op":"RESET","params":{"device":"dut"}}
{"v":1,"id":"11","op":"READY"}
{"v":1,"id":"12","op":"LIMITS"}
"#;

const PACKETS: &str = "$qSupported:swbreak+;hwbreak+#00$?#3f$g#67$p10#d1$P10=00001000#00\
    $m1000,10#00$M1000,2:4400#00$X1000,2:ab#00$Z0,1000,2#00$z0,1000,2#00$Hg1#e0$qC#b4\
    $qXfer:features:read:target.xml:0,40#00$vCont;s:1#00$s#73$c#63\x03$qRcmd,68656c70#00$k#6b";

pub const TARGETS: [Target; 9] = [
    Target {
        name: "decode",
        run: decode,
        seeds: &[Seed::Text("0123456789abcdef")],
    },
    Target {
        name: "core",
        run: core,
        seeds: &[Seed::Text(
            "0123456789abcdef0123456789abcdef0123456789abcdef",
        )],
    },
    Target {
        name: "definition",
        run: definition,
        seeds: &[
            Seed::File("definitions/boards/devkit-mpc5744p-rev-e1.toml"),
            Seed::File("definitions/packages/mpc5744p-lqfp144.toml"),
        ],
    },
    Target {
        name: "device",
        run: device,
        seeds: &[Seed::File("definitions/devices/mpc5744p.toml")],
    },
    Target {
        name: "elf",
        run: elf,
        seeds: &[Seed::File("crates/e200-debug/tests/data/inline.elf")],
    },
    Target {
        name: "scenario",
        run: scenario,
        seeds: &[
            Seed::File("crates/sim-scenario/tests/data/all-fields.yaml"),
            Seed::File("scenarios/blink5.yaml"),
            Seed::File("scenarios/buttons-pot-can.yaml"),
            Seed::File("scenarios/pwm-fault-shutdown.yaml"),
        ],
    },
    Target {
        name: "protocol",
        run: protocol,
        seeds: &[Seed::Text(TALK)],
    },
    Target {
        name: "protocol-board",
        run: protocol_board,
        seeds: &[Seed::Text(TALK)],
    },
    Target {
        name: "gdb",
        run: gdb,
        seeds: &[Seed::Text(PACKETS)],
    },
];

/// The profile, the encoding and the rest of an input.
fn header(data: &[u8]) -> Option<(&'static e200_isa::CoreProfile, bool, &[u8])> {
    let ([a, b], rest) = data.split_first_chunk::<2>()?;
    Some((
        &PROFILES[usize::from(*a) % PROFILES.len()],
        b & 1 == 0,
        rest,
    ))
}

fn decode(data: &[u8]) {
    let Some((profile, vle, rest)) = header(data) else {
        return;
    };
    let decoder = Decoder::new(profile, vle);
    for (i, word) in rest.as_chunks::<4>().0.iter().enumerate() {
        let word = u32::from_be_bytes(*word);
        if let Ok(op) = decoder.decode(word, 4 * i as u32) {
            // Every operand of a decoded instruction can be read and printed.
            op.def.fields.iter().for_each(|f| {
                f.extract(op.word);
            });
            assert!(op.def.width == 16 || op.word == word, "{word:08x}");
        }
    }
}

/// Memory and registers come from the input, which repeats to fill them.
fn core(data: &[u8]) {
    const SIZE: u32 = 0x4000;
    let Some((profile, vle, rest)) = header(data) else {
        return;
    };
    let mut bytes = rest.iter().copied().cycle();
    let mut word = || {
        (0..4).fold(0, |v, _| {
            v << 8 | u32::from(bytes.next().unwrap_or_default())
        })
    };
    let config = CoreConfig {
        reset_vector: 0x1000,
        vle,
        ..Default::default()
    };
    let Ok(mut core) = Core::new(profile, config) else {
        return;
    };
    let Ok(mut ram) = FlatRam::new(0, SIZE) else {
        return;
    };
    let image: Vec<u8> = (0..SIZE / 4).flat_map(|_| word().to_be_bytes()).collect();
    if ram.load(0, &image).is_err() {
        return;
    }
    for r in 0..32 {
        core.cpu
            .set_gpr64(r, u64::from(word()) << 32 | u64::from(word()));
    }
    (core.cpu.ctr, core.cpu.lr, core.cpu.spefscr) = (word(), word(), word());
    for _ in 0..500 {
        let step = core.step(&mut ram);
        if step.stop.is_some() || step.reset.is_some() || step.state != RunState::Running {
            break;
        }
    }
}

fn text<'a>(data: &'a [u8], file: &'a str) -> Option<Text<'a>> {
    let text = std::str::from_utf8(data).ok()?;
    Some(Text { file, text })
}

fn definition(data: &[u8]) {
    let package = Text {
        file: "package",
        text: include_str!("../../../definitions/packages/mpc5744p-lqfp144.toml"),
    };
    let (Some(t), Ok(device)) = (text(data, "input"), mpc5744p()) else {
        return;
    };
    let _ = Package::load(t, &device);
    let Some(t) = text(data, "input") else { return };
    if let Ok(board) = Board::load(t, package, device) {
        for name in board.endpoint_names() {
            let _ = (board.resolve(&name), board.drivable(&name));
        }
    }
}

fn device(data: &[u8]) {
    let pads = Text {
        file: "pads",
        text: include_str!("../../../definitions/devices/mpc5744p-pads.toml"),
    };
    if let Some(t) = text(data, "input")
        && let Ok(d) = Device::load(t, pads)
    {
        let _ = (d.unmodeled().count(), d.peripheral_at(0xFFFF_FFFF));
    }
}

fn elf(data: &[u8]) {
    let Ok(f) = Firmware::parse(data) else { return };
    for p in PROFILES {
        let _ = f.check_profile(p);
    }
    for a in [0, f.image.entry, u32::MAX] {
        let _ = (f.symbol_at(a), f.describe(a), f.is_vle(a));
        if let Ok(info) = f.debug_info() {
            let _ = info.frames(a);
        }
    }
}

fn scenario(data: &[u8]) {
    if let Ok(t) = std::str::from_utf8(data)
        && let Ok(s) = Scenario::parse(t)
    {
        let _ = s.plan();
    }
}

fn talk(data: &[u8], sim: Box<dyn SimControl>) {
    let mut target = Configurable {
        sim: Some(sim),
        build: Box::new(|c| Ok(Box::new(FakeSim::new(c, &["dut.PA0", "dut.PA1"])))),
    };
    let options = Options {
        max_line: 1 << 16,
        slice_time: 1_000_000,
        ..Options::default()
    };
    let mut framer = Framer::new(options.max_line);
    let mut session = Session::new(Rc::new(options), None);
    for part in data.chunks(4096) {
        framer.feed(part);
        while let Some(line) = framer.next_line() {
            let _ = session.push(line);
            // A run can be as long as the client asks. It stays unfinished here.
            for _ in 0..8 {
                if let Some(reply) = session.poll(&mut target) {
                    assert!(!reply.contains('\n'), "a reply is one line");
                }
            }
        }
    }
    session.disconnect(&mut target, framer.partial());
}

/// `se_b` to itself, which runs without end.
fn endless() -> Image {
    Image {
        entry: 0x4000_0000,
        segments: vec![Segment {
            address: 0x4000_0000,
            data: vec![0xE8, 0x00, 0xE8, 0x00],
            zero_fill: 0,
        }],
        sha256: [0; 32],
    }
}

fn protocol(data: &[u8]) {
    let sim = FakeSim::new(FakeSim::config(true), &["dut.PA0", "dut.PA1"]);
    talk(data, Box::new(sim));
}

fn protocol_board(data: &[u8]) {
    let mut sim = Bench::new(bench::configuration()).expect("the built-in board builds");
    sim.load("dut", &endless(), BootMode::Entry)
        .expect("the program loads");
    talk(data, Box::new(sim));
}

fn gdb(data: &[u8]) {
    let mut sim = Bench::new(bench::configuration()).expect("the built-in board builds");
    sim.load("dut", &endless(), BootMode::Entry)
        .expect("the program loads");
    let mut stub = GdbStub::new(&sim, "dut").expect("the device exists");
    for part in data.chunks(64) {
        stub.receive(&mut sim, part);
        stub.poll(&mut sim);
    }
    stub.release(&mut sim);
}

/// Gives every packet its checksum, so that a changed packet is read and not only refused.
fn checksums(data: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    let mut rest = data;
    while let Some(at) = rest.iter().position(|b| *b == b'$') {
        out.extend(&rest[..at]);
        let body = &rest[at + 1..];
        let end = body.iter().position(|b| *b == b'#').unwrap_or(body.len());
        let sum = body[..end].iter().fold(0u8, |s, b| s.wrapping_add(*b));
        out.extend(format!("${}#{sum:02x}", body[..end].escape_ascii()).bytes());
        rest = body.get(end + 3..).unwrap_or_default();
    }
    out.extend(rest);
    out
}

/// Numbers and marks that parsers treat specially.
const WORDS: [&str; 16] = [
    "-1",
    "0",
    "4294967295",
    "4294967296",
    "18446744073709551615",
    "9007199254740993",
    "1e999",
    "0x",
    "\"",
    "[",
    "{}",
    "null",
    "\n",
    "\u{FFFF}",
    "&a *a",
    "ms",
];

/// A changed copy of `seed`.
fn mutate(seed: &[u8], random: &mut Random) -> Vec<u8> {
    let mut data = seed.to_vec();
    for _ in 0..=random.below(6) {
        let n = data.len() as u32;
        let at = random.below(n) as usize;
        let end = (at + 1 + random.below(24) as usize).min(data.len());
        match random.below(8) {
            0 if n > 0 => data[at] ^= 1 << random.below(8),
            1 if n > 0 => data[at] = random.word() as u8,
            2 if n > 0 => drop(data.drain(at..end)),
            3 if n > 0 => {
                let copy = data[at..end].to_vec();
                let to = random.below(n) as usize;
                data.splice(to..to, copy);
            }
            4 if n >= 4 => {
                let at = at.min(data.len() - 4);
                data[at..at + 4].copy_from_slice(&random.value().to_be_bytes());
            }
            5 => {
                let word = random.pick(&WORDS).unwrap_or_default();
                data.splice(at..at, word.bytes());
            }
            // A whole number of the text.
            6 => {
                let Some(start) = data[at..].iter().position(u8::is_ascii_digit) else {
                    continue;
                };
                let start = at + start;
                let digits = data[start..].iter().take_while(|b| b.is_ascii_digit());
                let end = start + digits.count();
                let word = random.pick(&WORDS).unwrap_or_default();
                data.splice(start..end, word.bytes());
            }
            _ => data.truncate(at.max(1)),
        }
    }
    data
}

/// Longest time for one input before it counts as a hang.
const PATIENCE: Duration = Duration::from_secs(5);

/// One input that failed.
#[derive(Debug)]
pub struct Failure {
    pub target: &'static str,
    pub what: String,
    pub input: Vec<u8>,
}

/// When a campaign ends.
#[derive(Clone, Copy)]
pub enum Until {
    Inputs(u64),
    Time(Duration),
}

fn seeds(root: &Path, target: &Target) -> Result<Vec<Vec<u8>>> {
    let read = |s: &Seed| match s {
        Seed::File(f) => std::fs::read(root.join(f)).map_err(|e| format!("{f}: {e}").into()),
        Seed::Text(t) => Ok(t.as_bytes().to_vec()),
    };
    target.seeds.iter().map(read).collect()
}

fn attempt(target: &Target, input: Vec<u8>) -> Option<Failure> {
    let start = Instant::now();
    let done = catch_unwind(AssertUnwindSafe(|| (target.run)(&input)));
    let what = match done {
        Err(e) => {
            let text = e.downcast_ref::<String>().cloned();
            text.or_else(|| e.downcast_ref::<&str>().map(|s| (*s).into()))
                .unwrap_or_else(|| "panic".into())
        }
        Ok(()) if start.elapsed() > PATIENCE => format!("took {:?}", start.elapsed()),
        Ok(()) => return None,
    };
    Some(Failure {
        target: target.name,
        what,
        input,
    })
}

/// Runs the seeds and changed copies of them. Returns the number of inputs, and the failures up
/// to the tenth. The seed fixes the inputs, but not how many fit into a time.
pub fn campaign(
    root: &Path,
    target: &Target,
    seed: u64,
    until: Until,
) -> Result<(u64, Vec<Failure>)> {
    let seeds = seeds(root, target)?;
    let mut random = Random(seed);
    let start = Instant::now();
    let mut failures: Vec<Failure> = seeds
        .iter()
        .filter_map(|s| attempt(target, s.clone()))
        .collect();
    let mut n = seeds.len() as u64;
    let more = |n| match until {
        Until::Inputs(end) => n < end,
        Until::Time(t) => start.elapsed() < t,
    };
    while more(n) && failures.len() < 10 {
        n += 1;
        let from = &seeds[random.below(seeds.len() as u32) as usize];
        let input = match target.name {
            // These take any bytes as valid input, so nothing has to be preserved.
            "decode" | "core" => (0..random.below(512))
                .map(|_| random.word() as u8)
                .collect(),
            "gdb" => checksums(&mutate(from, &mut random)),
            _ => mutate(from, &mut random),
        };
        failures.extend(attempt(target, input));
    }
    Ok((n, failures))
}

/// Stores the inputs of failures and returns one line for each.
pub fn keep(root: &Path, failures: &[Failure]) -> Result<Vec<String>> {
    let dir = root.join("target/verify/fuzz");
    std::fs::create_dir_all(&dir)?;
    let mut lines = vec![];
    for (i, f) in failures.iter().enumerate() {
        let path = dir.join(format!("{}-{i}", f.target));
        std::fs::write(&path, &f.input)?;
        lines.push(format!("{}: {} ({})", f.target, f.what, path.display()));
    }
    Ok(lines)
}

/// Runs one stored input again.
pub fn replay(name: &str, path: &str) -> Result<()> {
    let target = TARGETS.iter().find(|t| t.name == name);
    let target = target.ok_or_else(|| format!("no fuzz target {name}"))?;
    let input = std::fs::read(repo::root().join(path))?;
    match attempt(target, input) {
        None => Ok(()),
        Some(f) => Err(format!("{}: {}", f.target, f.what).into()),
    }
}
