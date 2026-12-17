//! The result's grid track: time steps of power over one fixed axis, frequency in hertz.

use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::*;
use ww_tape::{AxisCoordsOwned, Element, ElementDesc, FixedAxisOwned, GridDefOwned, TrackDefOwned, TrackKindOwned};
use ww_tape_summary::{SeriesStats, SeriesSummarySpec};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::Error;
use crate::settings::Settings;

/// The key of a spectrogram track's identity, its dimensions the input's label and the producer.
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
        // spirit-level: allow(exact-units-rounding) a bin step under a picohertz is rounded to the nearest, `rounded` says so
        let step = (scaled + step_den / 2) / step_den;
        let step = i64::try_from(step).map_err(|_e| Error::Input("a bin step over 2^63 units"))?;
        let origin = i64::try_from(origin_bins * i128::from(step)).map_err(|_e| Error::Input("an origin over 2^63 units"))?;
        let k = i8::try_from(k).expect("12 places at most");
        Ok(Self { bins, origin, step, scale: Magnitude::pow10(-k), rounded })
    }

    /// The axis as the grid's [FixedAxisOwned], in tiles of `tile_bins`.
    pub fn fixed_axis(&self, tile_bins: u32) -> FixedAxisOwned {
        FixedAxisOwned {
            name: AXIS.to_owned(),
            extent: UNib32(self.bins),
            tile_extent: UNib32(tile_bins.min(self.bins)),
            unit: Some(hz_unit()),
            scale: self.scale,
            coords: AxisCoordsOwned::Regular { origin: self.origin, step: self.step },
            downsample: true,
        }
    }
}

/// The definition of the spectrogram of `input` as track `number` of the result's run on its clock `clock`.
///
/// A grid of f32 linear power (a mean square at full scale 1) over [AXIS], a time step each `period` ticks, with
/// summaries.
pub fn grid_def(
    input: &TrackDefOwned,
    number: u32,
    clock: u32,
    axis: &FrequencyAxis,
    settings: &Settings,
    period: Ratio64,
) -> TrackDefOwned {
    let element = ElementDesc::of(Element::F32);
    let label = format!("{} spectrogram", input.label);
    TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: ww_tape::TrackKey(TRACK_KEY),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![
            ww_tape::DimensionOwned { name: "input".into(), value: input.label.clone() },
            ww_tape::DimensionOwned { name: "producer".into(), value: "spectrogram".into() },
        ],
        items: ww_tape::ItemsOwned::Numbers { element, unit: None },
        label,
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: UNib32(1),
            period,
            scale: Magnitude::ONE,
            summaries: Some(SeriesSummarySpec { base_shift: 4, stats: SeriesStats::all(element), clip: None }),
            media: None,
            axes: vec![axis.fixed_axis(settings.tile_bins)],
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}
