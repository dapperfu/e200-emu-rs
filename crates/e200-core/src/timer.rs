use serde::{Deserialize, Serialize};

pub mod tcr {
    pub const WRC: u32 = 3 << 28;
    pub const WIE: u32 = 1 << 27;
    pub const DIE: u32 = 1 << 26;
    pub const FIE: u32 = 1 << 23;
    pub const ARE: u32 = 1 << 22;
    pub const IMPLEMENTED: u32 = 0xFFDF_E000;
}
pub mod tsr {
    pub const ENW: u32 = 1 << 31;
    pub const WIS: u32 = 1 << 30;
    pub const DIS: u32 = 1 << 27;
    pub const FIS: u32 = 1 << 26;
}

/// Time base, decrementer, fixed-interval timer and watchdog.
///
/// Purpose: Count timer ticks that the caller supplies. No host time is involved.
/// Constraints: A period event is a 0 to 1 transition of the selected time base bit. A software
/// write of the time base does not create one here.
/// Reference: e200z4RM Rev. 0, 2.4.8 and 2.4.9; EREF 2.0 Rev. 0, 3.7
/// Reference: Req: CPU-025, TIME-015, TIME-017, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timers {
    pub tb: u64,
    pub dec: u32,
    pub decar: u32,
    pub tcr: u32,
    pub tsr: u32,
}

impl Timers {
    /// WRC cannot be changed once it is nonzero.
    pub fn write_tcr(&mut self, v: u32) {
        let v = v & tcr::IMPLEMENTED;
        self.tcr = match self.tcr & tcr::WRC {
            0 => v,
            wrc => (v & !tcr::WRC) | wrc,
        };
    }
    /// Shift of the watched time base bit, from the two period fields.
    fn watchdog_bit(&self) -> u32 {
        63 - ((self.tcr >> 17 & 0xF) << 2 | self.tcr >> 30)
    }
    fn interval_bit(&self) -> u32 {
        63 - ((self.tcr >> 13 & 0xF) << 2 | self.tcr >> 24 & 3)
    }
    /// How often bit `b` of the time base goes from 0 to 1 within `n` ticks.
    fn rises(&self, b: u32, n: u64) -> u128 {
        let half = 1u128 << b;
        let at = |t: u128| (t + half) >> (b + 1);
        at(u128::from(self.tb) + u128::from(n)) - at(u128::from(self.tb))
    }
    /// Ticks until bit `b` next goes from 0 to 1.
    fn until_rise(&self, b: u32) -> u64 {
        let half = 1u128 << b;
        let period = half << 1;
        let phase = u128::from(self.tb) & (period - 1);
        let n = if phase < half {
            half - phase
        } else {
            period + half - phase
        };
        n.min(u128::from(u64::MAX)) as u64
    }

    /// Advances by `n` ticks. Returns TCR[WRC] when the watchdog asks for a reset.
    pub fn advance(&mut self, n: u64) -> Option<u8> {
        if n == 0 {
            return None;
        }
        if self.rises(self.interval_bit(), n) > 0 {
            self.tsr |= tsr::FIS;
        }
        let mut reset = None;
        // Three time-outs reach the end of the watchdog sequence from any state.
        for _ in 0..self.rises(self.watchdog_bit(), n).min(3) {
            if self.tsr & tsr::ENW == 0 {
                self.tsr |= tsr::ENW;
            } else if self.tsr & tsr::WIS == 0 {
                self.tsr |= tsr::WIS;
            } else if self.tcr & tcr::WRC != 0 {
                self.tsr |= self.tcr & tcr::WRC;
                reset = Some((self.tcr >> 28 & 3) as u8);
            }
        }
        self.count_down(n);
        self.tb = self.tb.wrapping_add(n);
        reset
    }

    fn count_down(&mut self, n: u64) {
        let dec = u64::from(self.dec);
        if dec == 0 {
            return;
        }
        if n < dec {
            self.dec = (dec - n) as u32;
            return;
        }
        self.tsr |= tsr::DIS;
        self.dec = match (self.tcr & tcr::ARE != 0, u64::from(self.decar)) {
            (true, period) if period > 0 => (period - (n - dec) % period) as u32,
            _ => 0,
        };
    }

    /// Ticks until an enabled timer interrupt or a watchdog reset can appear. `None` when
    /// none is armed. An already pending event gives zero.
    pub fn next_event(&self) -> Option<u64> {
        let mut next: Option<u64> = None;
        let mut add = |n: u64| next = Some(next.map_or(n, |m| m.min(n)));
        if self.tcr & tcr::DIE != 0 {
            if self.tsr & tsr::DIS != 0 {
                add(0);
            } else if self.dec != 0 {
                add(u64::from(self.dec));
            }
        }
        if self.tcr & tcr::FIE != 0 {
            add(if self.tsr & tsr::FIS != 0 {
                0
            } else {
                self.until_rise(self.interval_bit())
            });
        }
        if self.tcr & (tcr::WIE | tcr::WRC) != 0 {
            let pending = self.tcr & tcr::WIE != 0 && self.tsr & tsr::WIS != 0;
            add(if pending {
                0
            } else {
                self.until_rise(self.watchdog_bit())
            });
        }
        next
    }
}
