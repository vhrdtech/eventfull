//! Series runs: stretches of `i16` counts written to one series track with summaries, read back through the
//! store; frame 4's phase currents and microphone level.

use std::path::Path;

use eventfull_core::TrackId;
use eventfull_datagen::series::{
    AUTORANGE_RATE_HZ, MIC_RATE_HZ, PHASE_CHANNELS, PHASE_RATE_HZ, Stretch, autorange_current, frame4_mic, frame4_phase, phase_currents,
};
use eventfull_store::{
    ChainReader, CloseAs, PieceFiles, PieceSources, ProjectOptions, ProjectPieces, ReadMode, RunFile, RunOptions, RunReader, SeriesChain,
};
use eventfull_time::{Clock, FloatSecs, Tick};
use exact_units::{Magnitude, Ratio64, Secs};
use shrink_wrap::prelude::UNib32;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{DimensionOwned, Element, ElementDesc, GridDefOwned, Sample, TrackDefOwned, TrackKindOwned};

use crate::cache::Key;
use crate::{SampleError, ns_clock, record};

/// A level-0 summary node holds 2^this samples; each level up 16 times more.
pub(crate) const BASE_SHIFT: u8 = 6;
/// Samples pushed at a time when streaming a long run.
const BLOCK_SAMPLES: usize = 1 << 16;

/// A finished run of one series track: opened read-only from the [cache](crate::cache), or the bench's long run in
/// its scratch folder, deleted when dropped.
pub struct SeriesRun {
    reader: RunReader,
    track: TrackId,
    clock: Clock,
    channels: usize,
    /// The project file holding the run
    project: std::path::PathBuf,
    run: eventfull_core::RunId,
    _dir: Option<tempfile::TempDir>,
}

impl SeriesRun {
    /// The chain holding the track: its timeline, levels, summaries and samples.
    pub fn chain(&self) -> &ChainReader<ProjectPieces> {
        self.reader.chain_of(self.track)
    }

    /// The track's id.
    pub fn track(&self) -> TrackId {
        self.track
    }

    /// The track's clock.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Channels per sample.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// The chain holding the track opened again, its reads of the files counted ([CountedFiles::bytes_read]).
    pub fn counted_chain(&self) -> Result<ChainReader<CountedFiles>, SampleError> {
        let ProjectPieces::File(files) = self.chain().sources() else {
            return Err(SampleError::Empty);
        };
        let counted = CountedFiles {
            files: files.clone(),
            bytes: std::sync::Arc::default(),
            max: std::sync::Arc::new(u64::MAX.into()),
        };
        Ok(ChainReader::open_as(
            counted,
            ReadMode::Prefix,
            eventfull_store::TrackOwner::Of(self.run.to_tape()),
        )?)
    }

    /// The run opened again by a reader of its own: one that has read nothing yet.
    pub fn reopen(&self) -> Result<RunReader, SampleError> {
        Ok(RunReader::open(&self.project, self.run, ReadMode::Prefix)?)
    }
}

pub(crate) fn def(
    label: &str,
    clock: u32,
    (channels, element): (usize, Element),
    period: Ratio64,
    scale: Magnitude,
) -> Result<TrackDefOwned, SampleError> {
    def_nodes(label, clock, (channels, element), (period, Some(BASE_SHIFT)), scale)
}

/// [def] with summary nodes of 2^`base_shift` samples at the finest level, or without summaries.
pub(crate) fn def_nodes(
    label: &str,
    clock: u32,
    (channels, element): (usize, Element),
    (period, base_shift): (Ratio64, Option<u8>),
    scale: Magnitude,
) -> Result<TrackDefOwned, SampleError> {
    #[expect(
        clippy::map_err_ignore,
        reason = "a TryFromIntError says only out of range; the variant names the value"
    )]
    let channels = u16::try_from(channels).map_err(|_| SampleError::Shape { channels })?;
    Ok(TrackDefOwned {
        number: ww_tape::TrackNum::MIN,
        key: ww_tape::track_key(0x5a3e, &[ww_tape::Segment::Name(label)]),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![DimensionOwned { name: "input".into(), value: label.into() }],
        items: ww_tape::ItemsOwned::Numbers { element: ElementDesc::of(element), unit: None },
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: UNib32(u32::from(channels)),
            period,
            scale,
            // bits keep bit summaries: no statistics of their own
            summaries: base_shift.map(|base_shift| SeriesSummarySpec {
                base_shift,
                stats: SeriesStats::all(ElementDesc::of(element)),
                clip: None,
            }),
            media: None,
            axes: Vec::new(),
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    })
}

fn magnitude((num, den): (u32, u32)) -> Magnitude {
    Magnitude::ratio(u64::from(num), u64::from(den))
}

/// The tick of `clock` nearest `s` seconds.
fn tick_of(clock: &Clock, s: f64) -> Tick {
    let (n, d) = clock.ticks_per_second().expect("a clock of time").parts();
    Tick((s * n as f64 / d as f64).round() as i64)
}

/// Writes a finished run of the series track `label` on `clock` into folder `dir`, `channels` per sample at `rate_hz`,
/// its finest summary nodes 2^`base_shift` samples (none: no summaries), from the blocks `fill` gives in order: a block starting a new stretch gives its scale and, after a restart, its start in
/// seconds; without a start it is a rescale on the same time grid.
pub(crate) fn write_series<T: Sample + Send + Sync + 'static>(
    dir: &Path,
    clock: &Clock,
    label: &str,
    (channels, rate_hz, base_shift): (usize, u32, Option<u8>),
    mut fill: impl FnMut(&mut dyn FnMut(Option<(Option<f64>, (u32, u32))>, &[T]) -> Result<(), SampleError>) -> Result<(), SampleError>,
) -> Result<(), SampleError> {
    // ticks per sample, exact: 48 kHz is 62 500/3 ns
    let (n, d) = clock.ticks_per_second().expect("a clock of time").parts();
    let period = d.checked_mul(u64::from(rate_hz)).and_then(|den| Ratio64::new(n, den)).ok_or(SampleError::Empty)?;
    let mut w = crate::run_file(dir, RunOptions::deterministic())?;
    let number = w.add_clock(clock)?;
    let mut track_def = None;
    let mut writer = None;
    let mut started = false;
    let mut push = |stretch: Option<(Option<f64>, (u32, u32))>, counts: &[T]| -> Result<(), SampleError> {
        if let Some((start_s, per_count)) = stretch {
            match (writer.as_mut(), start_s) {
                (None, start_s) => {
                    let shape = (channels, Element::of_scalar(T::SCALAR));
                    let d = def_nodes(label, number, shape, (period, base_shift), magnitude(per_count))?;
                    let tick = tick_of(clock, start_s.unwrap_or(0.0));
                    writer = Some(w.add_series_track(&d, tick, None, SeriesChain::Own)?);
                    track_def = Some(d);
                }
                (Some(s), Some(start_s)) => s.restart(tick_of(clock, start_s), magnitude(per_count))?,
                (Some(s), None) => s.rescale(magnitude(per_count))?,
            }
            started = true;
        }
        match (started, writer.as_mut()) {
            (true, Some(s)) => Ok(s.push_samples(counts)?),
            _ => Err(SampleError::Empty),
        }
    };
    fill(&mut push)?;
    drop(push);
    drop(writer);
    track_def.ok_or(SampleError::Empty)?;
    w.close(CloseAs::Closed)?;
    Ok(())
}

/// The series run in folder `dir` (a cached folder or a scratch one, kept by `keep`), opened read-only.
fn open_series(dir: &Path, clock: Clock, channels: usize, keep: Option<tempfile::TempDir>) -> Result<SeriesRun, SampleError> {
    let (project, run) = crate::cache::project_run(dir)?;
    let reader = RunReader::open(&project, run, ReadMode::Prefix)?;
    let track = reader.streams.keys().next().copied().ok_or(SampleError::Empty)?;
    Ok(SeriesRun { reader, track, clock, channels, project, run, _dir: keep })
}

/// The series run of `key` from the [cache](crate::cache), written by [write_series] from what `fill` gives when it
/// is not there yet.
fn series_cached<T: Sample + Send + Sync + 'static>(
    key: &Key,
    clock: Clock,
    label: &str,
    (channels, rate_hz, base_shift): (usize, u32, Option<u8>),
    fill: impl FnMut(&mut dyn FnMut(Option<(Option<f64>, (u32, u32))>, &[T]) -> Result<(), SampleError>) -> Result<(), SampleError>,
) -> Result<SeriesRun, SampleError> {
    let dir = crate::cache::folder(key, |dir| write_series(dir, &clock, label, (channels, rate_hz, base_shift), fill))?;
    open_series(&dir, clock, channels, None)
}

/// The key of a series run of `label` on `clock`, `channels` at `rate_hz`, under generator `name`.
fn series_key(name: &'static str, clock: &Clock, label: &str, (channels, rate_hz): (usize, u32)) -> Key {
    Key::new(name).str(&format!("{clock:?}")).str(label).u64(channels as u64).u64(u64::from(rate_hz))
}

/// A finished run of `stretches` on `clock`, `channels` per sample at `rate_hz`.
pub fn stretches_run(clock: Clock, label: &str, channels: usize, rate_hz: u32, stretches: &[Stretch]) -> Result<SeriesRun, SampleError> {
    let mut key = series_key("stretches", &clock, label, (channels, rate_hz));
    for s in stretches {
        key = key
            .bytes(&s.start.map_or([0xff; 8], |t| t.get().to_le_bytes()))
            .u64(u64::from(s.per_count.0))
            .u64(u64::from(s.per_count.1));
        key = key.u64(s.counts.len() as u64);
        for c in &s.counts {
            key = key.bytes(&c.to_le_bytes());
        }
    }
    series_cached(&key, clock, label, (channels, rate_hz, Some(BASE_SHIFT)), |push| {
        for s in stretches {
            push(Some((s.start.map(FloatSecs::get), s.per_count)), &s.counts)?;
        }
        Ok(())
    })
}

/// A finished run of one stretch of `values` from 0 s on `clock`, `channels` per sample at `rate_hz`, each value
/// worth itself: f32 samples, NaN and infinities kept as written.
pub fn floats_run(clock: Clock, label: &str, channels: usize, rate_hz: u32, values: &[f32]) -> Result<SeriesRun, SampleError> {
    let mut key = series_key("floats", &clock, label, (channels, rate_hz)).u64(values.len() as u64);
    for v in values {
        key = key.bytes(&v.to_bits().to_le_bytes());
    }
    series_cached(&key, clock, label, (channels, rate_hz, Some(BASE_SHIFT)), |push| {
        push(Some((Some(0.0), (1, 1))), values)
    })
}

/// [floats_run] without summaries, as another writer may leave them out: what is asked of all its samples reads each.
pub fn bare_floats_run(clock: Clock, label: &str, channels: usize, rate_hz: u32, values: &[f32]) -> Result<SeriesRun, SampleError> {
    let mut key = series_key("bare-floats", &clock, label, (channels, rate_hz)).u64(values.len() as u64);
    for v in values {
        key = key.bytes(&v.to_bits().to_le_bytes());
    }
    series_cached(&key, clock, label, (channels, rate_hz, None), |push| push(Some((Some(0.0), (1, 1))), values))
}

/// A finished run of one stretch of bits from 0 s on `clock`, `channels` per sample at `rate_hz`, each sample's
/// channels in turn, with bit summaries.
pub fn bits_run(clock: Clock, label: &str, channels: usize, rate_hz: u32, values: &[bool]) -> Result<SeriesRun, SampleError> {
    let mut key = series_key("bits", &clock, label, (channels, rate_hz)).u64(values.len() as u64);
    for chunk in values.chunks(8) {
        key = key.bytes(&[chunk.iter().enumerate().fold(0u8, |b, (i, v)| b | (u8::from(*v) << i))]);
    }
    series_cached(&key, clock, label, (channels, rate_hz, Some(BASE_SHIFT)), |push| {
        push(Some((Some(0.0), (1, 1))), values)
    })
}

/// Samples a second of [flags_run].
pub const FLAGS_RATE_HZ: u32 = 1000;
/// Its span.
pub const FLAGS_SPAN: FloatSecs = FloatSecs::of(20.0);
/// Its channels' names.
pub const FLAGS_NAMES: [&str; 3] = ["slipping", "wall_contact", "in_goal"];

/// Bit `c` of sample `i` of [flags_run]: slipping from 2 s to 4 s and chattering every 20 ms from 10 s to 12 s, a wall
/// contact from 8 s to 8.4 s, in the goal from 16 s on.
pub fn flag(i: usize, c: usize) -> bool {
    match c {
        0 => (2000..4000).contains(&i) || ((10_000..12_000).contains(&i) && (i / 20).is_multiple_of(2)),
        1 => (8000..8400).contains(&i),
        _ => i >= 16_000,
    }
}

/// A robot's state flags as `sensors.state`: [FLAGS_NAMES] as bits at [FLAGS_RATE_HZ] for [FLAGS_SPAN] ([flag]).
pub fn flags_run() -> Result<SeriesRun, SampleError> {
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a whole count of samples")]
    let n = (FLAGS_SPAN.get() * f64::from(FLAGS_RATE_HZ)) as usize;
    let values: Vec<bool> = (0..n).flat_map(|i| (0..FLAGS_NAMES.len()).map(move |c| flag(i, c))).collect();
    bits_run(ns_clock()?, "sensors.state", FLAGS_NAMES.len(), FLAGS_RATE_HZ, &values)
}

/// Where [non_finite_run] holds samples that are not finite numbers: 3 NaN at 5 s, +inf at 9 s, two -inf after it
/// and a whole second of NaN from 15 s, as sample ranges.
pub const NON_FINITE_AT: [(std::ops::Range<usize>, f32); 4] = [
    (5000..5003, f32::NAN),
    (9000..9001, f32::INFINITY),
    (9001..9003, f32::NEG_INFINITY),
    (15_000..16_000, f32::NAN),
];

/// 20 s of a 1.9 V sine at 1 kHz on the nanosecond clock as `v`, with NaN and infinities among its samples where
/// [NON_FINITE_AT] says.
pub fn non_finite_run() -> Result<SeriesRun, SampleError> {
    #[expect(clippy::cast_precision_loss, reason = "a sample index, under 2^24")]
    let mut v: Vec<f32> = (0..20_000).map(|i| 1.9 * (i as f32 * 0.01).sin()).collect();
    for (r, x) in NON_FINITE_AT {
        if let Some(part) = v.get_mut(r) {
            part.fill(x);
        }
    }
    floats_run(ns_clock()?, "v", 1, 1000, &v)
}

/// A robot's heading as `pose.yaw`, radians from −π to π at 1 kHz: a slow turn, a wobble across the wrap, a fast
/// spin and corners ([eventfull_datagen::series::heading]).
pub fn heading_run() -> Result<SeriesRun, SampleError> {
    floats_run(
        ns_clock()?,
        "pose.yaw",
        1,
        eventfull_datagen::series::HEADING_RATE_HZ,
        &eventfull_datagen::series::heading(),
    )
}

/// Samples in each of [growing_runs]' halves.
pub const GROWING_HALF: usize = 10_000;

/// Sample `i` of [growing_runs] in counts of a millivolt: a sine of 0.9 V for [GROWING_HALF] samples, then of 2.6 V.
pub fn growing_count(i: usize) -> i16 {
    let amplitude = if i < GROWING_HALF { 900.0 } else { 2600.0 };
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "a sample index; counts in i16"
    )]
    let c = (amplitude * (i as f64 * 0.01).sin()).round() as i16;
    c
}

/// A track `v` that grows past its range, one channel at 1 kHz in millivolts on the nanosecond clock.
///
/// The run of its first [GROWING_HALF] samples, as a live track holds at first, and of all of them, as it holds later.
pub fn growing_runs() -> Result<[SeriesRun; 2], SampleError> {
    let run = |n: usize| {
        let counts = (0..n).map(growing_count).collect();
        stretches_run(
            ns_clock()?,
            "v",
            1,
            1000,
            &[Stretch { start: Some(FloatSecs::of(0.0)), per_count: (1, 1000), counts }],
        )
    };
    Ok([run(GROWING_HALF)?, run(2 * GROWING_HALF)?])
}

/// Frame 4's phase currents of `seed` as `phase.current`, three channels at 48 kHz with a restart.
pub fn frame4_phase_run(seed: u64) -> Result<SeriesRun, SampleError> {
    let clock = ns_clock()?;
    let key = series_key("frame4_phase", &clock, "phase.current", (PHASE_CHANNELS, PHASE_RATE_HZ)).u64(seed);
    series_cached(&key, clock, "phase.current", (PHASE_CHANNELS, PHASE_RATE_HZ, Some(BASE_SHIFT)), |push| {
        for s in frame4_phase(seed) {
            push(Some((s.start.map(FloatSecs::get), s.per_count)), &s.counts)?;
        }
        Ok(())
    })
}

/// Frame 4's microphone level as `mic.level`, one channel at 48 kHz, rescaled after a restart.
pub fn frame4_mic_run() -> Result<SeriesRun, SampleError> {
    let clock = ns_clock()?;
    let key = series_key("frame4_mic", &clock, "mic.level", (1, MIC_RATE_HZ));
    series_cached(&key, clock, "mic.level", (1, MIC_RATE_HZ, Some(BASE_SHIFT)), |push| {
        for s in frame4_mic() {
            push(Some((s.start.map(FloatSecs::get), s.per_count)), &s.counts)?;
        }
        Ok(())
    })
}

/// The finest summary nodes of [coarse_nodes_run], as a power of two: 512 samples, as a sound proxy keeps them.
pub const COARSE_BASE_SHIFT: u8 = 9;
/// The rate of [coarse_nodes_run], samples a second.
pub const COARSE_RATE_HZ: u32 = 16_000;
/// How long [coarse_nodes_run] runs: 100 nodes of its third level, 2^17 samples, and 108 800 samples after.
pub const COARSE_SPAN: Secs<u32> = Secs::new(826);

/// [COARSE_SPAN] of noise as `sound.level`, one channel at [COARSE_RATE_HZ], nodes of 2^[COARSE_BASE_SHIFT].
///
/// A node holds more samples than a lane reads raw a point, so a band of zoom has no level fine enough.
pub fn coarse_nodes_run() -> Result<SeriesRun, SampleError> {
    let clock = ns_clock()?;
    let shape = (1, COARSE_RATE_HZ, Some(COARSE_BASE_SHIFT));
    let key = series_key("coarse_nodes", &clock, "sound.level", (1, COARSE_RATE_HZ))
        .u64(u64::from(COARSE_BASE_SHIFT))
        .u64(u64::from(COARSE_SPAN.get()));
    series_cached(&key, clock, "sound.level", shape, |push| {
        let mut rng = eventfull_datagen::Rng::new(9);
        #[expect(clippy::cast_possible_truncation, reason = "within i16 by construction")]
        let mut second = |_| -> Vec<i16> { (0..COARSE_RATE_HZ).map(|_| (rng.unit() * 20_000.0 - 10_000.0) as i16).collect() };
        // a second a block, as a writer pushes them
        push(Some((Some(0.0), (1, 1000))), &second(0))?;
        for s in 1..COARSE_SPAN.get() {
            push(None, &second(s))?;
        }
        Ok(())
    })
}

/// The autoranging current meter of `seed` as `supply.current`, one channel at 1 kHz: milliamperes, then a range switch
/// to microamperes while the device sleeps, then back ([autorange_current]).
pub fn autorange_run(seed: u64) -> Result<SeriesRun, SampleError> {
    let stretches = autorange_current(seed);
    stretches_run(ns_clock()?, "supply.current", 1, AUTORANGE_RATE_HZ, &stretches)
}

/// The longest run [long_phase_run] writes, 24 hours: about 24 GB on disk.
pub const LONG_RUN_MAX: FloatSecs = FloatSecs::of(24.0 * 3600.0);

/// `span` of the phase currents of `seed` without a restart, streamed in blocks into a folder in `scratch`: the
/// bench's long run, about 1 GB an hour; refused past [LONG_RUN_MAX].
pub fn long_phase_run(scratch: &Path, seed: u64, span: FloatSecs) -> Result<SeriesRun, SampleError> {
    if !(span.get() > 0.0 && span.get() <= LONG_RUN_MAX.get()) {
        return Err(SampleError::Span { span });
    }
    let total = (span.get() * f64::from(PHASE_RATE_HZ)) as u64;
    let dir = tempfile::tempdir_in(scratch)?;
    let clock = ns_clock()?;
    write_series(dir.path(), &clock, "phase.current", (PHASE_CHANNELS, PHASE_RATE_HZ, Some(BASE_SHIFT)), |push| {
        let mut block = Vec::with_capacity(BLOCK_SAMPLES * PHASE_CHANNELS);
        let mut at = 0;
        while at < total {
            let n = (total - at).min(BLOCK_SAMPLES as u64);
            block.clear();
            phase_currents(seed, at, n as usize, &mut block);
            let first = (at == 0).then_some((Some(0.0), eventfull_datagen::series::PHASE_AMPERE_PER_COUNT));
            push(first, &block)?;
            at += n;
        }
        Ok(())
    })?;
    let path = dir.path().to_path_buf();
    open_series(&path, clock, PHASE_CHANNELS, Some(dir))
}

/// Series tracks of a [LiveSeries].
pub const LIVE_SERIES: u32 = 4;
/// Samples a second of each [LiveSeries] track: a 1 ms grid.
pub const LIVE_RATE_HZ: u32 = 1000;
/// Events a second of a [LiveSeries]' events track.
const LIVE_EVENTS: i64 = 5;

/// A run written a second at a time while a reader follows it, as the gallery's Live page writes its own.
///
/// [LIVE_SERIES] series of `i16` counts on a 1 ms grid and one events track, all in the shared chain, every track
/// sealed each second, nothing synced. Written in a scratch folder deleted with it, or kept in memory within a bound.
pub struct LiveSeries {
    run: RunFile,
    series: Vec<(TrackId, eventfull_store::SeriesWriter)>,
    events: eventfull_store::EventsWriter,
    events_track: TrackId,
    /// The time written so far, a second a block.
    written: Secs<u64>,
    /// None for a run in memory.
    _dir: Option<tempfile::TempDir>,
}

impl LiveSeries {
    /// The run, nothing written yet; its pieces cut every `cut_chunks` chunks, 0 for the default size.
    pub fn new(cut_chunks: u64) -> Result<Self, SampleError> {
        Self::in_folder(cut_chunks, Some(BASE_SHIFT))
    }

    /// The run, nothing written yet, its series without summaries, as another writer may leave them out.
    pub fn bare() -> Result<Self, SampleError> {
        Self::in_folder(0, None)
    }

    fn in_folder(cut_chunks: u64, base_shift: Option<u8>) -> Result<Self, SampleError> {
        let dir = tempfile::tempdir()?;
        let mut o = RunOptions::deterministic();
        o.sync = ww_tape::SyncPolicy::None;
        o.cut.chunks = exact_units::Count::new(cut_chunks);
        let run = crate::run_file(dir.path(), o)?;
        Self::with_run(run, Some(dir), base_shift)
    }

    /// The run kept in memory within `bound`, its oldest pieces dropped past it; nothing written yet.
    pub fn in_memory(bound: eventfull_store::MemoryBound) -> Result<Self, SampleError> {
        let run = RunFile::memory(ProjectOptions::deterministic(), bound, &record(), RunOptions::deterministic())?;
        Self::with_run(run, None, Some(BASE_SHIFT))
    }

    /// The tracks added to `run`, which lives in `dir`; the series' finest summary nodes 2^`base_shift` samples, none: no
    /// summaries.
    fn with_run(mut run: RunFile, dir: Option<tempfile::TempDir>, base_shift: Option<u8>) -> Result<Self, SampleError> {
        let clock = ns_clock()?;
        let number = run.add_clock(&clock)?;
        let period = Ratio64::new(1_000_000_000 / u64::from(LIVE_RATE_HZ), 1).ok_or(SampleError::Empty)?;
        let mut series = Vec::new();
        for n in 0..LIVE_SERIES {
            let label = format!("live.s{n}");
            let d = TrackDefOwned {
                number: ww_tape::TrackNum::new(n + 2),
                ..def_nodes(&label, number, (1, Element::I16), (period, base_shift), Magnitude::ONE)?
            };
            let h = run.add_series_track(&d, Tick(0), None, SeriesChain::Shared)?;
            series.push((eventfull_store::describe::track_def_id(&d), h));
        }
        let ev = crate::def("live.events", number);
        let events = run.add_events_track(&ev)?;
        let events_track = eventfull_store::describe::track_def_id(&ev);
        Ok(Self {
            run,
            series,
            events,
            events_track,
            written: Secs::new(0),
            _dir: dir,
        })
    }

    /// Writes `counts` to the first series track alone and seals them.
    pub fn push(&mut self, counts: &[i16]) -> Result<(), SampleError> {
        let (_, h) = self.series.first_mut().ok_or(SampleError::Empty)?;
        h.push_samples(counts)?;
        h.seal()?;
        self.run.seal_all()?;
        Ok(())
    }

    /// Writes the next second of every track and seals them.
    pub fn second(&mut self) -> Result<(), SampleError> {
        self.write_second(true)
    }

    /// Writes the next second of the series tracks alone and seals them: the events track stays quiet.
    pub fn second_without_events(&mut self) -> Result<(), SampleError> {
        self.write_second(false)
    }

    /// The next second of the series tracks, and of the events track when `events`.
    fn write_second(&mut self, events: bool) -> Result<(), SampleError> {
        let s = self.written.get();
        let mut block = vec![0i16; LIVE_RATE_HZ as usize];
        for (k, (_, h)) in self.series.iter_mut().enumerate() {
            for (i, v) in block.iter_mut().enumerate() {
                let x = (s * 7 + u64::try_from(i * 13 + k * 101).expect("small")) % 2000;
                *v = i16::try_from(x).expect("below 2000") - 1000;
            }
            h.push_samples(&block)?;
            h.seal()?;
        }
        if events {
            for e in 0..LIVE_EVENTS {
                let t = Tick(s.cast_signed() * 1_000_000_000 + e * (1_000_000_000 / LIVE_EVENTS));
                self.events.push(t, t, 0, b"tick")?;
            }
            self.events.seal()?;
        }
        self.run.seal_all()?;
        self.written += Secs::new(1);
        Ok(())
    }

    /// A reader of the run kept in memory ([Self::in_memory]); None for a run in a folder.
    pub fn memory_reader(&self) -> Option<Result<ChainReader<eventfull_store::MemoryChain>, SampleError>> {
        let chain = self.run.memory_chain().transpose()?;
        Some(
            chain
                .and_then(|c| ChainReader::open_as(c, ReadMode::Prefix, self.run.owner()))
                .map_err(SampleError::from),
        )
    }

    /// What the run kept in memory holds and dropped; None for a run in a folder.
    pub fn memory_held(&self) -> Option<Result<eventfull_store::MemoryHeld, SampleError>> {
        self.run.memory_held().map(|h| h.map_err(SampleError::from))
    }

    /// The project file the run is written into; None for a run kept in memory ([Self::in_memory]).
    pub fn project_path(&self) -> Option<&Path> {
        self.run.path()
    }

    /// A reader of the run in its project file, which a refresh follows; None for a run kept in memory.
    pub fn reader(&self) -> Option<Result<ChainReader<ProjectPieces>, SampleError>> {
        let path = self.project_path()?;
        Some(RunReader::open(path, self.run.id(), ReadMode::Prefix).map(|r| r.events).map_err(SampleError::from))
    }

    /// A reader of the run in its project file whose reads of the file are counted ([CountedFiles::bytes_read]); None
    /// for a run kept in memory.
    pub fn counted_reader(&self) -> Option<Result<ChainReader<CountedFiles>, SampleError>> {
        let path = self.project_path()?.to_path_buf();
        let open = std::num::NonZeroUsize::new(LIVE_OPEN_FILES)?;
        let files = PieceFiles::new(vec![path], eventfull_store::OpenFiles::new(open));
        let counted = CountedFiles {
            files,
            bytes: std::sync::Arc::default(),
            max: std::sync::Arc::new(u64::MAX.into()),
        };
        Some(ChainReader::open_as(counted, ReadMode::Prefix, self.run.owner()).map_err(SampleError::from))
    }

    /// The series tracks, in order.
    pub fn series(&self) -> Vec<TrackId> {
        self.series.iter().map(|(t, _)| *t).collect()
    }

    /// The events track.
    pub fn events(&self) -> TrackId {
        self.events_track
    }
}

/// Open piece files a [LiveSeries::counted_reader] reads through.
const LIVE_OPEN_FILES: usize = 8;

/// Piece files whose reads are counted: what a reader's work costs in bytes.
#[derive(Debug, Clone)]
pub struct CountedFiles {
    files: PieceFiles,
    bytes: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// A read past this many bytes in all fails.
    max: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl CountedFiles {
    /// Bytes read from the files so far, by every reader of these files.
    pub fn bytes_read(&self) -> u64 {
        self.bytes.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Lets the readers of these files read `more` bytes from now on; a read past them fails.
    pub fn fail_after(&self, more: u64) {
        self.max.store(self.bytes_read().saturating_add(more), std::sync::atomic::Ordering::Relaxed);
    }
}

/// A piece file of [CountedFiles].
#[derive(Debug)]
pub struct CountedFile {
    file: std::sync::Arc<<PieceFiles as PieceSources>::Source>,
    bytes: std::sync::Arc<std::sync::atomic::AtomicU64>,
    max: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl ww_tape::ByteSource for CountedFile {
    type Error = <PieceFiles as PieceSources>::Error;

    fn size(&self) -> Result<u64, Self::Error> {
        self.file.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Self::Error> {
        let len = buf.len() as u64;
        let read = self.bytes.fetch_add(len, std::sync::atomic::Ordering::Relaxed) + len;
        if read > self.max.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(ww_tape_fs::FsError::Io {
                what: "read",
                path: std::path::PathBuf::new(),
                error: std::io::Error::other("no more bytes are let through"),
            });
        }
        self.file.read_at(offset, buf)
    }
}

impl PieceSources for CountedFiles {
    type Error = <PieceFiles as PieceSources>::Error;
    type Source = CountedFile;

    fn count(&self) -> usize {
        self.files.count()
    }

    fn open(&self, i: usize) -> Result<std::sync::Arc<CountedFile>, eventfull_store::StoreError> {
        let file = self.files.open(i)?;
        Ok(std::sync::Arc::new(CountedFile {
            file,
            bytes: std::sync::Arc::clone(&self.bytes),
            max: std::sync::Arc::clone(&self.max),
        }))
    }

    fn rescan(&mut self) -> Result<eventfull_store::Rescanned, eventfull_store::StoreError> {
        self.files.rescan()
    }
}

#[cfg(test)]
mod tests {
    use eventfull_time::FloatSecs;

    use super::{LONG_RUN_MAX, long_phase_run};
    use crate::SampleError;

    /// A long run past its named bound, or of no length, is refused before anything is written.
    #[test]
    fn a_long_run_is_bounded() {
        let dir = tempfile::tempdir().expect("a scratch folder");
        for secs in [0.0, -1.0, f64::NAN, LONG_RUN_MAX.get() * 2.0] {
            assert!(
                matches!(long_phase_run(dir.path(), 1, FloatSecs::of(secs)), Err(SampleError::Span { .. })),
                "{secs}"
            );
        }
    }
}
