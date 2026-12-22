//! The producer over the store: a series track read as its caller's reader holds it, its spectrogram written as a grid track of
//! a run of its own.

use eventfull_core::{
    ClockKey, ClockSpan, InputReadOwned, ProducerOwned, RunId, RunRecordOwned, TrackId, TrackIdentityOwned, TrackReadOwned,
};
use eventfull_dsp::Complex;
use eventfull_store::{
    ChainReader, CloseAs, GridWriter, PieceSources, ProjectFile, RunClosed, RunOptions, RunWriter, Store, StoreError, StoreWriter,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::Ratio64;
use shrink_wrap::prelude::*;
use ww_tape::{Element, ItemNum, Sample, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::engine::{Stepper, Threads};
use crate::settings::Settings;
use crate::track::{FrequencyAxis, grid_def, level_of};
use crate::{Error, Part};

/// The id of the producer in its runs' records.
pub const PRODUCER: &str = "eventfull_spectrogram";

/// Input samples one read takes at least, unless the end the reader holds or the stretch's end comes first.
const READ_SAMPLES: u64 = 1 << 21;

/// Samples a thread transforms in a batch, at least: a batch takes as many time steps of every thread as make that
/// much FFT work, so a small FFT's steps are woken for as rarely as a large one's.
const WORK_A_THREAD: u64 = 1 << 16;

/// Most powers a batch of time steps holds, 64 MiB of them: a batch of an FFT's largest sizes takes fewer steps, and
/// as many threads as it has steps.
const BATCH_POWERS_MAX: u64 = 1 << 24;

/// How far a [Producer::catch_up] got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// The input's samples the reader held when the call began: sealed, or open in this process.
    pub sealed: u64,
    /// The input's next sample to read: all before it are in the result or before a gap.
    pub read: u64,
    /// The time steps written so far.
    pub steps: u64,
}

impl Progress {
    /// Samples of the input the reader holds, not read yet: how far the result lags.
    pub fn lag(&self) -> u64 {
        self.sealed.saturating_sub(self.read)
    }
}

/// The writer of the result's run: in a bare project file, or registered with a [Store] that reads it live.
enum Writer {
    /// Begun with [Producer::begin]: the run is in the file, and a store open on it learns of it at its next open.
    File(RunWriter),
    /// Begun with [Producer::begin_on]: the store's readers and timeline see the run as it grows.
    Store(StoreWriter),
}

impl Writer {
    fn get(&self) -> &RunWriter {
        match self {
            Self::File(w) => w,
            Self::Store(w) => w,
        }
    }

    fn get_mut(&mut self) -> &mut RunWriter {
        match self {
            Self::File(w) => w,
            Self::Store(w) => w,
        }
    }

    fn close(self) -> Result<RunClosed, StoreError> {
        match self {
            Self::File(mut w) => w.close(CloseAs::Closed),
            Self::Store(mut w) => w.close(CloseAs::Closed),
        }
    }
}

/// The result's grid track as its precision holds it.
enum Grid {
    /// f32 linear power.
    Power(GridWriter<f32>),
    /// i16 levels in steps of `10^exponent` dB, a time step's levels converted in `levels`.
    Levels {
        writer: GridWriter<i16>,
        exponent: i8,
        levels: Vec<i16>,
    },
}

impl Grid {
    /// The grid track `def` of `run`, its first time step at `tick`.
    fn add(run: &mut RunWriter, def: &TrackDefOwned, settings: &Settings, tick: Tick) -> Result<Self, StoreError> {
        Ok(match settings.precision.step_exponent() {
            Some(exponent) => Self::Levels {
                writer: run.add_grid_track::<i16>(def, tick, None)?,
                exponent,
                levels: Vec::new(),
            },
            None => Self::Power(run.add_grid_track::<f32>(def, tick, None)?),
        })
    }

    fn gap(&mut self, tick: Tick) -> Result<(), StoreError> {
        match self {
            Self::Power(w) => w.gap(tick),
            Self::Levels { writer, .. } => writer.gap(tick),
        }
    }

    /// Append the time steps of powers `powers`.
    fn push(&mut self, powers: &[f32]) -> Result<(), StoreError> {
        match self {
            Self::Power(w) => w.push(powers),
            Self::Levels { writer, exponent, levels } => {
                levels.clear();
                levels.extend(powers.iter().map(|p| level_of(*p, *exponent)));
                writer.push(levels)
            }
        }
    }

    fn seal(&mut self) -> Result<(), StoreError> {
        match self {
            Self::Power(w) => w.seal(),
            Self::Levels { writer, .. } => writer.seal(),
        }
    }
}

/// The spectrogram of one series track, written as it is read: a run of its own holding one grid track.
///
/// The producer reads the input's chunks and the open frames of its writer in this process, through the reader its
/// caller refreshes ([Store::refresh_held]), at its own pace: a recording never waits on it. Its time steps show to
/// readers of the store as they are written, sealed or not. Live, it lags by what [Progress::lag] says; after the recording, or behind it, [Self::catch_up] reads
/// on to the end, and [Self::catch_up_by] a bounded batch of it, so a caller can report progress or stop between
/// batches. Each stretch of the input (a time grid, contiguous samples) starts its time steps afresh; the steps of the
/// next stretch go on the result's next time grid ([GridWriter::gap]).
pub struct Producer {
    engine: Stepper,
    input: TrackId,
    /// Values a sample of the input holds: its channels' parts
    lanes: usize,
    /// The first value of the channel read
    lane: usize,
    scalar: Element,
    run: Writer,
    /// The result's track: made at the first time step, its first tick then known
    grid: Option<Grid>,
    def: TrackDefOwned,
    axis: FrequencyAxis,
    /// The input's next sample to read
    next: u64,
    /// The first sample of the input's stretch being read
    stretch: Option<u64>,
    /// The next time step starts a time grid
    regrid: bool,
    steps: u64,
    /// Time steps computed at once
    batch: u64,
    out: Vec<f32>,
    /// The input's clock, which the run's live edge is on
    clock: eventfull_time::Clock,
    /// The tick of the last time step written, up to which [Self::catch_up_by] sets the run's live edge
    written: Option<Tick>,
    /// The ticks of the input's samples read, from the first to after the last
    read_span: Option<TickSpan>,
    /// The input's samples read
    fed: u64,
}

/// The input's facts the producer needs: its definition, clock rate and shape.
struct InputFacts {
    def: TrackDefOwned,
    clock: eventfull_time::Clock,
    period: Ratio64,
    scalar: Element,
    complex: bool,
    lanes: usize,
}

/// Whether a producer reads tracks as `def` describes: a series of real or complex samples in signed integers of 8 to
/// 32 bits or floats, kept in the project and not in a media file.
pub fn reads(def: &TrackDefOwned) -> bool {
    series_of(def).is_ok()
}

/// The series `def` describes, its samples' scalar type and the scalars of a sample.
fn series_of(def: &TrackDefOwned) -> Result<(&ww_tape::GridDefOwned, Element, u32), Error> {
    let TrackKindOwned::Series(series) = &def.kind else {
        return Err(Error::Input("the input is not a series"));
    };
    if !series.axes.is_empty() {
        return Err(Error::Input("the input is a grid, not a series"));
    }
    if series.media.is_some() {
        return Err(Error::Input("the input's samples are in a media file"));
    }
    let ww_tape::ItemsOwned::Numbers { element, .. } = &def.items else {
        return Err(Error::Input("the input's items are not numbers"));
    };
    let parts = element.parts.0;
    let scalar = element.element().ok_or(Error::Input("the input's element has no scalar type"))?.scalar();
    if element.zero.is_some() || !matches!(scalar, Element::I8 | Element::I16 | Element::I32 | Element::F32 | Element::F64) {
        return Err(Error::Input("the input's samples are not signed integers of 8 to 32 bits or floats"));
    }
    if !(1..=2).contains(&parts) {
        return Err(Error::Input("the input's samples are real or complex"));
    }
    Ok((series, scalar, parts))
}

fn input_facts<P: PieceSources>(reader: &ChainReader<P>, input: TrackId, channel: u32) -> Result<InputFacts, Error> {
    let described = reader.described();
    let def = described.track_by_id(input).ok_or(Error::Input("the reader holds no such track"))?.clone();
    let (series, scalar, parts) = series_of(&def)?;
    let period = series.period;
    if channel >= series.channels.0 {
        return Err(Error::Input("the input has no such channel"));
    }
    let clock = described
        .clocks
        .get(&def.clock.get())
        .ok_or(Error::Input("the input's clock is not described"))?
        .clone();
    let lanes = usize::try_from(series.channels.0 * parts).expect("lanes of a sample fit memory");
    Ok(InputFacts { period, scalar, complex: parts == 2, lanes, clock, def })
}

/// What a producer computes before its run begins: the input's facts, the engine, the axis and the time step.
struct Planned {
    facts: InputFacts,
    engine: Stepper,
    axis: FrequencyAxis,
    /// Ticks of the input's clock from a time step to the next
    period: Ratio64,
    settings: Settings,
    /// Time steps computed at once
    batch: u64,
}

impl Planned {
    /// The plan of the spectrogram of `input` read through `reader` with `settings` on `threads`.
    ///
    /// # Panics
    ///
    /// Never: a checked step is at least one sample.
    fn of<P: PieceSources>(reader: &ChainReader<P>, input: TrackId, settings: Settings, threads: Threads) -> Result<Self, Error> {
        settings.check().map_err(Error::Settings)?;
        let facts = input_facts(reader, input, settings.channel)?;
        let batch = batch_of(&settings, facts.complex, threads.width());
        let engine = Stepper::new(settings, facts.complex, threads).map_err(Error::Settings)?;
        let rate = facts
            .clock
            .ticks_per_second()
            .checked_div(facts.period)
            .ok_or(Error::Input("a sample rate past 64 bits"))?;
        let axis = FrequencyAxis::of(&settings, rate, facts.complex)?;
        let period = facts
            .period
            .checked_mul(Ratio64::int(u64::from(settings.step)).expect("a step of at least one sample"))
            .ok_or(Error::Input("a time step past 64 bits of ticks"))?;
        Ok(Self { facts, engine, axis, period, settings, batch })
    }

    /// The producer writing its run through `run`, begun with the plan's record.
    ///
    /// # Panics
    ///
    /// Never: a channel index fits a `usize`.
    fn begin(self, mut run: Writer, input: TrackId) -> Result<Producer, Error> {
        let clock = run.get_mut().add_clock(&self.facts.clock)?;
        let def = grid_def(&self.facts.def, 1, clock, &self.axis, &self.settings, self.period);
        let per_channel = if self.facts.complex { 2 } else { 1 };
        Ok(Producer {
            engine: self.engine,
            input,
            lanes: self.facts.lanes,
            lane: usize::try_from(self.settings.channel).expect("a channel index") * per_channel,
            scalar: self.facts.scalar,
            run,
            grid: None,
            def,
            axis: self.axis,
            next: 0,
            stretch: None,
            regrid: true,
            steps: 0,
            batch: self.batch,
            out: Vec::new(),
            clock: self.facts.clock,
            written: None,
            read_span: None,
            fed: 0,
        })
    }
}

/// The time steps of a batch of `settings` over a real or a `complex` input on `threads` threads: [WORK_A_THREAD]
/// samples transformed a thread, at most [BATCH_POWERS_MAX] powers and at least one step. The engine runs a batch on
/// at most one thread a step.
fn batch_of(settings: &Settings, complex: bool, threads: usize) -> u64 {
    let bins = crate::engine::bins(settings, complex) as u64;
    let work = u64::from(settings.frames()) * u64::from(settings.fft);
    let a_thread = WORK_A_THREAD.div_ceil(work).max(1);
    a_thread.saturating_mul(threads.max(1) as u64).min(BATCH_POWERS_MAX / bins).max(1)
}

/// The record of the spectrogram run of track `def` on `clock` of run `input_run` with `settings`, over their span.
fn record(input_run: RunId, (def, clock): (&TrackDefOwned, ClockKey), settings: &Settings) -> Result<RunRecordOwned, Error> {
    let version = |s: &str| s.parse::<u32>().expect("cargo's version numbers");
    let krate = FullVersionOwned::new(
        PRODUCER.into(),
        VersionOwned::new(
            version(env!("CARGO_PKG_VERSION_MAJOR")),
            version(env!("CARGO_PKG_VERSION_MINOR")),
            version(env!("CARGO_PKG_VERSION_PATCH")),
        ),
    );
    let settings_type = ww_tape::TypeRefOwned {
        bundle: Vec::new(),
        krate: krate.clone(),
        path: "Settings".into(),
        wire: None,
    };
    let value = settings.to_ww_bytes_owned().map_err(|e| Error::Store(StoreError::Encode(e)))?;
    let dims = def.dimensions.iter().map(|d| (d.name.clone(), d.value.clone()));
    let identity = TrackIdentityOwned::new(def.key.0, dims).ok_or(Error::Input("the input's dimensions are not unique"))?;
    Ok(RunRecordOwned {
        producer: ProducerOwned { id: PRODUCER.into(), version: krate, git_sha: String::new() },
        settings: Some(ww_tape::TypedItemOwned { ty: settings_type, value }),
        inputs: vec![InputReadOwned {
            run: input_run,
            tracks: vec![TrackReadOwned {
                identity,
                range: settings.span.map(|span| ClockSpan { clock, span }),
            }],
            last_close: None,
        }],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    })
}

impl Producer {
    /// Begin the spectrogram of series track `input` of run `input_run`, read through `reader`, as a run of
    /// `project` written with `options`, computed on `threads`. Its record names the input and the
    /// settings: the same input with the same settings is the same run, other settings another.
    ///
    /// A [Store] open on `project` does not see this run until it opens the file again: begin it with
    /// [Self::begin_on] there.
    pub fn begin<P: PieceSources>(
        project: &ProjectFile,
        input_run: RunId,
        reader: &ChainReader<P>,
        input: TrackId,
        settings: Settings,
        options: RunOptions,
        threads: Threads,
    ) -> Result<Self, Error> {
        let planned = Planned::of(reader, input, settings, threads)?;
        let run = RunWriter::begin_in(project, &record(input_run, (&planned.facts.def, planned.facts.clock.key()), &settings)?, options)?;
        planned.begin(Writer::File(run), input)
    }

    /// [Self::begin] as a run of `store`, registered with it before anything is written: its readers and timeline see
    /// the result grow, and [Store::set_current] shows it over its track once [Self::track] names one.
    pub fn begin_on<P: PieceSources>(
        store: &Store,
        input_run: RunId,
        reader: &ChainReader<P>,
        input: TrackId,
        settings: Settings,
        options: RunOptions,
        threads: Threads,
    ) -> Result<Self, Error> {
        let planned = Planned::of(reader, input, settings, threads)?;
        let run = store.begin_run(&record(input_run, (&planned.facts.def, planned.facts.clock.key()), &settings)?, options)?;
        planned.begin(Writer::Store(run), input)
    }

    /// The result's track definition.
    pub fn def(&self) -> &TrackDefOwned {
        &self.def
    }

    /// The result's frequency axis.
    pub fn axis(&self) -> &FrequencyAxis {
        &self.axis
    }

    /// The result's run.
    pub fn run(&self) -> &RunWriter {
        self.run.get()
    }

    /// The result's track, once the first time step made it; None before.
    pub fn track(&self) -> Option<TrackId> {
        self.grid.as_ref().map(|_| eventfull_store::describe::track_def_id(&self.def))
    }

    /// Read the input's samples `reader` holds from where the last call stopped and write every whole time step they
    /// make. Returns at their end; a caller following a live input refreshes `reader` ([Store::refresh_held]) and calls
    /// again.
    pub fn catch_up<P: PieceSources>(&mut self, reader: &ChainReader<P>) -> Result<Progress, Error> {
        self.catch_up_by(reader, u64::MAX)
    }

    /// [Self::catch_up] of at most `samples_max` of the input's samples, so a caller can report progress or stop
    /// between batches. The time steps they complete are written, and the run's live edge ([RunWriter::cover_to])
    /// moves to the last one's tick, so a timeline shows how far it has come (TL-243); [Progress::lag] says what is
    /// left.
    pub fn catch_up_by<P: PieceSources>(&mut self, reader: &ChainReader<P>, samples_max: u64) -> Result<Progress, Error> {
        let sealed = reader.sealed_end(self.input)?.items;
        let until = sealed.min(self.next.saturating_add(samples_max));
        let read = match self.scalar {
            Element::I8 => self.read::<i8, P>(reader, until),
            Element::I16 => self.read::<i16, P>(reader, until),
            Element::I32 => self.read::<i32, P>(reader, until),
            Element::F32 => self.read::<f32, P>(reader, until),
            _ => self.read::<f64, P>(reader, until),
        };
        read?;
        if let Some(t) = self.written {
            self.run.get().cover_to(&self.clock, t);
        }
        Ok(Progress { sealed, read: self.next, steps: self.steps })
    }

    /// Read the input's samples up to `until` and write the whole time steps they make.
    fn read<T: Part + Sample, P: PieceSources>(&mut self, reader: &ChainReader<P>, until: u64) -> Result<(), Error> {
        if self.next >= until {
            return Ok(());
        }
        let (timeline, _damage) = reader.series_timeline(self.input)?;
        let mut buf: Vec<T> = Vec::new();
        while self.next < until {
            let Some(stretch) = timeline.stretch_of(ItemNum::new(self.next)).copied() else {
                // samples the input lost: on at its next stretch
                match timeline.stretches().iter().find(|s| s.first_item.get() > self.next) {
                    Some(s) => {
                        self.next = s.first_item.get();
                        continue;
                    }
                    None => break,
                }
            };
            let (from, to) = eventfull_follow::within(&stretch, timeline.period(), self.engine.settings().span);
            if self.next < from || self.next >= to {
                // samples outside the span: on at its first in this stretch, else past the stretch
                self.next = if self.next < from && from < to {
                    from
                } else {
                    stretch.end_item.get()
                }
                .min(until);
                continue;
            }
            if self.stretch != Some(stretch.first_item.get()) {
                self.stretch = Some(stretch.first_item.get());
                self.engine.restart(self.next);
                self.regrid = true;
            }
            let read = READ_SAMPLES.max(self.batch * u64::from(self.engine.settings().step));
            let end = stretch.end_item.get().min(to).min(until).min(self.next.saturating_add(read));
            let (engine, regrid) = (&mut self.engine, &mut self.regrid);
            let (lanes, lane, complex) = (self.lanes, self.lane, engine.complex());
            reader.visit_samples::<T>(self.input, Some(self.next..end), &mut buf, |first, values, _suspect| {
                if first != engine.end() {
                    // samples lost inside a stretch: a new time grid after them
                    engine.restart(first);
                    *regrid = true;
                }
                // each piece starts at the channel's lanes of one sample
                let frames = values.get(lane..).unwrap_or_default().chunks(lanes);
                if complex {
                    engine.feed_complex(frames.filter_map(|v| match v {
                        [re, im, ..] => Some(Complex { re: re.unit(), im: im.unit() }),
                        _ => None,
                    }));
                } else {
                    engine.feed_real(frames.filter_map(|v| v.first().map(|v| v.unit())));
                }
            })?;
            let period = timeline.period();
            let ticks = (stretch.grid.tick(period, ItemNum::new(self.next)), stretch.grid.tick(period, ItemNum::new(end)));
            if let (Some(first), Some(after)) = ticks {
                let start = self.read_span.map_or(Tick(first), TickSpan::start);
                let span = TickSpan::new(start, Tick(after));
                debug_assert!(span.is_some(), "the input's ticks rise with its samples");
                self.read_span = span.or(self.read_span);
            }
            self.fed += end - self.next;
            self.next = end;
            self.emit(&timeline)?;
        }
        Ok(())
    }

    /// Compute and write every whole time step the engine holds.
    fn emit(&mut self, timeline: &ww_tape::SeriesTimeline) -> Result<(), Error> {
        let batch = self.batch;
        while self.engine.ready() > 0 {
            let first = self.engine.next_start();
            self.out.clear();
            let n = self.engine.compute(batch, &mut self.out);
            if self.regrid {
                // a step's tick is its centre's, floored to a tick of the input's
                let centre = first + self.engine.settings().span() / 2;
                let tick = timeline.tick(ItemNum::new(centre)).ok_or(Error::Input("a time step past the input's ticks"))?;
                match &mut self.grid {
                    None => self.grid = Some(Grid::add(self.run.get_mut(), &self.def, self.engine.settings(), Tick(tick))?),
                    Some(g) => g.gap(Tick(tick))?,
                }
                self.regrid = false;
            }
            self.grid.as_mut().expect("made above").push(&self.out)?;
            self.steps += n;
            // the last step's centre, as a step's tick is
            let last = first + (n.saturating_sub(1)) * u64::from(self.engine.settings().step) + self.engine.settings().span() / 2;
            self.written = timeline.tick(ItemNum::new(last)).map(Tick).or(self.written);
        }
        Ok(())
    }

    /// Seal the time steps written: a reader of the project file finds them. Readers of the store see them without it;
    /// a writer seals by itself as they add up.
    pub fn seal(&mut self) -> Result<(), Error> {
        if let Some(g) = &mut self.grid {
            g.seal()?;
        }
        Ok(())
    }

    /// The input ends where the reads stopped. An input whose samples made no time step, shorter than one frame, gets
    /// the grid track, empty, and a note over the samples read that says so ([RunWriter::note]): its lane shows why it
    /// is empty. Nothing for an input that made a time step or had no sample. [Self::finish] calls it.
    pub fn end(&mut self) -> Result<(), Error> {
        let Some(span) = self.read_span.filter(|_| self.grid.is_none()) else {
            return Ok(());
        };
        let frame = self.engine.settings().span();
        let text = format!("shorter than one frame: {} of {frame} samples", self.fed);
        // given first, the note is written with the track's definition
        self.run.get().note(eventfull_store::describe::track_def_id(&self.def), span, &text)?;
        let mut grid = Grid::add(self.run.get_mut(), &self.def, self.engine.settings(), span.start())?;
        grid.seal()?;
        self.grid = Some(grid);
        Ok(())
    }

    /// Close the result's run: the time steps written are its whole result. An input shorter than one frame ends
    /// with a note ([Self::end]).
    pub fn finish(mut self) -> Result<RunClosed, Error> {
        self.end()?;
        drop(self.grid.take());
        Ok(self.run.close()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_holds_the_same_fft_work_a_thread_at_any_size() {
        let real = |fft| Settings::stft(fft, fft / 2);
        assert_eq!(batch_of(&real(4096), false, 8), 128, "16 steps of 4096 samples a thread");
        assert_eq!(batch_of(&real(256), false, 8), 2048, "256 steps of 256 samples a thread");
        assert_eq!(batch_of(&real(4096), false, 0), 16, "at least one thread");
        assert_eq!(batch_of(&Settings::averaged(1024, 8192, 512), false, 1), 5, "15 frames a step");
    }

    #[test]
    fn a_batch_of_the_largest_ffts_holds_fewer_steps() {
        let real = |fft| Settings::stft(fft, fft / 2);
        assert_eq!(batch_of(&real(crate::FFT_MAX), false, 8), 3, "64 MiB of powers: 3 steps of 2^22 + 1 bins");
        assert_eq!(batch_of(&real(crate::FFT_MAX), true, 8), 2, "2 steps of 2^23 bins");
        assert_eq!(batch_of(&real(crate::FFT_MAX), true, 1), 1, "one step a thread");
    }
}
