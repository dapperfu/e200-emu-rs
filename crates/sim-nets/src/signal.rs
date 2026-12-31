use serde::{Deserialize, Serialize};

/// Resolved digital state of a pad or net.
///
/// Reference: Req: PAD-010, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Logic {
    Low,
    High,
    #[default]
    HighZ,
    Unknown,
}

impl Logic {
    pub fn from_bool(level: bool) -> Self {
        if level { Logic::High } else { Logic::Low }
    }
    /// The level as a boolean, or `None` for High-Z and Unknown (PAD-017).
    pub fn known(self) -> Option<bool> {
        match self {
            Logic::Low => Some(false),
            Logic::High => Some(true),
            Logic::HighZ | Logic::Unknown => None,
        }
    }
}

/// Drive strength. A strong driver overrides a weak one, such as a pull resistor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Strength {
    Weak,
    Strong,
}

/// The value one driver puts on a net.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Level {
    Low,
    High,
    /// A driver that is active with an unknown level.
    Unknown,
    /// An analog source, in microvolts (PAD-024).
    Analog(i64),
}

/// One driver's contribution to a net, kept apart from the resolved state.
///
/// Reference: Req: PAD-011, PAD-018, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Drive {
    #[default]
    Released,
    Active {
        level: Level,
        strength: Strength,
    },
}

impl Drive {
    pub const fn strong(high: bool) -> Self {
        Drive::Active {
            level: if high { Level::High } else { Level::Low },
            strength: Strength::Strong,
        }
    }
    pub const fn weak(high: bool) -> Self {
        Drive::Active {
            level: if high { Level::High } else { Level::Low },
            strength: Strength::Weak,
        }
    }
    pub const fn analog(microvolts: i64) -> Self {
        Drive::Active {
            level: Level::Analog(microvolts),
            strength: Strength::Strong,
        }
    }
}
