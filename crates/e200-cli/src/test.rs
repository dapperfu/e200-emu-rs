//! The command that runs scenarios.

use crate::args::{Args, Command, opt};
use crate::engine;
use crate::exit::{Exit, Failure, Outcome, Result, config};
use crate::select::NO_SKIP;
use e200_debug::{Firmware, MAX_FILE};
use sim_mcu::control::{Fidelity, Image, SimConfig, SimControl};
use sim_native::files;
use sim_scenario::{Factory, Report, Scenario, Verdict, to_junit};
use std::fmt::Write;
use std::path::Path;

/// A scenario is written by hand, so this is generous.
const MAX_SCENARIO: u64 = 16 << 20;

pub const TEST: Command = Command {
    name: "test",
    operands: ("SCENARIO...", 1, usize::MAX),
    about: "Run scenario files and report each verdict: pass, fail, inconclusive or error.",
    notes: "Firmware paths in a scenario are relative to the current directory. With several files,\n\
            the exit status is the first that applies of 2, 5, 3, 1, 4 and 0.",
    options: &[&[
        opt(
            "check",
            "",
            "Only check the files. Nothing is printed when they are correct.",
        ),
        opt(
            "capture",
            "FILE",
            "Write the recorded signals as VCD. For one scenario.",
        ),
        opt(
            "report",
            "FILE",
            "Write the JSON report to a file. For one scenario.",
        ),
        opt(
            "junit",
            "FILE",
            "Write the verdicts of all scenarios as JUnit XML.",
        ),
        opt("json", "", "Print the JSON report. For one scenario."),
        NO_SKIP,
    ]],
};

/// Builds simulations for the scenario runner and remembers why it could not.
struct Devices {
    build: engine::Build,
    skip_idle: bool,
    failure: Option<Failure>,
}

impl Factory for Devices {
    fn fidelity(&self, _: &SimConfig) -> Fidelity {
        engine::FIDELITY
    }
    fn image(&mut self, file: &[u8]) -> std::result::Result<Image, String> {
        Firmware::parse(file)
            .map(|f| f.image)
            .map_err(|e| e.to_string())
    }
    fn build(&mut self, config: &SimConfig) -> std::result::Result<Box<dyn SimControl>, String> {
        let built = (self.build)(config).map(|mut sim| {
            sim.skip_idle(self.skip_idle);
            sim
        });
        built.map_err(|e| {
            let message = e.message.clone();
            self.failure = Some(e);
            message
        })
    }
}

/// Purpose: Tell a test that failed from one that did not work.
/// Constraints: Only a pass gives success. A report without evidence belongs to a scenario that
/// never started.
/// Reference: Req: CLI-007, SAFE-009, SCN-014, plans/20261230_215228_e200-sim-parallel-build.md
fn exit(report: &Report, failure: Option<&Failure>) -> Exit {
    match report.verdict {
        Verdict::Pass => Exit::Success,
        Verdict::Fail => Exit::Failed,
        Verdict::Inconclusive => Exit::Inconclusive,
        Verdict::Error if report.evidence.is_some() => Exit::Simulation,
        Verdict::Error => failure.map_or(Exit::Configuration, |f| f.exit),
    }
}

fn worst(all: &[Exit]) -> Exit {
    use Exit::*;
    let order = [Configuration, Unavailable, Simulation, Failed, Inconclusive];
    order
        .into_iter()
        .find(|e| all.contains(e))
        .unwrap_or(Success)
}

fn read(path: &str) -> Result<String> {
    files::read_text(Path::new(path), MAX_SCENARIO).map_err(config)
}

/// Reference: Req: CLI-004, SCN-001, SCN-006, SCN-017, SCN-018, SCN-020, plans/20261230_215228_e200-sim-parallel-build.md
pub fn test(args: &Args) -> Result<Outcome> {
    test_with(args, engine::build)
}

fn test_with(args: &Args, build: engine::Build) -> Result<Outcome> {
    if args.flag("check") {
        return check(args);
    }
    let several = args.operands.len() > 1;
    if let Some(o) = ["capture", "report", "json"]
        .iter()
        .find(|o| several && args.flag(o))
    {
        return Err(config(format!("--{o} works with one scenario")));
    }
    let mut text = String::new();
    let mut exits = vec![];
    let mut reports = vec![];
    for path in &args.operands {
        let mut devices = Devices {
            build,
            skip_idle: !args.flag("no-idle-skip"),
            failure: None,
        };
        let mut firmware =
            |path: &str| files::read(Path::new(path), MAX_FILE as u64).map_err(|e| e.to_string());
        let report = sim_scenario::run(path, &read(path)?, &mut firmware, &mut devices);
        exits.push(exit(&report, devices.failure.as_ref()));
        summary(&mut text, &report);
        reports.push(report);
    }
    let save = |name: &str, content: &dyn Fn() -> String| match args.get(name) {
        None => Ok(()),
        Some(to) => files::write_atomic(Path::new(to), content().as_bytes())
            .map_err(|e| config(format!("--{name} {to}: {e}"))),
    };
    save("junit", &|| to_junit(&reports))?;
    if let [report] = reports.as_slice() {
        // A scenario that never started has no signals. An empty file would hide that.
        if report.evidence.is_some() {
            save("capture", &|| report.to_vcd())?;
        }
        save("report", &|| report.to_json())?;
        if args.flag("json") {
            text = report.to_json();
        }
    }
    let exit = worst(&exits);
    let bad = exits.iter().filter(|e| **e != Exit::Success).count();
    Ok(Outcome {
        text,
        exit,
        note: (bad > 0).then(|| match reports.as_slice() {
            [r] => format!("{}: {}: {}", r.name, r.verdict, reason(r)),
            _ => format!("{bad} of {} scenarios did not pass", exits.len()),
        }),
    })
}

fn reason(r: &Report) -> String {
    let failed = r
        .assertions
        .iter()
        .filter(|a| a.verdict != Verdict::Pass)
        .count();
    match (&r.evidence, failed) {
        (None, _) | (_, 0) => r.completion.reason.clone(),
        (_, n) => format!("{n} of {} assertions did not pass", r.assertions.len()),
    }
}

fn summary(out: &mut String, r: &Report) {
    let _ = writeln!(out, "{}: {}", r.name, r.verdict);
    for r in &r.resets {
        let text = format!("{} {} resets: {}", r.device, r.kind, r.count);
        let _ = writeln!(out, "  {text}, first at {} ps, by {}", r.first_ps, r.cause);
    }
    for f in &r.memory_cell_faults {
        let (device, bits, time) = (&f.device, f.wrong_bits, &f.time_ps);
        let _ = writeln!(
            out,
            "  injected memory cell fault: {device} at 0x{:08X}, {bits} wrong bits, from {time} ps on",
            f.address
        );
    }
    if r.completion.verdict != Verdict::Pass || r.verdict != Verdict::Pass {
        let _ = writeln!(
            out,
            "  run: {}",
            r.completion.reason.replace('\n', "\n    ")
        );
    }
    if r.evidence.is_none() {
        return;
    }
    for a in r.assertions.iter().filter(|a| a.verdict != Verdict::Pass) {
        let _ = writeln!(
            out,
            "  {}: {}: expected {}, observed {}",
            a.id, a.verdict, a.expected, a.observed
        );
    }
}

fn check(args: &Args) -> Result<Outcome> {
    let mut problems = vec![];
    for path in &args.operands {
        let errors = match Scenario::parse(&read(path)?).map_err(|e| vec![e]) {
            Ok(s) => s.plan().err().unwrap_or_default(),
            Err(e) => e,
        };
        problems.extend(errors.iter().map(|e| format!("{path}: {e}")));
    }
    if problems.is_empty() {
        return Ok(String::new().into());
    }
    Err(config(problems.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_kernel::SimTime;
    use sim_mcu::control::StopReason;
    use sim_mcu::fake::FakeSim;
    use sim_nets::Drive;

    const ELF: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../e200-debug/tests/data/inline.elf"
    );

    /// A pretended firmware that raises PA0 at 5 ms.
    fn fake(c: &SimConfig) -> Result<Box<dyn SimControl>> {
        let mut sim = FakeSim::new(c.clone(), &["dut.PA0"]);
        sim.script_output(SimTime(0), "dut.PA0", Drive::strong(false))
            .unwrap();
        let rise = SimTime(5_000_000_000);
        sim.script_output(rise, "dut.PA0", Drive::strong(true))
            .unwrap();
        Ok(Box::new(sim))
    }
    /// The same, but it meets something unsupported at 7 ms.
    fn broken(c: &SimConfig) -> Result<Box<dyn SimControl>> {
        let mut sim = FakeSim::new(c.clone(), &["dut.PA0"]);
        let message = "a test".into();
        let stop = StopReason::Unsupported { message };
        sim.script_stop(SimTime(7_000_000_000), stop).unwrap();
        Ok(Box::new(sim))
    }

    /// Runs a scenario with one assertion and returns the outcome and the folder of its files.
    fn outcome(name: &str, assertion: &str, build: engine::Build) -> (Outcome, std::path::PathBuf) {
        let unique = format!("e200-cli-test-{}-{name}", std::process::id());
        let folder = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&folder).unwrap();
        let scenario = format!(
            "schema: 1\nname: {name}\ndevices:\n  dut:\n    device: MPC5744P\n    \
             revision: \"2\"\n    firmware: {{path: \"{ELF}\"}}\nduration: 10ms\n\
             assertions:\n{assertion}"
        );
        let file = |n: &str| folder.join(n).display().to_string();
        std::fs::write(file("s.yaml"), scenario).unwrap();
        let words = [
            file("s.yaml"),
            "--capture".into(),
            file("s.vcd"),
            "--junit".into(),
            file("s.xml"),
            "--json".into(),
        ];
        let args = TEST.parse(words).unwrap();
        (test_with(&args, build).unwrap(), folder)
    }

    #[test]
    fn each_verdict_has_its_exit_status_and_files() {
        let level = |at: &str, level: &str| {
            format!("  - {{id: one, level_at: {{signal: dut.PA0, at: {at}, equals: {level}}}}}\n")
        };
        let cases: [(&str, String, engine::Build, Exit); 4] = [
            ("pass", level("6ms", "high"), fake, Exit::Success),
            ("fail", level("4ms", "high"), fake, Exit::Failed),
            ("inconclusive", "  []\n".into(), fake, Exit::Inconclusive),
            ("error", level("4ms", "high"), broken, Exit::Simulation),
        ];
        for (name, assertion, build, exit) in cases {
            let (o, folder) = outcome(name, &assertion, build);
            assert_eq!(o.exit, exit, "{name}: {}", o.text);
            assert_eq!(o.note.is_none(), exit == Exit::Success);
            assert!(
                o.text.contains(&format!("\"verdict\": \"{name}\"")),
                "{}",
                o.text
            );
            let read = |n: &str| std::fs::read_to_string(folder.join(n)).unwrap();
            assert!(read("s.vcd").contains("$enddefinitions"));
            assert!(read("s.xml").contains("<testsuite "));
            std::fs::remove_dir_all(&folder).unwrap();
        }
    }

    #[test]
    fn only_passes_give_success() {
        use Exit::*;
        assert_eq!(worst(&[Success, Success]), Success);
        assert_eq!(worst(&[Success, Inconclusive]), Inconclusive);
        assert_eq!(worst(&[Inconclusive, Failed]), Failed);
        assert_eq!(worst(&[Failed, Simulation, Success]), Simulation);
        assert_eq!(worst(&[Unavailable, Configuration]), Configuration);
    }
}
