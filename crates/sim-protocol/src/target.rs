use sim_mcu::control::{Control, ControlError, SimConfig, SimControl};

/// What a session controls. `None` means that nothing is configured yet.
pub trait Target {
    fn sim(&mut self) -> Option<&mut dyn SimControl>;
    /// Replaces the simulation. A failure keeps the old one.
    fn configure(&mut self, config: SimConfig) -> Control<()>;
}

/// A simulation the client cannot reconfigure.
pub struct Fixed<'a>(pub &'a mut dyn SimControl);

impl Target for Fixed<'_> {
    fn sim(&mut self) -> Option<&mut dyn SimControl> {
        Some(self.0)
    }
    fn configure(&mut self, _: SimConfig) -> Control<()> {
        Err(ControlError::Unsupported {
            message: "this server has a fixed configuration".into(),
        })
    }
}

pub type Builder = Box<dyn FnMut(SimConfig) -> Control<Box<dyn SimControl>>>;

/// A simulation that CONFIGURE builds.
pub struct Configurable {
    pub sim: Option<Box<dyn SimControl>>,
    pub build: Builder,
}

impl Target for Configurable {
    fn sim(&mut self) -> Option<&mut dyn SimControl> {
        match &mut self.sim {
            Some(s) => Some(s.as_mut()),
            None => None,
        }
    }
    fn configure(&mut self, config: SimConfig) -> Control<()> {
        self.sim = Some((self.build)(config)?);
        Ok(())
    }
}
