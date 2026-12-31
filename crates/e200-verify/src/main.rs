//! Command line of the verification tools. `e200-verify` without arguments prints the usage.
#![forbid(unsafe_code)]

use e200_verify::{
    Result, audit, differential, equivalence, fuzz, gdb, manifest, record, repo, trace, workload,
};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
usage: e200-verify <command>

  record [cargo test arguments]   run the tests and save the outcomes
  trace                           check requirement links and write the matrix
  differential [--cases N] [--seed N] [--profile NAME] [--form ID-PREFIX]
                                  compare single instructions with the QEMU binary
  equivalence [--steps N] [--seed N] [--micros N]
                                  compare the native and the WebAssembly build
  fuzz [--seconds N] [--seed N] [--target NAME [--input FILE]]
                                  run changed inputs, or one stored input again
  manifest                        write the capability manifest
  audit [--write]                 check the dependency list, or update it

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

fn record(root: &Path, args: &[String]) -> Result<()> {
    let run = record::run(root, args)?;
    save(
        &out_dir(root)?.join("run.json"),
        &serde_json::to_string_pretty(&run)?,
    )?;
    let failed: Vec<String> = run
        .tests
        .iter()
        .filter(|t| t.outcome == record::Outcome::Failed)
        .map(|t| format!("failed: {} {}", t.source, t.name))
        .collect();
    let not_run = run
        .tests
        .iter()
        .filter(|t| t.outcome == record::Outcome::NotRun);
    println!(
        "{} tests, {} failed, {} not run",
        run.tests.len(),
        failed.len(),
        not_run.count()
    );
    verdict("record", &failed)
}

fn trace(root: &Path) -> Result<()> {
    let dir = out_dir(root)?;
    let path = dir.join("run.json");
    let run = path
        .exists()
        .then(|| record::Run::load(&path))
        .transpose()?;
    let (matrix, errors) = trace::build(root, run.as_ref())?;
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
fn differential(root: &Path, args: &[String]) -> Result<()> {
    if gdb::binary().is_none() {
        println!(
            "differential: not run, no QEMU binary at {} or in E200_QEMU",
            gdb::QEMU
        );
        return Ok(());
    }
    let known = differential::known(&std::fs::read_to_string(root.join(differential::KNOWN))?)?;
    let (cases, seed) = (number(args, "--cases", 20)?, number(args, "--seed", 1)?);
    let profile = option(args, "--profile");
    let mut open = vec![];
    let mut report = String::new();
    for t in differential::TARGETS {
        if profile.is_some_and(|p| p != t.profile) {
            continue;
        }
        let s = differential::campaign(*t, seed, cases as usize, &known, option(args, "--form"))?;
        let (text, unknown) = differential::report(&s, &known);
        print!("{}", text.lines().next().unwrap_or(""));
        println!(" {} unclassified groups", unknown.len());
        report += &text;
        open.extend(unknown);
    }
    save(&out_dir(root)?.join("differential.md"), &report)?;
    verdict("differential", &open)
}

fn audit(root: &Path, write: bool) -> Result<()> {
    let meta = audit::metadata(root)?;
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

/// Reference: Req: QPV-002, VFY-009, plans/20261230_215228_e200-sim-parallel-build.md
fn equivalence(root: &Path, args: &[String]) -> Result<()> {
    let (steps, seed) = (number(args, "--steps", 5000)?, number(args, "--seed", 1)?);
    let module = std::fs::read(equivalence::build(root)?)?;
    let mut guest = equivalence::Guest::new(&module)?;
    let (bytes, mut wrong) = equivalence::compare(&mut guest, seed as u32, steps as u32)?;
    println!(
        "{} cases of {steps} steps, {bytes} bytes of records compared, {} different",
        workload::cases(),
        wrong.len()
    );
    match equivalence::blink5(root) {
        None => println!("Blink5: not run, the file is missing"),
        Some(elf) => {
            // Blink5 sets up its pins at 16.2 ms and changes the first at 62.0 ms.
            let micros = number(args, "--micros", 65_000)? as u32;
            let (record, found) = equivalence::compare_bench(&mut guest, &elf, micros)?;
            println!(
                "Blink5 for {micros} us, {} bytes, {} edges, {} different",
                record.len(),
                record.matches("Edge {").count(),
                usize::from(found.is_some())
            );
            save(&out_dir(root)?.join("blink5.txt"), &record)?;
            wrong.extend(found.map(|f| format!("Blink5: {f}")));
        }
    }
    verdict("equivalence", &wrong)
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

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = repo::root();
    let done = match args.first().map(String::as_str) {
        Some("record") => record(&root, &args[1..]),
        Some("trace") => trace(&root),
        Some("differential") => differential(&root, &args[1..]),
        Some("equivalence") => equivalence(&root, &args[1..]),
        Some("fuzz") => fuzz(&root, &args[1..]),
        Some("manifest") => capability_manifest(&root),
        Some("audit") => audit(&root, args.iter().any(|a| a == "--write")),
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
