//! The producer over the store: an events track's sealed items read in order, those whose field passes copied into an
//! events track of a run of its own.

use eventfull_core::{ClockSpan, RunId, TrackId};
use eventfull_field::{Field, FieldError};
use eventfull_follow::{Cause, EventsInput, EventsProducer, InputReads, LateInput, Progress};
use eventfull_store::{ChainReader, CloseAs, EventItem, EventsWriter, PieceSources, RunClosed, RunOptions, Store, StoreWriter, describe};
use eventfull_time::{Clock, Tick};
use ww_self::signature::Resolve;
use ww_tape::TrackDefOwned;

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
    late: LateInput,
    /// The input's next item to read
    next: u64,
    run: StoreWriter,
    def: TrackDefOwned,
    out: Passing,
}

/// The items that pass, written as they are given.
struct Passing {
    settings: SettingsOwned,
    field: Field,
    events: EventsWriter,
    written: u64,
    unread: u64,
}

impl Passing {
    fn write(&mut self, item: &EventItem) -> Result<(), Error> {
        if !self.settings.within(Tick(item.start)) {
            return Ok(());
        }
        match self.settings.filter.passes_reading(self.field.read(&item.payload)) {
            Some(true) => {
                self.events.push(Tick(item.start), Tick(item.end), item.flags, &item.payload)?;
                self.written += 1;
            }
            Some(false) => {}
            None => self.unread += 1,
        }
        Ok(())
    }
}

impl Producer {
    /// Items not kept because their field did not read: a payload that does not decode, or holds no number at the
    /// field's path.
    pub fn unread(&self) -> u64 {
        self.out.unread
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
            Error::Record(_) | Error::Judge(_) | Error::Store(_) => Cause::Fault,
        }
    }

    /// The field is read by the bundle of the item type the input's run holds, or by `eventfull_core`'s own for its
    /// types; the result's run carries the same bundle.
    fn begin<P: PieceSources>(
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
        eventfull_follow::carry(&input_def, bundles, &mut options);
        let range = settings.span.map(|span| ClockSpan { clock: clock.key(), span });
        let krate = eventfull_follow::producer_crate!(crate, eventfull_follow::COMMIT);
        let record =
            eventfull_follow::record(PRODUCER, &krate, settings, (input_run, &input_def), range, &mut options).map_err(Error::Record)?;
        let mut run = store.begin_run(&record, options)?;
        let number = run.add_clock(&clock)?;
        let def = Self::result_def(&input_def, (number, &clock), settings)?;
        let events = run.add_events_track(&def)?;
        Ok(Self {
            late: LateInput::begin(store, (input_run, input)),
            next: 0,
            run,
            def,
            out: Passing { settings: settings.clone(), field, events, written: 0, unread: 0 },
        })
    }

    /// The input's events track again, labelled as the settings say.
    fn result_def(input: &TrackDefOwned, (number, _): (u32, &Clock), settings: &SettingsOwned) -> Result<TrackDefOwned, Error> {
        Ok(events_def(input, (1, number), (settings.instance, settings.label.as_deref())))
    }

    fn def(&self) -> &TrackDefOwned {
        &self.def
    }

    fn run(&self) -> &StoreWriter {
        &self.run
    }

    /// Those that passed.
    fn written(&self) -> u64 {
        self.out.written
    }

    fn late_left(&self) -> u64 {
        self.late.left()
    }

    /// Writes those that pass.
    fn catch_up_by<P: PieceSources + Sync>(&mut self, reader: &ChainReader<P>, items_max: u64) -> Result<Progress, Error> {
        let InputReads { reads, end, sealed } = self.late.reads(&self.run, reader)?;
        // items a run kept in memory dropped are gone: on from the first held
        self.next = self.next.max(reads.first().unwrap_or(self.next));
        let from = self.next;
        let end = end.min(self.next.saturating_add(items_max));
        while self.next < end {
            let batch = self.next..end.min(self.next.saturating_add(READ_ITEMS));
            for item in reads.iter_items(batch.clone())? {
                self.out.write(&item?)?;
            }
            self.next = batch.end;
        }
        // a late item is copied as one: past the result's own reorder window it lies in the result's backfill run
        let left = if self.next < sealed {
            0
        } else {
            let room = items_max.saturating_sub(self.next - from).max(1);
            let late = self.late.late(&self.run)?;
            self.late.take(late, reads, room, |_, item| self.out.write(&item))?
        };
        Ok(Progress { sealed: sealed.saturating_add(left), read: self.next })
    }

    fn seal(&mut self) -> Result<(), Error> {
        Ok(self.out.events.seal()?)
    }

    fn finish(mut self) -> Result<RunClosed, Error> {
        self.out.events.seal()?;
        drop(self.out);
        self.late.note_left(&self.run, describe::track_def_id(&self.def))?;
        Ok(self.run.close(CloseAs::Closed)?)
    }
}
