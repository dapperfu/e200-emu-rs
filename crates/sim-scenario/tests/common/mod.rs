//! A factory for the scripted simulator.
use sim_kernel::SimTime;
use sim_mcu::control::{Fidelity, Image, SimConfig, SimControl};
use sim_mcu::fake::FakeSim;
use sim_scenario::{Factory, Time};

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
