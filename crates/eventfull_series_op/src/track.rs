//! The result's series track: one channel of the input's element, period and scale.

use eventfull_store::describe::derived_dimensions;
use shrink_wrap::prelude::UNib32;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{ClockNum, DimensionOwned, GridDefOwned, ItemsOwned, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat};

use crate::SettingsOwned;

/// The key of a series operation's track identity: its dimensions
/// [derived_dimensions](eventfull_store::describe::derived_dimensions) of the input's and the operation's own.
pub const TRACK_KEY: u64 = 0x5e71_e50b;

/// A summary node at level 0 holds 2^this samples, for an input that has no summaries.
const BASE_SHIFT: u8 = 6;

/// The definition of the result of `settings` over `input`, as track `number` of the result's run on `clock`.
///
/// One channel of the input's element and unit, its period and starting scale; the input's summaries, or all
/// statistics of the element when it has none. Its identity is the input's, the operation's (a channel's number) and
/// the instance's; the label names it.
pub fn series_def(input: &TrackDefOwned, (number, clock): (u32, u32), settings: &SettingsOwned) -> Option<TrackDefOwned> {
    let (TrackKindOwned::Series(grid), ItemsOwned::Numbers { element, unit }) = (&input.kind, &input.items) else {
        return None;
    };
    let mut dimensions = derived_dimensions(input, "series_op", settings.instance);
    let (name, value) = settings.op.dimension();
    dimensions.push(DimensionOwned { name: name.to_owned(), value });
    dimensions.sort_by(|a, b| a.name.cmp(&b.name));
    let summaries = grid.summaries.or_else(|| {
        Some(SeriesSummarySpec {
            base_shift: BASE_SHIFT,
            stats: SeriesStats::all(*element),
            clip: None,
        })
    });
    Some(TrackDefOwned {
        number: TrackNum::new(number),
        key: TrackKey(TRACK_KEY),
        clock: ClockNum::new(clock),
        dimensions,
        items: ItemsOwned::Numbers { element: *element, unit: unit.clone() },
        label: settings.label.clone().unwrap_or_else(|| settings.op.label(&input.label)),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: UNib32(1),
            period: grid.period,
            scale: grid.scale,
            summaries,
            media: None,
            axes: Vec::new(),
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    })
}
