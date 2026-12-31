//! Temperature sensor, MPC5744P Reference Manual chapter 37.
//!
//! The sensor has no registers. Its threshold flags are read and enabled in the PMC, and its
//! analog output is ADC channel 15.

/// Purpose: The outputs of one sensor for a junction temperature that the scenario sets.
/// Assumptions: The analog output is what makes the formula of Figure 37-2 return that
/// temperature. The manual gives no hysteresis width, so the flags have none.
/// Reference: Req: MCU-018, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tsens {
    /// Calibration constants K1 to K4, the same as in the test flash of the scenario.
    pub k: [i16; 4],
    /// Voltage that the ADC sees on the bandgap channel.
    pub bandgap_uv: i64,
}

/// Digital outputs of the sensor (37.2.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Thresholds {
    /// Below -40 degrees Celsius.
    pub low: bool,
    /// Above 150 degrees Celsius.
    pub high1: bool,
    /// Above 165 degrees Celsius.
    pub high2: bool,
}

impl Tsens {
    /// Analog output in microvolts at a junction temperature in millikelvin. `None` when the
    /// constants give no voltage for it.
    pub fn output_uv(&self, millikelvin: i64) -> Option<i64> {
        let [k1, k2, k3, k4] = self.k.map(i128::from);
        let t = i128::from(millikelvin);
        // Figure 37-2 solved for VTSENS, with T in thousandths.
        let over = 512_000 * k1 - 16 * t * k3;
        let under = 4 * t * k4 - 8_192_000 * k2;
        let uv = (i128::from(self.bandgap_uv) * over).checked_div(under)?;
        i64::try_from(uv).ok().filter(|&uv| uv >= 0)
    }

    pub fn thresholds(millicelsius: i64) -> Thresholds {
        Thresholds {
            low: millicelsius < -40_000,
            high1: millicelsius > 150_000,
            high2: millicelsius > 165_000,
        }
    }
}
