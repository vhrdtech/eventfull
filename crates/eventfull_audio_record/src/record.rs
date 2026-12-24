//! [Recorder]: a capture stream's blocks and events onto a run.

use core::fmt;

use eventfull_audio_in::{
    Block, BlockFlags, BlockMark, CRATE, Captured, EventOwned, SNAPSHOT_API_HASH, SNAPSHOT_BUNDLE, SourceOwned, TakeOwned,
};
use eventfull_core::{ProducerOwned, RunId, RunRecordOwned, ShownHint, TrackHints, TypedItemOwned};
use eventfull_store::{CloseAs, EventsOptions, EventsWriter, RunOptions, SeriesChain, SeriesWriter, Store, StoreWriter};
use eventfull_time::{Clock, ClockMap, Tick};
use exact_units::Count;
use exact_units::units::Item;
use shrink_wrap::prelude::*;

use crate::error::RecordError;
use crate::form::{Form, Numbers};
use crate::host::{HostFit, NoMap, host_clock};
use crate::layout::{LABEL, Plan, RecordingTracks, SOURCE_PATH, clock, defs, period_of, tick_of, type_ref};
use crate::route::Route;
use crate::size::Size;

/// A block's samples and its mark: the device said it lost data before the block.
pub const FLAG_DISCONTINUITY: u32 = 1;

/// A block's samples and its mark: the device marked the block silent.
pub const FLAG_SILENT: u32 = 1 << 1;

/// A block's samples and its mark: the device could not timestamp the block.
pub const FLAG_TIMESTAMP_ERROR: u32 = 1 << 2;

/// A block's mark: samples of the block had bits set below their valid ones, which the track does not hold
/// ([EventOwned::Padding] says how many).
pub const FLAG_PADDING: u32 = 1 << 3;

/// How a stream is recorded.
#[derive(Debug, Clone)]
pub struct RecorderOptions {
    /// How the run is written; its put and its storage are the app's choice.
    pub run: RunOptions,
    /// What tells this stream's clock from the endpoint's other streams: the wall time of the start, or a counter.
    pub epoch: u64,
    /// Which channels are recorded, and onto which tracks.
    pub route: Route,
    /// The take whose tracks this one goes on, by its [Self::number]: its own begins new tracks. `None` goes on the
    /// tracks of the endpoint's takes in this format and route that no take began as its own.
    pub begun_by: Option<Count<Item, u32>>,
    /// The endpoint whose tracks this take goes on, by its id, where that is not the stream's own: a device that is on
    /// another port now is another endpoint. [endpoint_of_tracks](crate::endpoint_of_tracks) reads it from an earlier
    /// take and refuses another format. The run's source names the stream's own endpoint all the same. `None` goes on
    /// the tracks of the stream's own.
    pub tracks_of: Option<String>,
    /// The label of the track of every channel; the others are `<label>.blocks`, `<label>.events` and, for a track of
    /// some channels, `<label>.ch 1`. A take that began its own tracks has `<label> take 2` in place of the label.
    pub label: String,
    /// Which take of its source it is, counted from 1 ([TakeOwned::number]).
    pub number: Count<Item, u32>,
    /// What the app keeps with the run ([RunRecordOwned::application]).
    pub application: Option<TypedItemOwned>,
    /// The clock the blocks' host times are on, which the run's map goes to: [host_clock] unless the app names its own.
    pub host: Clock,
}

impl RecorderOptions {
    /// A run written as `run` says, of the stream named `epoch`: every channel on one track labelled [LABEL], take 1,
    /// mapped to [host_clock].
    ///
    /// # Panics
    ///
    /// Never: [host_clock] is a valid 1 GHz clock.
    pub fn new(run: RunOptions, epoch: u64) -> Self {
        Self {
            run,
            epoch,
            route: Route::default(),
            begun_by: None,
            tracks_of: None,
            label: LABEL.to_owned(),
            number: Count::new(1),
            application: None,
            host: host_clock().expect("a 1 GHz clock is valid"),
        }
    }
}

/// The record of a recording's run: this crate as the producer, `source` as its settings, no input.
///
/// # Errors
///
/// [RecordError::Encode] when the source does not encode.
pub fn run_record(source: &SourceOwned) -> Result<RunRecordOwned, RecordError> {
    Ok(RunRecordOwned {
        producer: ProducerOwned {
            id: env!("CARGO_PKG_NAME").to_owned(),
            // one version for the workspace's crates
            version: CRATE.make_owned(),
            git_sha: String::new(),
        },
        settings: Some(TypedItemOwned {
            ty: type_ref(SOURCE_PATH),
            value: source.to_ww_bytes_owned().map_err(RecordError::Encode)?,
        }),
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    })
}

/// A recording's run, closed.
#[derive(Debug, Clone, PartialEq)]
pub struct Finished {
    /// The run.
    pub run: RunId,
    /// The map from the device's clock to the host's put on the run, or why there is none.
    pub host_map: Result<ClockMap, NoMap>,
    /// Samples with a padding bit set, each block of them marked ([FLAG_PADDING]).
    pub padded: Count<Item, u64>,
    /// The take as it ended; its size as last read before the close, until [Self::measure].
    pub take: TakeOwned,
    tracks: RecordingTracks,
}

impl Finished {
    /// Reads from `store`, the one the run is in, what the closed take's tracks take there, all of it sealed now.
    ///
    /// # Errors
    ///
    /// [RecordError::Store] when the run does not read; the size stays as it was.
    pub fn measure(&mut self, store: &Store) -> Result<(), RecordError> {
        self.take.stored = Size::default().read(store, self.run, &self.tracks)?;
        Ok(())
    }
}

/// Writes one capture stream onto a run of its own; see the [crate docs](crate).
///
/// Frames are numbered from the stream's first: a block stands at its device position less the stream's start offset.
/// Where the positions jump back, the block follows the one before and the numbers go on from there; its
/// [BlockMark] keeps the position as reported.
///
/// Dropped without [Self::finish], the run stays open in the store, as of a program that died: the store recovers it.
pub struct Recorder {
    writer: StoreWriter,
    samples: Vec<Lane>,
    blocks: EventsWriter,
    events: EventsWriter,
    clock: Clock,
    tracks: RecordingTracks,
    numbers: Numbers,
    /// The bytes of the channels of one track, kept between blocks as the numbers are.
    room: Vec<u8>,
    rate: u32,
    frame_bytes: usize,
    sample_bytes: usize,
    place: Place,
    /// The frame after the last one on the samples' track.
    written: u64,
    stopped: bool,
    host: Clock,
    host_fit: HostFit,
    /// Samples so far with a padding bit set.
    padded: u64,
    take: TakeOwned,
    size: Size,
}

impl fmt::Debug for Recorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Recorder")
            .field("run", &self.run())
            .field("place", &self.place)
            .field("stopped", &self.stopped)
            .finish_non_exhaustive()
    }
}

/// A samples' track being written.
struct Lane {
    series: SeriesWriter,
    /// Its channels in a frame, or none when it holds them all.
    picked: Option<Vec<usize>>,
}

impl Lane {
    /// Its part of `bytes`, whole frames of `format`: gathered in `room`, unless it holds every channel.
    fn part<'b>(&self, bytes: &'b [u8], (frame, sample): (usize, usize), room: &'b mut Vec<u8>) -> &'b [u8] {
        let Some(picked) = &self.picked else { return bytes };
        room.clear();
        for frame in bytes.chunks_exact(frame) {
            for channel in picked {
                let at = channel * sample;
                room.extend_from_slice(frame.get(at..at + sample).unwrap_or_default());
            }
        }
        room
    }
}

/// Where the next block is due, in frames of the run.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Place {
    /// The next frame, those told missing counted.
    next: u64,
    /// Frames from a block's first frame to its reported position.
    offset: u64,
    /// Frames the run is ahead of the device positions, after they jumped back.
    ahead: u64,
    /// Whether an event since the last block told of a jump back.
    back: bool,
}

/// What a block's position says against the frame due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Found {
    /// The frame due.
    Due,
    /// This many frames later, told by no event.
    Missing(u64),
    /// Before it, told by no event.
    Back,
}

impl Place {
    /// Moves to the block reported at `position`.
    fn block(&mut self, position: u64) -> Found {
        let first = position.saturating_sub(self.offset).saturating_add(self.ahead);
        let told = core::mem::take(&mut self.back);
        if first < self.next {
            self.ahead = self.ahead.saturating_add(self.next - first);
            return if told { Found::Due } else { Found::Back };
        }
        let missing = first - self.next;
        self.next = first;
        if missing == 0 { Found::Due } else { Found::Missing(missing) }
    }
}

/// The flag bits of a block.
fn bits(flags: BlockFlags) -> u32 {
    let bit = |on: bool, bit: u32| if on { bit } else { 0 };
    bit(flags.discontinuity, FLAG_DISCONTINUITY) | bit(flags.silent, FLAG_SILENT) | bit(flags.timestamp_error, FLAG_TIMESTAMP_ERROR)
}

/// Frames `event` tells are missing.
fn missing(event: &EventOwned) -> u64 {
    match event {
        EventOwned::Discontinuity { lost, .. } => lost.map_or(0, Count::get),
        EventOwned::Overrun { frames, .. } => frames.get(),
        _ => 0,
    }
}

impl Recorder {
    /// Begins the run of a stream opened as `source` says, before the stream is started.
    ///
    /// # Errors
    ///
    /// [RecordError::Format] for samples no track holds as delivered (64-bit integers, an unknown kind);
    /// [RecordError::NoChannel] when the route leaves every channel out;
    /// [RecordError::Store] when the store refuses the run.
    pub fn begin(store: &Store, source: &SourceOwned, options: RecorderOptions) -> Result<Self, RecordError> {
        let format = source.stream.format;
        let (form, period) = (Form::of(&format)?, period_of(&format)?);
        let routed = options.route.tracks(&format)?;
        let clock = clock(source, options.epoch)?;
        let mut record = run_record(source)?;
        record.application = options.application;
        let mut run = options.run;
        run.bundles.push((SNAPSHOT_API_HASH.to_vec(), SNAPSHOT_BUNDLE.to_vec()));
        let mut writer = store.begin_run(&record, run)?;
        let plan = Plan {
            form,
            period,
            routed,
            begun_by: options.begun_by,
            endpoint: options.tracks_of.as_deref().unwrap_or(&source.endpoint.id),
            label: &options.label,
        };
        let defs = defs(source, &plan, writer.add_clock(&clock)?);
        let tracks = defs.ids();
        let mut samples = Vec::with_capacity(defs.samples.len());
        for (def, channels) in &defs.samples {
            let series = writer.add_series_track(def, Tick(0), None, SeriesChain::Shared)?;
            let some = channels.len() < usize::from(format.channels.get());
            let picked = some.then(|| channels.iter().map(|channel| usize::from(channel.get())).collect());
            samples.push(Lane { series, picked });
        }
        // the marks serve a reader of the run, not a person at the timeline
        writer.hint(tracks.blocks, TrackHints { shown: ShownHint::Hidden, ..TrackHints::default() })?;
        // one thread stamps every item in order
        let in_order = EventsOptions { window: Some(0), ..EventsOptions::default() };
        let blocks = writer.add_events_track_with(&defs.blocks, in_order)?;
        let events = writer.add_events_track_with(&defs.events, in_order)?;
        Ok(Self {
            writer,
            samples,
            blocks,
            events,
            clock,
            tracks,
            numbers: Numbers::new(form),
            room: Vec::new(),
            rate: format.rate.get(),
            frame_bytes: format.frame_bytes(),
            sample_bytes: format.sample_bytes(),
            place: Place::default(),
            written: 0,
            stopped: false,
            host: options.host,
            host_fit: HostFit::new(format.rate.get()),
            padded: 0,
            take: TakeOwned::new(options.number),
            size: Size::default(),
        })
    }

    /// Takes the next thing the stream delivered.
    ///
    /// # Errors
    ///
    /// [RecordError::BlockLength] for a block whose bytes are not its frames, [RecordError::Store] when the store
    /// fails. What was taken before stays.
    pub fn take(&mut self, captured: &Captured<'_>) -> Result<(), RecordError> {
        match captured {
            Captured::Block(block) => self.block(block)?,
            Captured::Event(event) => self.event(event)?,
        }
        self.take.length = Count::new(self.place.next);
        self.writer.cover_to(&self.clock, self.tick(self.place.next)?);
        self.idle()
    }

    /// Lets time pass for the store while the stream delivers nothing.
    ///
    /// # Errors
    ///
    /// [RecordError::Store] when the store fails.
    pub fn idle(&self) -> Result<(), RecordError> {
        Ok(self.writer.tick()?)
    }

    /// Whether the stream's [Stopped](EventOwned::Stopped) event was taken: nothing follows.
    pub const fn stopped(&self) -> bool {
        self.stopped
    }

    /// The run.
    pub fn run(&self) -> RunId {
        self.writer.id()
    }

    /// The run's tracks.
    pub const fn tracks(&self) -> &RecordingTracks {
        &self.tracks
    }

    /// The device's clock, for tracks the app adds to the run.
    pub const fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Samples so far with a padding bit set: bits below the valid ones, which the track does not hold.
    pub const fn padded(&self) -> Count<Item, u64> {
        Count::new(self.padded)
    }

    /// The take so far: its length, its marks, and its size as [Self::measure] last read it.
    pub const fn so_far(&self) -> &TakeOwned {
        &self.take
    }

    /// Reads from `store`, the one the recorder began in, what the take's tracks take there: in the file, or in memory
    /// for a store kept there. It reads only what the run gained since the last call.
    ///
    /// # Errors
    ///
    /// [RecordError::Store] when the run does not read; the size stays as it was.
    pub fn measure(&mut self, store: &Store) -> Result<(), RecordError> {
        self.take.stored = self.size.read(store, self.writer.id(), &self.tracks)?;
        Ok(())
    }

    /// The run's writer, for tracks, hints and notes of the app's own.
    pub const fn writer(&mut self) -> &mut StoreWriter {
        &mut self.writer
    }

    /// The map from the device's clock to [RecorderOptions::host] by the blocks so far; see the [crate docs](crate).
    ///
    /// # Errors
    ///
    /// [NoMap] says why there is none.
    pub fn host_map(&self) -> Result<ClockMap, NoMap> {
        self.host_fit.map(self.clock.key(), self.host.key())
    }

    /// Closes the run with everything taken, a stream cut short by its device included, and its map to the host
    /// clock where the blocks give one.
    ///
    /// # Errors
    ///
    /// [RecordError::Store] when the store fails, or the app still holds a track it added.
    pub fn finish(self) -> Result<Finished, RecordError> {
        let host_map = self.host_map();
        let Self {
            mut writer,
            samples,
            blocks,
            events,
            host,
            padded,
            size,
            take,
            tracks,
            ..
        } = self;
        drop((samples, blocks, events, size));
        if let Ok(map) = &host_map {
            if writer.clock_number(&host).is_none() {
                writer.add_clock(&host)?;
            }
            writer.add_map(map)?;
        }
        writer.close(CloseAs::Closed)?;
        Ok(Finished {
            run: writer.id(),
            host_map,
            padded: Count::new(padded),
            take,
            tracks,
        })
    }

    fn tick(&self, frame: u64) -> Result<Tick, RecordError> {
        tick_of(frame, self.rate)
    }

    fn block(&mut self, block: &Block<'_>) -> Result<(), RecordError> {
        let bytes = block.samples.as_slice();
        let frames = block.frames.get();
        if usize::try_from(frames).ok().and_then(|f| f.checked_mul(self.frame_bytes)) != Some(bytes.len()) {
            return Err(RecordError::BlockLength { frames, bytes: bytes.len() });
        }
        let (due, ahead) = (self.place.next, self.place.ahead);
        let untold = |lost| EventOwned::Discontinuity { at: block.position, lost, flagged: false };
        match self.place.block(block.position.get()) {
            Found::Due => {}
            Found::Missing(n) => self.item(&untold(Some(Count::new(n))), due, self.place.next)?,
            Found::Back => self.item(&untold(None), due, due)?,
        }
        let first = self.place.next;
        let end = first.saturating_add(u64::from(frames));
        let (from, to) = (self.tick(first)?, self.tick(end)?);
        if self.place.ahead != ahead {
            // the device's count went back: the time between is not known
            self.host_fit.split(from);
        }
        if !block.flags.timestamp_error {
            let stamped = first.saturating_add(self.place.offset);
            self.host_fit.add(from, (stamped, self.tick(stamped)?), block.host_time.get());
        }
        let mut flags = bits(block.flags);
        let mut padded = 0;
        if frames > 0 {
            for lane in &mut self.samples {
                if first != self.written {
                    lane.series.gap(from)?;
                }
                let part = lane.part(bytes, (self.frame_bytes, self.sample_bytes), &mut self.room);
                padded += self.numbers.push(&mut lane.series, part, flags)?.padded;
            }
            self.written = end;
        }
        if padded > 0 {
            flags |= FLAG_PADDING;
            self.padded = self.padded.saturating_add(padded);
            self.item(&EventOwned::Padding { at: block.position, samples: Count::new(padded) }, first, end)?;
        }
        let mark = BlockMark::from(block).to_ww_bytes_owned().map_err(RecordError::Encode)?;
        self.blocks.push(from, to, flags, &mark)?;
        self.place.next = end;
        Ok(())
    }

    fn event(&mut self, event: &EventOwned) -> Result<(), RecordError> {
        match event {
            EventOwned::StartOffset { frames } => self.place.offset = frames.get(),
            EventOwned::Discontinuity { lost: None, .. } => self.place.back = true,
            EventOwned::Stopped { .. } => self.stopped = true,
            _ => {}
        }
        let from = self.place.next;
        let to = from.saturating_add(missing(event));
        self.item(event, from, to)?;
        self.place.next = to;
        Ok(())
    }

    /// The item of `event` over the frames `from..to`.
    fn item(&mut self, event: &EventOwned, from: u64, to: u64) -> Result<(), RecordError> {
        let payload = event.to_ww_bytes_owned().map_err(RecordError::Encode)?;
        self.take.mark(Count::new(from), event);
        Ok(self.events.push(self.tick(from)?, self.tick(to)?, 0, &payload)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_is_placed_by_its_position() {
        let mut p = Place { offset: 960, ..Place::default() };
        assert_eq!(p.block(960), Found::Due);
        p.next = 960;
        assert_eq!(p.block(2_400), Found::Missing(480));
        assert_eq!(p.next, 1_440);
        p.next = 2_400;
        // the device restarts its count at 0 with no event
        assert_eq!(p.block(960), Found::Back);
        assert_eq!((p.next, p.ahead), (2_400, 2_400));
        p.next = 3_360;
        assert_eq!(p.block(1_920), Found::Due);
        p.back = true;
        assert_eq!(p.block(960), Found::Due);
    }
}
