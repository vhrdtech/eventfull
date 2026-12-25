//! The run a recording makes: the device's clock and the tracks on it.

use eventfull_audio_in::{CRATE, Format, SNAPSHOT_API_HASH, SampleKind, SourceOwned, VERSION};
use eventfull_core::{EventsDef, ItemsOwned, RunId, TrackId, TypeRefOwned};
use eventfull_store::Store;
use eventfull_store::describe::track_def_id;
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::units::{Channel, Item};
use exact_units::{Count, Index, Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{
    ClockNum, DimensionOwned, Ends, GridDefOwned, Segment, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat, track_key,
};

use crate::error::RecordError;
use crate::form::{CONTAINER_DIMENSION, Form, VALID_DIMENSION};
use crate::read::source_of;
use crate::route::{CHANNELS_DIMENSION, text_of};

/// The label of a recording's samples, as sound files' tracks are labelled.
pub const LABEL: &str = "Sound";

/// The path of [Source](eventfull_audio_in::Source), the type of the run's settings.
pub(crate) const SOURCE_PATH: &str = "Source";

/// The dimension naming the endpoint whose tracks they are.
const ENDPOINT_DIMENSION: &str = "endpoint";
/// The dimension of every track of a take that began tracks of its own: its number.
const TAKE_DIMENSION: &str = "take";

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

/// A track of a recording's samples.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SamplesTrack {
    /// The track: a series of its channels, interleaved.
    pub track: TrackId,
    /// The stream's channels it holds, counted from 0, in ascending order.
    pub channels: Vec<Index<Channel, u16>>,
}

/// The ids of a recording's tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingTracks {
    /// The samples, at least one track, in ascending order of their channels; each holds as many frames.
    pub samples: Vec<SamplesTrack>,
    /// The block times: a span per block, a [BlockMark](eventfull_audio_in::BlockMark) each.
    pub blocks: TrackId,
    /// What happened: an [Event](eventfull_audio_in::Event) each, over the frames missing where it tells of any.
    pub events: TrackId,
}

impl RecordingTracks {
    /// The tracks, for a put over all of them.
    pub fn all(&self) -> Vec<TrackId> {
        self.samples.iter().map(|samples| samples.track).chain([self.blocks, self.events]).collect()
    }
}

/// The definitions of a recording's tracks.
pub(crate) struct Defs {
    /// Each samples' track with its channels.
    pub samples: Vec<(TrackDefOwned, Vec<Index<Channel, u16>>)>,
    pub blocks: TrackDefOwned,
    pub events: TrackDefOwned,
}

impl Defs {
    pub(crate) fn ids(&self) -> RecordingTracks {
        RecordingTracks {
            samples: self
                .samples
                .iter()
                .map(|(def, channels)| SamplesTrack { track: track_def_id(def), channels: channels.clone() })
                .collect(),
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

/// What a take's tracks are made from beside its source.
pub(crate) struct Plan<'a> {
    pub form: Form,
    /// Ticks a frame.
    pub period: Ratio64,
    /// The channels of each samples' track.
    pub routed: Vec<Vec<Index<Channel, u16>>>,
    /// The take that began the tracks, for a take that began its own.
    pub begun_by: Option<Count<Item, u32>>,
    /// The id of the endpoint whose tracks they are.
    pub endpoint: &'a str,
    pub label: &'a str,
}

/// The tracks of `source`'s recording by `plan`, on clock number `clock`.
pub(crate) fn defs(source: &SourceOwned, plan: &Plan<'_>, clock: u32) -> Defs {
    let [_, blocks, events] = keys();
    let Plan { routed, begun_by, endpoint, label, .. } = plan;
    let def = |at: usize, key, label: String, (items, kind)| TrackDefOwned {
        number: TrackNum::new(u32::try_from(at).unwrap_or(u32::MAX).saturating_add(1)),
        key,
        clock: ClockNum::new(clock),
        dimensions: common(endpoint, *begun_by),
        items,
        label,
        repeat: TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    };
    let spans = |path| {
        (
            ItemsOwned::ShrinkWrap(type_ref(path)),
            TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true }),
        )
    };
    let after = routed.len();
    let group = begun_by.map_or_else(|| (*label).to_owned(), |take| format!("{label} take {}", take.get()));
    let blocks = def(after, blocks, format!("{group}.blocks"), spans("BlockMark"));
    let events = def(after + 1, events, format!("{group}.events"), spans("Event"));
    let samples = routed.iter().enumerate().map(|(at, channels)| {
        let every = channels.len() == usize::from(source.stream.format.channels.get());
        // a lane shows the part after the dot, so each track of some of the channels tells which
        let label = if every {
            group.clone()
        } else {
            format!("{group}.ch {}", text_of(channels))
        };
        let mut def = def(at, keys()[0], label, series(plan, channels.len()));
        def.dimensions.extend(told(&source.stream.format, channels));
        // a track's dimensions go in ascending order of name
        def.dimensions.sort_by(|a, b| a.name.cmp(&b.name));
        (def, channels.clone())
    });
    Defs { samples: samples.collect(), blocks, events }
}

/// The dimensions every track of a take has, in ascending order of name.
fn common(endpoint: &str, begun_by: Option<Count<Item, u32>>) -> Vec<DimensionOwned> {
    let endpoint = dimension(ENDPOINT_DIMENSION, endpoint.to_owned());
    let take = begun_by.map(|take| dimension(TAKE_DIMENSION, take.get().to_string()));
    core::iter::once(endpoint).chain(take).collect()
}

/// The dimensions of a samples' track of `channels` of a stream in `format`: which channels, unless it holds them all,
/// and how a reader shifts an integer's valid bits back up into the container ([crate::form]).
fn told(format: &Format, channels: &[Index<Channel, u16>]) -> Vec<DimensionOwned> {
    let mut told = Vec::new();
    if channels.len() < usize::from(format.channels.get()) {
        told.push(dimension(CHANNELS_DIMENSION, text_of(channels)));
    }
    if format.kind == SampleKind::Int {
        told.push(dimension(CONTAINER_DIMENSION, format.container.get().to_string()));
        told.push(dimension(VALID_DIMENSION, format.valid.get().to_string()));
    }
    told
}

fn dimension(name: &str, value: String) -> DimensionOwned {
    DimensionOwned { name: name.to_owned(), value }
}

/// The numbers and the grid of a samples' track of `channels` channels by `plan`.
fn series(plan: &Plan<'_>, channels: usize) -> (ItemsOwned, TrackKindOwned) {
    let element = plan.form.element();
    let grid = GridDefOwned {
        channels: UNib32(u32::try_from(channels).unwrap_or(u32::MAX)),
        period: plan.period,
        scale: plan.form.scale(),
        summaries: Some(SeriesSummarySpec {
            base_shift: BASE_SHIFT,
            stats: SeriesStats::all(element),
            clip: None,
        }),
        media: None,
        axes: Vec::new(),
    };
    (ItemsOwned::Numbers { element, unit: None }, TrackKindOwned::Series(grid))
}

/// The take that began the tracks of the recording `run` of `store`.
///
/// It is what [RecorderOptions::begun_by] names for a take that goes on them. None for tracks no take began as its own, and for a run that is no recording.
///
/// [RecorderOptions::begun_by]: crate::RecorderOptions::begun_by
///
/// # Errors
///
/// [RecordError::Store] when the store fails.
pub fn begun_by(store: &Store, run: RunId) -> Result<Option<Count<Item, u32>>, RecordError> {
    let described = store.described(run)?;
    let [_, _, events] = keys();
    let def = described.tracks.values().find(|def| def.key == events);
    let take = def.and_then(|def| def.dimensions.iter().find(|dimension| dimension.name == TAKE_DIMENSION));
    Ok(take.and_then(|take| take.value.parse().ok()).map(Count::new))
}

/// The endpoint whose tracks the recording `run` of `store` is on, for a take of `source` that goes on them.
///
/// It is what [RecorderOptions::tracks_of] names. Whether the two endpoints are one device is the caller's to know.
///
/// [RecorderOptions::tracks_of]: crate::RecorderOptions::tracks_of
///
/// # Errors
///
/// [RecordError::OtherFormat] when `source` is another endpoint than the tracks' and its rate, channels or samples
/// differ from the recording's; [RecordError::NotARecording] for a run that is none; [RecordError::Store] when the
/// store fails.
pub fn endpoint_of_tracks(store: &Store, run: RunId, source: &SourceOwned) -> Result<String, RecordError> {
    let described = store.described(run)?;
    let lacks = |lacks| RecordError::NotARecording { run, lacks };
    let [_, _, events] = keys();
    let def = described.tracks.values().find(|def| def.key == events);
    let of = def.and_then(|def| def.dimensions.iter().find(|dimension| dimension.name == ENDPOINT_DIMENSION));
    let endpoint = of.ok_or_else(|| lacks("endpoint"))?.value.clone();
    let had = source_of(&described).ok_or_else(|| lacks("source"))??.stream.format;
    let has = source.stream.format;
    if endpoint != source.endpoint.id && had != has {
        return Err(RecordError::OtherFormat { had, has });
    }
    Ok(endpoint)
}

/// Whether `def` is a samples' track of a recording, whatever its label.
pub fn is_samples(def: &TrackDefOwned) -> bool {
    let [samples, _, _] = keys();
    def.key == samples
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
