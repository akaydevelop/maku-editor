//! The level taper shared by the mixer faders and timeline automation.

use filmcraft_project::mixer::{FADER_MAX_DB, FADER_MIN_DB};

/// Fader taper: (dB, position 0 … 1). Our own law: most of the travel around unity gain.
const TAPER: [(f64, f64); 10] =
    [(-96.0, 0.0), (-60.0, 0.05), (-40.0, 0.14), (-30.0, 0.24), (-20.0, 0.38), (-12.0, 0.52), (-6.0, 0.64), (0.0, 0.76), (6.0, 0.88), (15.0, 1.0)];
/// The fader law as the framework's slider scale.
pub const FADER_SCALE: craft::ui::value_drag::SliderScale = craft::ui::value_drag::SliderScale::Table(&TAPER);
/// The fader's range in dB.
pub const FADER_RANGE: std::ops::RangeInclusive<f64> = std::ops::RangeInclusive::new(FADER_MIN_DB, FADER_MAX_DB);
