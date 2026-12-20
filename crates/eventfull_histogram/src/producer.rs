//! The producer over the store: an events track's sealed items read in order, their counts per bin and window
//! written as a grid track of a run of its own.

use std::num::NonZeroU32;

use eventfull_core::{ClockSpan, RunId, TrackId};
use eventfull_field::{Field, Reading};
use eventfull_follow::{EventsInput, Progress};
use eventfull_rate::{CountSink, Counter};
use eventfull_store::{ChainReader, CloseAs, GridWriter, PieceSources, RunClosed, RunOptions, Store, StoreWriter};
use eventfull_time::Tick;
use exact_units::Ratio64;
use ww_self::signature::Resolve;
use ww_tape::TrackDefOwned;

use crate::Error;
use crate::settings::{SettingsError, SettingsOwned};
use crate::track::grid_def;

/// The id of the producer in its runs' records.
pub const PRODUCER: &str = "eventfull_histogram";

/// Input items one read takes at most.
const READ_ITEMS: u64 = 1 << 16;

/// Cells of one push at most: a stretch of empty windows goes in pieces of this many.
const PUSH_CELLS_MAX: usize = 1 << 16;

/// The histogram of a field of an events track's items, written as its windows close: a run of its own holding one
/// grid track of `u32` counts, a time step per window at the window's middle, a cell per bin.
///
/// The producer reads only sealed items, through the reader its caller refreshes, at its own pace: a recording never
/// waits on it. A window is written once an item starts at or after its end; [Self::finish] writes the rest, through
/// the span's last window or the last item's.
pub struct Producer {
    input: TrackId,
    counter: Counter,
    field: Field,
    settings: SettingsOwned,
    /// The input's next item to read
    next: u64,
    grid: Grid,
    unread: u64,
    outside: u64,
}

/// Where the counter's windows go: the result's run and its grid, added with the first window.
struct Grid {
    run: StoreWriter,
    def: TrackDefOwned,
    writer: Option<GridWriter<u32>>,
    /// Ticks from a window's start to its middle, where its time step sits: a heat map draws a step around its tick
    middle: i64,
    /// Rows of one push of windows in a row
    rows: Vec<u32>,
    written: u64,
}

impl CountSink for Grid {
    type Error = Error;

    fn put(&mut self, start: i64, counts: &[u32], windows: u64) -> Result<(), Error> {
        let writer = match &mut self.writer {
            Some(w) => w,
            None => self
                .writer
                .insert(self.run.add_grid_track::<u32>(&self.def, Tick(start.saturating_add(self.middle)), None)?),
        };
        if windows == 1 {
            writer.push(counts)?;
        } else {
            let rows_max = (PUSH_CELLS_MAX / counts.len().max(1)).max(1);
            let mut left = windows;
            while left > 0 {
                let rows = usize::try_from(left).map_or(rows_max, |l| l.min(rows_max));
                self.rows.clear();
                for _ in 0..rows {
                    self.rows.extend_from_slice(counts);
                }
                writer.push(&self.rows)?;
                left -= rows as u64;
            }
        }
        self.written += windows;
        Ok(())
    }
}

impl Producer {
    /// Begin the histogram of events track `input` of run `input_run`, read through `reader`, as a run of `store`
    /// written with `options`. Its record names the input and the settings: the same input with the same settings is
    /// the same run, other settings another.
    ///
    /// The field is read by the bundle of the item type the input's run holds, or by `eventfull_core`'s own for its
    /// types. A bundle leaves out the definitions known from other crates' API snapshots (`exact_units`' `Fixed` of a
    /// burst's peak); `resolve` finds those snapshots by crate version: a host's `ww_snapshots::Resolver`.
    pub fn begin<P: PieceSources>(
        store: &Store,
        (input_run, reader, input): (RunId, &ChainReader<P>, TrackId),
        settings: &SettingsOwned,
        options: RunOptions,
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, Error> {
        settings.check().map_err(Error::Settings)?;
        let EventsInput { def: input_def, clock, .. } = EventsInput::of(reader, input).map_err(Error::Input)?;
        let windows = settings.windows(clock.ticks_per_second()).map_err(Error::Settings)?;
        let field = Field::new(&input_def, &reader.described().bundles, &settings.field, resolve).map_err(Error::Field)?;
        let range = settings.span.map(|span| ClockSpan { clock: clock.key(), span });
        let record = eventfull_follow::record(PRODUCER, eventfull_follow::producer_crate!(), settings, (input_run, &input_def), range)
            .map_err(Error::Record)?;
        let mut run = store.begin_run(&record, options)?;
        let number = run.add_clock(&clock)?;
        let step = Ratio64::int(windows.step()).ok_or(Error::Settings(SettingsError::Windows(eventfull_rate::SettingsError::Ticks)))?;
        let def = grid_def(&input_def, 1, number, (settings, step));
        let bins = NonZeroU32::new(settings.bins).ok_or(Error::Settings(SettingsError::Bins))?;
        // at most 2^62: a window is at most 2^63 ticks
        let middle = (windows.window() / 2).cast_signed();
        Ok(Self {
            input,
            counter: Counter::of_channels(windows, settings.span, bins),
            field,
            settings: settings.clone(),
            next: 0,
            grid: Grid { run, def, writer: None, middle, rows: Vec::new(), written: 0 },
            unread: 0,
            outside: 0,
        })
    }

    /// The result's track definition.
    pub fn def(&self) -> &TrackDefOwned {
        &self.grid.def
    }

    /// The result's track, once the first window is written; None before. [Store::set_current] shows the run over it.
    pub fn track(&self) -> Option<TrackId> {
        self.grid.writer.as_ref().map(|_| eventfull_store::describe::track_def_id(&self.grid.def))
    }

    /// The result's run.
    pub fn run(&self) -> &StoreWriter {
        &self.grid.run
    }

    /// Windows written so far.
    pub fn written(&self) -> u64 {
        self.grid.written
    }

    /// Items not counted because their field did not read: a payload that does not decode, or holds no number at the
    /// field's path.
    pub fn unread(&self) -> u64 {
        self.unread
    }

    /// Items in the span not counted because their field's value lies outside the bins.
    pub fn outside(&self) -> u64 {
        self.outside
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
            for item in reads.iter_items(batch.clone()) {
                let item = item?;
                let bin = match self.field.read(&item.payload) {
                    Reading::Number(v) => {
                        let bin = self.settings.bin_of(v);
                        let inside = self.settings.span.is_none_or(|s| s.contains(Tick(item.start)));
                        self.outside += u64::from(bin.is_none() && inside);
                        bin
                    }
                    Reading::Absent => None,
                    Reading::Unread => {
                        self.unread += 1;
                        None
                    }
                };
                self.counter.push(item.start, bin, &mut self.grid)?;
            }
            self.next = batch.end;
        }
        Ok(Progress { sealed, read: self.next })
    }

    /// Seal the windows written: a reader of the project finds them.
    pub fn seal(&mut self) -> Result<(), Error> {
        match &mut self.grid.writer {
            Some(w) => Ok(w.seal()?),
            None => Ok(()),
        }
    }

    /// Write every window left, through the span's last or the last item's, and close the result's run: the windows
    /// written are its whole result. Without a span and without an item the run holds no track.
    pub fn finish(mut self) -> Result<RunClosed, Error> {
        self.counter.finish(&mut self.grid)?;
        if let Some(mut w) = self.grid.writer.take() {
            w.seal()?;
        }
        Ok(self.grid.run.close(CloseAs::Closed)?)
    }
}
