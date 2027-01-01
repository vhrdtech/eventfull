//! What a host calls of every producer over an events track alike: begin, follow the input, seal, finish.

use eventfull_core::{RunId, TrackId};
use eventfull_store::{ChainReader, PieceSources, RunClosed, RunOptions, Store, StoreError, StoreWriter, describe};
use eventfull_time::Clock;
use ww_self::signature::Resolve;
use ww_tape::TrackDefOwned;

use crate::Progress;

/// Why an events producer was refused or stopped, alike for every producer, so a host answers each the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// The settings are out of their ranges, or the input's clock refuses them.
    Settings,
    /// The input is not an events track the producer reads.
    Input,
    /// The field the producer reads is not read from the input's items.
    Field,
    /// The field needs a definition from another crate's API snapshot that the resolver did not give.
    Unresolved,
    /// The store, the result's record or the input's items failed: no fault of the settings or the input chosen.
    Fault,
}

/// A producer over an events track of the store, its result a run of its own with one track.
///
/// The rate, the filter and the histogram are such producers, so a host runs each the same way.
pub trait EventsProducer: Sized {
    /// The settings a run's record keeps.
    type Settings;
    /// Why the producer is refused or stops.
    type Error: From<StoreError>;
    /// The id of the producer in its runs' records.
    const PRODUCER: &'static str;

    /// Why `error` refused or stopped the producer.
    fn cause(error: &Self::Error) -> Cause;

    /// Begin it over events track `input` of run `input_run`, read through `reader`, as a run of `store` written with
    /// `options`. Its record names the input and the settings: the same input with the same settings is the same run,
    /// other settings another. The run holds the result's track from here on, empty until the first item is written: a
    /// producer over the result begins as soon as this one has.
    ///
    /// A bundle leaves out the definitions known from other crates' API snapshots (`exact_units`' `Fixed` of a
    /// burst's peak); `resolve` finds those a field needs by crate version: a host's `ww_snapshots::Resolver`, or
    /// [no_resolve](ww_self::signature::no_resolve) for a type that needs none.
    ///
    /// # Errors
    ///
    /// The producer's for an input or settings it refuses, or the store's when it refuses the run.
    fn begin<P: PieceSources>(
        store: &Store,
        input: (RunId, &ChainReader<P>, TrackId),
        settings: &Self::Settings,
        options: RunOptions,
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, Self::Error>;

    /// The definition of the result's track over an input defined by `input`, on clock `clock` of the result's run
    /// with its number.
    ///
    /// # Errors
    ///
    /// The producer's for settings the clock refuses.
    fn result_def(input: &TrackDefOwned, clock: (u32, &Clock), settings: &Self::Settings) -> Result<TrackDefOwned, Self::Error>;

    /// The result's track definition.
    fn def(&self) -> &TrackDefOwned;

    /// The result's track, in its run since [Self::begin]. [Store::set_current] shows the run over it.
    fn track(&self) -> TrackId {
        describe::track_def_id(self.def())
    }

    /// The result's run.
    fn run(&self) -> &StoreWriter;

    /// Items written so far: windows, events.
    fn written(&self) -> u64;

    /// Late items of the input the result leaves out, as far as they are known: those that came past the reorder window
    /// of an input still written when the producer began, or do not read ([LateInput](crate::LateInput)). A host says it
    /// where it shows the result; the result's run notes it when it is finished.
    fn late_left(&self) -> u64;

    /// [Self::catch_up] of at most `items_max` of the input's items, so a caller can report progress or stop between
    /// batches; [Progress::lag] says what is left.
    ///
    /// # Errors
    ///
    /// The store's when the input does not read or an item is not written.
    fn catch_up_by<P: PieceSources + Sync>(&mut self, reader: &ChainReader<P>, items_max: u64) -> Result<Progress, Self::Error>;

    /// Read the input's items sealed in `reader` from where the last call stopped and write what they make. Returns at
    /// the sealed end; a caller following a live input refreshes `reader` and calls again.
    ///
    /// # Errors
    ///
    /// The store's when the input does not read or an item is not written.
    fn catch_up<P: PieceSources + Sync>(&mut self, reader: &ChainReader<P>) -> Result<Progress, Self::Error> {
        self.catch_up_by(reader, u64::MAX)
    }

    /// Seal what is written: a reader of the project finds it.
    ///
    /// # Errors
    ///
    /// The store's when the seal is refused.
    fn seal(&mut self) -> Result<(), Self::Error>;

    /// Write what is left, seal it and close the result's run: what is written is its whole result.
    ///
    /// # Errors
    ///
    /// The store's when an item is not written or the run does not close.
    fn finish(self) -> Result<RunClosed, Self::Error>;

    /// The track of result run `run` in `store` over track `input` with `settings`, for a caller without the producer;
    /// `None` where the store does not describe the input or the run's clock.
    fn track_of(store: &Store, run: RunId, (input_run, input): (RunId, TrackId), settings: &Self::Settings) -> Option<TrackId> {
        let input_def = store.described(input_run).ok()?.track_by_id(input)?.clone();
        let described = store.described(run).ok()?;
        let (&number, clock) = described.clocks.iter().next()?;
        let def = Self::result_def(&input_def, (number, clock), settings).ok()?;
        Some(describe::track_def_id(&def))
    }
}
