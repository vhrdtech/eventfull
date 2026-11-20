//! The self-performance run's tracks: what each holds, its channels in order, and its definition.

use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{DimensionOwned, Element, SampleShape, SeriesDefOwned, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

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
/// The hitch track: one span per frame over budget, payload [crate::Hitch].
pub const HITCH: &str = "selfperf.hitch";

/// A summary node at level 0 holds 2^this samples.
const BASE_SHIFT: u8 = 6;

/// The key space of the run's tracks.
const KEY_SPACE: u64 = 0x5e1f;

fn base(number: u32, clock: u32, label: &str, kind: TrackKindOwned) -> TrackDefOwned {
    TrackDefOwned {
        number: UNib32(number),
        key: ww_tape::track_key(KEY_SPACE, &[ww_tape::Segment::Name(label)]),
        clock: UNib32(clock),
        dimensions: vec![DimensionOwned { name: "selfperf".into(), value: label.into() }],
        api: FullVersionOwned::new("eventfull_selfperf".into(), VersionOwned::new(1, 0, 0)),
        bundle: vec![],
        path: vec![UNib32(number)],
        keys: vec![],
        item: None,
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: Vec::new(),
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
    let shape = SampleShape::new(element, channels);
    let kind = TrackKindOwned::Series(SeriesDefOwned {
        sample: None,
        shape,
        period,
        scale,
        summaries: Some(SeriesSummarySpec {
            base_shift: BASE_SHIFT,
            stats: SeriesStats::all(element),
            clip: None,
        }),
        media: None,
    });
    base(number, clock, label, kind)
}

/// The run's clock number: the host clock, its only clock.
pub(crate) const CLOCK_NUMBER: u32 = 1;
/// The hitch track's number in the run.
pub(crate) const HITCH_NUMBER: u32 = 1;

/// The hitch track's id: a reader finds it before the first hitch, when it has no chunk yet.
pub fn hitch_id() -> eventfull_core::TrackId {
    eventfull_store::describe::track_def_id(&hitch(HITCH_NUMBER, CLOCK_NUMBER))
}

/// The hitch track: spans with flags.
pub(crate) fn hitch(number: u32, clock: u32) -> TrackDefOwned {
    let kind = TrackKindOwned::Events(eventfull_core::EventsDef { ends: eventfull_core::Ends::Spans, flags: true });
    base(number, clock, HITCH, kind)
}
