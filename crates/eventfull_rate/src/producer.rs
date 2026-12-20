//! The producer over the store: an events track's sealed items read in order, their counts per window written as a
//! series track of a run of its own.

use eventfull_core::{ClockSpan, RunId, TrackId};
use eventfull_field::{Field, FilterOwned};
use eventfull_follow::Progress;
use eventfull_store::{ChainReader, CloseAs, PieceSources, RunClosed, RunOptions, SeriesChain, SeriesWriter, Store, StoreWriter};
use eventfull_time::Tick;
use exact_units::Ratio64;
use ww_self::signature::Resolve;
use ww_tape::{TrackDefOwned, TrackKindOwned};

use crate::counter::{Counter, Counts};
use crate::settings::{SettingsOwned, Windows};
use crate::track::series_def;
use crate::{Error, InputError};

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
    input: TrackId,
    counter: Counter,
    field: Option<(Field, FilterOwned)>,
    /// The input's next item to read
    next: u64,
    run: StoreWriter,
    def: TrackDefOwned,
    /// The result's track, added with the first window written
    series: Option<SeriesWriter>,
    /// Windows closed, not written yet
    out: Vec<Counts>,
    written: u64,
    unread: u64,
}

impl Producer {
    /// Begin the rate of events track `input` of run `input_run`, read through `reader`, as a run of `store` written
    /// with `options`. Its record names the input and the settings: the same input with the same settings is the same
    /// run, other settings another.
    ///
    /// A filter's field is read by the bundle of the item type the input's run holds, or by `eventfull_core`'s own for
    /// its types. A bundle leaves out the definitions known from other crates' API snapshots (`exact_units`' `Fixed` of
    /// a burst's peak); `resolve` finds those snapshots by crate version: a host's `ww_snapshots::Resolver`, or
    /// [no_resolve](ww_self::signature::no_resolve) without a filter.
    pub fn begin<P: PieceSources>(
        store: &Store,
        (input_run, reader, input): (RunId, &ChainReader<P>, TrackId),
        settings: &SettingsOwned,
        options: RunOptions,
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, Error> {
        settings.check().map_err(Error::Settings)?;
        let described = reader.described();
        let input_def = described.track_by_id(input).ok_or(Error::Input(InputError::NoTrack))?;
        if !matches!(input_def.kind, TrackKindOwned::Events(_)) {
            return Err(Error::Input(InputError::NotEvents));
        }
        if input_def.repeat.state().is_some() {
            return Err(Error::Input(InputError::State));
        }
        let clock = described.clocks.get(&input_def.clock.get()).ok_or(Error::Input(InputError::Clock))?;
        let windows = Windows::new(settings.window, settings.step, clock.ticks_per_second()).map_err(Error::Settings)?;
        let field = match &settings.filter {
            Some(f) => Some((Field::new(input_def, &described.bundles, &f.field, resolve).map_err(Error::Field)?, f.clone())),
            None => None,
        };
        let range = settings.span.map(|span| ClockSpan { clock: clock.key(), span });
        let record = eventfull_follow::record(PRODUCER, eventfull_follow::producer_crate!(), settings, (input_run, input_def), range)
            .map_err(Error::Record)?;
        let mut run = store.begin_run(&record, options)?;
        let number = run.add_clock(clock)?;
        let step = Ratio64::int(windows.step()).ok_or(Error::Settings(crate::SettingsError::Ticks))?;
        let def = series_def(input_def, 1, number, (step, settings.instance));
        Ok(Self {
            input,
            counter: Counter::new(windows, settings.span),
            field,
            next: 0,
            run,
            def,
            series: None,
            out: Vec::new(),
            written: 0,
            unread: 0,
        })
    }

    /// The result's track definition.
    pub fn def(&self) -> &TrackDefOwned {
        &self.def
    }

    /// The result's track, once the first window is written; None before. [Store::set_current] shows the run over it.
    pub fn track(&self) -> Option<TrackId> {
        self.series.as_ref().map(|_| eventfull_store::describe::track_def_id(&self.def))
    }

    /// The result's run.
    pub fn run(&self) -> &StoreWriter {
        &self.run
    }

    /// Windows written so far.
    pub fn written(&self) -> u64 {
        self.written
    }

    /// Items not counted because their filter's field did not read: a payload that does not decode, or holds no
    /// number at the field's path.
    pub fn unread(&self) -> u64 {
        self.unread
    }

    /// Read the input's items sealed in `reader` from where the last call stopped and write every window they close.
    /// Returns at the sealed end; a caller following a live input refreshes `reader` and calls again.
    pub fn catch_up<P: PieceSources + Sync>(&mut self, reader: &ChainReader<P>) -> Result<Progress, Error> {
        self.catch_up_by(reader, u64::MAX)
    }

    /// [Self::catch_up] of at most `items_max` of the input's items, so a caller can report progress or stop between
    /// batches; [Progress::lag] says what is left.
    pub fn catch_up_by<P: PieceSources + Sync>(&mut self, reader: &ChainReader<P>, items_max: u64) -> Result<Progress, Error> {
        let sealed = reader.sealed_end(self.input)?.items;
        let reads = reader.event_reads(self.input)?;
        // items a run kept in memory dropped are gone: on from the first held
        self.next = self.next.max(reads.first_ordinal().unwrap_or(self.next));
        let end = sealed.min(self.next.saturating_add(items_max));
        while self.next < end {
            let batch = self.next..end.min(self.next.saturating_add(READ_ITEMS));
            match &self.field {
                None => {
                    let (counter, out) = (&mut self.counter, &mut self.out);
                    let mut failed = None;
                    reads.scan(batch.clone(), false, |times| {
                        for &start in times.starts {
                            if let Err(e) = counter.push(start, true, out) {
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
                    for item in reads.iter_items(batch.clone()) {
                        let item = item?;
                        let passes = filter.passes_reading(field.read(&item.payload));
                        self.unread += u64::from(passes.is_none());
                        self.counter.push(item.start, passes == Some(true), &mut self.out).map_err(Error::Count)?;
                    }
                }
            }
            self.next = batch.end;
            self.write()?;
        }
        Ok(Progress { sealed, read: self.next })
    }

    /// Seal the windows written: a reader of the project finds them.
    pub fn seal(&mut self) -> Result<(), Error> {
        match &mut self.series {
            Some(s) => Ok(s.seal()?),
            None => Ok(()),
        }
    }

    /// Write every window left, through the span's last or the last item's, and close the result's run: the windows
    /// written are its whole result. Without a span and without an item the run holds no track.
    pub fn finish(mut self) -> Result<RunClosed, Error> {
        self.counter.finish(&mut self.out).map_err(Error::Count)?;
        self.write()?;
        if let Some(mut s) = self.series.take() {
            s.seal()?;
        }
        Ok(self.run.close(CloseAs::Closed)?)
    }

    /// Write the windows closed, the result's track added with the first.
    fn write(&mut self) -> Result<(), Error> {
        if self.out.is_empty() {
            return Ok(());
        }
        if self.series.is_none() {
            let first = self.counter.first_start().ok_or(Error::Count(crate::CountError::Range))?;
            self.series = Some(self.run.add_series_track(&self.def, Tick(first), None, SeriesChain::Shared)?);
        }
        let Some(series) = &mut self.series else { return Ok(()) };
        let mut same = Vec::new();
        for c in self.out.drain(..) {
            let mut left = c.windows;
            while left > 0 {
                let n = usize::try_from(left).map_or(SAME_SAMPLES_MAX, |l| l.min(SAME_SAMPLES_MAX));
                same.clear();
                same.resize(n, c.count);
                series.push_samples(&same)?;
                left -= n as u64;
            }
            self.written += c.windows;
        }
        Ok(())
    }
}
