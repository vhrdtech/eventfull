//! The producer over the store: an events track's sealed items read in order, their counts per window written as a
//! series track of a run of its own.

use eventfull_core::{ClockSpan, RunId, TrackId};
use eventfull_field::{Field, FieldError, FilterOwned};
use eventfull_follow::{Cause, EventsInput, EventsProducer, InputError, InputReads, LateInput, Progress};
use eventfull_store::{ChainReader, CloseAs, PieceSources, RunClosed, RunOptions, SeriesChain, SeriesWriter, Store, StoreWriter, describe};
use eventfull_time::{Clock, Tick};
use exact_units::Ratio64;
use ww_self::signature::Resolve;
use ww_tape::TrackDefOwned;

use crate::Error;
use crate::counter::{Counter, Counts};
use crate::settings::{SettingsOwned, Windows};
use crate::track::series_def;

/// The id of the producer in its runs' records.
pub const PRODUCER: &str = "eventfull_rate";

/// Input items one read takes at most before the counts they close are written.
const READ_ITEMS: u64 = 1 << 16;

/// Samples of one count written in one push at most: a stretch of empty windows goes in pieces of this.
const SAME_SAMPLES_MAX: usize = 4096;

/// The rate of an events track, written as its windows close: a run of its own holding one series track of `u32`
/// counts, a sample per window at the window's start.
///
/// The producer reads only sealed items, through the reader its caller refreshes, at its own pace: a recording never
/// waits on it. A window is written once an item starts at or after its end; [Self::finish] writes the rest, through
/// the span's last window or the last item's. Any events track is an input: bursts, decoded frames, edges, log lines.
pub struct Producer {
    late: LateInput,
    counter: Counter,
    field: Option<(Field, FilterOwned)>,
    /// The input's next item to read
    next: u64,
    run: StoreWriter,
    def: TrackDefOwned,
    /// The result's track, there from the start; the first window written sets its first tick
    series: SeriesWriter,
    /// Windows closed, not written yet
    out: Vec<Counts>,
    written: u64,
    unread: u64,
}

impl Producer {
    /// Items not counted because their filter's field did not read: a payload that does not decode, or holds no
    /// number at the field's path.
    pub fn unread(&self) -> u64 {
        self.unread
    }

    /// Write the windows closed, the first of all at its own tick.
    fn write(&mut self) -> Result<(), Error> {
        if self.out.is_empty() {
            return Ok(());
        }
        if self.written == 0 {
            let first = self.counter.first_start().ok_or(Error::Count(crate::CountError::Range))?;
            self.series.gap(Tick(first))?;
        }
        let mut same = Vec::new();
        for c in self.out.drain(..) {
            let mut left = c.windows;
            while left > 0 {
                let n = usize::try_from(left).map_or(SAME_SAMPLES_MAX, |l| l.min(SAME_SAMPLES_MAX));
                same.clear();
                same.resize(n, c.count);
                self.series.push_samples(&same)?;
                left -= n as u64;
            }
            self.written += c.windows;
        }
        Ok(())
    }
}

impl EventsProducer for Producer {
    type Settings = SettingsOwned;
    type Error = Error;
    const PRODUCER: &'static str = PRODUCER;

    fn cause(error: &Error) -> Cause {
        match error {
            Error::Settings(_) => Cause::Settings,
            Error::Input(_) => Cause::Input,
            Error::Field(FieldError::Skipped(_)) => Cause::Unresolved,
            Error::Field(_) => Cause::Field,
            Error::Record(_) | Error::Store(_) | Error::Count(_) => Cause::Fault,
        }
    }

    /// A filter's field is read by the bundle of the item type the input's run holds, or by `eventfull_core`'s own for
    /// its types; without a filter `resolve` may be [no_resolve](ww_self::signature::no_resolve).
    fn begin<P: PieceSources>(
        store: &Store,
        (input_run, reader, input): (RunId, &ChainReader<P>, TrackId),
        settings: &SettingsOwned,
        mut options: RunOptions,
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, Error> {
        settings.check().map_err(Error::Settings)?;
        let EventsInput { def: input_def, clock, .. } = EventsInput::of(reader, input).map_err(Error::Input)?;
        let windows = Windows::new(settings.window, settings.step, clock.ticks_per_second().ok_or(Error::Input(InputError::Places))?)
            .map_err(Error::Settings)?;
        let field = match &settings.filter {
            Some(f) => Some((
                Field::new(&input_def, &reader.described().bundles, &f.field, resolve).map_err(Error::Field)?,
                f.clone(),
            )),
            None => None,
        };
        let range = settings.span.map(|span| ClockSpan { clock: clock.key(), span });
        let krate = eventfull_follow::producer_crate!(crate, eventfull_follow::COMMIT);
        let record =
            eventfull_follow::record(PRODUCER, &krate, settings, (input_run, &input_def), range, &mut options).map_err(Error::Record)?;
        let mut run = store.begin_run(&record, options)?;
        let number = run.add_clock(&clock)?;
        let def = Self::result_def(&input_def, (number, &clock), settings)?;
        // the first window's start is learnt with it
        let series = run.add_series_track(&def, Tick(0), None, SeriesChain::Shared)?;
        Ok(Self {
            late: LateInput::begin(store, (input_run, input)),
            counter: Counter::new(windows, settings.span),
            field,
            next: 0,
            run,
            def,
            series,
            out: Vec::new(),
            written: 0,
            unread: 0,
        })
    }

    /// A series of `u32` counts, a sample per step of the windows on the clock's ticks.
    fn result_def(input: &TrackDefOwned, (number, clock): (u32, &Clock), settings: &SettingsOwned) -> Result<TrackDefOwned, Error> {
        let windows = Windows::new(settings.window, settings.step, clock.ticks_per_second().ok_or(Error::Input(InputError::Places))?)
            .map_err(Error::Settings)?;
        let step = Ratio64::int(windows.step()).ok_or(Error::Settings(crate::SettingsError::Ticks))?;
        Ok(series_def(input, 1, number, (step, settings.instance)))
    }

    fn def(&self) -> &TrackDefOwned {
        &self.def
    }

    fn run(&self) -> &StoreWriter {
        &self.run
    }

    /// Windows written so far.
    fn written(&self) -> u64 {
        self.written
    }

    fn late_left(&self) -> u64 {
        self.late.left()
    }

    /// Writes every window they close.
    fn catch_up_by<P: PieceSources + Sync>(&mut self, reader: &ChainReader<P>, items_max: u64) -> Result<Progress, Error> {
        let InputReads { reads, end, sealed } = self.late.reads(&self.run, reader)?;
        // items a run kept in memory dropped are gone: on from the first held
        self.next = self.next.max(reads.first().unwrap_or(self.next));
        let end = end.min(self.next.saturating_add(items_max));
        while self.next < end {
            let batch = self.next..end.min(self.next.saturating_add(READ_ITEMS));
            match &self.field {
                None => {
                    let (counter, out) = (&mut self.counter, &mut self.out);
                    let mut failed = None;
                    reads.scan(batch.clone(), false, |times| {
                        for &start in times.starts {
                            if let Err(e) = counter.push(start, Some(0), out) {
                                failed = Some(e);
                                return core::ops::ControlFlow::Break(());
                            }
                        }
                        core::ops::ControlFlow::Continue(())
                    })?;
                    if let Some(e) = failed {
                        return Err(Error::Count(e));
                    }
                }
                Some((field, filter)) => {
                    for item in reads.iter_items(batch.clone())? {
                        let item = item?;
                        let passes = filter.passes_reading(field.read(&item.payload));
                        self.unread += u64::from(passes.is_none());
                        self.counter
                            .push(item.start, (passes == Some(true)).then_some(0), &mut self.out)
                            .map_err(Error::Count)?;
                    }
                }
            }
            self.next = batch.end;
            self.write()?;
        }
        self.late.count(&self.run)?;
        Ok(Progress { sealed, read: self.next })
    }

    fn seal(&mut self) -> Result<(), Error> {
        Ok(self.series.seal()?)
    }

    /// Writes every window left, through the span's last or the last item's. Without a span and without an item the
    /// track stays empty.
    fn finish(mut self) -> Result<RunClosed, Error> {
        self.counter.finish(&mut self.out).map_err(Error::Count)?;
        self.write()?;
        self.series.seal()?;
        drop(self.series);
        self.late.count(&self.run)?;
        self.late.note_left(&self.run, describe::track_def_id(&self.def))?;
        Ok(self.run.close(CloseAs::Closed)?)
    }
}
