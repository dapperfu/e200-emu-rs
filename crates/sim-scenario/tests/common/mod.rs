//! A factory for the scripted simulator.
use sim_kernel::SimTime;
use sim_mcu::control::{Fidelity, Image, SimConfig, SimControl};
use sim_mcu::fake::FakeSim;
use sim_scenario::{Factory, Report, Time, run};

pub const FIRMWARE: &[u8] = b"abc";

pub fn at(text: &str) -> SimTime {
    SimTime(text.parse::<Time>().unwrap().0)
}

/// Builds a `FakeSim` with these endpoints and lets `script` play the firmware.
pub struct Fake<F> {
    pub endpoints: &'static [&'static str],
    pub script: F,
}

impl<F: FnMut(&mut FakeSim)> Factory for Fake<F> {
    fn fidelity(&self, _: &SimConfig) -> Fidelity {
        Fidelity::InstructionTimed
    }
    fn image(&mut self, file: &[u8]) -> Result<Image, String> {
        if file != FIRMWARE {
            return Err("not a firmware file".into());
        }
        Ok(Image::default())
    }
    fn build(&mut self, config: &SimConfig) -> Result<Box<dyn SimControl>, String> {
        let mut sim = FakeSim::new(config.clone(), self.endpoints);
        (self.script)(&mut sim);
        Ok(Box::new(sim))
    }
}

pub fn play(
    text: &str,
    endpoints: &'static [&'static str],
    script: impl FnMut(&mut FakeSim),
) -> Report {
    let mut files = |path: &str| match path {
        "fw.elf" => Ok(FIRMWARE.to_vec()),
        "bad.elf" => Ok(b"bad".to_vec()),
        _ => Err("no such file".to_owned()),
    };
    run(
        "file.yaml",
        text,
        &mut files,
        &mut Fake { endpoints, script },
    )
}
