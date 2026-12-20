//! The result's grid track: time steps of power over one fixed axis, frequency in hertz.

use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::*;
use ww_tape::{AxisCoordsOwned, Element, ElementDesc, FixedAxisOwned, GridDefOwned, TrackDefOwned, TrackKindOwned};
use ww_tape_summary::{SeriesStats, SeriesSummarySpec};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::Error;
use crate::settings::Settings;

/// The key of a spectrogram track's identity, its dimensions
/// [derived_dimensions](eventfull_store::describe::derived_dimensions) of the input's.
pub const TRACK_KEY: u64 = 0x5bec_7a0f;

/// The name of the grid's one fixed axis.
pub const AXIS: &str = "frequency";

/// Most decimal places of the axis' scale: picohertz.
const SCALE_DIGITS_MAX: u32 = 12;

/// The type of the axis' coordinates: hertz, by its path `Hz`.
pub fn hz_unit() -> ww_tape::TypeRefOwned {
    ww_tape::TypeRefOwned {
        bundle: Vec::new(),
        krate: FullVersionOwned::new("exact_units".into(), VersionOwned::new(0, 1, 0)),
        path: "Hz".into(),
        wire: None,
    }
}

/// The type of a level form's values: decibels, by their symbol `dB`.
pub fn db_unit() -> ww_tape::TypeRefOwned {
    ww_tape::TypeRefOwned {
        bundle: Vec::new(),
        krate: FullVersionOwned::new("exact_units".into(), VersionOwned::new(0, 1, 0)),
        path: "dB".into(),
        wire: None,
    }
}

/// Power `power` as a level form holds it: `10·log10(power)` in steps of `10^exponent` dB.
///
/// The level is rounded to the nearest step, ties away from zero. Zero power, NaN and a level below the i16's range
/// give [i16::MIN], one above it [i16::MAX].
pub fn level_of(power: f32, exponent: i8) -> i16 {
    let steps = 10.0 * libm::log10(f64::from(power)) / libm::pow(10.0, f64::from(exponent));
    let steps = libm::round(steps);
    if steps >= f64::from(i16::MAX) {
        i16::MAX
    } else if steps > f64::from(i16::MIN) {
        #[expect(clippy::cast_possible_truncation, reason = "a whole number inside i16's range")]
        let level = steps as i16;
        level
    } else {
        // below the range, zero power (minus infinity) and NaN
        i16::MIN
    }
}

/// The frequency axis of a spectrogram: bin `j` is at `origin + j * step` units of `scale` hertz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrequencyAxis {
    /// Bins along the axis.
    pub bins: u32,
    /// The first bin's frequency, in units of `scale` hertz: 0 for a real input, minus half the rate for a complex one.
    pub origin: i64,
    /// From a bin to the next, in units of `scale` hertz: the sample rate over the FFT's points.
    pub step: i64,
    /// The unit of `origin` and `step`: 10^-k hertz, the least k up to 12 that makes `step` and `origin` whole.
    pub scale: Magnitude,
    /// Whether `step` was rounded to [Self::scale]: a rate whose bins are no whole picohertz.
    pub rounded: bool,
}

impl FrequencyAxis {
    /// The axis of `settings` over samples at `rate` per second, real or `complex`.
    ///
    /// # Panics
    ///
    /// Never: the scale has 12 places at most.
    pub fn of(settings: &Settings, rate: Ratio64, complex: bool) -> Result<Self, Error> {
        let fft = settings.fft;
        let bins = if complex { fft } else { fft / 2 + 1 };
        // the step and the origin in hertz, as fractions of u128
        let (num, den) = rate.parts();
        let (step_num, step_den) = (u128::from(num), u128::from(den) * u128::from(fft));
        let origin_bins = if complex { -i128::from(fft / 2) } else { 0 };
        let mut k = 0;
        while k < SCALE_DIGITS_MAX && !(step_num * 10u128.pow(k)).is_multiple_of(step_den) {
            k += 1;
        }
        let scaled = step_num * 10u128.pow(k);
        let rounded = !scaled.is_multiple_of(step_den);
        // a bin step under a picohertz is rounded to the nearest, `rounded` says so
        let step = (scaled + step_den / 2) / step_den;
        let step = i64::try_from(step).map_err(|_e| Error::Input("a bin step over 2^63 units"))?;
        let origin = i64::try_from(origin_bins * i128::from(step)).map_err(|_e| Error::Input("an origin over 2^63 units"))?;
        let k = i8::try_from(k).expect("12 places at most");
        Ok(Self { bins, origin, step, scale: Magnitude::pow10(-k), rounded })
    }

    /// The axis as the grid's [FixedAxisOwned], in tiles of `tile_bins`, with space overviews when `overviews`.
    pub fn fixed_axis(&self, tile_bins: u32, overviews: bool) -> FixedAxisOwned {
        FixedAxisOwned {
            name: AXIS.to_owned(),
            extent: UNib32(self.bins),
            tile_extent: UNib32(tile_bins.min(self.bins)),
            unit: Some(hz_unit()),
            scale: self.scale,
            coords: AxisCoordsOwned::Regular { origin: self.origin, step: self.step },
            downsample: overviews,
        }
    }
}

/// Cells a level-0 summary node of a tile holds at least: 16 time steps of tiles of 16 bins, 256 of tiles of one.
const LEAF_CELLS_MIN: u32 = 256;

/// Time steps a level-0 node of a tile holds at least, as a power of two.
const LEAF_SHIFT_MIN: u8 = 4;

/// The base shift of the summaries of tiles of `tile_cells` cells: the fewest time steps, a power of two of at least
/// 2^[LEAF_SHIFT_MIN], whose cells make [LEAF_CELLS_MIN].
fn leaf_shift(tile_cells: u32) -> u8 {
    assert!(tile_cells > 0, "settings refuse tiles of no bins and an axis of none");
    let steps = LEAF_CELLS_MIN.div_ceil(tile_cells).next_power_of_two();
    u8::try_from(steps.trailing_zeros()).expect("a shift of a u32").max(LEAF_SHIFT_MIN)
}

/// The definition of the spectrogram of `input` as track `number` of the result's run on its clock `clock`.
///
/// A grid over [AXIS], a time step each `period` ticks, its cells as [Settings::precision] says: f32 linear power (a
/// mean square at full scale 1), or i16 levels in [db_unit] at a scale of the precision's step. Its summaries keep
/// the minimum, the maximum, the sum and the flags: a heat map's range and its zoomed-out cells. A level-0 node of a
/// tile holds a power of two of time steps, at least 16 and at least 256 cells: tiles of few bins cost no more
/// summary work per cell than tiles of many.
pub fn grid_def(
    input: &TrackDefOwned,
    number: u32,
    clock: u32,
    axis: &FrequencyAxis,
    settings: &Settings,
    period: Ratio64,
) -> TrackDefOwned {
    let (element, scale, unit) = match settings.precision.step_exponent() {
        Some(k) => (ElementDesc::of(Element::I16), Magnitude::pow10(k), Some(db_unit())),
        None => (ElementDesc::of(Element::F32), Magnitude::ONE, None),
    };
    let stats = SeriesStats {
        min: true,
        max: true,
        sum: true,
        flags: true,
        ..SeriesStats::default()
    };
    let label = format!("{} spectrogram", input.label);
    TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: ww_tape::TrackKey(TRACK_KEY),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: eventfull_store::describe::derived_dimensions(input, "spectrogram", settings.instance),
        items: ww_tape::ItemsOwned::Numbers { element, unit },
        label,
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: UNib32(1),
            period,
            scale,
            summaries: Some(SeriesSummarySpec {
                base_shift: leaf_shift(settings.tile_bins.min(axis.bins)),
                stats,
                clip: None,
            }),
            media: None,
            axes: vec![axis.fixed_axis(settings.tile_bins, settings.overviews)],
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leaf_holds_at_least_256_cells_and_16_steps() {
        assert_eq!(leaf_shift(1), 8, "256 steps of one bin");
        assert_eq!(leaf_shift(3), 7, "128 steps of 3 bins: 384 cells");
        assert_eq!(leaf_shift(4), 6, "64 steps of 4 bins");
        assert_eq!(leaf_shift(16), 4, "16 steps of 16 bins");
        assert_eq!(leaf_shift(1024), 4, "never fewer than 16 steps");
    }
}
