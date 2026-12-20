//! The result's grid track: a time step per window, a cell per bin holding the items counted in it.

use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{
    AxisCoordsOwned, ClockNum, Element, ElementDesc, FixedAxisOwned, GridDefOwned, ItemsOwned, TrackDefOwned, TrackKey, TrackKindOwned,
    TrackNum, TrackRepeat,
};

use crate::settings::SettingsOwned;

/// The key of a histogram track's identity, its dimensions
/// [derived_dimensions](eventfull_store::describe::derived_dimensions) of the input's.
pub const TRACK_KEY: u64 = 0x4157_0641;

/// The definition of the histogram of `input` by `settings`, as track `number` of the result's run on `clock`, a time
/// step each `step` ticks.
///
/// A grid over one axis named after the field, bin `j` at `origin + j * width` units of the settings' scale, its
/// cells `u32` counts. Its summaries keep the minimum, the maximum, the sum and the flags, as a spectrogram's.
///
/// # Panics
///
/// When `settings` were not checked ([SettingsOwned::check]): a bin's width past 2^63.
pub fn grid_def(input: &TrackDefOwned, number: u32, clock: u32, (settings, step): (&SettingsOwned, Ratio64)) -> TrackDefOwned {
    let element = ElementDesc::of(Element::U32);
    let tile = settings.tile_bins.min(settings.bins);
    let stats = SeriesStats {
        min: true,
        max: true,
        sum: true,
        flags: true,
        ..SeriesStats::default()
    };
    let axis = FixedAxisOwned {
        name: settings.field.clone(),
        extent: UNib32(settings.bins),
        tile_extent: UNib32(tile),
        unit: None,
        scale: settings.scale,
        coords: AxisCoordsOwned::Regular {
            origin: settings.origin,
            step: i64::try_from(settings.width).expect("checked settings: a width under 2^63"),
        },
        downsample: false,
    };
    TrackDefOwned {
        number: TrackNum::new(number),
        key: TrackKey(TRACK_KEY),
        clock: ClockNum::new(clock),
        dimensions: eventfull_store::describe::derived_dimensions(input, "histogram", settings.instance),
        items: ItemsOwned::Numbers { element, unit: None },
        label: settings.label.clone().unwrap_or_else(|| format!("{} {} histogram", input.label, settings.field)),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: UNib32(1),
            period: step,
            scale: Magnitude::ONE,
            summaries: Some(SeriesSummarySpec {
                base_shift: eventfull_follow::leaf_shift(tile),
                stats,
                clip: None,
            }),
            media: None,
            axes: vec![axis],
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}
