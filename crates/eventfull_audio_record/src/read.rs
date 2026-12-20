//! [Recording]: a recorded run read back.

use std::sync::Arc;

use eventfull_audio_in::{BlockMark, CRATE, EventOwned, SourceOwned, VERSION};
use eventfull_core::{ItemsOwned, RunId, TrackId, TypeRefOwned, TypedItemOwned};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Described, EventItem, HeldRun, Store, StoreError};
use eventfull_time::{At as TickAt, ClockMap, Mapped, Rounding, Tick, TickSpan};
use exact_units::Count;
use exact_units::units::Frame;
use shrink_wrap::prelude::*;
use ww_tape::TrackDefOwned;

use crate::error::RecordError;
use crate::form::{Form, Numbers, Stored, VALID_DIMENSION};
use crate::layout::{RecordingTracks, SOURCE_PATH, frame_of, keys, tick_of};

/// Frames recorded without a gap between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    /// Its first frame, counted from the stream's first with the missing ones.
    pub first: u64,
    /// The number of its first frame on the samples' track, which counts recorded frames only.
    pub item: u64,
    /// Its frames.
    pub frames: Count<Frame, u64>,
}

/// An item of a recording with the frames it covers, counted from the stream's first; `from == to` for an instant.
#[derive(Debug, Clone, PartialEq)]
pub struct At<T> {
    /// Its first frame.
    pub from: u64,
    /// The frame after its last.
    pub to: u64,
    /// The item.
    pub item: T,
}

/// A run a [Recorder](crate::Recorder) wrote.
#[derive(Debug)]
pub struct Recording {
    held: HeldRun,
    source: SourceOwned,
    form: Form,
    tracks: RecordingTracks,
    segments: Vec<Segment>,
    host_map: Option<ClockMap>,
}

/// Whether `ty` is `eventfull_audio_in`'s type at `path` of a wire version this crate reads.
fn is_type(ty: &TypeRefOwned, path: &str) -> bool {
    ty.krate.crate_id == CRATE.crate_id && ty.path == path && ty.wire.is_some_and(|w| w.same_line(&VERSION) && w <= VERSION)
}

/// The recording's source, from the run's settings.
fn source_of(described: &Described) -> Option<Result<SourceOwned, RecordError>> {
    let TypedItemOwned { ty, value } = described.run.as_ref()?.settings.as_ref()?;
    is_type(ty, SOURCE_PATH).then(|| SourceOwned::from_ww_bytes_owned(value).map_err(RecordError::Decode))
}

/// The map from the clock of `track` in `described` to another clock: the host's, as a recorder puts it on its run.
fn host_map_of(described: &Described, track: TrackId) -> Option<ClockMap> {
    let clock = described.tracks.values().find(|d| track_def_id(d) == track)?.clock.get();
    described.maps.iter().find(|((from, _), _)| *from == clock).map(|(_, map)| map.clone())
}

/// The form the samples' track `track` in `described` holds `source`'s samples in: their valid bits where it names
/// them, else the container, as eventfull 0.113 stored it.
fn form_of(described: &Described, track: TrackId, source: &SourceOwned) -> Result<Form, RecordError> {
    let format = &source.stream.format;
    let def = described.tracks.values().find(|d| track_def_id(d) == track);
    let names_valid = def.is_some_and(|d| d.dimensions.iter().any(|dim| dim.name == VALID_DIMENSION));
    if names_valid { Form::of(format) } else { Form::legacy(format) }
}

/// The ids of a recording's tracks in `described`, by their keys.
fn tracks_of(described: &Described) -> Option<RecordingTracks> {
    let [samples, blocks, events] = keys();
    let id = |key, holds: fn(&TrackDefOwned) -> bool| described.tracks.values().find(|d| d.key == key && holds(d)).map(track_def_id);
    Some(RecordingTracks {
        samples: id(samples, |d| matches!(d.items, ItemsOwned::Numbers { .. }))?,
        blocks: id(blocks, |d| matches!(&d.items, ItemsOwned::ShrinkWrap(t) if is_type(t, "BlockMark")))?,
        events: id(events, |d| matches!(&d.items, ItemsOwned::ShrinkWrap(t) if is_type(t, "Event")))?,
    })
}

impl Recording {
    /// The recordings a store shows, in the order of their runs' ids.
    ///
    /// # Errors
    ///
    /// [RecordError::Store] when the store fails.
    pub fn list(store: &Store) -> Result<Vec<RunId>, RecordError> {
        let mut found = Vec::new();
        for (run, state) in &store.project().state().runs {
            if state.hidden || state.removed {
                continue;
            }
            let described = store.described(*run)?;
            if source_of(&described).is_some() && tracks_of(&described).is_some() {
                found.push(*run);
            }
        }
        Ok(found)
    }

    /// Run `run` of `store`, as far as it is in the files: a run still being written is read up to its last sealed
    /// chunk.
    ///
    /// # Errors
    ///
    /// [RecordError::NotARecording] for another producer's run, [RecordError::Store] when the store fails or the
    /// samples' track is damaged.
    pub fn open(store: &Store, run: RunId) -> Result<Self, RecordError> {
        let held = store.read_run(run)?;
        let described: Arc<Described> = store.described(run)?;
        let lacks = |lacks| RecordError::NotARecording { run, lacks };
        let source = source_of(&described).ok_or_else(|| lacks("source"))??;
        let tracks = tracks_of(&described).ok_or_else(|| lacks("sound, blocks and events tracks"))?;
        let form = form_of(&described, tracks.samples, &source)?;
        let rate = source.stream.format.rate.get();
        let (timeline, damage) = held.chain_of(tracks.samples).series_timeline(tracks.samples)?;
        if let Some(damage) = damage.into_iter().next() {
            return Err(StoreError::Damaged(damage).into());
        }
        let segments = timeline
            .stretches()
            .iter()
            .map(|s| {
                let tick = timeline.tick(s.first_item).ok_or_else(|| lacks("tick for a sample"))?;
                let item = s.first_item.get();
                Ok(Segment {
                    first: frame_of(tick, rate),
                    item,
                    frames: Count::new(s.end_item.get().saturating_sub(item)),
                })
            })
            .collect::<Result<_, RecordError>>()?;
        let host_map = host_map_of(&described, tracks.samples);
        Ok(Self { held, source, form, tracks, segments, host_map })
    }

    /// Where it came from.
    pub const fn source(&self) -> &SourceOwned {
        &self.source
    }

    /// Its tracks.
    pub const fn tracks(&self) -> RecordingTracks {
        self.tracks
    }

    /// Its frames in stretches without a gap, in order.
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    /// The map from the device's clock to the host's, which its recorder put on the run when it finished; none for a
    /// run still being written or one whose blocks gave no map.
    pub const fn host_map(&self) -> Option<&ClockMap> {
        self.host_map.as_ref()
    }

    /// The host time of frame `frame`, counted from the stream's first, with the bound of its error; none without a
    /// map or where the map has no segment.
    pub fn host_time(&self, frame: u64) -> Option<Mapped> {
        let map = self.host_map.as_ref()?;
        let tick = tick_of(frame, self.source.stream.format.rate.get()).ok()?;
        map.convert(TickAt::new(map.from(), tick), Rounding::NearestEven).ok()
    }

    /// Its span on the device's clock: from the stream's first frame, tick 0, to the end of its last frame, the
    /// missing ones counted; none for a run without a frame or one past the clock's reach.
    pub fn span(&self) -> Option<TickSpan> {
        let last = self.segments.last()?;
        let end = tick_of(last.first.saturating_add(last.frames.get()), self.source.stream.format.rate.get()).ok()?;
        TickSpan::new(Tick(0), end)
    }

    /// Frames recorded, the missing ones not counted.
    pub fn frames(&self) -> Count<Frame, u64> {
        Count::new(self.segments.iter().map(|s| s.frames.get()).sum())
    }

    /// The samples of recorded frames `items` (all of them when none), byte for byte as the device delivered them:
    /// handed to `f` a chunk at a time with the chunk's first frame on the samples' track ([Segment::item]).
    ///
    /// # Errors
    ///
    /// [RecordError::Store] when a chunk does not read; what came before it was handed over.
    pub fn samples(&self, items: Option<core::ops::Range<u64>>, mut f: impl FnMut(u64, &[u8])) -> Result<(), RecordError> {
        let track = self.tracks.samples;
        let stored = Stored { chain: self.held.chain_of(track), track, frames: items };
        Ok(Numbers::new(self.form).read(&stored, &mut f)?)
    }

    /// The marks of the blocks that touch frames `frames`, or of all of them.
    ///
    /// # Errors
    ///
    /// [RecordError::Store] or [RecordError::Decode].
    pub fn blocks(&self, frames: Option<core::ops::Range<u64>>) -> Result<Vec<At<BlockMark>>, RecordError> {
        self.items(self.tracks.blocks, frames, BlockMark::from_ww_bytes_owned)
    }

    /// What happened to the stream over frames `frames`, or from its start to its end.
    ///
    /// # Errors
    ///
    /// [RecordError::Store] or [RecordError::Decode].
    pub fn events(&self, frames: Option<core::ops::Range<u64>>) -> Result<Vec<At<EventOwned>>, RecordError> {
        self.items(self.tracks.events, frames, EventOwned::from_ww_bytes_owned)
    }

    fn items<T>(
        &self,
        track: TrackId,
        frames: Option<core::ops::Range<u64>>,
        decode: impl Fn(&[u8]) -> Result<T, shrink_wrap::Error>,
    ) -> Result<Vec<At<T>>, RecordError> {
        let rate = self.source.stream.format.rate.get();
        let span = match frames {
            None => None,
            Some(f) => {
                Some(TickSpan::new(tick_of(f.start, rate)?, tick_of(f.end.max(f.start), rate)?).expect("the end is not before the start"))
            }
        };
        let read = self.held.chain_of(track).items(track, span)?;
        if let Some(damage) = read.stopped {
            return Err(StoreError::Damaged(damage).into());
        }
        let at = |i: EventItem| {
            Ok(At {
                from: frame_of(i.start, rate),
                to: frame_of(i.end, rate),
                item: decode(&i.payload).map_err(RecordError::Decode)?,
            })
        };
        read.items.into_iter().map(at).collect()
    }
}
