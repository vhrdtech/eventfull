//! The producer over the store: a series track read from its sealed chunks, its spectrogram written as a grid track of
//! a run of its own.

use eventfull_core::{InputReadOwned, ProducerOwned, RunId, RunRecordOwned, TrackId, TrackIdentityOwned, TrackReadOwned};
use eventfull_dsp::Complex;
use eventfull_store::{ChainReader, CloseAs, GridWriter, PieceSources, ProjectFile, RunClosed, RunOptions, RunWriter, StoreError};
use eventfull_time::Tick;
use exact_units::Ratio64;
use shrink_wrap::prelude::*;
use ww_tape::{Element, ItemNum, Sample, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::engine::Stepper;
use crate::settings::Settings;
use crate::track::{FrequencyAxis, grid_def};
use crate::{Error, Part};

/// The id of the producer in its runs' records.
pub const PRODUCER: &str = "eventfull_spectrogram";

/// Input samples one read takes at least, unless the sealed end or the stretch's end comes first.
const READ_SAMPLES: u64 = 1 << 21;

/// Time steps computed at once a thread: a read takes the samples of as many steps of every thread, so the threads
/// share a batch.
const STEPS_A_THREAD: u64 = 4;

/// How far a [Producer::catch_up] got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// The input's samples sealed when the call began.
    pub sealed: u64,
    /// The input's next sample to read: all before it are in the result or before a gap.
    pub read: u64,
    /// The time steps written so far.
    pub steps: u64,
}

impl Progress {
    /// Sealed samples of the input not read yet: how far the result lags.
    pub fn lag(&self) -> u64 {
        self.sealed.saturating_sub(self.read)
    }
}

/// The spectrogram of one series track, written as it is read: a run of its own holding one grid track.
///
/// The producer reads only sealed chunks, through the reader its caller refreshes, at its own pace: a recording never
/// waits on it. Live, it lags by what [Progress::lag] says; after the recording, or behind it, [Self::catch_up] reads
/// on to the end. Each stretch of the input (a time grid, contiguous samples) starts its time steps afresh; the steps of
/// the next stretch go on the result's next time grid ([GridWriter::gap]).
pub struct Producer {
    engine: Stepper,
    input: TrackId,
    /// Values a sample of the input holds: its channels' parts
    lanes: usize,
    /// The first value of the channel read
    lane: usize,
    scalar: Element,
    run: RunWriter,
    /// The result's track: made at the first time step, its first tick then known
    grid: Option<GridWriter<f32>>,
    def: TrackDefOwned,
    axis: FrequencyAxis,
    /// The input's next sample to read
    next: u64,
    /// The first sample of the input's stretch being read
    stretch: Option<u64>,
    /// The next time step starts a time grid
    regrid: bool,
    steps: u64,
    threads: usize,
    out: Vec<f32>,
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

fn input_facts<P: PieceSources>(reader: &ChainReader<P>, input: TrackId, channel: u32) -> Result<InputFacts, Error> {
    let described = reader.described();
    let def = described.track_by_id(input).ok_or(Error::Input("the reader holds no such track"))?.clone();
    let TrackKindOwned::Series(series) = &def.kind else {
        return Err(Error::Input("the input is not a series"));
    };
    if !series.axes.is_empty() {
        return Err(Error::Input("the input is a grid, not a series"));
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
    if channel >= series.channels.0 {
        return Err(Error::Input("the input has no such channel"));
    }
    let clock = described
        .clocks
        .get(&def.clock.get())
        .ok_or(Error::Input("the input's clock is not described"))?
        .clone();
    let lanes = usize::try_from(series.channels.0 * parts).expect("lanes of a sample fit memory");
    Ok(InputFacts {
        period: series.period,
        scalar,
        complex: parts == 2,
        lanes,
        clock,
        def,
    })
}

/// The record of the spectrogram run of track `def` of run `input_run` with `settings`.
fn record(input_run: RunId, def: &TrackDefOwned, settings: &Settings) -> Result<RunRecordOwned, Error> {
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
            tracks: vec![TrackReadOwned { identity, range: None }],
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
    /// `project` written with `options`, computed on up to `threads` threads. Its record names the input and the
    /// settings: the same input with the same settings is the same run, other settings another.
    ///
    /// # Panics
    ///
    /// Never: a checked step is at least one sample, a channel index fits a `usize`.
    pub fn begin<P: PieceSources>(
        project: &ProjectFile,
        input_run: RunId,
        reader: &ChainReader<P>,
        input: TrackId,
        settings: Settings,
        options: RunOptions,
        threads: usize,
    ) -> Result<Self, Error> {
        settings.check().map_err(Error::Settings)?;
        let facts = input_facts(reader, input, settings.channel)?;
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
        let mut run = RunWriter::begin_in(project, &record(input_run, &facts.def, &settings)?, options)?;
        let clock = run.add_clock(&facts.clock)?;
        let def = grid_def(&facts.def, 1, clock, &axis, &settings, period);
        Ok(Self {
            engine,
            input,
            lanes: facts.lanes,
            lane: usize::try_from(settings.channel).expect("a channel index") * if facts.complex { 2 } else { 1 },
            scalar: facts.scalar,
            run,
            grid: None,
            def,
            axis,
            next: 0,
            stretch: None,
            regrid: true,
            steps: 0,
            threads: threads.max(1),
            out: Vec::new(),
        })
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
        &self.run
    }

    /// Read the input's samples sealed in `reader` from where the last call stopped and write every whole time step
    /// they make. Returns at the sealed end; a caller following a live input refreshes `reader` and calls again.
    pub fn catch_up<P: PieceSources>(&mut self, reader: &ChainReader<P>) -> Result<Progress, Error> {
        let sealed = reader.sealed_end(self.input)?.items;
        let progress = match self.scalar {
            Element::I8 => self.read::<i8, P>(reader, sealed),
            Element::I16 => self.read::<i16, P>(reader, sealed),
            Element::I32 => self.read::<i32, P>(reader, sealed),
            Element::F32 => self.read::<f32, P>(reader, sealed),
            _ => self.read::<f64, P>(reader, sealed),
        }?;
        Ok(progress)
    }

    fn read<T: Part + Sample, P: PieceSources>(&mut self, reader: &ChainReader<P>, sealed: u64) -> Result<Progress, Error> {
        if self.next >= sealed {
            return Ok(Progress { sealed, read: self.next, steps: self.steps });
        }
        let (timeline, _damage) = reader.series_timeline(self.input)?;
        let mut buf: Vec<T> = Vec::new();
        while self.next < sealed {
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
            if self.stretch != Some(stretch.first_item.get()) {
                self.stretch = Some(stretch.first_item.get());
                self.engine.restart(self.next);
                self.regrid = true;
            }
            let read = READ_SAMPLES.max(STEPS_A_THREAD * self.threads as u64 * u64::from(self.engine.settings().step));
            let end = stretch.end_item.get().min(sealed).min(self.next.saturating_add(read));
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
            self.next = end;
            self.emit(&timeline)?;
        }
        Ok(Progress { sealed, read: self.next, steps: self.steps })
    }

    /// Compute and write every whole time step the engine holds.
    fn emit(&mut self, timeline: &ww_tape::SeriesTimeline) -> Result<(), Error> {
        let batch = STEPS_A_THREAD * self.threads as u64;
        while self.engine.ready() > 0 {
            let first = self.engine.next_start();
            self.out.clear();
            let n = self.engine.compute(batch, &mut self.out);
            if self.regrid {
                // a step's tick is its centre's, floored to a tick of the input's
                let centre = first + self.engine.settings().span() / 2;
                let tick = timeline.tick(ItemNum::new(centre)).ok_or(Error::Input("a time step past the input's ticks"))?;
                match &mut self.grid {
                    None => self.grid = Some(self.run.add_grid_track::<f32>(&self.def, Tick(tick), None)?),
                    Some(g) => g.gap(Tick(tick))?,
                }
                self.regrid = false;
            }
            self.grid.as_mut().expect("made above").push(&self.out)?;
            self.steps += n;
        }
        Ok(())
    }

    /// Seal the time steps written: a reader of the project finds them.
    pub fn seal(&mut self) -> Result<(), Error> {
        if let Some(g) = &mut self.grid {
            g.seal()?;
        }
        Ok(())
    }

    /// Close the result's run: the time steps written are its whole result.
    pub fn finish(mut self) -> Result<RunClosed, Error> {
        drop(self.grid.take());
        Ok(self.run.close(CloseAs::Closed)?)
    }
}
