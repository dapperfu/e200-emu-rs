//! `e200-sim`: the command line of the simulator. `docs/cli.html` describes it.
#![forbid(unsafe_code)]

#[macro_use]
mod exit;
mod args;
mod bare;
mod catalog;
mod engine;
mod execute;
mod firmware;
mod report;
mod run;
mod select;
mod serve;
mod test;

use args::{Args, Command};
use exit::{Exit, Outcome, Result, config};
use std::io::{ErrorKind, Write};
use std::process::ExitCode;

type Run = fn(&Args) -> Result<Outcome>;

const COMMANDS: &[(Command, Run)] = &[
    (run::RUN, run::run),
    (run::CORE, run::core),
    (run::GDB, run::gdb),
    (test::TEST, test::test),
    (serve::SERVE, serve::serve),
    (firmware::INSPECT, firmware::inspect),
    (firmware::DISASM, firmware::disasm),
    (catalog::DEVICES, catalog::devices),
    (catalog::BOARDS, catalog::boards),
    (catalog::CAPABILITIES, catalog::capabilities),
];

const VERSION: &str = concat!("e200-sim ", env!("CARGO_PKG_VERSION"), "\n");

/// Reference: Req: CLI-008, plans/20261230_215228_e200-sim-parallel-build.md
fn help() -> String {
    let mut out = "Simulator for NXP e200 microcontrollers.\n\nUsage: e200-sim COMMAND [OPTIONS]\n\nCommands:\n"
        .to_owned();
    for (c, _) in COMMANDS {
        out += &format!("  {:<13} {}\n", c.name, c.about);
    }
    out + "\n'e200-sim COMMAND --help' describes a command. --version prints the version.\n\n"
        + exit::TABLE
}

/// Reference: Req: CLI-001, plans/20261230_215228_e200-sim-parallel-build.md
fn execute(mut words: Vec<String>) -> Result<Outcome> {
    if words.is_empty() {
        return Err(config(format!("no command\n\n{}", help().trim_end())));
    }
    let name = words.remove(0);
    let find = |name: &str| {
        let found = COMMANDS.iter().find(|(c, _)| c.name == name);
        found.ok_or_else(|| config(format!("unknown command '{name}'. See 'e200-sim --help'")))
    };
    match name.as_str() {
        "--version" | "-V" | "version" => return Ok(VERSION.to_owned().into()),
        "--help" | "-h" | "help" => {
            return Ok(match words.first() {
                None => help().into(),
                Some(n) => find(n)?.0.help().into(),
            });
        }
        _ => {}
    }
    let (command, run) = find(&name)?;
    let options = words.iter().take_while(|w| *w != "--");
    if options.into_iter().any(|w| w == "--help" || w == "-h") {
        return Ok(command.help().into());
    }
    run(&command.parse(words)?)
}

fn main() -> ExitCode {
    let words: std::result::Result<Vec<_>, _> = std::env::args_os()
        .skip(1)
        .map(|a| a.into_string())
        .collect();
    let result = match words {
        Ok(w) => execute(w),
        Err(w) => Err(config(format!("{}: not valid UTF-8", w.display()))),
    };
    let outcome = result.unwrap_or_else(|f| Outcome {
        text: String::new(),
        exit: f.exit,
        note: Some(f.message),
    });
    let mut out = std::io::stdout().lock();
    let written = out
        .write_all(outcome.text.as_bytes())
        .and_then(|()| out.flush());
    if let Some(note) = outcome.note {
        say!("e200-sim: {note}");
    }
    match written {
        // The reader has seen enough, as in `e200-sim disasm FILE | head`.
        Err(e) if e.kind() != ErrorKind::BrokenPipe => {
            say!("e200-sim: standard output: {e}");
            ExitCode::from(Exit::Configuration as u8)
        }
        _ => ExitCode::from(outcome.exit as u8),
    }
}
