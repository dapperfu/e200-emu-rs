//! Command line of the verification tools. `e200-verify` without arguments prints the usage.
#![forbid(unsafe_code)]

use e200_verify::{Result, record, repo, trace};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
usage: e200-verify <command>

  record [cargo test arguments]   run the tests and save the outcomes
  trace                           check requirement links and write the matrix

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

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = repo::root();
    let done = match args.first().map(String::as_str) {
        Some("record") => record(&root, &args[1..]),
        Some("trace") => trace(&root),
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
