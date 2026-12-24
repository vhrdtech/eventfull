//! [Recording]: a recorded run read back.

use std::sync::Arc;

use eventfull_audio_in::{BlockMark, CRATE, ChannelMask, EventOwned, Format, SourceOwned, VERSION};
use eventfull_core::{ItemsOwned, RunId, TrackId, TypeRefOwned, TypedItemOwned, reads_wire};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Described, EventItem, HeldRun, Store, StoreError};
use eventfull_time::{At as TickAt, ClockMap, Mapped, Rounding, Tick, TickSpan};
use exact_units::units::{Channel, Frame};
use exact_units::{Count, Index};
use shrink_wrap::prelude::*;
use ww_tape::TrackDefOwned;

use crate::error::RecordError;
use crate::form::{Form, Numbers, Stored, VALID_DIMENSION};
use crate::layout::{RecordingTracks, SOURCE_PATH, SamplesTrack, frame_of, keys, tick_of};
use crate::route::{CHANNELS_DIMENSION, channels_of};

/// Most frames put together at once from tracks of a channel each.
const WOVEN_FRAMES: u64 = 1 << 15;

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

/// Whether `ty` is `eventfull_audio_in`'s type at `path` of a wire version this crate reads ([reads_wire]).
fn is_type(ty: &TypeRefOwned, path: &str) -> bool {
    ty.krate.crate_id == CRATE.crate_id && ty.path == path && reads_wire(VERSION, ty.wire)
}

/// The recording's source, from the run's settings.
pub(crate) fn source_of(described: &Described) -> Option<Result<SourceOwned, RecordError>> {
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

/// The channels of a stream of `count` that the samples' track `def` holds.
fn held_channels(def: &TrackDefOwned, count: Count<Channel, u16>) -> Option<Vec<Index<Channel, u16>>> {
    let told = def.dimensions.iter().find(|dimension| dimension.name == CHANNELS_DIMENSION);
    told.map_or_else(|| Some((0..count.get()).map(Index::new).collect()), |told| channels_of(&told.value, count.get()))
}

/// The ids of the tracks in `described` of a recording of a stream of `count` channels, by their keys.
fn tracks_of(described: &Described, count: Count<Channel, u16>) -> Option<RecordingTracks> {
    let [samples, blocks, events] = keys();
    let id = |key, holds: fn(&TrackDefOwned) -> bool| described.tracks.values().find(|d| d.key == key && holds(d)).map(track_def_id);
    let sound = described
        .tracks
        .values()
        .filter(|d| d.key == samples && matches!(d.items, ItemsOwned::Numbers { .. }));
    let sound = sound.map(|d| Some(SamplesTrack { track: track_def_id(d), channels: held_channels(d, count)? }));
    let mut samples = sound.collect::<Option<Vec<_>>>().filter(|samples| !samples.is_empty())?;
    samples.sort_by_key(|samples| samples.channels.first().copied());
    Some(RecordingTracks {
        samples,
        blocks: id(blocks, |d| matches!(&d.items, ItemsOwned::ShrinkWrap(t) if is_type(t, "BlockMark")))?,
        events: id(events, |d| matches!(&d.items, ItemsOwned::ShrinkWrap(t) if is_type(t, "Event")))?,
    })
}

/// The stretches of `track` in `held` at `rate` frames a second; none where the track gives a sample no tick.
fn segments_of(held: &HeldRun, track: TrackId, rate: u32) -> Result<Option<Vec<Segment>>, RecordError> {
    let (timeline, damage) = held.chain_of(track).series_timeline(track)?;
    if let Some(damage) = damage.into_iter().next() {
        return Err(StoreError::Damaged(damage).into());
    }
    let segments = timeline.stretches().iter().map(|s| {
        let item = s.first_item.get();
        Some(Segment {
            first: frame_of(timeline.tick(s.first_item)?, rate),
            item,
            frames: Count::new(s.end_item.get().saturating_sub(item)),
        })
    });
    Ok(segments.collect())
}

/// The frames of `segments`.
fn frames_of(segments: &[Segment]) -> u64 {
    segments.iter().map(|s| s.frames.get()).sum()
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
            if source_of(&described).is_some_and(|source| source.is_ok_and(|s| tracks_of(&described, s.stream.format.channels).is_some())) {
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
        let tracks = tracks_of(&described, source.stream.format.channels).ok_or_else(|| lacks("sound, blocks and events tracks"))?;
        let sound = tracks.samples.first().map(|samples| samples.track).ok_or_else(|| lacks("sound track"))?;
        let form = form_of(&described, sound, &source)?;
        let rate = source.stream.format.rate.get();
        // the tracks of a run still being written are sealed one after the other: as far as all of them reach
        let mut segments: Option<Vec<Segment>> = None;
        for samples in &tracks.samples {
            let read = segments_of(&held, samples.track, rate)?.ok_or_else(|| lacks("tick for a sample"))?;
            if segments.as_ref().is_none_or(|shortest| frames_of(&read) < frames_of(shortest)) {
                segments = Some(read);
            }
        }
        let segments = segments.unwrap_or_default();
        let host_map = host_map_of(&described, sound);
        Ok(Self { held, source, form, tracks, segments, host_map })
    }

    /// Where it came from.
    pub const fn source(&self) -> &SourceOwned {
        &self.source
    }

    /// Its tracks.
    pub const fn tracks(&self) -> &RecordingTracks {
        &self.tracks
    }

    /// The format of the frames [Self::samples] gives: the stream's, of the channels recorded alone. Without some of
    /// them it names no speaker positions.
    pub fn format(&self) -> Format {
        let format = self.source.stream.format;
        let channels: usize = self.tracks.samples.iter().map(|samples| samples.channels.len()).sum();
        let channels = u16::try_from(channels).unwrap_or(u16::MAX);
        if channels == format.channels.get() {
            return format;
        }
        Format {
            channels: Count::new(channels),
            mask: ChannelMask { bits: 0 },
            ..format
        }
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
        Count::new(frames_of(&self.segments))
    }

    /// The samples of recorded frames `items` (all of them when none) in [Self::format], byte for byte as the device
    /// delivered them, the channels left out missing: handed to `f` a part at a time with the part's first frame,
    /// counted without the missing ones ([Segment::item]).
    ///
    /// # Errors
    ///
    /// [RecordError::Store] when a chunk does not read; what came before it was handed over.
    pub fn samples(&self, items: Option<core::ops::Range<u64>>, mut f: impl FnMut(u64, &[u8])) -> Result<(), RecordError> {
        let mut numbers = Numbers::new(self.form);
        if let [one] = self.tracks.samples.as_slice() {
            let stored = Stored {
                chain: self.held.chain_of(one.track),
                track: one.track,
                frames: items,
            };
            return Ok(numbers.read(&stored, &mut f)?);
        }
        let end = self.segments.last().map_or(0, |s| s.item.saturating_add(s.frames.get()));
        let asked = items.unwrap_or(0..end);
        let mut from = asked.start;
        let mut frames = Vec::new();
        while from < asked.end.min(end) {
            let to = from.saturating_add(WOVEN_FRAMES).min(asked.end).min(end);
            self.weave(&mut numbers, from..to, &mut frames)?;
            f(from, &frames);
            from = to;
        }
        Ok(())
    }

    /// The frames `items` out of every samples' track, in place of what `out` held.
    fn weave(&self, numbers: &mut Numbers, items: core::ops::Range<u64>, out: &mut Vec<u8>) -> Result<(), RecordError> {
        let format = self.format();
        let (frame, sample) = (format.frame_bytes(), format.sample_bytes());
        let count = usize::try_from(items.end - items.start).unwrap_or(0);
        out.clear();
        out.resize(count.saturating_mul(frame), 0);
        let mut at = 0;
        for samples in &self.tracks.samples {
            let part = samples.channels.len() * sample;
            let stored = Stored {
                chain: self.held.chain_of(samples.track),
                track: samples.track,
                frames: Some(items.clone()),
            };
            numbers.read(&stored, &mut |first, bytes| {
                let skip = usize::try_from(first.saturating_sub(items.start)).unwrap_or(usize::MAX);
                for (whole, own) in out.chunks_exact_mut(frame).skip(skip).zip(bytes.chunks_exact(part)) {
                    if let Some(place) = whole.get_mut(at..at + part) {
                        place.copy_from_slice(own);
                    }
                }
            })?;
            at += part;
        }
        Ok(())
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

#[cfg(test)]
mod tests {
    use eventfull_core::WireVersion;

    use super::*;
    use crate::layout::type_ref;

    #[test]
    fn a_type_reads_at_its_own_and_older_revisions_of_the_line() {
        let reads = |wire| is_type(&TypeRefOwned { bundle: b"another1".to_vec(), wire, ..type_ref(SOURCE_PATH) }, SOURCE_PATH);
        let (line, revision) = (VERSION.line.0, VERSION.revision.0);
        assert!(reads(Some(VERSION)));
        assert!(reads(Some(WireVersion::new(line, 0))), "the line's first revision");
        assert!(!reads(Some(WireVersion::new(line, revision + 1))), "a newer revision");
        assert!(!reads(Some(WireVersion::new(line + 1, 0))), "another line");
        assert!(!reads(Some(WireVersion::new(0, 1))), "the design line");
        assert!(!reads(None), "no wire stated");
    }
}
