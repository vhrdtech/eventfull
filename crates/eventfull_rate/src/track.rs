//! The result's series track: a sample per window, the number of items counted in it.

use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{
    ClockNum, DimensionOwned, Element, ElementDesc, GridDefOwned, ItemsOwned, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum,
    TrackRepeat,
};

/// The key of a rate track's identity, its dimensions the input's label and the producer.
pub const TRACK_KEY: u64 = 0x7a7e_c0a7;

/// A summary node at level 0 holds 2^this samples.
const BASE_SHIFT: u8 = 6;

/// The definition of the rate of `input` as track `number` of the result's run on its clock `clock`, a sample each
/// `step` ticks: a `u32` count per window, with summaries for reads zoomed out.
pub fn series_def(input: &TrackDefOwned, number: u32, clock: u32, step: Ratio64) -> TrackDefOwned {
    let element = ElementDesc::of(Element::U32);
    TrackDefOwned {
        number: TrackNum::new(number),
        key: TrackKey(TRACK_KEY),
        clock: ClockNum::new(clock),
        dimensions: vec![
            DimensionOwned { name: "input".into(), value: input.label.clone() },
            DimensionOwned { name: "producer".into(), value: "rate".into() },
        ],
        items: ItemsOwned::Numbers { element, unit: None },
        label: format!("{} rate", input.label),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: UNib32(1),
            period: step,
            scale: Magnitude::ONE,
            summaries: Some(SeriesSummarySpec {
                base_shift: BASE_SHIFT,
                stats: SeriesStats::all(element),
                clip: None,
            }),
            media: None,
            axes: Vec::new(),
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}
