//! The producer over the store: the inputs' samples read in order, the result's made of them written as a
//! series track of a run of its own.

use eventfull_core::{ClockSpan, RunId, TrackId};
use eventfull_follow::{InputError, Progress};
use eventfull_store::{ChainReader, CloseAs, PieceSources, RunClosed, RunOptions, SeriesChain, SeriesWriter, Store, StoreWriter};
use eventfull_time::Tick;
use exact_units::Ratio64;
use ww_tape::samples::Scalar;
use ww_tape::{ItemNum, Sample, SeriesGrid, SeriesStretch, TrackDefOwned};

use crate::input::Source;
use crate::settings::SettingsOwned;
use crate::track::series_def;
use crate::{Error, Op};

/// The id of the producer in its runs' records.
pub const PRODUCER: &str = "eventfull_series_op";

/// Input samples one read takes at most before they are written.
const READ_SAMPLES: u64 = 1 << 16;

/// A series track made from series tracks, written as their samples are read: a run of its own holding one series.
///
/// The producer reads what its caller's readers hold, sealed samples and the open frames they were given
/// ([Store::refresh_held]), at its own pace: a recording never waits on it. Any series without axes whose samples are in chunks is an input: a sound, an ADC's channels, a
/// CSV import's columns.
pub struct Producer {
    source: Source,
    settings: SettingsOwned,
    /// The input's next sample to read
    next: u64,
    /// The input grid of the last sample written and the input sample the result goes on with
    last: Option<(SeriesGrid, u64)>,
    run: StoreWriter,
    def: TrackDefOwned,
    series: SeriesWriter,
    written: u64,
}

impl Producer {
    /// Begin `settings` over `inputs`, one per track the operation takes ([Op::inputs]): each a run, the reader of
    /// its chain and a series track it holds, as a run of `store` written with `options`. Its record names the input
    /// and the settings: the same input with the same settings is the same run, other settings another.
    ///
    /// # Errors
    ///
    /// [Error::Inputs] for another number of inputs, [Error::Input] for an input that is not a series the operation
    /// reads (a channel past the input's), [Error::Settings] for settings out of range, the store's when it refuses
    /// the run (the same input and settings again).
    pub fn begin<P: PieceSources>(
        store: &Store,
        inputs: &[(RunId, &ChainReader<P>, TrackId)],
        settings: &SettingsOwned,
        mut options: RunOptions,
    ) -> Result<Self, Error> {
        settings.check().map_err(Error::Settings)?;
        let &[(input_run, reader, track)] = inputs else {
            return Err(Error::Inputs { takes: settings.op.inputs(), given: inputs.len() });
        };
        let source = Source::of(reader, track).map_err(Error::Input)?;
        match settings.op {
            Op::Channel(n) if n >= source.channels => return Err(Error::Input(InputError::Channel)),
            Op::Channel(_) => {}
            Op::Unknown(_) => return Err(Error::Settings(crate::SettingsError::Op)),
        }
        eventfull_follow::carry(&source.def, &reader.described().bundles, &mut options);
        let range = settings.span.map(|span| ClockSpan { clock: source.clock.key(), span });
        let krate = eventfull_follow::producer_crate!(crate, eventfull_follow::COMMIT);
        let record =
            eventfull_follow::record(PRODUCER, &krate, settings, (input_run, &source.def), range, &mut options).map_err(Error::Record)?;
        let mut run = store.begin_run(&record, options)?;
        let clock = run.add_clock(&source.clock)?;
        let def = series_def(&source.def, (1, clock), settings).ok_or(Error::Input(InputError::NotSeries))?;
        // the first sample's tick is learnt with it: a restart before the first sample names it
        let series = run.add_series_track(&def, Tick(0), None, SeriesChain::Shared)?;
        Ok(Self {
            source,
            settings: settings.clone(),
            next: 0,
            last: None,
            run,
            def,
            series,
            written: 0,
        })
    }

    /// The track of result run `run` in `store` over `inputs`, each a run and its track, with `settings`, also before
    /// the producer begins; None where the store does not describe an input or the run's clock.
    pub fn track_of(store: &Store, run: RunId, inputs: &[(RunId, TrackId)], settings: &SettingsOwned) -> Option<TrackId> {
        let &[(input_run, input)] = inputs else { return None };
        let input_def = store.described(input_run).ok()?.track_by_id(input)?.clone();
        let described = store.described(run).ok()?;
        let (&number, _) = described.clocks.iter().next()?;
        let def = series_def(&input_def, (1, number), settings)?;
        Some(eventfull_store::describe::track_def_id(&def))
    }

    /// The first input.
    pub fn source(&self) -> &Source {
        &self.source
    }

    /// The result's track. [Store::set_current] shows the run over it.
    pub fn track(&self) -> TrackId {
        self.series.id()
    }

    /// The result's track definition.
    pub fn def(&self) -> &TrackDefOwned {
        &self.def
    }

    /// The result's run.
    pub fn run(&self) -> &StoreWriter {
        &self.run
    }

    /// Samples written so far.
    pub fn written(&self) -> u64 {
        self.written
    }

    /// Read the inputs' samples `readers` hold, one reader per input as [Self::begin] took them, from where the last
    /// call stopped, and write the result's: sealed samples and the open frames a reader was given. Returns at their
    /// end; a caller following a live input refreshes the readers ([Store::refresh_held]) and calls again.
    ///
    /// # Errors
    ///
    /// [Error::Inputs] for another number of readers; the store's when an input does not read or a sample is not
    /// written.
    pub fn catch_up<P: PieceSources>(&mut self, readers: &[&ChainReader<P>]) -> Result<Progress, Error> {
        self.catch_up_by(readers, u64::MAX)
    }

    /// [Self::catch_up] of at most `samples_max` of the input's samples, so a caller can report progress or stop
    /// between batches; [Progress::lag] says what is left. A damaged chunk stops a read in
    /// [ReadMode::Prefix](eventfull_store::ReadMode::Prefix) before it: the lag stays.
    ///
    /// # Errors
    ///
    /// As [Self::catch_up].
    pub fn catch_up_by<P: PieceSources>(&mut self, readers: &[&ChainReader<P>], samples_max: u64) -> Result<Progress, Error> {
        let &[reader] = readers else {
            return Err(Error::Inputs { takes: self.settings.op.inputs(), given: readers.len() });
        };
        let sealed = reader.sealed_end(self.source.track)?.items;
        let stop = sealed.min(self.next.saturating_add(samples_max));
        match self.source.element.scalar() {
            Scalar::Bool => self.copy::<bool, P>(reader, stop),
            Scalar::I8 => self.copy::<i8, P>(reader, stop),
            Scalar::I16 => self.copy::<i16, P>(reader, stop),
            Scalar::I32 => self.copy::<i32, P>(reader, stop),
            Scalar::I64 => self.copy::<i64, P>(reader, stop),
            Scalar::U8 => self.copy::<u8, P>(reader, stop),
            Scalar::U16 => self.copy::<u16, P>(reader, stop),
            Scalar::U32 => self.copy::<u32, P>(reader, stop),
            Scalar::U64 => self.copy::<u64, P>(reader, stop),
            Scalar::F32 => self.copy::<f32, P>(reader, stop),
            Scalar::F64 => self.copy::<f64, P>(reader, stop),
        }?;
        Ok(Progress { sealed, read: self.next })
    }

    /// Read the input's samples up to `stop` in scalars `T`, and write the result's.
    fn copy<T: Sample + Send + Sync + 'static, P: PieceSources>(&mut self, reader: &ChainReader<P>, stop: u64) -> Result<(), Error> {
        if self.next >= stop {
            return Ok(());
        }
        let track = self.source.track;
        let (timeline, _damage) = reader.series_timeline(track)?;
        let period = timeline.period();
        let (op, shape) = (self.settings.op, self.source.lanes());
        let (mut buf, mut out) = (Vec::<T>::new(), Vec::<T>::new());
        while self.next < stop {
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
            let (from, to) = eventfull_follow::within(&stretch, period, self.settings.span);
            if self.next < from || self.next >= to {
                // samples outside the span: on at its first in this stretch, else past the stretch
                self.next = if self.next < from && from < to {
                    from
                } else {
                    stretch.end_item.get()
                }
                .min(stop);
                continue;
            }
            let end = stretch.end_item.get().min(to).min(stop).min(self.next.saturating_add(READ_SAMPLES));
            let mut failed = None;
            let (series, last, written) = (&mut self.series, &mut self.last, &mut self.written);
            let visited = reader.visit_samples::<T>(track, Some(self.next..end), &mut buf, |first, values, _suspect| {
                if failed.is_some() {
                    return;
                }
                out.clear();
                op.apply(shape, values, &mut out);
                let samples = (values.len() / shape.0.max(1)) as u64;
                if samples == 0 {
                    return;
                }
                match go_on(series, *last, (&stretch, period), first).and_then(|()| Ok(series.push_samples(&out)?)) {
                    Ok(()) => {
                        *last = Some((stretch.grid, first + samples));
                        *written += samples;
                    }
                    Err(e) => failed = Some(e),
                }
            })?;
            if let Some(e) = failed {
                return Err(e);
            }
            if visited.stopped.is_some() {
                // a damaged chunk: on after the last sample written, at the next call
                self.next = self.last.map_or(self.next, |(_, fed)| fed.max(self.next));
                break;
            }
            self.next = end;
        }
        Ok(())
    }

    /// Seal what is written: a reader of the project finds it.
    ///
    /// # Errors
    ///
    /// The store's when the seal is refused.
    pub fn seal(&mut self) -> Result<(), Error> {
        Ok(self.series.seal()?)
    }

    /// Seal what is written and close the result's run: what is written is its whole result.
    ///
    /// # Errors
    ///
    /// The store's when the seal is refused or the run does not close.
    pub fn finish(mut self) -> Result<RunClosed, Error> {
        self.series.seal()?;
        drop(self.series);
        Ok(self.run.close(CloseAs::Closed)?)
    }
}

/// Make `series` go on with input sample `first` of `stretch`, on a series of `period` ticks a sample, after the
/// input grid and the input sample of `last`: as it is when it follows on the same grid at the same scale, at the
/// stretch's scale when only that changed, else on a new grid at the sample's tick.
fn go_on(
    series: &mut SeriesWriter,
    last: Option<(SeriesGrid, u64)>,
    (stretch, period): (&SeriesStretch, Ratio64),
    first: u64,
) -> Result<(), Error> {
    let grid = stretch.grid;
    match last {
        Some((g, fed)) if fed == first && g == grid => Ok(()),
        Some((g, fed)) if fed == first && g.same_grid(&grid) => Ok(series.rescale(grid.scale)?),
        _ => {
            let tick = grid.tick(period, ItemNum::new(first)).ok_or(Error::Tick { sample: first })?;
            Ok(series.restart(Tick(tick), grid.scale)?)
        }
    }
}
