//! The example scenarios with their real firmware on the bench.
mod support;
use e200_debug::Firmware;
use sim_board::Bench;
use sim_mcu::control::*;
use sim_scenario::{Factory, Report, Verdict, run};
use std::path::Path;
use support::*;

struct Benches;

impl Factory for Benches {
    fn fidelity(&self, _: &SimConfig) -> Fidelity {
        Fidelity::InstructionTimed
    }
    fn image(&mut self, file: &[u8]) -> Result<Image, String> {
        Ok(Firmware::parse(file).map_err(|e| e.to_string())?.image)
    }
    fn build(&mut self, config: &SimConfig) -> Result<Box<dyn SimControl>, String> {
        let bench = Bench::new(config.clone()).map_err(|e| e.to_string())?;
        Ok(Box::new(bench))
    }
}

/// `None` when the firmware is absent.
fn play(name: &str, edit: fn(String) -> String) -> Option<Report> {
    if elf_files().is_empty() {
        return None;
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scenarios");
    let text = edit(std::fs::read_to_string(path.join(name)).unwrap());
    let mut files = |path: &str| {
        let path = firmware_root().join(path.strip_prefix("firmware/").unwrap());
        std::fs::read(path).map_err(|e| e.to_string())
    };
    Some(run(name, &text, &mut files, &mut Benches))
}

fn passes(name: &str) -> usize {
    check(name, |text| text)
}
/// The number of assertions that passed.
fn check(name: &str, edit: fn(String) -> String) -> usize {
    play(name, edit).map_or(0, |r| {
        assert_eq!(r.verdict, Verdict::Pass, "{r:#?}");
        // The scenarios name the board without its revision.
        let evidence = r.evidence.as_ref().unwrap();
        let board = evidence.devices[0].board.as_deref();
        assert_eq!(board, Some("DEVKIT-MPC5744P-rev-E1"));
        r.assertions.len()
    })
}

/// Removes the text from `from` up to `to`.
fn cut(text: &mut String, from: &str, to: &str) {
    let start = text.find(from).unwrap();
    let end = start + text[start..].find(to).unwrap();
    text.replace_range(start..end, "");
}

/// The five LEDs, the heartbeat of the red LED, the common return, and the blue LED that
/// follows the potentiometer.
///
/// Reference: Req: ACC-002, ACC-012, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies SW-006.
#[test]
fn blink5() {
    passes("blink5.yaml");
}
#[test]
fn buttons_pot_can() {
    passes("buttons-pot-can.yaml");
}
/// The lane change to the left with the limits of the whole scenario, up to its end at 3.5 s.
/// Verifies ACC-005.
#[test]
fn turn_signal_left() {
    let count = check("turn-signal.yaml", |mut text| {
        cut(&mut text, "  - {id: hold right,", "\nassertions:");
        cut(&mut text, "  - {id: right-reacts,", "  # Byte 0 bit 3");
        cut(&mut text, "  # Mode 3,", "  - {id: can-hazard,");
        cut(&mut text, "  - {id: can-hazard,", "\n");
        let text = text.replace("duration: 12s", "duration: 3600ms");
        text.replace("5000ms", "3600ms")
    });
    assert!(count == 8 || elf_files().is_empty(), "{count} assertions");
}
/// Verifies ACC-005.
#[test]
#[ignore = "12 s of virtual time: run it in release mode with --ignored"]
fn turn_signal() {
    passes("turn-signal.yaml");
}
