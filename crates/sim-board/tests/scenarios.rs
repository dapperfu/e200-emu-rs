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
fn play(name: &str) -> Option<Report> {
    if elf_files().is_empty() {
        return None;
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scenarios");
    let text = std::fs::read_to_string(path.join(name)).unwrap();
    let mut files = |path: &str| {
        let path = firmware_root().join(path.strip_prefix("firmware/").unwrap());
        std::fs::read(path).map_err(|e| e.to_string())
    };
    Some(run(name, &text, &mut files, &mut Benches))
}

fn passes(name: &str) {
    if let Some(r) = play(name) {
        assert_eq!(r.verdict, Verdict::Pass, "{r:#?}");
    }
}

/// The five LEDs, the heartbeat of the red LED, the common return, and the blue LED that
/// follows the potentiometer.
///
/// Reference: Req: ACC-002, ACC-012, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn blink5() {
    passes("blink5.yaml");
}
#[test]
fn buttons_pot_can() {
    passes("buttons-pot-can.yaml");
}
#[test]
fn turn_signal() {
    passes("turn-signal.yaml");
}
