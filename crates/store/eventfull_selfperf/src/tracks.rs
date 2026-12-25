//! The recorder's tracks: what each holds, its channels in order, and its definition.

use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{
    ClockNum, DimensionOwned, Element, ElementDesc, ForeignOwned, GridDefOwned, ItemsOwned, TrackDefOwned, TrackKindOwned, TrackNum,
};

/// The frame track: milliseconds a frame takes.
///
/// Its channels: the frame's UI pass, from the frame before's start, the app's layout within
/// the pass, and the recorder's own time on the frame before, f32 at 10^-3 s a count. Frames a second are
/// 1000 / interval: no channel of their own.
pub const FRAME: &str = "selfperf.frame";
/// The frame track's channels.
pub const FRAME_CHANNELS: [&str; 4] = ["cpu", "interval", "layout", "record"];
/// The store track: milliseconds the store's reads spent in piece file reads and in parses since the frame before,
/// f32 at 10^-3 s a count.
pub const STORE: &str = "selfperf.store";
/// The store track's channels.
pub const STORE_CHANNELS: [&str; 2] = ["read", "parse"];
/// The memory track: bytes resident, held by the app's chunk caches and by its group sums, u64.
pub const MEMORY: &str = "selfperf.memory";
/// The memory track's channels.
pub const MEMORY_CHANNELS: [&str; 3] = ["resident", "caches", "group_sums"];
/// The ingest track: items a second the app's writers took over the frame, f32.
pub const INGEST: &str = "selfperf.ingest";
/// The ingest track's channels.
pub const INGEST_CHANNELS: [&str; 1] = ["items"];
/// The series' labels, in [crate::Tracks::series] order.
pub const SERIES: [&str; 4] = [FRAME, STORE, MEMORY, INGEST];
/// The hitch track: one span per frame over budget, payload [crate::Hitch].
pub const HITCH: &str = "selfperf.hitch";
/// The name of the hitch payload's format: [crate::Hitch]'s own byte layout, not a wire_weaver type.
pub const HITCH_FORMAT: &str = "eventfull_selfperf.hitch";

/// A summary node at level 0 holds 2^this samples.
const BASE_SHIFT: u8 = 6;

/// The key space of the recorder's tracks.
const KEY_SPACE: u64 = 0x5e1f;

fn base(number: u32, clock: u32, label: &str, (items, kind): (ItemsOwned, TrackKindOwned)) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(number),
        key: ww_tape::track_key(KEY_SPACE, &[ww_tape::Segment::Name(label)]),
        clock: ClockNum::new(clock),
        dimensions: vec![DimensionOwned { name: "selfperf".into(), value: label.into() }],
        items,
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// A series track `label` of `channels` of `element`, a sample each `period` ticks, a stored number worth `scale`.
pub(crate) fn series(
    (number, clock): (u32, u32),
    label: &str,
    (channels, element): (u32, Element),
    period: Ratio64,
    scale: Magnitude,
) -> TrackDefOwned {
    let kind = TrackKindOwned::Series(GridDefOwned {
        channels: UNib32(channels),
        period,
        scale,
        summaries: Some(SeriesSummarySpec {
            base_shift: BASE_SHIFT,
            stats: SeriesStats::all(ElementDesc::of(element)),
            clip: None,
        }),
        media: None,
        axes: Vec::new(),
    });
    let items = ItemsOwned::Numbers { element: ElementDesc::of(element), unit: None };
    base(number, clock, label, (items, kind))
}

/// The hitch track: spans with flags, items in [HITCH_FORMAT].
pub(crate) fn hitch(number: u32, clock: u32) -> TrackDefOwned {
    let kind = TrackKindOwned::Events(eventfull_core::EventsDef { ends: eventfull_core::Ends::Spans, flags: true });
    let items = ItemsOwned::Foreign(ForeignOwned {
        name: HITCH_FORMAT.to_owned(),
        media_type: String::new(),
        version: "1".to_owned(),
        schema: Vec::new(),
    });
    base(number, clock, HITCH, (items, kind))
}
