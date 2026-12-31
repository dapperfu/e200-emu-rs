//! Motor-control and analog peripherals: FlexPWM, eTimer, eMIOS, ADC, CTU, BCTU, SGEN and
//! TSENS.
//!
//! Every model keeps at most one scheduled event, with token 0.
pub mod adc;
pub mod bctu;
pub mod ctu;
pub mod emios;
pub mod etimer;
pub mod flexpwm;
pub mod sgen;
pub mod tsens;
mod util;

pub use adc::{Adc, AdcConfig};
pub use bctu::Bctu;
pub use ctu::Ctu;
pub use emios::Emios;
pub use etimer::ETimer;
pub use flexpwm::FlexPwm;
pub use sgen::Sgen;
pub use tsens::Tsens;
