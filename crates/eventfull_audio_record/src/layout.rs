//! The run a recording makes: the device's clock and the three tracks on it.

use eventfull_audio_in::{CRATE, Format, SNAPSHOT_API_HASH, SampleKind, SourceOwned, VERSION};
use eventfull_core::{EventsDef, ItemsOwned, TrackId, TypeRefOwned};
use eventfull_store::describe::track_def_id;
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{
    ClockNum, DimensionOwned, Ends, GridDefOwned, Segment, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat, track_key,
};

use crate::error::RecordError;
use crate::form::{CONTAINER_DIMENSION, Form, VALID_DIMENSION};

/// The label of a recording's samples, as sound files' tracks are labelled.
pub const LABEL: &str = "Sound";

/// The path of [Source](eventfull_audio_in::Source), the type of the run's settings.
pub(crate) const SOURCE_PATH: &str = "Source";

/// The key space of the recorder's clock and tracks.
const KEY_SPACE: u64 = ww_tape::api_root_id("eventfull_audio_record");

/// Ticks of the device clock a second, as its crystal counts them: 1 ns each at the nominal rate.
pub const TICKS_PER_SECOND: u64 = 1_000_000_000;

/// A summary node at level 0 holds 2^this frames.
const BASE_SHIFT: u8 = 6;

/// The tick of frame `frame` at `rate` frames a second, rounded down.
pub(crate) fn tick_of(frame: u64, rate: u32) -> Result<Tick, RecordError> {
    let ticks = u128::from(frame) * u128::from(TICKS_PER_SECOND) / u128::from(rate.max(1));
    i64::try_from(ticks).ok().map(Tick).ok_or(RecordError::TooFar { frame })
}

/// The frame whose tick [tick_of] gives: exact below a frame per tick, which [defs] refuses past.
pub(crate) fn frame_of(tick: i64, rate: u32) -> u64 {
    let scaled = u128::from(tick.unsigned_abs()) * u128::from(rate);
    u64::try_from(scaled.div_ceil(u128::from(TICKS_PER_SECOND))).unwrap_or(u64::MAX)
}

/// The ids of a recording's tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordingTracks {
    /// The samples: a series of every channel, interleaved.
    pub samples: TrackId,
    /// The block times: a span per block, a [BlockMark](eventfull_audio_in::BlockMark) each.
    pub blocks: TrackId,
    /// What happened: an [Event](eventfull_audio_in::Event) each, over the frames missing where it tells of any.
    pub events: TrackId,
}

impl RecordingTracks {
    /// The tracks, for a put over all of them.
    pub const fn all(&self) -> [TrackId; 3] {
        [self.samples, self.blocks, self.events]
    }
}

/// The definitions of a recording's tracks.
pub(crate) struct Defs {
    pub samples: TrackDefOwned,
    pub blocks: TrackDefOwned,
    pub events: TrackDefOwned,
}

impl Defs {
    pub(crate) fn ids(&self) -> RecordingTracks {
        RecordingTracks {
            samples: track_def_id(&self.samples),
            blocks: track_def_id(&self.blocks),
            events: track_def_id(&self.events),
        }
    }
}

/// The keys of the samples, the blocks and the events, which name them in a recorded run.
pub(crate) fn keys() -> [TrackKey; 3] {
    ["samples", "blocks", "events"].map(|name| track_key(KEY_SPACE, &[Segment::Name(name)]))
}

/// The device's clock: a tick is 1 ns by the device's own crystal, tick 0 the first frame of the stream started at
/// `epoch`.
pub(crate) fn clock(source: &SourceOwned, epoch: u64) -> Result<Clock, RecordError> {
    let key = ww_tape::clock_key(KEY_SPACE, &[Segment::Name(&source.endpoint.id)], epoch);
    let rate = Rate::new(Magnitude::pow10(9));
    Ok(Clock::with_tick_resolution(
        ClockKey(key.0),
        ClockOrigin::RunStart,
        rate,
        source.endpoint.name.clone(),
    )?)
}

/// Ticks from one frame to the next at `format`'s rate: at least one, so a tick names its frame.
pub(crate) fn period_of(format: &Format) -> Result<Ratio64, RecordError> {
    let rate = u64::from(format.rate.get());
    let period = Ratio64::new(TICKS_PER_SECOND, rate).filter(|_| rate <= TICKS_PER_SECOND);
    period.ok_or(RecordError::Format { format: *format })
}

/// The tracks of `source`'s recording in `form`, `period` ticks a frame, on clock number `clock`, labelled `label`.
pub(crate) fn defs(source: &SourceOwned, (form, period): (Form, Ratio64), clock: u32, label: &str) -> Defs {
    let format: &Format = &source.stream.format;
    let [samples, blocks, events] = keys();
    let dimensions = vec![DimensionOwned { name: "endpoint".to_owned(), value: source.endpoint.id.clone() }];
    let def = |number, key, label: String, items, kind| TrackDefOwned {
        number: TrackNum::new(number),
        key,
        clock: ClockNum::new(clock),
        dimensions: dimensions.clone(),
        items,
        label,
        repeat: TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    };
    let element = form.element();
    let grid = TrackKindOwned::Series(GridDefOwned {
        channels: UNib32(u32::from(format.channels.get())),
        period,
        scale: form.scale(),
        summaries: Some(SeriesSummarySpec {
            base_shift: BASE_SHIFT,
            stats: SeriesStats::all(element),
            clip: None,
        }),
        media: None,
        axes: Vec::new(),
    });
    let spans = || TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true });
    let mut samples_def = def(1, samples, label.to_owned(), ItemsOwned::Numbers { element, unit: None }, grid);
    if format.kind == SampleKind::Int {
        // a reader shifts the valid bits back up into the container ([crate::form])
        let bits = |name: &str, bits: u8| DimensionOwned { name: name.to_owned(), value: bits.to_string() };
        // in ascending order of name, as a track's dimensions go
        samples_def.dimensions.insert(0, bits(CONTAINER_DIMENSION, format.container.get()));
        samples_def.dimensions.push(bits(VALID_DIMENSION, format.valid.get()));
    }
    Defs {
        samples: samples_def,
        blocks: def(2, blocks, format!("{label}.blocks"), ItemsOwned::ShrinkWrap(type_ref("BlockMark")), spans()),
        events: def(3, events, format!("{label}.events"), ItemsOwned::ShrinkWrap(type_ref("Event")), spans()),
    }
}

/// The type of `eventfull_audio_in` at `path`.
pub(crate) fn type_ref(path: &str) -> TypeRefOwned {
    TypeRefOwned {
        bundle: SNAPSHOT_API_HASH.to_vec(),
        krate: CRATE.make_owned(),
        path: path.to_owned(),
        wire: Some(VERSION),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_found_again_from_its_tick() {
        for rate in [8_000, 44_100, 96_000, 176_400, 768_000] {
            for frame in (0..100_000).chain(u64::from(rate) * 86_400..u64::from(rate) * 86_400 + 1_000) {
                let tick = tick_of(frame, rate).expect("in range");
                assert_eq!(frame_of(tick.0, rate), frame, "{rate} Hz");
            }
        }
    }
}
