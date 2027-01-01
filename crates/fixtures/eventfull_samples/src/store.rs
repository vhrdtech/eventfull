//! A store in a scratch folder holding sample runs, for what reads a whole store: the timeline widget, its tests.
//!
//! [SampleStore::new] writes one closed run, made current: bursty CAN frames, sparse errors with flags, and a phase
//! current as a series; [SampleStore::with_more_series] adds two series to draw over the phase (TRK-18);
//! [SampleStore::with_device_clock] an events track on a device clock without a map to the host's (TL-23);
//! [SampleStore::with_colour_hints] hints the CAN frames and the phase a colour family and key (TL-161). [SampleStore::live] starts a second run whose one events track grows while it is written; [SampleStore::rerun_phase] layers a rerun over part of the phase (CORE-116).

use std::sync::Arc;

use eventfull_core::{ColourFamily, ColourHint, RunId, TrackHints, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{
    Aborted, BytePlace, CloseAs, EventsWriter, LAYOUT_SPANS_MAX, Marks, SeriesChain, SpanKind, SpanOwner, Store, StoreOptions, StoreWriter,
};
use eventfull_time::{Clock, ClockOrigin, FloatSecs, MapSegment, Rate, Tick, TickSpan, Ticks};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::*;
use ww_tape::{Element, TrackDefOwned};

use crate::{SampleError, def, ns_clock, record};

/// Frames on the CAN track of [SampleStore::new].
pub const FRAMES: usize = 20_000;
/// Samples of the phase track, at 10 kHz: two seconds.
pub const PHASE_SAMPLES: usize = 20_000;
/// Where the phase track ends: 2 s.
pub const PHASE_END: Tick = Tick(2_000_000_000);
/// One item of the errors track every this many CAN frames.
pub const ERROR_EVERY: usize = 97;
/// Channels of the series [SampleStore::with_channel_series] adds.
pub const MANY_CHANNELS: usize = 8;
/// The ApiHash the errors track's item type names; no bundle with it is in the store.
const ERROR_BUNDLE: [u8; 8] = *b"samples1";

/// The item type of the errors track of [SampleStore::new], for a test to register a decoder under.
pub fn error_type() -> ww_tape::TypeRefOwned {
    ww_tape::TypeRefOwned {
        bundle: ERROR_BUNDLE.to_vec(),
        krate: ww_version::FullVersionOwned::new("samples".into(), ww_version::VersionOwned::new(1, 0, 0)),
        path: "can::Error".to_owned(),
        wire: Some(ww_version::WireVersion::new(1, 0)),
    }
}

/// The item type of the CAN frames of [SampleStore::with_packets] (`can1.frames`), for a host to register a decoder
/// under; no bundle with it is in the store.
pub fn frame_type() -> ww_tape::TypeRefOwned {
    ww_tape::TypeRefOwned { path: "can::Frame".to_owned(), ..error_type() }
}

/// The item type of `layout.piece` of [SampleStore::with_pieces], for a host to register a keyed decoder under
/// (TL-199); no bundle with it is in the store.
pub fn piece_type() -> ww_tape::TypeRefOwned {
    ww_tape::TypeRefOwned { path: "layout::Piece".to_owned(), ..error_type() }
}

/// Bursts of [SampleStore::with_bursts]: about a minute at 50 a second.
pub const BURSTS: usize = 3000;
/// The density exponent of the energies of [SampleStore::with_bursts].
pub const BURSTS_ALPHA: f64 = 1.8;

/// Items of each pieces' track of [SampleStore::with_pieces].
pub const PIECE_STORE_ITEMS: usize = 600;

/// A store in a scratch folder, deleted with it.
pub struct SampleStore {
    /// The store, shared with what reads it.
    pub store: Arc<Store>,
    /// The closed run.
    pub run: RunId,
    /// Its tracks: CAN frames, errors, phase current.
    pub tracks: [TrackId; 3],
    /// The series [Self::with_more_series] adds: torque, of the phase's value type, and speed, of another; the CAN frames
    /// [Self::with_packets] adds.
    pub more: Vec<TrackId>,
    /// The track [Self::with_device_clock] adds, on [DEVICE_CLOCK].
    pub device: Option<TrackId>,
    /// The tracks [Self::with_media_clock] adds, on [MEDIA_CLOCK]: the frames, then the sound's level.
    pub media: Option<[TrackId; 2]>,
    /// The edit tracks [Self::with_clips] adds, on the host clock, empty: a picture track, then a sound track.
    pub edit: Option<[TrackId; 2]>,
    /// The two runs [Self::with_callsites] adds after the closed run, in order.
    pub callsites: Option<[RunId; 2]>,
    /// The tracks [Self::with_hosts] adds: host A's steps, then host B's, each in a run on its host's clock.
    pub hosts: Option<[TrackId; 2]>,
    pub(crate) _dir: tempfile::TempDir,
}

/// A run being written, its one series track growing: i16 samples at 10 kHz from tick 0, or at the period
/// [SampleStore::live_series_every] gives.
pub struct LiveSeries {
    series: eventfull_store::SeriesWriter,
    writer: StoreWriter,
    clock: Clock,
    /// Its series track.
    pub track: TrackId,
    written: usize,
}

impl LiveSeries {
    /// Begins a run of `store` with record `r` and `options`, of one series track `label`, i16 at 10 kHz from tick
    /// `from`; nothing pushed yet.
    pub(crate) fn begin(
        store: &Store,
        (r, options): (&eventfull_core::RunRecordOwned, eventfull_store::RunOptions),
        label: &str,
        from: Tick,
    ) -> Result<Self, SampleError> {
        let clock = ns_clock()?;
        let mut writer = store.begin_run(r, options)?;
        let number = writer.add_clock(&clock)?;
        let period = Ratio64::new(100_000, 1).ok_or(SampleError::Empty)?;
        let d = crate::series::def(label, number, (1, Element::I16), period, Magnitude::pow10(-3))?;
        let series = writer.add_series_track(&d, from, None, SeriesChain::Own)?;
        Ok(Self { series, writer, clock, track: track_def_id(&d), written: 0 })
    }

    /// Pushes `n` more samples of the phase's triangle and seals them, so they are in the run's files.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn push(&mut self, n: usize) -> Result<(), SampleError> {
        let samples: Vec<i16> = (self.written..self.written + n).map(triangle).collect();
        self.series.push_samples(&samples)?;
        self.series.seal()?;
        self.written += n;
        Ok(())
    }

    /// The run being written.
    pub fn run(&self) -> RunId {
        self.writer.id()
    }

    /// Says the run is written up to tick `t`: its live edge ([eventfull_store::RunWriter::cover_to]).
    pub fn cover_to(&self, t: Tick) {
        self.writer.cover_to(&self.clock, t);
    }

    /// Pushes `n` more samples of the phase's triangle and leaves them open: readers in this process see them as the
    /// writer's open frames until a seal.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn push_open(&mut self, n: usize) -> Result<(), SampleError> {
        let samples: Vec<i16> = (self.written..self.written + n).map(triangle).collect();
        self.series.push_samples(&samples)?;
        self.written += n;
        Ok(())
    }

    /// Closes the run.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn close(self) -> Result<(), SampleError> {
        let Self { series, mut writer, .. } = self;
        drop(series);
        writer.close(CloseAs::Closed)?;
        Ok(())
    }
}

/// A run being written as a recorder writes one ([SampleStore::live_recording]).
///
/// A series track `{name}.level`, i16 at 10 kHz, and a state track `{name}.mode`, both from tick `from`, put over
/// every tick from `from` on.
pub struct LiveRecording {
    series: eventfull_store::SeriesWriter,
    states: EventsWriter,
    writer: StoreWriter,
    clock: Clock,
    /// Its series track.
    pub series_track: TrackId,
    /// Its state track.
    pub state_track: TrackId,
    written: usize,
    /// Where it starts.
    from: Tick,
    /// The put that shows it while it is written.
    put: eventfull_core::FactRef,
}

/// Ticks between two samples of a [LiveRecording]'s series: 10 kHz.
pub const RECORDING_PERIOD: Ticks = Ticks(100_000);

impl LiveRecording {
    /// Pushes `n` more samples of the phase's triangle and seals them.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn push(&mut self, n: usize) -> Result<(), SampleError> {
        let samples: Vec<i16> = (self.written..self.written + n).map(triangle).collect();
        self.series.push_samples(&samples)?;
        self.series.seal()?;
        self.written += n;
        Ok(())
    }

    /// Pushes state `payload` from tick `at` on and seals it.
    ///
    /// # Errors
    ///
    /// The store refused: `at` before the state before.
    pub fn state(&mut self, at: Tick, payload: &[u8]) -> Result<(), SampleError> {
        self.states.push(at, at, 0, payload)?;
        self.states.seal()?;
        Ok(())
    }

    /// The run being written.
    pub fn run(&self) -> RunId {
        self.writer.id()
    }

    /// Says the run is written up to tick `t`: its live edge ([eventfull_store::RunWriter::cover_to]).
    pub fn cover_to(&self, t: Tick) {
        self.writer.cover_to(&self.clock, t);
    }

    /// Stops the run: closes it, its put left over every tick from its start on, as a recorder leaves it.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn close(self) -> Result<(), SampleError> {
        let Self { series, states, mut writer, .. } = self;
        drop(series);
        drop(states);
        writer.close(CloseAs::Closed)?;
        Ok(())
    }
}

impl SampleStore {
    /// Stops `rec` at tick `at`, as a recorder told to stop does: its tracks put over the ticks from its start to `at`,
    /// excluded, whatever they hold by then, the put that showed them while they were written withdrawn, its run closed.
    ///
    /// # Errors
    ///
    /// `at` before its start, or the store refused.
    pub fn stop_recording(&self, rec: LiveRecording, at: Tick) -> Result<(), SampleError> {
        let tracks = [rec.series_track, rec.state_track];
        let span = eventfull_time::TickSpan::new(rec.from, at).ok_or(SampleError::Empty)?;
        let recorded = eventfull_core::ClockSpan { clock: crate::HOST, span };
        self.store.put(rec.run(), &tracks, Some(recorded), Aborted::Refuse)?;
        self.store.withdraw(rec.put, &tracks)?;
        rec.close()
    }
}

impl SampleStore {
    /// Starts a run as a recorder does ([LiveRecording]): its tracks `{name}.level` and `{name}.mode` from tick
    /// `from`, put over every tick from `from` on while it is written and after it stops. Pushes nothing yet.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn live_recording(&self, name: &str, from: i64) -> Result<LiveRecording, SampleError> {
        let clock = ns_clock()?;
        let mut r = record();
        r.producer.git_sha = format!("{name} recording from {from}");
        let mut writer = self.store.begin_run(&r, eventfull_store::RunOptions::deterministic())?;
        let number = writer.add_clock(&clock)?;
        let period = Ratio64::new(RECORDING_PERIOD.0.unsigned_abs(), 1).ok_or(SampleError::Empty)?;
        let level = crate::series::def(&format!("{name}.level"), number, (1, Element::I16), period, Magnitude::pow10(-3))?;
        let mode = numbered(
            ww_tape::TrackDefOwned {
                repeat: ww_tape::TrackRepeat::STATE,
                items: ww_tape::ItemsOwned::RawBytes,
                kind: ww_tape::TrackKindOwned::Events(ww_tape::EventsDef::INSTANTS),
                ..def(&format!("{name}.mode"), number)
            },
            2,
        );
        let series = writer.add_series_track(&level, Tick(from), None, SeriesChain::Own)?;
        let states = writer.add_events_track(&mode)?;
        let (series_track, state_track) = (track_def_id(&level), track_def_id(&mode));
        let span = eventfull_time::TickSpan::new(Tick(from), Tick(i64::MAX)).ok_or(SampleError::Empty)?;
        let clock_span = eventfull_core::ClockSpan { clock: crate::HOST, span };
        let put = self.store.put(writer.id(), &[series_track, state_track], Some(clock_span), Aborted::Refuse)?;
        Ok(LiveRecording {
            series,
            states,
            writer,
            clock,
            series_track,
            state_track,
            written: 0,
            from: Tick(from),
            put,
        })
    }
}

impl SampleStore {
    /// Writes a closed run as a recorder leaves one ([LiveRecording]): a series track `label` of `values`, bits of
    /// `channels` channels, the first at tick `from` and one every `period`, put over every tick from `from` on.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn bits_recording(
        &self,
        label: &str,
        (from, period): (Tick, Ticks),
        channels: usize,
        values: &[bool],
    ) -> Result<TrackId, SampleError> {
        let mut r = record();
        r.producer.git_sha = format!("{label} bits from {}", from.0);
        let mut writer = self.store.begin_run(&r, eventfull_store::RunOptions::deterministic())?;
        let number = writer.add_clock(&ns_clock()?)?;
        let period = Ratio64::new(period.0.unsigned_abs(), 1).ok_or(SampleError::Empty)?;
        let d = crate::series::def(label, number, (channels, Element::Bool), period, Magnitude::ONE)?;
        let mut series = writer.add_series_track(&d, from, None, SeriesChain::Own)?;
        let track = track_def_id(&d);
        let span = eventfull_time::TickSpan::new(from, Tick(i64::MAX)).ok_or(SampleError::Empty)?;
        let clock_span = eventfull_core::ClockSpan { clock: crate::HOST, span };
        self.store.put(writer.id(), &[track], Some(clock_span), Aborted::Refuse)?;
        series.push_samples(values)?;
        series.seal()?;
        drop(series);
        writer.close(CloseAs::Closed)?;
        Ok(track)
    }
}

/// What a sample store holds besides its three tracks.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Extras {
    /// The frames and errors stop where the phase does, [PHASE_END].
    pub(crate) short: bool,
    /// Torque and speed series.
    pub(crate) more_series: bool,
    /// An events track on a device clock.
    pub(crate) device_clock: bool,
    /// CAN frames as `can::item` writes them, typed.
    pub(crate) packets: bool,
    /// A video stream's packet track and keys track.
    pub(crate) video: bool,
    /// A series of [MANY_CHANNELS] channels.
    pub(crate) channel_series: bool,
    /// A stereo microphone's two channels, each a wave of its own.
    pub(crate) stereo: bool,
    /// A wave whose amplitude grows over the run.
    pub(crate) swell: bool,
    /// Three channels of sound, one at an offset.
    pub(crate) offset: bool,
    /// Colour hints on the CAN frames and the phase.
    pub(crate) colour_hints: bool,
    /// Where the CAN frames come from, [FRAMES_ORIGIN].
    pub(crate) origin: bool,
    /// A camera's frames and sound level on a media clock, mapped to the host's.
    pub(crate) media_clock: bool,
    /// Two empty edit tracks of clips on the host clock.
    pub(crate) edit: bool,
    /// Overlapping spans of the pieces of a screen, typed and untyped.
    pub(crate) pieces: bool,
    /// Two more runs of marks naming callsites by ids each run defines.
    pub(crate) callsites: bool,
    /// Two more runs, each on a host's clock mapped to the host clock.
    pub(crate) hosts: bool,
    /// A microphone's spectrogram as a grid track.
    pub(crate) spectrogram: bool,
    /// A grid track without a time step and a note on why.
    pub(crate) noted_grid: bool,
    /// A microphone's bursts, typed.
    pub(crate) bursts: bool,
    /// A state, spans and a series with a gap (`crate::kinds`).
    pub(crate) kinds: bool,
    /// The store marks none of its work.
    pub(crate) unmarked: bool,
    /// The store has no room to sort late items in.
    pub(crate) no_late_room: bool,
}

impl Extras {
    /// The options of the store.
    fn store_options(&self) -> StoreOptions {
        let mut options = StoreOptions::deterministic();
        if self.unmarked {
            options.project.marks = Marks::Off;
        }
        if self.no_late_room {
            options.late_index_bytes_max = 0;
        }
        options
    }

    /// The options of the run, with the definitions of a spectrogram's units where it has one.
    fn run_options(&self) -> eventfull_store::RunOptions {
        let mut options = eventfull_store::RunOptions::deterministic();
        if self.spectrogram || self.noted_grid {
            eventfull_spectrogram::carry_units(&mut options);
        }
        options
    }
}

/// What the producer of `frames` and `phase` says of them on `w` beside their items, as `extras` asks: their colour
/// hints, where the frames come from.
fn producer_says(w: &StoreWriter, extras: &Extras, frames: &TrackDefOwned, phase: &TrackDefOwned) -> Result<(), SampleError> {
    if extras.colour_hints {
        w.hint(track_def_id(frames), TrackHints::default().with_colour(FRAMES_COLOUR))?;
        w.hint(track_def_id(phase), TrackHints::default().with_colour(PHASE_COLOUR))?;
    }
    if extras.origin {
        let rows: Vec<(String, String)> = FRAMES_ORIGIN.iter().map(|(n, v)| ((*n).to_owned(), (*v).to_owned())).collect();
        w.origin(track_def_id(frames), &rows)?;
    }
    Ok(())
}

/// The colour hint of the phase in [SampleStore::with_colour_hints].
pub const PHASE_COLOUR: ColourHint = ColourHint::named(ColourFamily::Motion, "phase");
/// The colour hint of the CAN frames in [SampleStore::with_colour_hints].
pub const FRAMES_COLOUR: ColourHint = ColourHint::named(ColourFamily::Sensors, "can0");
/// Where the CAN frames of [SampleStore::with_origin] come from, name and value (CORE-200).
pub const FRAMES_ORIGIN: [(&str, &str); 2] = [("serial", "0042"), ("firmware", "can-bridge 0.5.0")];

/// Frames of `src.video` of [SampleStore::with_video]: ten seconds at 30 a second.
pub const VIDEO_FRAMES: u64 = 300;

/// How far `can1.frames` of [SampleStore::with_packets] reaches: two seconds.
pub const PACKETS_SPAN: Ticks = Ticks(2_000_000_000);

/// The device clock of [SampleStore::with_device_clock]: 1 MHz, no map to the host's.
pub const DEVICE_CLOCK: eventfull_time::ClockKey = eventfull_time::ClockKey(0xDE70);
/// The first item's tick on it: 7 s after its boot.
pub const DEVICE_FIRST_TICK: i64 = 7_000_000;
/// Items on it.
pub const DEVICE_ITEMS: i64 = 200;
/// Ticks between two items: 10 ms.
pub const DEVICE_STEP_TICKS: i64 = 10_000;

/// The camera's media clock of [SampleStore::with_media_clock]: 1 GHz from the media's start, mapped to the host's.
pub const MEDIA_CLOCK: eventfull_time::ClockKey = eventfull_time::ClockKey(0x3ED1A);
/// The host tick of the media's start.
pub const MEDIA_AT: Tick = Tick(250_000_000);
/// Host ticks a media tick, as a ratio: the media clock runs 0.1 % slow against the host's.
pub const MEDIA_SLOPE: (u64, u64) = (1_001, 1_000);
/// A frame's span on the media clock: 25 frames a second.
pub const MEDIA_FRAME: Ticks = Ticks(40_000_000);
/// Frames on it: 1.6 s.
pub const MEDIA_FRAMES: i64 = 40;
/// Samples of the sound's level on it, one a millisecond: 1.6 s.
pub const MEDIA_LEVEL_SAMPLES: usize = 1_600;

/// A span of [LiveSample::push_frames]: a frame of a 60 frames a second video.
pub const LIVE_FRAME: Ticks = Ticks(16_666_666);
/// Of so many spans of [LiveSample::push_frames] the last one runs into the next.
pub const LIVE_LONG_EVERY: i64 = 2_500;
/// How far it runs into it.
pub const LIVE_LONG_BY: Ticks = Ticks(1_000_000);

/// A run being written, its one events track growing.
pub struct LiveSample {
    events: EventsWriter,
    writer: StoreWriter,
    clock: Clock,
    /// Its events track.
    pub track: TrackId,
    next: i64,
}

impl SampleStore {
    /// The project file: a sample store is a file in its scratch folder.
    ///
    /// # Panics
    ///
    /// Never: a sample store is opened from a file.
    pub fn project_path(&self) -> &std::path::Path {
        self.store.path().expect("a sample store is a project file")
    }

    /// The store with its closed run made current, written from `seed`.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn new(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras::default(), None)
    }

    /// [Self::new] in a store that marks none of its work ([Marks::Off]).
    ///
    /// # Errors
    ///
    /// As [Self::new].
    pub fn unmarked(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { unmarked: true, ..Extras::default() }, None)
    }

    /// [Self::new] with the frames and errors stopped at [PHASE_END], where the phase does: a run that ends within a
    /// window of a few seconds.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn short(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { short: true, ..Extras::default() }, None)
    }

    /// [Self::new] in a folder in `scratch`, deleted with the store.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn new_in(scratch: &std::path::Path, seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras::default(), Some(scratch))
    }

    /// [Self::new] with two more series in the run: `motor.torque`, i16 samples as the phase's, and `motor.speed`, i32.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_more_series(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { more_series: true, ..Extras::default() }, None)
    }

    /// [Self::new] with `motor.currents` in [Self::more]: a series of [MANY_CHANNELS] `i16` channels, each the phase's
    /// triangle.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_channel_series(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { channel_series: true, ..Extras::default() }, None)
    }

    /// [Self::with_channel_series] with `mic0.stereo` in [Self::more] after `motor.currents`: two `i16` channels, the
    /// phase's triangle and its inverse at half its size.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_stereo(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { channel_series: true, stereo: true, ..Extras::default() }, None)
    }

    /// [Self::new] with `load.current` in [Self::more]: a 50 Hz triangle about 0.2 whose amplitude grows from 0.05 to 1
    /// over the run, so each window of it holds another range (TL-308).
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_swell(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { swell: true, ..Extras::default() }, None)
    }

    /// [Self::with_swell] with `mic1.capsules` after it in [Self::more]: three channels of quiet sound, i16 at 1/32768
    /// and no unit, two swinging about 0 and the second about 0.0068, a constant offset (TL-308).
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_offset_channel(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { swell: true, offset: true, ..Extras::default() }, None)
    }

    /// [Self::new] with `can1.frames`: the first [PACKETS_SPAN] of frame v02's CAN frames
    /// (`eventfull_datagen::can::packets`) as `can::item` writes them, its items of type [frame_type], last in
    /// [Self::more].
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_packets(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { packets: true, ..Extras::default() }, None)
    }

    /// [Self::new] with a video stream's tracks in [Self::more]: `src.video`, [VIDEO_FRAMES] packets with B-frames in
    /// decode order (`media::video_packets`), and `src.video.keys`, a key at each IDR picture's
    /// presentation tick (TL-142).
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_video(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { video: true, ..Extras::default() }, None)
    }

    /// [Self::new] with `mic0`'s spectrogram in [Self::more]: [SPECTROGRAM](crate::grid::SPECTROGRAM) of a chirp
    /// over noise as a grid track of a frequency axis ([crate::grid]), from tick 0 of the host clock (TL-223).
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_spectrogram(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { spectrogram: true, ..Extras::default() }, None)
    }

    /// [Self::new] with `mic0`'s grid track in [Self::more] without a time step, and the note
    /// [NOTED_TEXT](crate::grid::NOTED_TEXT) over [noted_span](crate::grid::noted_span) of the host clock: the
    /// spectrogram of a sound shorter than one frame.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_noted_grid(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { noted_grid: true, ..Extras::default() }, None)
    }

    /// [Self::new] with `mic0.bursts` last in [Self::more]: [BURSTS] bursts of `eventfull_core`'s `Burst` type, energies
    /// of density exponent [BURSTS_ALPHA] (`crate::bursts`; AX-2).
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_bursts(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { bursts: true, ..Extras::default() }, None)
    }

    /// [Self::new] in a store without room to sort late items in: a lane of a track with some says that it leaves them out.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn without_late_room(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { no_late_room: true, ..Extras::default() }, None)
    }

    /// [Self::with_video] in a folder in `scratch`, deleted with the store.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_video_in(scratch: &std::path::Path, seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { video: true, ..Extras::default() }, Some(scratch))
    }

    /// [Self::new] with `dev0.events`: [DEVICE_ITEMS] items [DEVICE_STEP_TICKS] apart from tick [DEVICE_FIRST_TICK] of
    /// [DEVICE_CLOCK], a 1 MHz clock with no map to the host's.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_device_clock(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { device_clock: true, ..Extras::default() }, None)
    }

    /// [Self::new] with a camera on [MEDIA_CLOCK], mapped to the host's by a map track (TL-23, TL-38): `cam0.frames`,
    /// [MEDIA_FRAMES] items a frame long from the media's start, and `cam0.level`, a 1 kHz series of its sound's level.
    /// Media tick `t` lands on host tick [MEDIA_AT] plus `t` times [MEDIA_SLOPE].
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_media_clock(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { media_clock: true, ..Extras::default() }, None)
    }

    /// [Self::with_media_clock] with two edit tracks on the host clock (TL-163): `edit.picture` and `edit.sound`, whose
    /// items are clips, none written; a host places its clips on them as user items.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_clips(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { media_clock: true, edit: true, ..Extras::default() }, None)
    }

    /// [Self::new] with colour hints (TL-161): the phase [PHASE_COLOUR], the CAN frames [FRAMES_COLOUR]; the errors
    /// track has none.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_colour_hints(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { colour_hints: true, ..Extras::default() }, None)
    }

    /// [Self::new] with where the CAN frames come from, [FRAMES_ORIGIN] (CORE-200); the others say nothing of it.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_origin(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { origin: true, ..Extras::default() }, None)
    }

    /// [Self::new] with two tracks of [PIECE_STORE_ITEMS] overlapping spans of `crate::pieces`, last in [Self::more]
    /// (TL-199): `layout.piece`, its items of type [piece_type], then `layout.span`, the same items untyped.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_pieces(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { pieces: true, ..Extras::default() }, None)
    }

    /// [Self::new] and two more runs of `crate::callsites`, each naming callsite ids 1 and 2 its own way (TL-90).
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_callsites(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { callsites: true, ..Extras::default() }, None)
    }

    /// [Self::new] and two more runs of `crate::hosts`, one job's steps on two hosts' clocks, each mapped to the
    /// host clock (CORE-28).
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_hosts(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, Extras { hosts: true, ..Extras::default() }, None)
    }

    pub(crate) fn build(seed: u64, extras: Extras, scratch: Option<&std::path::Path>) -> Result<Self, SampleError> {
        let dir = match scratch {
            Some(root) => tempfile::tempdir_in(root)?,
            None => tempfile::tempdir()?,
        };
        let store = Store::open(&dir.path().join(crate::cache::PROJECT_FILE), extras.store_options())?;
        let clock = ns_clock()?;
        let mut w = store.begin_run(&record(), extras.run_options())?;
        let number = w.add_clock(&clock)?;
        let frames = numbered(def("can0.frames", number), 1);
        let mut errors = numbered(def("can0.errors", number), 2);
        if let ww_tape::ItemsOwned::WireWeaver { item, .. } = &mut errors.items {
            *item = Some(error_type());
        }
        let phase = numbered(
            crate::series::def(
                "motor.phase",
                number,
                (1, Element::I16),
                Ratio64::new(100_000, 1).ok_or(SampleError::Empty)?,
                Magnitude::pow10(-3),
            )?,
            3,
        );
        producer_says(&w, &extras, &frames, &phase)?;
        let mut h = w.add_events_track(&frames)?;
        let mut e = w.add_events_track(&errors)?;
        let load = eventfull_datagen::bursty(FRAMES, seed);
        for (i, s) in load.starts.iter().enumerate().take_while(|(_, s)| !extras.short || **s < PHASE_END.0) {
            let at = Tick(*s);
            h.push(at, at, 0, &[(i % 251) as u8])?;
            if i % ERROR_EVERY == 0 {
                e.push(at, at, 1, b"crc")?;
            }
        }
        let mut s = w.add_series_track(&phase, Tick(0), None, SeriesChain::Own)?;
        let samples: Vec<i16> = (0..PHASE_SAMPLES).map(triangle).collect();
        s.push_samples(&samples)?;
        drop((h, e, s));
        let mut more_tracks = Vec::new();
        let device = if extras.device_clock {
            let dev = crate::clock(DEVICE_CLOCK, Magnitude::pow10(6), "dev0")?;
            let dev_number = w.add_clock(&dev)?;
            let d = numbered(def("dev0.events", dev_number), 6);
            let mut t = w.add_events_track(&d)?;
            for i in 0..DEVICE_ITEMS {
                let at = Tick(DEVICE_FIRST_TICK + i * DEVICE_STEP_TICKS);
                t.push(at, at, 0, b"dev")?;
            }
            drop(t);
            Some(track_def_id(&d))
        } else {
            None
        };
        if extras.more_series {
            let period = Ratio64::new(100_000, 1).ok_or(SampleError::Empty)?;
            let torque = numbered(crate::series::def("motor.torque", number, (1, Element::I16), period, Magnitude::pow10(-3))?, 4);
            let speed = numbered(crate::series::def("motor.speed", number, (1, Element::I32), period, Magnitude::pow10(-3))?, 5);
            let mut t = w.add_series_track(&torque, Tick(0), None, SeriesChain::Own)?;
            let half: Vec<i16> = (0..PHASE_SAMPLES).map(|i| triangle(i) / 2).collect();
            t.push_samples(&half)?;
            let mut v = w.add_series_track(&speed, Tick(0), None, SeriesChain::Own)?;
            let fast: Vec<i32> = (0..PHASE_SAMPLES).map(|i| i32::from(triangle(i)) * 50).collect();
            v.push_samples(&fast)?;
            drop((t, v));
            more_tracks = vec![track_def_id(&torque), track_def_id(&speed)];
        }
        more_tracks.extend(extras.channel_series.then(|| channel_series(&mut w, number)).transpose()?);
        more_tracks.extend(extras.stereo.then(|| stereo_series(&mut w, number)).transpose()?);
        more_tracks.extend(extras.swell.then(|| swell_series(&mut w, number)).transpose()?);
        more_tracks.extend(extras.offset.then(|| offset_series(&mut w, number)).transpose()?);
        more_tracks.extend(extras.packets.then(|| packets_track(&mut w, number, seed)).transpose()?);
        if extras.video {
            let packets = crate::media::packets_def("src.video", number, 8);
            let keys = crate::media::keys_def("src.video.keys", number, 9);
            let mut p = w.add_events_track(&packets)?;
            let mut k = w.add_events_track(&keys)?;
            for (item, v) in crate::media::video_packets(VIDEO_FRAMES)?.iter().enumerate() {
                let end = Tick(v.start.0 + crate::media::VIDEO_FRAME.0);
                p.push(v.start, end, 0, &v.payload)?;
                if v.frame_type == eventfull_core::FrameType::Idr {
                    k.push(v.shown, v.shown, 0, &crate::media::key_payload(w.id(), item as u64, v.frame_type)?)?;
                }
            }
            drop((p, k));
            more_tracks.extend([track_def_id(&packets), track_def_id(&keys)]);
        }
        if extras.pieces {
            more_tracks.extend(pieces_tracks(&mut w, number, seed)?);
        }
        if extras.spectrogram {
            let mic = numbered(crate::grid::def("mic0", number), 20);
            more_tracks.push(crate::grid::write_spectrogram(&mut w, &mic, seed, Tick(0))?);
        }
        if extras.noted_grid {
            let mic = numbered(crate::grid::def("mic0", number), 20);
            more_tracks.push(crate::grid::write_noted(&mut w, &mic)?);
        }
        more_tracks.extend(extras.bursts.then(|| bursts_track(&mut w, number, seed)).transpose()?);
        if extras.kinds {
            more_tracks.extend(crate::kinds::write(&mut w, number)?);
        }
        let media = extras.media_clock.then(|| media_tracks(&mut w, &clock)).transpose()?;
        let edit = extras.edit.then(|| edit_tracks(&mut w, number)).transpose()?;
        let run = w.id();
        w.close(CloseAs::Closed)?;
        store.set_current(run)?;
        let callsites = extras.callsites.then(|| crate::callsites::write_runs(&store)).transpose()?;
        let hosts = extras.hosts.then(|| crate::hosts::write_runs(&store)).transpose()?;
        let tracks = [track_def_id(&frames), track_def_id(&errors), track_def_id(&phase)];
        Ok(Self {
            store: Arc::new(store),
            run,
            tracks,
            more: more_tracks,
            device,
            media,
            edit,
            callsites,
            hosts,
            _dir: dir,
        })
    }

    /// Starts a run of one events track `label` and pushes nothing yet.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn live(&self, label: &str) -> Result<LiveSample, SampleError> {
        self.live_of(label, None)
    }

    /// [Self::live] with items of [frame_type], CAN frames as typed packets.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn live_packets(&self, label: &str) -> Result<LiveSample, SampleError> {
        self.live_of(label, Some(frame_type()))
    }

    fn live_of(&self, label: &str, ty: Option<ww_tape::TypeRefOwned>) -> Result<LiveSample, SampleError> {
        let clock = ns_clock()?;
        let mut r = record();
        r.producer.git_sha = label.to_owned();
        let mut writer = self.store.begin_run(&r, eventfull_store::RunOptions::deterministic())?;
        let number = writer.add_clock(&clock)?;
        let mut d = def(label, number);
        if let ww_tape::ItemsOwned::WireWeaver { item, .. } = &mut d.items {
            *item = ty;
        }
        let events = writer.add_events_track(&d)?;
        Ok(LiveSample { events, writer, clock, track: track_def_id(&d), next: 0 })
    }

    /// Starts a run of one events track `label`, its items from tick `from` on, and puts it over every tick from
    /// `from` on while it is written, as a recorder does with the run it writes. Pushes nothing yet.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn live_put(&self, label: &str, from: i64) -> Result<LiveSample, SampleError> {
        self.live_put_over(label, (from, i64::MAX))
    }

    /// Starts a run of one events track `label`, its items from tick `start` on, and puts it over `start` to `end`
    /// while it is written, as a producer's run over a closed input is shown over the input's span. Pushes nothing
    /// yet.
    ///
    /// # Errors
    ///
    /// A span that ends before it starts, or the store refused.
    pub fn live_put_over(&self, label: &str, (start, end): (i64, i64)) -> Result<LiveSample, SampleError> {
        let mut live = self.live(label)?;
        live.next = start;
        let span = eventfull_time::TickSpan::new(Tick(start), Tick(end)).ok_or(SampleError::Empty)?;
        let clock_span = eventfull_core::ClockSpan { clock: crate::HOST, span };
        self.store.put(live.run(), &[live.track], Some(clock_span), Aborted::Refuse)?;
        Ok(live)
    }
}

impl SampleStore {
    /// Starts a run of one series track `label`, i16 at 10 kHz in `chain`, and pushes nothing yet.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn live_series(&self, label: &str, chain: SeriesChain) -> Result<LiveSeries, SampleError> {
        self.live_series_every(label, chain, Ticks(100_000))
    }

    /// Starts a run of one series track `label`, i16 every `period` ticks of the 1 ns clock in `chain`, and pushes
    /// nothing yet.
    ///
    /// # Errors
    ///
    /// The store refused, or `period` is not positive.
    pub fn live_series_every(&self, label: &str, chain: SeriesChain, period: Ticks) -> Result<LiveSeries, SampleError> {
        let period = u64::try_from(period.0).ok().and_then(|p| Ratio64::new(p, 1)).ok_or(SampleError::Empty)?;
        let clock = ns_clock()?;
        let mut r = record();
        r.producer.git_sha = label.to_owned();
        let mut writer = self.store.begin_run(&r, eventfull_store::RunOptions::deterministic())?;
        let number = writer.add_clock(&clock)?;
        let d = crate::series::def(label, number, (1, Element::I16), period, Magnitude::pow10(-3))?;
        let series = writer.add_series_track(&d, Tick(0), None, chain)?;
        Ok(LiveSeries { series, writer, clock, track: track_def_id(&d), written: 0 })
    }

    /// Writes a rerun of the phase track's samples `first..first + n` as a closed run of its own, each the phase's
    /// plus [RERUN_OFFSET], and puts it over the first run across the ticks of its samples.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn rerun_phase(&self, first: u32, n: u32) -> Result<RunId, SampleError> {
        let clock = ns_clock()?;
        let mut r = record();
        r.producer.git_sha = "rerun".to_owned();
        let mut w = self.store.begin_run(&r, eventfull_store::RunOptions::deterministic())?;
        let number = w.add_clock(&clock)?;
        let period = Ratio64::new(100_000, 1).ok_or(SampleError::Empty)?;
        let phase = numbered(crate::series::def("motor.phase", number, (1, Element::I16), period, Magnitude::pow10(-3))?, 3);
        let start = i64::from(first) * 100_000;
        let mut s = w.add_series_track(&phase, Tick(start), None, SeriesChain::Own)?;
        let samples: Vec<i16> = (first..first.saturating_add(n))
            .map(|i| triangle(i as usize).saturating_add(RERUN_OFFSET))
            .collect();
        s.push_samples(&samples)?;
        drop(s);
        let run = w.id();
        w.close(CloseAs::Closed)?;
        let end = i64::from(first.saturating_add(n)) * 100_000;
        let span = eventfull_time::TickSpan::new(Tick(start), Tick(end)).ok_or(SampleError::Empty)?;
        let range = eventfull_core::ClockSpan { clock: crate::HOST, span };
        self.store.put(run, &[track_def_id(&phase)], Some(range), Aborted::Refuse)?;
        Ok(run)
    }
}

impl SampleStore {
    /// Writes a rerun of the CAN frames as a closed run of its own and puts it over the first run's frames:
    /// across `span`, a patch beside it, both shown; with none, unranged, hiding the first run entirely (TRK-23).
    /// `starts` are the first run's, from the same seed; with `span`, only those inside it are written.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn rerun_frames(&self, starts: &[i64], span: Option<eventfull_time::TickSpan>) -> Result<RunId, SampleError> {
        let mut r = record();
        r.producer.git_sha = "rerun-frames".to_owned();
        let mut w = self.store.begin_run(&r, eventfull_store::RunOptions::deterministic())?;
        let number = w.add_clock(&ns_clock()?)?;
        let frames = numbered(def("can0.frames", number), 1);
        let mut h = w.add_events_track(&frames)?;
        let in_span = |s: &&i64| span.is_none_or(|span| (span.start().0..span.end().0).contains(*s));
        for &s in starts.iter().filter(in_span) {
            h.push(Tick(s), Tick(s), 0, b"r")?;
        }
        drop(h);
        let run = w.id();
        w.close(CloseAs::Closed)?;
        let range = span.map(|span| eventfull_core::ClockSpan { clock: crate::HOST, span });
        self.store.put(run, &[track_def_id(&frames)], range, Aborted::Refuse)?;
        Ok(run)
    }
}

impl SampleStore {
    /// Writes events track `label` as `chunks` closed runs, a run per chunk of [CHUNK] from tick 0, the way a pass
    /// writes a broadcast a chunk at a time: `per_chunk` instants spread evenly over each chunk, the first at its
    /// start. Each run is put over its chunk's ticks.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn chunk_events(&self, label: &str, chunks: u32, per_chunk: u32) -> Result<TrackId, SampleError> {
        let step = CHUNK.0 / i64::from(per_chunk.max(1));
        let mut track = None;
        for k in 0..chunks {
            let start = i64::from(k) * CHUNK.0;
            let (mut w, number) = self.chunk_run(label, k)?;
            let d = def(label, number);
            let mut e = w.add_events_track(&d)?;
            for i in 0..per_chunk {
                let at = Tick(start + i64::from(i) * step);
                e.push(at, at, 0, b"chunk")?;
            }
            drop(e);
            track = Some(self.put_chunk(w, &d, start)?);
        }
        track.ok_or(SampleError::Empty)
    }

    /// Writes events track `label` as two closed runs, answering the track and the file's run (TL-263): [PLACED_ITEMS] instants [PLACED_STEP] apart from host
    /// tick 0, put over them, and as many on [FILE_CLOCK](crate::FILE_CLOCK) from its tick 0, put whole: a file's own
    /// clock that a manual map places at host tick [PLACED_AT], two host ticks a file tick. Where `hidden`, a run
    /// holding no item is put whole between the two: it hides the file's run, which then shows to a peek alone (TRK-23).
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn placed_events(&self, label: &str, hidden: bool) -> Result<(TrackId, RunId), SampleError> {
        crate::place_file(&self.store, PLACED_AT, Ratio64::new(2, 1).ok_or(SampleError::Empty)?)?;
        // a put without a range hides the layers below it: the file's run goes first
        let mut r = record();
        r.producer.git_sha = format!("{label} file");
        let mut w = self.store.begin_run(&r, eventfull_store::RunOptions::deterministic())?;
        let number = w.add_clock(&crate::file_clock()?)?;
        let d = def(label, number);
        push_steps(&mut w.add_events_track(&d)?)?;
        let file = w.id();
        w.close(CloseAs::Closed)?;
        self.store.put(file, &[track_def_id(&d)], None, Aborted::Refuse)?;
        if hidden {
            let (mut w, number) = self.chunk_run(label, 1)?;
            let d = def(label, number);
            drop(w.add_events_track(&d)?);
            let run = w.id();
            w.close(CloseAs::Closed)?;
            self.store.put(run, &[track_def_id(&d)], None, Aborted::Refuse)?;
        }
        let (mut w, number) = self.chunk_run(label, 0)?;
        let d = def(label, number);
        push_steps(&mut w.add_events_track(&d)?)?;
        Ok((self.put_over(w, &d, (0, PLACED_ITEMS * PLACED_STEP.0))?, file))
    }

    /// Writes series track `label`, i16 every [PLACED_PERIOD] of its clock, as two closed runs (TL-263): one on the
    /// host's clock over its first [CHUNK], put over it, and one of half as many samples on a file's clock, put whole
    /// and placed as [Self::placed_events] places its run: from host tick [PLACED_AT], over a [CHUNK] of the host's.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn placed_series(&self, label: &str) -> Result<TrackId, SampleError> {
        const PER_CHUNK: usize = (CHUNK.0 / PLACED_PERIOD.0) as usize;
        crate::place_file(&self.store, PLACED_AT, Ratio64::new(2, 1).ok_or(SampleError::Empty)?)?;
        let period = Ratio64::new(PLACED_PERIOD.0.unsigned_abs(), 1).ok_or(SampleError::Empty)?;
        let shape = (1, Element::I16);
        // a put without a range hides the layers below it: the file's run goes first
        let mut r = record();
        r.producer.git_sha = format!("{label} file");
        let mut w = self.store.begin_run(&r, eventfull_store::RunOptions::deterministic())?;
        let number = w.add_clock(&crate::file_clock()?)?;
        let d = crate::series::def(label, number, shape, period, Magnitude::pow10(-3))?;
        let mut s = w.add_series_track(&d, Tick(0), None, SeriesChain::Own)?;
        s.push_samples(&(0..PER_CHUNK / 2).map(triangle).collect::<Vec<i16>>())?;
        drop(s);
        let file = w.id();
        w.close(CloseAs::Closed)?;
        self.store.put(file, &[track_def_id(&d)], None, Aborted::Refuse)?;
        let (mut w, number) = self.chunk_run(label, 0)?;
        let d = crate::series::def(label, number, shape, period, Magnitude::pow10(-3))?;
        let mut s = w.add_series_track(&d, Tick(0), None, SeriesChain::Own)?;
        s.push_samples(&(0..PER_CHUNK).map(triangle).collect::<Vec<i16>>())?;
        drop(s);
        self.put_chunk(w, &d, 0)
    }

    /// Writes series track `label`, i16 at 10 kHz, as `chunks` closed runs, a run per chunk of [CHUNK] from tick 0,
    /// each holding its chunk's samples of the phase's triangle: one line over the chunks. Each run is put over its
    /// chunk's ticks.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn chunk_series(&self, label: &str, chunks: u32) -> Result<TrackId, SampleError> {
        const PERIOD: Ticks = Ticks(100_000);
        const PER_CHUNK: usize = (CHUNK.0 / PERIOD.0) as usize;
        let per_chunk = PER_CHUNK;
        let mut track = None;
        for k in 0..chunks {
            let start = i64::from(k) * CHUNK.0;
            let (mut w, number) = self.chunk_run(label, k)?;
            let period = Ratio64::new(PERIOD.0.unsigned_abs(), 1).ok_or(SampleError::Empty)?;
            let d = crate::series::def(label, number, (1, Element::I16), period, Magnitude::pow10(-3))?;
            let mut s = w.add_series_track(&d, Tick(start), None, SeriesChain::Own)?;
            let first = k as usize * per_chunk;
            let samples: Vec<i16> = (first..first + per_chunk).map(triangle).collect();
            s.push_samples(&samples)?;
            drop(s);
            track = Some(self.put_chunk(w, &d, start)?);
        }
        track.ok_or(SampleError::Empty)
    }

    /// Writes series track `label` as one closed run of stretches with gaps between them: for each `(start, n)`, `n`
    /// samples every `period` from tick `start`. The run is put over its ticks, first sample to last.
    ///
    /// # Errors
    ///
    /// No stretch, or the store refused: one starting within a period of the one before.
    pub fn gapped_series(&self, label: &str, period: Ticks, stretches: &[(i64, usize)]) -> Result<TrackId, SampleError> {
        let (Some(&(first, _)), Some(&(last, n))) = (stretches.first(), stretches.last()) else {
            return Err(SampleError::Empty);
        };
        let (mut w, number) = self.chunk_run(label, 0)?;
        let ratio = u64::try_from(period.0).ok().and_then(|p| Ratio64::new(p, 1)).ok_or(SampleError::Empty)?;
        let d = crate::series::def(label, number, (1, Element::I16), ratio, Magnitude::pow10(-3))?;
        let mut s = w.add_series_track(&d, Tick(first), None, SeriesChain::Own)?;
        for &(start, n) in stretches {
            s.gap(Tick(start))?;
            let samples: Vec<i16> = (0..n).map(triangle).collect();
            s.push_samples(&samples)?;
        }
        drop(s);
        let run = w.id();
        w.close(CloseAs::Closed)?;
        let end = i64::try_from(n).ok().and_then(|n| n.checked_mul(period.0)).map(|d| last.saturating_add(d));
        let span = end.and_then(|e| eventfull_time::TickSpan::new(Tick(first), Tick(e))).ok_or(SampleError::Empty)?;
        let id = track_def_id(&d);
        self.store
            .put(run, &[id], Some(eventfull_core::ClockSpan { clock: crate::HOST, span }), Aborted::Refuse)?;
        Ok(id)
    }

    /// Writes events track `label` as one closed run of an instant with its flags at each of `items`, each of 32 bytes from
    /// `seed` that no codec makes smaller. The run is put from tick 0 past its last item. An item earlier than the reorder
    /// window reaches back is a late one, in the run's backfill run.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn noise_events(&self, label: &str, items: impl IntoIterator<Item = (Tick, u32)>, seed: u64) -> Result<TrackId, SampleError> {
        let (mut w, number) = self.chunk_run(label, 0)?;
        let d = def(label, number);
        let mut e = w.add_events_track(&d)?;
        let mut rng = eventfull_datagen::Rng::new(seed);
        let mut end = 1;
        for (at, flags) in items {
            end = end.max(at.0 + 1);
            let mut bytes = [0; 32];
            bytes.as_chunks_mut::<8>().0.iter_mut().for_each(|b| *b = rng.next_u64().to_le_bytes());
            e.push(at, at, flags, &bytes)?;
        }
        drop(e);
        self.put_closed(w, &d, (0, end), CloseAs::Closed)
    }

    /// Writes series track `label` as one closed run of `n` samples at 10 kHz from tick 0, noise from `seed` over the
    /// whole range of an i16: what no codec makes smaller, so its stream file holds two bytes a sample and more. The run is
    /// put over its ticks.
    ///
    /// # Errors
    ///
    /// No sample, or the store refused.
    pub fn noise_series(&self, label: &str, n: usize, seed: u64) -> Result<TrackId, SampleError> {
        self.noise_series_closed(label, (n, seed), CloseAs::Closed)
    }

    /// As [Self::noise_series], its run aborted at its end. Such a run states nowhere how long its stream file is, so an
    /// opening reads the file to say what the run holds.
    ///
    /// # Errors
    ///
    /// No sample, or the store refused.
    pub fn aborted_noise_series(&self, label: &str, n: usize, seed: u64) -> Result<TrackId, SampleError> {
        self.noise_series_closed(label, (n, seed), CloseAs::Aborted { why: "a sample" })
    }

    /// [Self::noise_series], its run closed as `how`.
    fn noise_series_closed(&self, label: &str, (n, seed): (usize, u64), how: CloseAs<'_>) -> Result<TrackId, SampleError> {
        let period = Ticks(100_000);
        let (mut w, number) = self.chunk_run(label, 0)?;
        let ratio = Ratio64::new(period.0.unsigned_abs(), 1).ok_or(SampleError::Empty)?;
        let d = crate::series::def(label, number, (1, Element::I16), ratio, Magnitude::pow10(-3))?;
        let mut s = w.add_series_track(&d, Tick(0), None, SeriesChain::Own)?;
        let mut rng = eventfull_datagen::Rng::new(seed);
        let samples: Vec<i16> = (0..n).map(|_| rng.next_u64() as i16).collect();
        s.push_samples(&samples)?;
        drop(s);
        let end = i64::try_from(n).ok().and_then(|n| n.checked_mul(period.0)).ok_or(SampleError::Empty)?;
        self.put_closed(w, &d, (0, end), how)
    }

    /// Writes f32 series track `label` of `values` as one closed run on a 100 us grid from tick 0, without summaries, as
    /// another writer may leave them out, and puts it over its ticks.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn bare_series(&self, label: &str, values: &[f32]) -> Result<TrackId, SampleError> {
        self.bare_runs(label, &[values])
    }

    /// As [Self::bare_series], a closed run per entry of `runs`, one after another without a gap.
    ///
    /// # Errors
    ///
    /// No run, or the store refused.
    pub fn bare_runs(&self, label: &str, runs: &[&[f32]]) -> Result<TrackId, SampleError> {
        let period = Ticks(100_000);
        let ratio = Ratio64::new(period.0.unsigned_abs(), 1).ok_or(SampleError::Empty)?;
        let (mut track, mut start) = (None, 0);
        for (k, values) in (0u32..).zip(runs) {
            let (mut w, number) = self.chunk_run(label, k)?;
            let d = crate::series::def_nodes(label, number, (1, Element::F32), (ratio, None), Magnitude::ONE)?;
            let mut s = w.add_series_track(&d, Tick(start), None, SeriesChain::Own)?;
            s.push_samples(values)?;
            drop(s);
            let len = i64::try_from(values.len()).ok().and_then(|n| n.checked_mul(period.0));
            let end = len.and_then(|len| start.checked_add(len)).ok_or(SampleError::Empty)?;
            track = Some(self.put_over(w, &d, (start, end))?);
            start = end;
        }
        track.ok_or(SampleError::Empty)
    }

    /// Writes state events track `label` as one closed run of `items` (start tick, payload), each the track's state
    /// from its start on, put over the first chunk's ticks ([CHUNK] from tick 0).
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn state_events(&self, label: &str, items: &[(i64, &[u8])]) -> Result<TrackId, SampleError> {
        self.state_runs(label, &[StateRun { span: (0, CHUNK.0), items }])
    }

    /// Writes state events track `label` as a closed run per entry of `runs`, one after another, each put over its
    /// span. Spans apart leave a gap that no run owns.
    ///
    /// # Errors
    ///
    /// No run, a span that ends before it starts, or the store refused.
    pub fn state_runs(&self, label: &str, runs: &[StateRun<'_>]) -> Result<TrackId, SampleError> {
        let mut track = None;
        for (k, StateRun { span: (start, end), items }) in (0u32..).zip(runs) {
            let (mut w, d) = self.begin_states(label, k)?;
            let mut e = w.add_events_track(&d)?;
            for (t, payload) in *items {
                e.push(Tick(*t), Tick(*t), 0, payload)?;
            }
            drop(e);
            track = Some(self.put_over(w, &d, (*start, *end))?);
        }
        track.ok_or(SampleError::Empty)
    }

    /// Writes state events track `label` as one closed run of `items` (start tick, payload) whose state is unknown from
    /// each tick of `losses` to the next item: a link lost there. Put over the first chunk's ticks ([CHUNK] from tick 0).
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn state_losses(&self, label: &str, items: &[(i64, &[u8])], losses: &[i64]) -> Result<TrackId, SampleError> {
        let (mut w, d) = self.begin_states(label, 0)?;
        let mut e = w.add_events_track(&d)?;
        let mut lost = losses.iter().copied().peekable();
        for (t, payload) in items {
            while let Some(at) = lost.next_if(|at| at < t) {
                e.gap_from(Tick(at))?;
            }
            e.push(Tick(*t), Tick(*t), 0, payload)?;
        }
        for at in lost {
            e.gap_from(Tick(at))?;
        }
        drop(e);
        self.put_over(w, &d, (0, CHUNK.0))
    }

    /// Begins the `k`th run of state events track `label`, and the track's definition to add.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn begin_states(&self, label: &str, k: u32) -> Result<(StoreWriter, ww_tape::TrackDefOwned), SampleError> {
        let (w, number) = self.chunk_run(label, k)?;
        // a state record has a tick and an item: instants without flags
        let d = ww_tape::TrackDefOwned {
            repeat: ww_tape::TrackRepeat::STATE,
            items: ww_tape::ItemsOwned::RawBytes,
            kind: ww_tape::TrackKindOwned::Events(ww_tape::EventsDef::INSTANTS),
            ..def(label, number)
        };
        Ok((w, d))
    }

    /// Writes events track `label` of [Burst](eventfull_core::Burst) items, the bursts track of AX-21, as one closed
    /// run: each `(start, end, burst)` a span, put over its ticks, first start to last end.
    ///
    /// # Errors
    ///
    /// No item, a burst that does not encode, or the store refused.
    pub fn bursts(&self, label: &str, items: &[(i64, i64, eventfull_core::Burst)]) -> Result<TrackId, SampleError> {
        let (Some(first), Some(end)) = (items.first().map(|i| i.0), items.iter().map(|i| i.1).max()) else {
            return Err(SampleError::Empty);
        };
        let (mut w, number) = self.chunk_run(label, 0)?;
        let d = ww_tape::TrackDefOwned {
            items: ww_tape::ItemsOwned::ShrinkWrap(eventfull_core::type_ref_owned(eventfull_core::BURST_PATH)),
            kind: ww_tape::TrackKindOwned::Events(ww_tape::EventsDef { ends: ww_tape::Ends::Spans, flags: false }),
            ..def(label, number)
        };
        let mut e = w.add_events_track(&d)?;
        for (start, end, burst) in items {
            let bytes = burst.to_ww_bytes_owned()?;
            e.push(Tick(*start), Tick(*end), 0, &bytes)?;
        }
        drop(e);
        self.put_over(w, &d, (first, end.max(first + 1)))
    }

    /// Writes events track `label` derived from the closed run's tracks labelled `from` (TL-240): one closed run whose
    /// record reads them, over `over` of the host clock or all of them, its instants at `ticks`, in order, put over
    /// its ticks, first to last.
    ///
    /// # Errors
    ///
    /// No item, or the store refused.
    pub fn derived(&self, label: &str, (from, over): (&[&str], Option<TickSpan>), ticks: &[i64]) -> Result<TrackId, SampleError> {
        let (Some(&first), Some(&last)) = (ticks.first(), ticks.last()) else {
            return Err(SampleError::Empty);
        };
        let mut r = record();
        r.producer.git_sha = format!("{label} derived");
        let identity = |source: &&str| {
            // the identity holds no clock: any number does
            let d = def(source, 1);
            let dims = d.dimensions.into_iter().map(|d| (d.name, d.value));
            eventfull_core::TrackIdentityOwned::new(d.key.0, dims).ok_or(SampleError::Empty)
        };
        let range = over.map(|span| eventfull_core::ClockSpan { clock: crate::HOST, span });
        let tracks = from.iter().map(|s| Ok(eventfull_core::TrackReadOwned { identity: identity(s)?, range }));
        r.inputs = vec![eventfull_core::InputReadOwned {
            run: self.run,
            tracks: tracks.collect::<Result<_, SampleError>>()?,
            last_close: None,
        }];
        let mut w = self.store.begin_run(&r, eventfull_store::RunOptions::deterministic())?;
        let number = w.add_clock(&ns_clock()?)?;
        let d = def(label, number);
        let mut e = w.add_events_track(&d)?;
        for &t in ticks {
            e.push(Tick(t), Tick(t), 0, label.as_bytes())?;
        }
        drop(e);
        self.put_over(w, &d, (first, last + 1))
    }

    /// Computes the spectrogram of the phase with its real producer, as one closed run whose record holds the settings
    /// and the input, shown whole (TL-344).
    ///
    /// # Errors
    ///
    /// The producer or the store refused.
    pub fn analysed(&self) -> Result<TrackId, SampleError> {
        let [_, _, phase] = self.tracks;
        let input = self.store.read_run(self.run)?;
        let mut p = eventfull_spectrogram::Producer::begin_on(
            &self.store,
            self.run,
            input.chain_of(phase),
            phase,
            eventfull_spectrogram::Settings::stft(256, 128),
            eventfull_store::RunOptions::deterministic(),
            eventfull_spectrogram::Threads::caller(),
        )?;
        let (run, track) = (p.run().id(), p.track());
        p.catch_up(input.chain_of(phase))?;
        p.finish()?;
        self.store.put(run, &[track], None, Aborted::Refuse)?;
        Ok(track)
    }

    /// Writes events track `label` of instants at `ticks`, in order, as one closed run whose writer says `gap` holds
    /// nothing recorded, put over its ticks, first to last.
    ///
    /// # Errors
    ///
    /// No item, a gap not between items, or the store refused.
    pub fn gapped(&self, label: &str, ticks: &[i64], gap: (i64, i64)) -> Result<TrackId, SampleError> {
        let (Some(&first), Some(&last)) = (ticks.first(), ticks.last()) else {
            return Err(SampleError::Empty);
        };
        let (mut w, number) = self.chunk_run(label, 0)?;
        let d = def(label, number);
        let mut e = w.add_events_track(&d)?;
        let (before, after) = ticks.split_at(ticks.partition_point(|&t| t < gap.0));
        for &t in before {
            e.push(Tick(t), Tick(t), 0, b"before")?;
        }
        e.gap_over(eventfull_time::TickSpan::new(Tick(gap.0), Tick(gap.1)).ok_or(SampleError::Empty)?)?;
        for &t in after {
            e.push(Tick(t), Tick(t), 0, b"after")?;
        }
        drop(e);
        self.put_over(w, &d, (first, last + 1))
    }

    /// Writes events track `label` of instants at `ticks`, in order, `chunk_items` a chunk, as one closed run put over
    /// its ticks, first to last; then flips a byte of its chunk `k` in its file, so a read of that chunk finds
    /// it damaged (TL-232).
    ///
    /// # Errors
    ///
    /// No item, no chunk `k`, its file, or the store refused.
    pub fn damaged(&self, label: &str, ticks: &[i64], (chunk_items, k): (u32, usize)) -> Result<TrackId, SampleError> {
        self.damaged_chunks(label, ticks, (chunk_items, &[k]))
    }

    /// [Self::damaged] with a byte flipped in each of `chunks`.
    ///
    /// # Errors
    ///
    /// No item, a chunk the track does not have, its file, or the store refused.
    pub fn damaged_chunks(&self, label: &str, ticks: &[i64], (chunk_items, chunks): (u32, &[usize])) -> Result<TrackId, SampleError> {
        let (Some(&first), Some(&last)) = (ticks.first(), ticks.last()) else {
            return Err(SampleError::Empty);
        };
        let (w, d) = self.own_chunks(label, ticks, (chunk_items, &ns_clock()?))?;
        let run = w.id();
        let id = self.put_over(w, &d, (first, last + 1))?;
        self.flip_chunks((run, id), chunks)?;
        Ok(id)
    }

    /// Writes events track `label` as [Self::placed_events] does, the file's run with instants at `ticks` of its own
    /// clock, `chunk_items` a chunk, and a byte flipped in its chunk `k` (TL-346).
    ///
    /// # Errors
    ///
    /// No chunk `k`, its file, or the store refused.
    pub fn damaged_placed(&self, label: &str, ticks: &[i64], (chunk_items, k): (u32, usize)) -> Result<TrackId, SampleError> {
        crate::place_file(&self.store, PLACED_AT, Ratio64::new(2, 1).ok_or(SampleError::Empty)?)?;
        // a put without a range hides the layers below it: the file's run goes first
        let (mut w, d) = self.own_chunks(label, ticks, (chunk_items, &crate::file_clock()?))?;
        let file = w.id();
        w.close(CloseAs::Closed)?;
        self.store.put(file, &[track_def_id(&d)], None, Aborted::Refuse)?;
        let (mut w, number) = self.chunk_run(label, 0)?;
        let d = def(label, number);
        push_steps(&mut w.add_events_track(&d)?)?;
        let id = self.put_over(w, &d, (0, PLACED_ITEMS * PLACED_STEP.0))?;
        self.flip_chunks((file, id), &[k])?;
        Ok(id)
    }

    /// A run of events track `label` in a file of its own, instants at `ticks` of `clock`, `chunk_items` a chunk; not
    /// closed.
    fn own_chunks(
        &self,
        label: &str,
        ticks: &[i64],
        (chunk_items, clock): (u32, &Clock),
    ) -> Result<(StoreWriter, ww_tape::TrackDefOwned), SampleError> {
        let mut r = record();
        r.producer.git_sha = format!("{label} damaged");
        let mut o = eventfull_store::RunOptions::deterministic();
        o.chunk_items = chunk_items;
        let mut w = self.store.begin_run(&r, o)?;
        let number = w.add_clock(clock)?;
        let d = def(label, number);
        let own = eventfull_store::EventsOptions { window: Some(0), chain: eventfull_store::EventsChain::Own };
        let mut e = w.add_events_track_with(&d, own)?;
        for &t in ticks {
            e.push(Tick(t), Tick(t), 0, b"item")?;
        }
        drop(e);
        Ok((w, d))
    }

    /// Flips a byte in each of `chunks` of track `track` of closed run `run`, in its file.
    fn flip_chunks(&self, (run, track): (RunId, TrackId), chunks: &[usize]) -> Result<(), SampleError> {
        for &k in chunks {
            let reader = self.store.read_run(run)?;
            let chain = reader.chain_of(track);
            let c = *chain.chunks(track)?.get(k).ok_or(SampleError::NoChunk { k })?;
            let source = chain.pieces().get(c.piece).map(|p| p.source);
            let path = source.and_then(|s| chain.sources().paths().get(s)).ok_or(SampleError::NoChunk { k })?.clone();
            drop(reader);
            let mut bytes = std::fs::read(&path)?;
            let at = usize::try_from(c.offset + u64::from(c.len)).ok().and_then(|end| end.checked_sub(8));
            let byte = at.and_then(|at| bytes.get_mut(at)).ok_or(SampleError::NoChunk { k })?;
            *byte ^= 0x20;
            std::fs::write(&path, bytes)?;
        }
        Ok(())
    }

    /// Flips a byte of every block of grid track `track` of [Self::run] in the project file: of its summaries, else of its
    /// cells, their overviews too, so a read of them finds them damaged.
    ///
    /// # Errors
    ///
    /// No such block, the file, or the store refused.
    pub fn damage_grid(&self, track: TrackId, summaries: bool) -> Result<(), SampleError> {
        use std::io::{Read, Seek, SeekFrom, Write};
        let reader = self.store.read_run(self.run)?;
        let chain = reader.chain_of(track);
        let mut hit = Vec::new();
        let mut from = Some(BytePlace::default());
        while let Some(at) = from {
            let list = chain.layout_spans(at, LAYOUT_SPANS_MAX)?;
            hit.extend(list.spans.iter().filter_map(|s| {
                let own = matches!(s.owner, SpanOwner::Track { id, .. } if id == track);
                let kind = match s.kind {
                    SpanKind::Summary(_) => summaries,
                    SpanKind::Chunk | SpanKind::Overview(_) => !summaries,
                    _ => false,
                };
                (own && kind).then_some((s.at.source, s.at.offset + s.len / 2))
            }));
            from = list.next;
        }
        if hit.is_empty() {
            return Err(SampleError::NoChunk { k: 0 });
        }
        let paths = chain.sources().paths().to_vec();
        drop(reader);
        for (source, at) in hit {
            let path = paths.get(source).ok_or(SampleError::NoChunk { k: 0 })?;
            // in place: the store holds the file open
            let mut file = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
            let mut byte = [0];
            file.seek(SeekFrom::Start(at))?;
            file.read_exact(&mut byte)?;
            file.seek(SeekFrom::Start(at))?;
            file.write_all(&[byte[0] ^ 0x20])?;
        }
        Ok(())
    }

    /// A run for chunk `k` of track `label`, and its clock's number.
    fn chunk_run(&self, label: &str, k: u32) -> Result<(StoreWriter, u32), SampleError> {
        let mut r = record();
        r.producer.git_sha = format!("{label} chunk {k}");
        let mut w = self.store.begin_run(&r, eventfull_store::RunOptions::deterministic())?;
        let number = w.add_clock(&ns_clock()?)?;
        Ok((w, number))
    }

    /// Closes run `w` of track `d` and puts it over the chunk from tick `start`.
    fn put_chunk(&self, w: StoreWriter, d: &ww_tape::TrackDefOwned, start: i64) -> Result<TrackId, SampleError> {
        self.put_over(w, d, (start, start + CHUNK.0))
    }

    /// Closes run `w` of track `d` and puts it over the ticks from `start` to `end`, `end` excluded.
    fn put_over(&self, w: StoreWriter, d: &ww_tape::TrackDefOwned, ticks: (i64, i64)) -> Result<TrackId, SampleError> {
        self.put_closed(w, d, ticks, CloseAs::Closed)
    }

    /// [Self::put_over], the run closed as `how`.
    fn put_closed(
        &self,
        mut w: StoreWriter,
        d: &ww_tape::TrackDefOwned,
        (start, end): (i64, i64),
        how: CloseAs<'_>,
    ) -> Result<TrackId, SampleError> {
        let run = w.id();
        w.close(how)?;
        let span = eventfull_time::TickSpan::new(Tick(start), Tick(end)).ok_or(SampleError::Empty)?;
        let id = track_def_id(d);
        self.store
            .put(run, &[id], Some(eventfull_core::ClockSpan { clock: crate::HOST, span }), Aborted::Allow)?;
        Ok(id)
    }
}

/// One run of a state track written by [SampleStore::state_runs].
#[derive(Debug, Clone, Copy)]
pub struct StateRun<'a> {
    /// The ticks the run is put over, start to end, end excluded.
    pub span: (i64, i64),
    /// Its states: start tick and payload, each the track's state from its start on.
    pub items: &'a [(i64, &'a [u8])],
}

/// A chunk of [SampleStore::chunk_events] and [SampleStore::chunk_series]: 1 s.
pub const CHUNK: Ticks = Ticks(1_000_000_000);

/// Items of each run of [SampleStore::placed_events].
pub const PLACED_ITEMS: i64 = 10;
/// Ticks between two of them, on the run's clock: 100 ms.
pub const PLACED_STEP: Ticks = Ticks(100_000_000);
/// The host tick the file clock's tick 0 of [SampleStore::placed_events] lands on: 2 s.
pub const PLACED_AT: Tick = Tick(2_000_000_000);
/// The ticks between two samples of [SampleStore::placed_series], each on its run's clock.
pub const PLACED_PERIOD: Ticks = Ticks(100_000);

/// Pushes [PLACED_ITEMS] instants [PLACED_STEP] apart from tick 0 into `e`.
fn push_steps(e: &mut EventsWriter) -> Result<(), SampleError> {
    for i in 0..PLACED_ITEMS {
        let at = Tick(i * PLACED_STEP.0);
        e.push(at, at, 0, b"step")?;
    }
    Ok(())
}

/// What a rerun of the phase adds to each sample ([SampleStore::rerun_phase]): far above the phase's range.
pub const RERUN_OFFSET: i16 = 5000;

impl LiveSample {
    /// Pushes `n` items 1 ms apart after the last one.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn push(&mut self, n: usize) -> Result<(), SampleError> {
        for _ in 0..n {
            let at = Tick(self.next);
            self.events.push(at, at, 0, b"live")?;
            self.next += 1_000_000;
        }
        Ok(())
    }

    /// Pushes an item at `at`; the next ones of [Self::push] go on from there.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn push_at(&mut self, at: Tick) -> Result<(), SampleError> {
        self.events.push(at, at, 0, b"live")?;
        self.next = at.0.saturating_add(1);
        Ok(())
    }

    /// Pushes `item` where it says, before the last one too: past the reorder window it is a late item.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn push_item(&mut self, item: &crate::Item) -> Result<(), SampleError> {
        self.events.push(item.start, item.end, item.flags, &item.payload)?;
        self.next = self.next.max(item.start.0.saturating_add(1));
        Ok(())
    }

    /// Pushes `n` spans after the last item, as a video stream's packets come: 60 a second, each ending where the
    /// next one starts, but one of every [LIVE_LONG_EVERY], which ends [LIVE_LONG_BY] into the next, its timestamp
    /// rounded the other way.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn push_frames(&mut self, n: usize) -> Result<(), SampleError> {
        for _ in 0..n {
            let next = self.next.saturating_add(LIVE_FRAME.0);
            let frame = self.next / LIVE_FRAME.0;
            let long = if frame % LIVE_LONG_EVERY == LIVE_LONG_EVERY - 1 {
                LIVE_LONG_BY.0
            } else {
                0
            };
            self.events.push(Tick(self.next), Tick(next.saturating_add(long)), 0, b"live")?;
            self.next = next;
        }
        Ok(())
    }

    /// The run's id.
    pub fn run(&self) -> RunId {
        self.writer.id()
    }

    /// Says the run is written up to tick `t`: its live edge ([eventfull_store::RunWriter::cover_to]).
    pub fn cover_to(&self, t: Tick) {
        self.writer.cover_to(&self.clock, t);
    }

    /// Closes the run.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn close(self) -> Result<(), SampleError> {
        let Self { events, mut writer, .. } = self;
        drop(events);
        writer.close(CloseAs::Closed)?;
        Ok(())
    }
}

/// `def` as track number `n`.
pub(crate) fn numbered(mut def: ww_tape::TrackDefOwned, n: u32) -> ww_tape::TrackDefOwned {
    def.number = ww_tape::TrackNum::new(n);
    if let ww_tape::ItemsOwned::WireWeaver { path, .. } = &mut def.items {
        *path = vec![shrink_wrap::prelude::UNib32(n)];
    }
    def
}

/// The media clock of [SampleStore::with_media_clock].
///
/// # Errors
///
/// Never for these constants: a clock of 1 GHz.
pub fn media_clock() -> Result<Clock, SampleError> {
    Ok(Clock::with_tick_resolution(
        MEDIA_CLOCK,
        ClockOrigin::MediaStart,
        Rate::new(Magnitude::pow10(9)),
        "cam0".into(),
    )?)
}

/// Writes `motor.currents` of [SampleStore::with_channel_series] into `w`'s run, on its clock `number`.
fn channel_series(w: &mut StoreWriter, number: u32) -> Result<TrackId, SampleError> {
    let period = Ratio64::new(100_000, 1).ok_or(SampleError::Empty)?;
    let d = crate::series::def("motor.currents", number, (MANY_CHANNELS, Element::I16), period, Magnitude::pow10(-3))?;
    let d = numbered(d, 10);
    let mut t = w.add_series_track(&d, Tick(0), None, SeriesChain::Own)?;
    let all: Vec<i16> = (0..PHASE_SAMPLES).flat_map(|i| [triangle(i); MANY_CHANNELS]).collect();
    t.push_samples(&all)?;
    Ok(track_def_id(&d))
}

/// Writes `mic0.stereo` of [SampleStore::with_stereo] into `w`'s run, on its clock `number`.
fn stereo_series(w: &mut StoreWriter, number: u32) -> Result<TrackId, SampleError> {
    let period = Ratio64::new(100_000, 1).ok_or(SampleError::Empty)?;
    let d = crate::series::def("mic0.stereo", number, (2, Element::I16), period, Magnitude::pow10(-3))?;
    let d = numbered(d, 11);
    let mut t = w.add_series_track(&d, Tick(0), None, SeriesChain::Own)?;
    let all: Vec<i16> = (0..PHASE_SAMPLES).flat_map(|i| [triangle(i), -triangle(i) / 2]).collect();
    t.push_samples(&all)?;
    Ok(track_def_id(&d))
}

/// Writes `load.current` of [SampleStore::with_swell] into `w`'s run, on its clock `number`.
fn swell_series(w: &mut StoreWriter, number: u32) -> Result<TrackId, SampleError> {
    const STEPS: usize = 950;
    let period = Ratio64::new(100_000, 1).ok_or(SampleError::Empty)?;
    let d = crate::series::def("load.current", number, (1, Element::I16), period, Magnitude::pow10(-3))?;
    let d = numbered(d, 22);
    let mut t = w.add_series_track(&d, Tick(0), None, SeriesChain::Own)?;
    let all: Vec<i16> = (0..PHASE_SAMPLES)
        .map(|i| {
            let amplitude = i32::try_from(50 + STEPS * i / PHASE_SAMPLES).expect("at most 1000");
            i16::try_from(i32::from(triangle(i)) * amplitude / 1000 + 200).expect("at most 1200")
        })
        .collect();
    t.push_samples(&all)?;
    Ok(track_def_id(&d))
}

/// Writes `mic1.capsules` of [SampleStore::with_offset_channel] into `w`'s run, on its clock `number`.
fn offset_series(w: &mut StoreWriter, number: u32) -> Result<TrackId, SampleError> {
    let period = Ratio64::new(100_000, 1).ok_or(SampleError::Empty)?;
    let d = crate::series::def("mic1.capsules", number, (3, Element::I16), period, Magnitude::ratio(1, 32_768))?;
    let d = numbered(d, 23);
    let mut t = w.add_series_track(&d, Tick(0), None, SeriesChain::Own)?;
    let all: Vec<i16> = (0..PHASE_SAMPLES)
        .flat_map(|i| [triangle(i) / 25, 223 + triangle(i + 50) / 20, triangle(i + 100) / 40])
        .collect();
    t.push_samples(&all)?;
    Ok(track_def_id(&d))
}

/// `layout.piece`, typed [piece_type], and `layout.span`, untyped: [PIECE_STORE_ITEMS] spans of `crate::pieces` each.
/// A CAN bus's frames as typed packets, track number 7.
fn packets_track(w: &mut StoreWriter, number: u32, seed: u64) -> Result<TrackId, SampleError> {
    let mut d = numbered(def("can1.frames", number), 7);
    if let ww_tape::ItemsOwned::WireWeaver { item, .. } = &mut d.items {
        *item = Some(frame_type());
    }
    let mut t = w.add_events_track(&d)?;
    let span = Tick(PACKETS_SPAN.0);
    for f in eventfull_datagen::can::packets(seed).iter().take_while(|f| f.start < span.0) {
        let it = crate::can::item(f);
        t.push(it.start, it.end, it.flags, &it.payload)?;
    }
    drop(t);
    Ok(track_def_id(&d))
}

fn bursts_track(w: &mut StoreWriter, number: u32, seed: u64) -> Result<TrackId, SampleError> {
    let mut d = numbered(def("mic0.bursts", number), 21);
    if let ww_tape::ItemsOwned::WireWeaver { item, .. } = &mut d.items {
        *item = Some(eventfull_core::type_ref_owned(eventfull_core::BURST_PATH));
    }
    let mut t = w.add_events_track(&d)?;
    for it in crate::bursts::burst_items(BURSTS, BURSTS_ALPHA, seed)? {
        t.push(it.start, it.end, it.flags, &it.payload)?;
    }
    drop(t);
    Ok(track_def_id(&d))
}

fn pieces_tracks(w: &mut StoreWriter, number: u32, seed: u64) -> Result<[TrackId; 2], SampleError> {
    let mut keyed = numbered(def(crate::pieces::LABEL, number), 14);
    if let ww_tape::ItemsOwned::WireWeaver { item, .. } = &mut keyed.items {
        *item = Some(piece_type());
    }
    let packed = numbered(def("layout.span", number), 15);
    let items = crate::pieces::items(PIECE_STORE_ITEMS, seed);
    for d in [&keyed, &packed] {
        let mut t = w.add_events_track(d)?;
        for it in &items {
            t.push(it.start, it.end, it.flags, &it.payload)?;
        }
    }
    Ok([track_def_id(&keyed), track_def_id(&packed)])
}

/// Writes [SampleStore::with_media_clock]'s camera into `w`: its clock, the map to `host`, the frames and the level.
fn media_tracks(w: &mut StoreWriter, host: &Clock) -> Result<[TrackId; 2], SampleError> {
    let media = media_clock()?;
    let number = w.add_clock(&media)?;
    let mut map = w.add_map_track(&media, host.key(), false)?;
    let slope = Ratio64::new(MEDIA_SLOPE.0, MEDIA_SLOPE.1).ok_or(SampleError::Empty)?;
    map.push(&MapSegment::new(Tick(0), None, MEDIA_AT, slope, 0).ok_or(SampleError::Empty)?)?;
    let frames = numbered(def("cam0.frames", number), 10);
    let mut f = w.add_events_track(&frames)?;
    for k in 0..MEDIA_FRAMES {
        f.push(Tick(k * MEDIA_FRAME.0), Tick((k + 1) * MEDIA_FRAME.0), 0, b"frame")?;
    }
    let level = numbered(
        crate::series::def(
            "cam0.level",
            number,
            (1, Element::I16),
            Ratio64::new(1_000_000, 1).ok_or(SampleError::Empty)?,
            Magnitude::pow10(-3),
        )?,
        11,
    );
    let mut l = w.add_series_track(&level, Tick(0), None, SeriesChain::Own)?;
    let samples: Vec<i16> = (0..MEDIA_LEVEL_SAMPLES).map(|i| triangle(i * 10)).collect();
    l.push_samples(&samples)?;
    drop((map, f, l));
    Ok([track_def_id(&frames), track_def_id(&level)])
}

/// Writes [SampleStore::with_clips]' edit tracks into `w`, on clock `number`: events tracks of clips, empty.
fn edit_tracks(w: &mut StoreWriter, number: u32) -> Result<[TrackId; 2], SampleError> {
    let clips = |label, n| {
        let mut d = numbered(def(label, number), n);
        if let ww_tape::ItemsOwned::WireWeaver { item, .. } = &mut d.items {
            *item = Some(eventfull_core::type_ref_owned(eventfull_core::CLIP_PATH));
        }
        d
    };
    let (video, sound) = (clips("edit.picture", 12), clips("edit.sound", 13));
    drop((w.add_events_track(&video)?, w.add_events_track(&sound)?));
    Ok([track_def_id(&video), track_def_id(&sound)])
}

/// A 50 Hz triangle of amplitude 1000 at sample `i` of 10 kHz.
pub(crate) fn triangle(i: usize) -> i16 {
    const PERIOD_SAMPLES: usize = 200;
    let phase = i % PERIOD_SAMPLES;
    let v = if phase < PERIOD_SAMPLES / 2 {
        phase
    } else {
        PERIOD_SAMPLES - phase
    };
    i16::try_from(v * 20).expect("at most 2000") - 1000
}

/// A store of one large closed run in a scratch folder the caller names, deleted with it: what a benchmark of the
/// timeline over a store reads ([Self::events], [Self::phase]).
pub struct LargeStore {
    /// The store.
    pub store: Arc<Store>,
    /// Its run, made current.
    pub run: RunId,
    /// The run's tracks, in the order written.
    pub tracks: Vec<TrackId>,
    /// From the first item's start to the last's, on the 1 GHz host clock.
    pub span: eventfull_time::TickSpan,
    _dir: tempfile::TempDir,
}

/// Frames are written into the run's tracks in blocks of this many a track.
const LARGE_BLOCK: usize = 4096;

impl LargeStore {
    /// `tracks` events tracks `busN.frames` of `per_track` busy CAN frames each (`eventfull_datagen::can::busy`, a burst
    /// of 12 every 2 ms, one in 20 000 an error) of type [frame_type], track `k` from seed `seed + k`, in a folder in
    /// `scratch`.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn events(scratch: &std::path::Path, tracks: usize, per_track: usize, seed: u64) -> Result<Self, SampleError> {
        let dir = tempfile::tempdir_in(scratch)?;
        let store = Store::open(&dir.path().join(crate::cache::PROJECT_FILE), StoreOptions::deterministic())?;
        let mut w = store.begin_run(&record(), eventfull_store::RunOptions::deterministic())?;
        let number = w.add_clock(&ns_clock()?)?;
        let mut handles = Vec::with_capacity(tracks);
        let mut ids = Vec::with_capacity(tracks);
        let mut sources = Vec::with_capacity(tracks);
        for k in 0..tracks {
            let mut d = numbered(def(&format!("bus{k:03}.frames"), number), u32::try_from(k + 1).map_err(|_e| SampleError::Empty)?);
            if let ww_tape::ItemsOwned::WireWeaver { item, .. } = &mut d.items {
                *item = Some(frame_type());
            }
            handles.push(w.add_events_track(&d)?);
            ids.push(track_def_id(&d));
            sources.push(eventfull_datagen::can::busy(seed + k as u64, FloatSecs::of(0.002), 12.0, 0.000_05).take(per_track));
        }
        let (mut first, mut last) = (i64::MAX, i64::MIN);
        let mut left = per_track;
        while left > 0 {
            let n = left.min(LARGE_BLOCK);
            for (h, src) in handles.iter_mut().zip(&mut sources) {
                for f in src.by_ref().take(n) {
                    let it = crate::can::item(&f);
                    (first, last) = (first.min(it.start.0), last.max(it.start.0));
                    h.push(it.start, it.end, it.flags, &it.payload)?;
                }
            }
            left -= n;
        }
        drop(handles);
        Self::finish(store, w, ids, (first, last), dir)
    }

    /// Frame 4's three phase currents, `i16` at 48 kHz, for `span` without a restart, in a chain of its own, in a
    /// folder in `scratch`: about 1 GB an hour.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused, or `span` is not a positive length.
    pub fn phase(scratch: &std::path::Path, span: FloatSecs, seed: u64) -> Result<Self, SampleError> {
        use eventfull_datagen::series::{PHASE_CHANNELS, PHASE_RATE_HZ, phase_currents};
        if !(span.get() > 0.0 && span.get().is_finite()) {
            return Err(SampleError::Span { span });
        }
        let dir = tempfile::tempdir_in(scratch)?;
        let store = Store::open(&dir.path().join(crate::cache::PROJECT_FILE), StoreOptions::deterministic())?;
        let mut w = store.begin_run(&record(), eventfull_store::RunOptions::deterministic())?;
        let clock = ns_clock()?;
        let number = w.add_clock(&clock)?;
        let (n, d) = clock.ticks_per_second().ok_or(SampleError::Empty)?.parts();
        let period = d
            .checked_mul(u64::from(PHASE_RATE_HZ))
            .and_then(|den| Ratio64::new(n, den))
            .ok_or(SampleError::Empty)?;
        let (num, den) = eventfull_datagen::series::PHASE_AMPERE_PER_COUNT;
        let scale = Magnitude::ratio(u64::from(num), u64::from(den));
        let def = crate::series::def("phase.current", number, (PHASE_CHANNELS, Element::I16), period, scale)?;
        let mut s = w.add_series_track(&def, Tick(0), None, SeriesChain::Own)?;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a checked positive length in samples"
        )]
        let total = (span.get() * f64::from(PHASE_RATE_HZ)) as u64;
        let mut block = Vec::with_capacity(LARGE_BLOCK * 16 * PHASE_CHANNELS);
        let mut at = 0;
        while at < total {
            let k = (total - at).min(LARGE_BLOCK as u64 * 16);
            block.clear();
            phase_currents(seed, at, usize::try_from(k).map_err(|_e| SampleError::Empty)?, &mut block);
            s.push_samples(&block)?;
            at += k;
        }
        drop(s);
        let end = i64::try_from(u128::from(total) * u128::from(n) / (u128::from(d) * u128::from(PHASE_RATE_HZ))).unwrap_or(i64::MAX);
        Self::finish(store, w, vec![track_def_id(&def)], (0, end), dir)
    }

    fn finish(
        store: Store,
        mut w: StoreWriter,
        tracks: Vec<TrackId>,
        (first, last): (i64, i64),
        dir: tempfile::TempDir,
    ) -> Result<Self, SampleError> {
        let run = w.id();
        w.close(CloseAs::Closed)?;
        store.set_current(run)?;
        let span = eventfull_time::TickSpan::new(Tick(first), Tick(last.saturating_add(1))).ok_or(SampleError::Empty)?;
        Ok(Self { store: Arc::new(store), run, tracks, span, _dir: dir })
    }
}
