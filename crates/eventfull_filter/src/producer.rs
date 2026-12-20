//! The producer over the store: an events track's sealed items read in order, those whose field passes copied into an
//! events track of a run of its own.

use eventfull_core::{ClockSpan, RunId, TrackId};
use eventfull_field::Field;
use eventfull_follow::{EventsInput, Progress};
use eventfull_store::{ChainReader, CloseAs, EventsWriter, PieceSources, RunClosed, RunOptions, Store, StoreWriter};
use eventfull_time::Tick;
use ww_self::signature::Resolve;
use ww_tape::{ItemsOwned, TrackDefOwned};

use crate::Error;
use crate::settings::SettingsOwned;
use crate::track::events_def;

/// The id of the producer in its runs' records.
pub const PRODUCER: &str = "eventfull_filter";

/// Input items one read takes at most.
const READ_ITEMS: u64 = 1 << 16;

/// The items of an events track whose field passes a filter, written as they are read: a run of its own holding one
/// events track of the input's item type and kind.
///
/// The producer reads only sealed items, through the reader its caller refreshes, at its own pace: a recording never
/// waits on it. Any events track whose items have a numeric field is an input: decoded frames, bursts, log lines.
pub struct Producer {
    input: TrackId,
    settings: SettingsOwned,
    field: Field,
    /// The input's next item to read
    next: u64,
    run: StoreWriter,
    def: TrackDefOwned,
    events: EventsWriter,
    written: u64,
    unread: u64,
}

impl Producer {
    /// Begin the filter of events track `input` of run `input_run`, read through `reader`, as a run of `store` written
    /// with `options`. Its record names the input and the settings: the same input with the same settings is the same
    /// run, other settings another.
    ///
    /// The field is read by the bundle of the item type the input's run holds, or by `eventfull_core`'s own for its
    /// types; the result's run carries the same bundle. A bundle leaves out the definitions known from other crates'
    /// API snapshots (`exact_units`' `Fixed` of a burst's peak); `resolve` finds those snapshots by crate version: a
    /// host's `ww_snapshots::Resolver`, or [no_resolve](ww_self::signature::no_resolve) for a type that needs none.
    pub fn begin<P: PieceSources>(
        store: &Store,
        (input_run, reader, input): (RunId, &ChainReader<P>, TrackId),
        settings: &SettingsOwned,
        mut options: RunOptions,
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, Error> {
        settings.check().map_err(Error::Settings)?;
        let EventsInput { def: input_def, clock, .. } = EventsInput::of(reader, input).map_err(Error::Input)?;
        let bundles = &reader.described().bundles;
        let field = Field::new(&input_def, bundles, &settings.filter.field, resolve).map_err(Error::Field)?;
        if let ItemsOwned::ShrinkWrap(t) = &input_def.items
            && let Some(bytes) = bundles.get(&t.bundle)
            && options.bundles.iter().all(|(hash, _)| *hash != t.bundle)
        {
            options.bundles.push((t.bundle.clone(), bytes.to_vec()));
        }
        let range = settings.span.map(|span| ClockSpan { clock: clock.key(), span });
        let record = eventfull_follow::record(PRODUCER, eventfull_follow::producer_crate!(), settings, (input_run, &input_def), range)
            .map_err(Error::Record)?;
        let mut run = store.begin_run(&record, options)?;
        let number = run.add_clock(&clock)?;
        let def = events_def(&input_def, (1, number), (settings.instance, settings.label.as_deref()));
        let events = run.add_events_track(&def)?;
        Ok(Self {
            input,
            settings: settings.clone(),
            field,
            next: 0,
            run,
            def,
            events,
            written: 0,
            unread: 0,
        })
    }

    /// The result's track definition.
    pub fn def(&self) -> &TrackDefOwned {
        &self.def
    }

    /// The result's track. [Store::set_current] shows the run over it.
    pub fn track(&self) -> TrackId {
        self.events.id()
    }

    /// The result's run.
    pub fn run(&self) -> &StoreWriter {
        &self.run
    }

    /// Items written so far: those that passed.
    pub fn written(&self) -> u64 {
        self.written
    }

    /// Items not kept because their field did not read: a payload that does not decode, or holds no number at the
    /// field's path.
    pub fn unread(&self) -> u64 {
        self.unread
    }

    /// Read the input's items sealed in `reader` from where the last call stopped and write those that pass. Returns
    /// at the sealed end; a caller following a live input refreshes `reader` and calls again.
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
                if !self.settings.within(Tick(item.start)) {
                    continue;
                }
                match self.settings.filter.passes_reading(self.field.read(&item.payload)) {
                    Some(true) => {
                        self.events.push(Tick(item.start), Tick(item.end), item.flags, &item.payload)?;
                        self.written += 1;
                    }
                    Some(false) => {}
                    None => self.unread += 1,
                }
            }
            self.next = batch.end;
        }
        Ok(Progress { sealed, read: self.next })
    }

    /// Seal the items written: a reader of the project finds them.
    pub fn seal(&mut self) -> Result<(), Error> {
        Ok(self.events.seal()?)
    }

    /// Seal the items written and close the result's run: they are its whole result.
    pub fn finish(mut self) -> Result<RunClosed, Error> {
        self.events.seal()?;
        drop(self.events);
        Ok(self.run.close(CloseAs::Closed)?)
    }
}
