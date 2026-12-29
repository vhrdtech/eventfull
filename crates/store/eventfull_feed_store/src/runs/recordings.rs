//! The recordings of a file as runs of a store, shown by nobody until the app says so.

use std::fmt;
use std::sync::Arc;

use eventfull_core::{RunId, RunRecordOwned, TrackId};
use eventfull_feed::RunsError;
use eventfull_feed_api::HowOwned;
use eventfull_reader_api::{BeginError, JobEnd, RecordingOwned, RecordingSink};
use eventfull_store::describe::{Described, track_def_id};
use eventfull_store::{CloseAs, RunOptions, Store, StoreError};
use exact_units::Bytes;
use ww_tape::TrackNum;

use super::output::{MayWrite, StoreOutput};
use super::{mark, of_feed, runs, shown};
use crate::sink::{FeedEnd, OUTPUT_BYTES_MAX, StoreSink};

/// The record of the run for a recording, and how the store keeps it.
pub type BeginRecording = dyn FnMut(&RecordingOwned) -> Result<(RunRecordOwned, RunOptions), BeginError> + Send;

/// A recording that came whole: a closed run that nothing shows yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRecording {
    /// Its run
    pub run: RunId,
    /// What the file calls it
    pub name: String,
    /// The tracks asked for, as the run has them, in the order of the file
    pub tracks: Vec<TrackId>,
}

/// Writes the recordings that a reader module gives into runs of a store.
///
/// Every run is [kept back](RunOptions::kept_back) and carries the name of the import from its beginning. While the job
/// runs, and after it, nothing of it is on the timeline of this store. A job that did not end as
/// [done](JobEnd::is_done) has its runs taken back at once: a [compact](Store::compact) frees what they took.
///
/// # Showing them
///
/// After a job that is done, the app shows all of it by one entry, which is one undo for the person:
///
/// 1. For each of [stored](Self::stored) the app makes a withheld put with [Store::prepare_put], as a machine: a person's
///    next undo would else be this put. Recordings with the same track, by key and dimensions, lie on one track: there the
///    later one covers the earlier, unless each put has the `range` of its own part.
/// 2. Inside [Store::call_made_as], as the person, the app makes one [ShowPuts](eventfull_core::ShowPuts): those puts in
///    `show`, puts that they replace in `hide`, and in `items` and `paths` what else came with the file, such as its tables.
///    The maker is given the project as it is at that moment, so an edit made meanwhile is not lost.
/// 3. Where that entry is refused, the app calls [take_back](Self::take_back) with the runs.
///
/// # After a crash
///
/// A process that ends before that entry leaves runs that nothing ever showed. At the next open, and before an import
/// begins, the app asks [left_over](Self::left_over) for them and gives them to [take_back](Self::take_back). It finds
/// them by the name with [Store::never_shown], so an import that was shown and undone is not among them: a redo needs it.
///
/// Another process that follows the project does not know that a run is kept back. [import_of](Self::import_of) tells it.
pub struct StoreRecordings {
    store: Arc<Store>,
    import: String,
    begin: Box<BeginRecording>,
    origin: Vec<(String, String)>,
    bytes_max: Bytes<u64>,
    room: Option<Arc<MayWrite>>,
    /// Every run begun, also one that failed
    begun: Vec<StoredRecording>,
}

impl fmt::Debug for StoreRecordings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoreRecordings")
            .field("import", &self.import)
            .field("begun", &self.begun)
            .finish_non_exhaustive()
    }
}

impl StoreRecordings {
    /// Runs in `store` for one import, marked with the name `import`: 1 to
    /// [TRACK_ORIGIN_VALUE_MAX](eventfull_core::TRACK_ORIGIN_VALUE_MAX) bytes, or no run begins.
    ///
    /// `begin` gives the record of each run, or refuses the recording. The record says what made it, so two imports of one
    /// file need records or nonces that differ. Of the options, `kept_back` is always set and `put` never. A run that is
    /// kept in memory only cannot be shown by a withheld put until it is saved.
    pub fn new(
        store: Arc<Store>,
        import: impl Into<String>,
        begin: impl FnMut(&RecordingOwned) -> Result<(RunRecordOwned, RunOptions), BeginError> + Send + 'static,
    ) -> Self {
        Self {
            store,
            import: import.into(),
            begin: Box::new(begin),
            origin: Vec::new(),
            bytes_max: OUTPUT_BYTES_MAX,
            room: None,
            begun: Vec::new(),
        }
    }

    /// Each track states `rows` as its origin ([StoreSink::with_origin]), such as the file it comes from.
    #[must_use]
    pub fn with_origin(self, rows: Vec<(String, String)>) -> Self {
        Self { origin: rows, ..self }
    }

    /// Each run takes at most `max` ([StoreSink::with_bytes_max]).
    #[must_use]
    pub fn with_bytes_max(self, max: Bytes<u64>) -> Self {
        Self { bytes_max: max, ..self }
    }

    /// Asks `may_write` before each write whether there is room for that many bytes more, on the disk for example. A no
    /// ends the job as failed.
    #[must_use]
    pub fn with_room(self, may_write: impl Fn(Bytes<u64>) -> bool + Send + Sync + 'static) -> Self {
        Self { room: Some(Arc::new(may_write)), ..self }
    }

    /// The runs of the job, in the order of the file. Empty after a job that was not done.
    pub fn stored(&self) -> &[StoredRecording] {
        &self.begun
    }

    /// The runs of imports in `store` that nothing ever showed and whose name `is_of` takes, oldest first.
    ///
    /// An import under way looks the same once its runs are written: ask before one begins.
    ///
    /// # Errors
    ///
    /// As [Store::never_shown].
    pub fn left_over(store: &Store, is_of: impl Fn(&str) -> bool) -> Result<Vec<RunId>, StoreError> {
        store.never_shown(|described| Self::import_of(described).is_some_and(&is_of))
    }

    /// The name of the import that a run came by, from its definitions. None for a run of anything else.
    ///
    /// A process that follows the project leaves such a run out until a put shows it.
    pub fn import_of(described: &Described) -> Option<&str> {
        mark::import_in(described)
    }

    /// Takes `runs` of an import back, each ended first where a crash left it open. A run taken back before stays so.
    ///
    /// Give it runs that nothing shows. The entries are those of a machine: no undo of a person steps on them.
    ///
    /// # Errors
    ///
    /// The store has no such run, it is still written, or a named path holds it. The other runs are taken back all the same.
    pub fn take_back(store: &Store, runs: &[RunId]) -> Result<(), RunsError> {
        let taken = runs.iter().map(|run| shown::take_back(store, *run));
        // each is tried; the first error is the one to tell
        taken.fold(Ok(()), Result::and)
    }
}

impl RecordingSink for StoreRecordings {
    type Writer = StoreOutput;

    fn begin(&mut self, recording: &RecordingOwned, tracks: &[TrackNum]) -> Result<(eventfull_feed_api::RunId, StoreOutput), BeginError> {
        let mark = mark::import_rows(&self.import)?;
        let (record, options) = (self.begin)(recording)?;
        let options = RunOptions { kept_back: true, put: None, ..options };
        let mut writer = self.store.begin_run(&record, options).map_err(runs)?;
        let run = writer.id();
        let asked = recording.tracks.iter().filter(|track| tracks.contains(&track.def.number));
        self.begun.push(StoredRecording {
            run,
            name: recording.name.clone(),
            tracks: asked.map(|track| track_def_id(&track.def)).collect(),
        });
        // in the file before anything of the recording: a crash leaves no run whose import nobody knows
        let marked = writer.origin(mark::IMPORT_MARK, &mark).and_then(|()| self.store.project().flush().map(drop));
        if let Err(refused) = marked {
            // the first error is the one to tell
            drop(writer.close(CloseAs::Aborted { why: "it could not be marked as an import" }));
            return Err(runs(refused).into());
        }
        let sink = StoreSink::for_module(writer, &[]).map_err(runs)?;
        let sink = sink.with_origin(self.origin.clone()).with_bytes_max(self.bytes_max);
        Ok((of_feed(run), StoreOutput::new(sink, self.room.clone())))
    }

    fn end(&mut self, writer: StoreOutput, how: &HowOwned) -> Result<(), RunsError> {
        writer.close(FeedEnd::of(how)).map_err(runs)
    }

    fn close(&mut self, over: JobEnd<'_>) -> Result<(), RunsError> {
        if over.is_done() {
            return Ok(());
        }
        let begun: Vec<RunId> = std::mem::take(&mut self.begun).into_iter().map(|stored| stored.run).collect();
        Self::take_back(&self.store, &begun)
    }
}
