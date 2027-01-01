//! Command line of the verification tools. `e200-verify` without arguments prints the usage.
#![forbid(unsafe_code)]

use e200_verify::record::{Check, Outcome, ProgramRun};
use e200_verify::{
    Result, audit, differential, equivalence, fuzz, gdb, layout, manifest, notices, programs,
    record, repo, trace, workload,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
usage: e200-verify <command>

  record [--acceptance] [--comparisons] [cargo test arguments]
                                  run the tests and save the outcomes. The options add the
                                  scenarios with real firmware, and the comparisons with
                                  WebAssembly and QEMU
  trace                           check requirement links and write the matrix
  differential [--cases N] [--seed N] [--profile NAME] [--form ID-PREFIX]
                                  compare single instructions with the QEMU binary
  equivalence [--steps N] [--seed N] [--micros N]
                                  compare the native and the WebAssembly build
  fuzz [--seconds N] [--seed N] [--target NAME [--input FILE]]
                                  run changed inputs, or one stored input again
  manifest                        write the capability manifest
  notices DIR [--target TRIPLE]   write the license texts that a package for this system, or for
                                  the given one, needs
  audit [--write]                 check the dependency list, or update it
  layout [--write]                check the stored types against the snapshot version, or record
                                  them

Results go to target/verify.";

fn out_dir(root: &Path) -> Result<PathBuf> {
    let dir = root.join("target/verify");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn save(path: &Path, text: &str) -> Result<()> {
    std::fs::write(path, text)?;
    println!("wrote {}", path.display());
    Ok(())
}

/// Fails with the list of problems, if there are any.
fn verdict(what: &str, errors: &[String]) -> Result<()> {
    for e in errors {
        eprintln!("{e}");
    }
    match errors.len() {
        0 => Ok(()),
        n => Err(format!("{what}: {n} problems").into()),
    }
}

/// Fails when a check of the program failed.
fn conclude(run: &ProgramRun) -> Result<()> {
    let bad = run.checks.iter().filter(|c| c.outcome == Outcome::Failed);
    let text: Vec<String> = bad.map(|c| format!("{}: {}", c.name, c.detail)).collect();
    verdict(&run.source, &text)
}

fn record(root: &Path, args: &[String]) -> Result<()> {
    let (extra, args): (Vec<String>, Vec<String>) = args
        .iter()
        .cloned()
        .partition(|a| a == "--acceptance" || a == "--comparisons");
    let mut run = record::run(root, &args)?;
    if extra.iter().any(|a| a == "--acceptance") {
        run.programs.extend(programs::acceptance(root)?);
    }
    if extra.iter().any(|a| a == "--comparisons") {
        // A comparison that cannot start is a failure, but the other results stay.
        let kept = |source: &str, result: Result<ProgramRun>| {
            result.unwrap_or_else(|e| ProgramRun {
                source: source.into(),
                inputs: BTreeMap::new(),
                checks: vec![Check::new("(start)", Outcome::Failed, e.to_string())],
            })
        };
        let result = equivalence(root, &[]);
        run.programs.push(kept(programs::EQUIVALENCE, result));
        let result = differential(root, &[]);
        run.programs.push(kept(programs::DIFFERENTIAL, result));
    }
    if repo::revision(root)? != run.revision {
        return Err("the working tree changed revision during the run".into());
    }
    save(
        &out_dir(root)?.join("run.json"),
        &serde_json::to_string_pretty(&run)?,
    )?;
    let tests = run.tests.iter().map(|t| (&t.source, &t.name, t.outcome));
    let checks = run
        .programs
        .iter()
        .flat_map(|p| p.checks.iter().map(|c| (&p.source, &c.name, c.outcome)));
    let mut failed = vec![];
    for (what, all) in [
        ("tests", tests.collect::<Vec<_>>()),
        ("checks of programs", checks.collect()),
    ] {
        let count = |o: Outcome| all.iter().filter(|t| t.2 == o).count();
        println!(
            "{} {what}, {} failed, {} not run, {} undecided",
            all.len(),
            count(Outcome::Failed),
            count(Outcome::NotRun),
            count(Outcome::Inconclusive)
        );
        let bad = all.iter().filter(|t| t.2 == Outcome::Failed);
        failed.extend(bad.map(|(source, name, _)| format!("failed: {source} {name}")));
    }
    for p in &run.programs {
        let bad = p.checks.iter().filter(|c| c.outcome == Outcome::Failed);
        bad.for_each(|c| println!("{} {}: {}", p.source, c.name, c.detail));
    }
    verdict("record", &failed)
}

fn trace(root: &Path) -> Result<()> {
    let dir = out_dir(root)?;
    let path = dir.join("run.json");
    let run = path
        .exists()
        .then(|| record::Run::load(&path))
        .transpose()?;
    let (matrix, errors) = trace::build(root, run.as_ref(), &programs::claims(root)?)?;
    save(
        &dir.join("trace.json"),
        &serde_json::to_string_pretty(&matrix)?,
    )?;
    save(&dir.join("trace.md"), &trace::report(&matrix))?;
    if run.is_some_and(|r| r.revision != matrix.revision) {
        println!("note: the recorded test run is from another revision");
    }
    verdict("trace", &errors)
}

/// The value after `name` in the arguments.
fn option<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let i = args.iter().position(|a| a == name)?;
    args.get(i + 1).map(String::as_str)
}

fn number(args: &[String], name: &str, default: u64) -> Result<u64> {
    let Some(text) = option(args, name) else {
        return Ok(default);
    };
    text.parse()
        .map_err(|_| format!("{name} {text}: not a number").into())
}

/// Reference: Req: QUAL-013, plans/20261230_215228_e200-sim-parallel-build.md
fn differential(root: &Path, args: &[String]) -> Result<ProgramRun> {
    let mut run = ProgramRun {
        source: programs::DIFFERENTIAL.into(),
        ..ProgramRun::default()
    };
    let Some(qemu) = gdb::binary() else {
        println!(
            "differential: not run, no QEMU binary at {} or in E200_QEMU",
            gdb::QEMU
        );
        let missing = Check::new("(run)", Outcome::NotRun, "no QEMU binary");
        run.checks.push(missing);
        return Ok(run);
    };
    run.inputs = BTreeMap::from([
        (
            "qemu-system-e200".into(),
            programs::digest(Path::new(&qemu))?,
        ),
        (
            differential::KNOWN.into(),
            programs::digest(&root.join(differential::KNOWN))?,
        ),
    ]);
    let known = differential::known(&std::fs::read_to_string(root.join(differential::KNOWN))?)?;
    let (cases, seed) = (number(args, "--cases", 20)?, number(args, "--seed", 1)?);
    let profile = option(args, "--profile");
    let mut report = String::new();
    for t in differential::TARGETS {
        if profile.is_some_and(|p| p != t.profile) {
            continue;
        }
        let s = differential::campaign(*t, seed, cases as usize, &known, option(args, "--form"))?;
        let (text, unknown) = differential::report(&s, &known);
        let first = text.lines().next().unwrap_or("");
        println!("{first} {} unclassified groups", unknown.len());
        report += &text;
        let (outcome, detail) = match unknown.len() {
            0 => (Outcome::Passed, first.to_string()),
            _ => (Outcome::Failed, unknown.join("\n")),
        };
        run.checks.push(Check::new(t.profile, outcome, detail));
    }
    save(&out_dir(root)?.join("differential.md"), &report)?;
    Ok(run)
}

fn audit(root: &Path, write: bool) -> Result<()> {
    let meta = audit::metadata_with_spice(root, &[])?;
    let rows = audit::inventory(&meta)?;
    let path = root.join(audit::DOCUMENT);
    let mut document = std::fs::read_to_string(&path)?;
    if write {
        document = audit::updated(&document, &rows);
        save(&path, &document)?;
    }
    let with = rows.iter().filter(|r| r.unsafe_uses != Some(0)).count();
    println!("{} dependencies, {with} with unsafe code", rows.len());
    let mut wrong = audit::problems(root, &meta, &document)?;
    if audit::stale(&document, &rows) {
        wrong.push(format!(
            "{} does not match Cargo.lock: run `e200-verify audit --write`",
            audit::DOCUMENT
        ));
    }
    verdict("audit", &wrong)
}

/// Reference: Req: SNAP-005, plans/20261230_215228_e200-sim-parallel-build.md
fn layout(root: &Path, write: bool) -> Result<()> {
    let path = root.join(layout::RECORD);
    let present = layout::current(root)?;
    let difference = layout::compare(
        &std::fs::read_to_string(&path).unwrap_or_default(),
        &present,
    );
    if write {
        if let Err(message) = difference {
            println!("before: {message}");
        }
        return save(&path, &present);
    }
    Ok(difference?)
}

/// Reference: Req: QPV-002, VFY-009, plans/20261230_215228_e200-sim-parallel-build.md
fn equivalence(root: &Path, args: &[String]) -> Result<ProgramRun> {
    let (steps, seed) = (number(args, "--steps", 5000)?, number(args, "--seed", 1)?);
    let path = equivalence::build(root)?;
    let module = std::fs::read(&path)?;
    let mut run = ProgramRun {
        source: programs::EQUIVALENCE.into(),
        inputs: BTreeMap::from([("wasm_guest.wasm".into(), programs::digest(&path)?)]),
        checks: vec![],
    };
    let mut add = |name: &str, seen: String, wrong: &[String]| {
        println!("{name}: {seen}, {} different", wrong.len());
        run.checks.push(match wrong {
            [] => Check::new(name, Outcome::Passed, seen),
            _ => Check::new(name, Outcome::Failed, wrong.join("\n")),
        });
    };
    let mut guest = equivalence::Guest::new(&module)?;
    let (bytes, wrong) = equivalence::compare(&mut guest, seed as u32, steps as u32)?;
    let cases = workload::cases();
    let seen = format!("{cases} cases of {steps} steps, {bytes} bytes of records compared");
    add("programs", seen, &wrong);
    match equivalence::blink5(root) {
        None => {
            println!("Blink5: not run, the file is missing");
            let missing = Check::new("Blink5", Outcome::NotRun, "the file is missing");
            run.checks.push(missing);
        }
        Some(elf) => {
            // Blink5 sets up its pins at 16.2 ms and changes the first at 62.0 ms.
            let micros = number(args, "--micros", 65_000)? as u32;
            let (record, found) = equivalence::compare_bench(&mut guest, &elf, micros)?;
            let edges = record.matches("Edge {").count();
            let seen = format!("{micros} us, {} bytes, {edges} edges", record.len());
            add("Blink5", seen, found.as_slice());
            save(&out_dir(root)?.join("blink5.txt"), &record)?;
            run.inputs.insert("Blink5.elf".into(), programs::hash(&elf));
        }
    }
    Ok(run)
}

/// Reference: Req: QUAL-012, plans/20261230_215228_e200-sim-parallel-build.md
fn fuzz(root: &Path, args: &[String]) -> Result<()> {
    let name = option(args, "--target");
    if let (Some(target), Some(input)) = (name, option(args, "--input")) {
        return fuzz::replay(target, input);
    }
    let seconds = std::time::Duration::from_secs(number(args, "--seconds", 5)?);
    let seed = number(args, "--seed", 1)?;
    let mut wrong = vec![];
    for t in &fuzz::TARGETS {
        if name.is_some_and(|n| n != t.name) {
            continue;
        }
        let (inputs, failures) = fuzz::campaign(root, t, seed, fuzz::Until::Time(seconds))?;
        println!("{}: {inputs} inputs, {} failed", t.name, failures.len());
        wrong.extend(fuzz::keep(root, &failures)?);
    }
    verdict("fuzz", &wrong)
}

/// Reference: Req: LOG-001, MCU-032, plans/20261230_215228_e200-sim-parallel-build.md
fn capability_manifest(root: &Path) -> Result<()> {
    let m = manifest::build(root)?;
    let dir = out_dir(root)?;
    let json = serde_json::to_string_pretty(&m)?;
    save(&dir.join("capabilities.json"), &json)?;
    save(&dir.join("capabilities.md"), &manifest::report(&m))
}

/// Rationale: This program does not build on Windows, so Linux writes the texts for both.
/// Reference: Req: PKG-010, plans/20261231_183701_bundle-e200-spice.md
fn write_notices(root: &Path, args: &[String]) -> Result<()> {
    let dir = args.first().filter(|a| !a.starts_with("--"));
    let dir = Path::new(dir.ok_or("notices needs a folder")?);
    let target = option(args, "--target").map_or_else(notices::host, |t| Ok(t.to_owned()))?;
    let meta = audit::metadata_with_spice(root, &["--filter-platform", &target])?;
    let text = notices::notices(root, &meta)?;
    std::fs::create_dir_all(dir)?;
    save(&dir.join(notices::NOTICES), &text)?;
    let rust = std::fs::read_to_string(notices::rust_notices()?)?;
    save(&dir.join(notices::RUST_NOTICES), &rust)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = repo::root();
    let done = match args.first().map(String::as_str) {
        Some("record") => record(&root, &args[1..]),
        Some("trace") => trace(&root),
        Some("differential") => differential(&root, &args[1..]).and_then(|r| conclude(&r)),
        Some("equivalence") => equivalence(&root, &args[1..]).and_then(|r| conclude(&r)),
        Some("fuzz") => fuzz(&root, &args[1..]),
        Some("manifest") => capability_manifest(&root),
        Some("notices") => write_notices(&root, &args[1..]),
        Some("audit") => audit(&root, args.iter().any(|a| a == "--write")),
        Some("layout") => layout(&root, args.iter().any(|a| a == "--write")),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
