//! A generic PHY with the basic register set of IEEE 802.3 clause 22.

use serde::{Deserialize, Serialize};

const CONTROL_RESET: u16 = 0x8000;
const CONTROL_AUTO: u16 = 0x1000;
const CONTROL_RESTART: u16 = 0x0200;
/// Loopback, power-down, isolate and collision test.
const CONTROL_UNSUPPORTED: u16 = 0x4C80;
/// 10 and 100 Mbit/s in both duplex modes, auto-negotiation, extended capability.
const STATUS: u16 = 0x7809;
const STATUS_LINK: u16 = 0x0004;
const STATUS_AUTO_DONE: u16 = 0x0020;
/// All four modes and the 802.3 selector.
const ABILITIES: u16 = 0x01E1;
const ACKNOWLEDGE: u16 = 0x4000;

/// The PHY of a board. It has no vendor registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhyConfig {
    pub address: u8,
    /// Registers 2 (upper half) and 3.
    pub id: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Phy {
    control: u16,
    advertised: u16,
    pub link: bool,
    /// The link was down since the last read of the status register.
    lost: bool,
}

impl Phy {
    pub fn new(link: bool) -> Self {
        Phy {
            control: 0x3100,
            advertised: ABILITIES,
            link,
            lost: !link,
        }
    }

    pub fn set_link(&mut self, link: bool) {
        self.link = link;
        self.lost |= !link;
    }

    pub fn read(&mut self, config: PhyConfig, register: u32) -> Result<u16, String> {
        let auto = self.link && self.control & CONTROL_AUTO != 0;
        Ok(match register {
            0 => self.control,
            1 => {
                let up = self.link && !self.lost;
                self.lost = !self.link;
                STATUS | if up { STATUS_LINK } else { 0 } | if auto { STATUS_AUTO_DONE } else { 0 }
            }
            2 => (config.id >> 16) as u16,
            3 => config.id as u16,
            4 => self.advertised,
            5 if auto => ABILITIES | ACKNOWLEDGE,
            5 => 0,
            _ => return Err(format!("read of PHY register {register}")),
        })
    }

    pub fn write(&mut self, register: u32, value: u16) -> Result<(), String> {
        match register {
            0 if value & CONTROL_RESET != 0 => *self = Phy::new(self.link),
            0 if value & CONTROL_UNSUPPORTED != 0 => {
                return Err(format!("PHY control value {value:#06x}"));
            }
            0 => self.control = value & !CONTROL_RESTART,
            1..=3 | 5 => {}
            4 => self.advertised = value,
            _ => return Err(format!("write of PHY register {register}")),
        }
        Ok(())
    }
}
