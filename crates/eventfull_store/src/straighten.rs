//! Straighten: a run's events tracks merged with its backfill runs and written again as one run, strictly ordered,
//! on the user's command ([Store::straighten]).
//!
//! A backfill run keeps every late item, but its chunks may overlap, and a read merges them with the run's on every
//! read ([Cursor](crate::Cursor)). A straighten reads each events track of a closed run through that merge and writes
//! the items, in order of start, to a new run: the run's record with the run's nonce, the run's clocks and maps, each
//! events track's definition, and [StoreNote::Straightened] naming the run. Bundles embedded in the run are not
//! copied, each track's definition names its own; `eventfull_core`'s is embedded.
//!
//! A straightened run replaces the run's events tracks only, not the run:
//!
//! - Series tracks take no late samples and are not copied ([Straightened::series_left]); they stay in the run.
//! - An item's ordinal in the new run is its place in order of start, not the one it had in the run or its backfill
//!   run. Each events track gets two origin tracks ([origin](crate::origin)): one
//!   [OriginStretch](eventfull_core::OriginStretch) per stretch of items that came from consecutive items of one
//!   run, in order of the new ordinal ([StoreNote::OriginMap]) and of the source ([StoreNote::OriginBySource]). A
//!   reference taken before resolves to the item after with [Store::item_straightened], and back with
//!   [Store::item_origin], each a binary search over an origin track's chunks. A completed straighten is journalled
//!   ([JournalKind::Straightened](crate::journal::JournalKind::Straightened)), so a reference resolves after the run
//!   is deleted and collected.
//!
//! Nothing is deleted or pointed at by a straighten. [Store::set_current] of the new run moves the pointers of its
//! events tracks only ([Straightened::events]). Origin tracks take no pointer and are no timeline tracks: they are
//! read through the new run ([RunRefused::OriginTrack]). A series track's pointer
//! stays on the run, and [Store::set_pointer] of a series track to the new run is refused.
//! The run, with its series data, stays until the application deletes it; [Store::delete] refuses while a pointer
//! names it.

use std::path::PathBuf;

use crate::journal::JournalKindOwned;
use eventfull_core::{ChainRef, RunId, StoreNote, TrackId};
use ww_tape::piece::ChainEnd;
use ww_tape::{CloseReason, TrackDefOwned, TrackKindOwned};

use crate::error::{Refused, RunRefused, StoreError};
use crate::facts::LastClose;
use crate::gc::Kept;
use crate::layout::RunDir;
use crate::origin::{OriginDefs, SCRATCH_DIR, copy_track, origin_defs};
use crate::pointers::{backfill_of, run_of};
use crate::read::{ReadMode, RunReader};
use crate::store::Store;
use crate::timeline::TrackState;
use crate::write::Ending;
use crate::write::{CloseAs, RunOptions, run_id_of};

/// What a straighten wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Straightened {
    /// The new run, finished. Its id is the run's record hashed with [StoreNote::Straightened] and the run's nonce:
    /// the same for every straighten of the run, never a producer's.
    pub run: RunId,
    /// False when an earlier straighten wrote it: it is returned as it is.
    pub written: bool,
    /// The events tracks the new run holds, sorted: the tracks whose pointers may move to it.
    pub events: Vec<TrackId>,
    /// The origin map of each of [Self::events], in its order: where each item came from
    /// ([StoreNote::OriginMap], [Store::item_origin]). Origin tracks take no pointer.
    pub origins: Vec<TrackId>,
    /// The stretches of each origin map by source, in the order of [Self::events]: what an item of the run or a
    /// backfill run became ([StoreNote::OriginBySource], [Store::item_straightened]).
    pub origins_by_source: Vec<TrackId>,
    /// The run's series tracks, sorted, not copied: they stay in the run, and deleting the run deletes them.
    pub series_left: Vec<TrackId>,
}

impl Store {
    /// Write run `run`'s events tracks, merged with its backfill runs, as one strictly ordered run, see the
    /// [module docs](crate::straighten). None when the run has no backfill run: it is ordered already. A call the
    /// application makes on the user's command, never on its own: it reads every item of the run.
    ///
    /// An aborted run, or one with an aborted backfill run, may be straightened: the new run ends
    /// aborted too, its reason [STRAIGHTENED_FROM] and the sources' reasons, and a pointer names it only as
    /// [Aborted::Allow](crate::Aborted::Allow) lets it.
    ///
    /// # Errors
    ///
    /// [RunRefused::Writing] while a writer holds the run, [RunRefused::Unclosed] for one whose writer stopped before its
    /// close, [RunRefused::IsBackfill] for a
    /// backfill run, [RunRefused::Unreadable] when a backfill run is gone or a chunk doesn't read: a straighten
    /// copies every item or none, [RunRefused::NotWhole] when a chain of the run or a backfill run doesn't read whole.
    /// A failed write is aborted and deleted. The next straighten of the run removes what a failed or stopped one left
    /// under its id, and its scratch folder, and writes it again.
    pub fn straighten(&self, run: RunId) -> Result<Option<Straightened>, StoreError> {
        let refused = |r| Err(StoreError::Runs(r));
        if self.inner.writer_on(run)? {
            return refused(RunRefused::Writing { run });
        }
        let index = self.inner.run_index(run)?;
        if !index.closed() {
            return refused(RunRefused::Unclosed { run });
        }
        if let Some(of) = backfill_of(&index.reader) {
            return refused(RunRefused::IsBackfill { run, of });
        }
        let Some(record) = run_of(&index.reader).cloned() else {
            return refused(RunRefused::Unreadable { run });
        };
        let described = index.reader.events.described();
        let timeline = self.timeline()?;
        let mut events = Vec::new();
        let mut series_left: Vec<TrackId> = index.reader.series.keys().copied().collect();
        let mut backfilled = false;
        let runs = &self.inner.roots.runs;
        check_whole(&index.reader, &RunDir::new(runs, run))?;
        let mut checked = vec![run];
        for def in described.tracks.values() {
            let id = crate::describe::track_def_id(def);
            if matches!(def.kind, TrackKindOwned::Series(_)) {
                series_left.push(id);
                continue;
            }
            let track = timeline.run_track(run, id)?;
            for (_, state, sources) in track.source_runs() {
                match state {
                    TrackState::Present => backfilled |= sources.len() > 1,
                    TrackState::Partial { backfill, .. } => return refused(RunRefused::Unreadable { run: backfill }),
                    TrackState::Missing(_) => return refused(RunRefused::Unreadable { run }),
                }
                // a backfill run's lost piece gives no hole to a read: its files are checked whole, as the run's
                for s in sources {
                    if !checked.contains(&s) {
                        check_whole(&self.inner.run_index(s)?.reader, &RunDir::new(runs, s))?;
                        checked.push(s);
                    }
                }
            }
            events.push((def, track));
        }
        if !backfilled {
            return Ok(None);
        }
        let end = end_of(&self.inner, &checked)?;
        // origin tracks take numbers past every number of the run, series tracks' too
        let numbers = std::iter::once(&index.reader.events).chain(index.reader.series.values());
        let past = numbers.filter_map(|c| c.described().tracks.keys().max().copied()).max().unwrap_or(0);
        let mut copies: Vec<(TrackId, &TrackDefOwned, OriginDefs, _)> = Vec::with_capacity(events.len());
        for ((def, track), number) in events.into_iter().zip((past.saturating_add(1)..).step_by(2)) {
            copies.push((crate::describe::track_def_id(def), def, origin_defs(def, number), track));
        }
        copies.sort_unstable_by_key(|c| c.0);
        let copied_tracks: Vec<TrackId> = copies.iter().map(|c| c.0).collect();
        let origins: Vec<TrackId> = copies.iter().map(|c| crate::describe::track_def_id(&c.2.map)).collect();
        let origins_by_source: Vec<TrackId> = copies.iter().map(|c| crate::describe::track_def_id(&c.2.by_source)).collect();
        series_left.sort_unstable();
        series_left.dedup();
        let note = StoreNote::Straightened { of: run };
        let id = run_id_of(&record, run.nonce, Some(&note))?;
        if self.straightened_before(id, run, end.ending())? {
            // the entry is missing when the store stopped between the finish and it
            self.journal_straightened(id, &checked)?;
            return Ok(Some(Straightened {
                run: id,
                written: false,
                events: copied_tracks,
                origins,
                origins_by_source,
                series_left,
            }));
        }
        self.remove_failed(id, run)?;
        // eventfull_core's bundle goes in, for the origin tracks' type; the run's other bundles don't
        let options = RunOptions {
            nonce: run.nonce,
            bundles: Vec::new(),
            embed_bundles: true,
            ..RunOptions::deterministic()
        };
        let mut w = self.begin_noted(&record, options, Some(note))?;
        debug_assert_eq!(w.id(), id, "the writer derives the same id");
        // this straighten's own: a folder a stopped one left goes first
        let scratch = self.inner.roots.runs.join(SCRATCH_DIR).join(crate::layout::run_dir_name(&id));
        remove_scratch(&scratch)?;
        let copied = (|| {
            // a run's files define only the clocks its data counts: the new run numbers them anew, by key
            let mut numbers = std::collections::BTreeMap::new();
            for (number, clock) in &described.clocks {
                numbers.insert(*number, w.add_clock(clock)?);
            }
            for map in described.maps.values() {
                w.add_map(map)?;
            }
            let renumbered = |d: &TrackDefOwned| -> Result<TrackDefOwned, StoreError> {
                let clock = numbers.get(&d.clock.0).ok_or(StoreError::Runs(RunRefused::Unreadable { run }))?;
                Ok(TrackDefOwned { clock: shrink_wrap::prelude::UNib32(*clock), ..d.clone() })
            };
            for (id, def, origins, track) in &copies {
                let origins = OriginDefs {
                    map: renumbered(&origins.map)?,
                    by_source: renumbered(&origins.by_source)?,
                };
                copy_track(&mut w, &renumbered(def)?, &origins, track, *id, &scratch.join(id.0.to_string()))?;
            }
            Ok(())
        })();
        let removed = remove_scratch(&scratch);
        match copied {
            Ok(()) => {
                w.end_as(end.ending())?;
                self.journal_straightened(id, &checked)?;
                removed?;
                Ok(Some(Straightened {
                    run: id,
                    written: true,
                    events: copied_tracks,
                    origins,
                    origins_by_source,
                    series_left,
                }))
            }
            Err(e) => {
                // a part copy is no straightened run: it goes, and the error says why
                w.close(CloseAs::Aborted { why: "straighten failed" })?;
                self.delete(id)?;
                Err(e)
            }
        }
    }
}

impl Store {
    /// Whether run `id` is a whole straighten of run `of` that ended as a completed straighten ends it ([end_of]),
    /// not deleted: a straighten done before. A part left by a failed one ends otherwise: aborted with another
    /// reason, or not closed.
    fn straightened_before(&self, id: RunId, of: RunId, end: Ending<'_>) -> Result<bool, StoreError> {
        if !RunDir::new(&self.inner.roots.runs, id).path().is_dir() || self.inner.lock_state().status(id) != crate::journal::RunStatus::Live
        {
            return Ok(false);
        }
        let index = self.inner.run_index(id)?;
        let noted = index.reader.events.described().notes.contains(&StoreNote::Straightened { of });
        let r = &index.reader;
        let want = LastClose {
            abort: match end {
                Ending::Aborted(reason) => Some(reason.to_owned()),
                Ending::Closed | Ending::Recovered => None,
            },
            recovered: end == Ending::Recovered,
        };
        let ended = std::iter::once(&r.events)
            .chain(r.series.values())
            .all(|c| c.end() == ChainEnd::Closed { reason: end.close() } && c.last_close() == want);
        Ok(noted && ended && check_whole(r, &RunDir::new(&self.inner.roots.runs, id)).is_ok())
    }

    /// Remove run `id`, when it is there and is no straighten done before ([Self::straightened_before]): a straighten
    /// of run `of` that stopped or failed left it. Its id is the straighten's own and its files carry
    /// [StoreNote::Straightened] of `of`; a run under the id without that note is refused ([Refused::Exists]).
    /// Refused while a writer in any process writes it, and as [Self::delete] refuses: a pointer, a run kept or a
    /// hold of this process keeps it. The files go at once, as gc collects them, under the writer lock.
    fn remove_failed(&self, id: RunId, of: RunId) -> Result<(), StoreError> {
        let dir = RunDir::new(&self.inner.roots.runs, id);
        if !dir.path().is_dir() {
            return Ok(());
        }
        if self.inner.writes(id) {
            return Err(StoreError::Runs(RunRefused::Writing { run: id }));
        }
        // a writer holds it while it lives; the operating system lets it go when the writer's process dies
        let lock = crate::recover::writer_lock(&dir)?;
        let reader = RunReader::open_in(&dir, ReadMode::Prefix, (self.inner.files(), &self.inner.cache), &self.inner.verdicts)?;
        if !reader.events.described().notes.contains(&StoreNote::Straightened { of }) {
            return Err(StoreError::Refused(Refused::Exists));
        }
        drop(reader);
        self.delete_locked(id, &lock)?;
        if !self.inner.holds.claim(id) {
            return Err(StoreError::Runs(RunRefused::Kept { run: id, why: Kept::Held }));
        }
        let removed = self.inner.remove(&[id]).map_err(|(_, e)| e);
        drop(lock);
        removed?;
        self.inner.record_collected(&[id], None)
    }

    /// Journal that a straighten wrote run `into` from runs `of`, unless the journal says so already.
    fn journal_straightened(&self, into: RunId, of: &[RunId]) -> Result<(), StoreError> {
        let mut state = self.inner.lock_state();
        self.inner.refresh_journal(&mut state)?;
        if of.iter().all(|r| state.straightened_into(*r) == Some(into)) {
            return Ok(());
        }
        for part in of.chunks(crate::journal::ENTRY_ITEMS_MAX) {
            self.inner.journal_locked(&mut state, JournalKindOwned::Straightened { into, of: part.to_vec() })?;
        }
        Ok(())
    }
}

/// Remove a straighten's scratch folder `dir` and what it holds, when there is one.
fn remove_scratch(dir: &std::path::Path) -> Result<(), StoreError> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(crate::error::io("removing a scratch folder", dir)(e)),
        _ => Ok(()),
    }
}

/// How a straighten of the runs `sources` (a run and its backfill runs) ends its run. Aborted when a source's last
/// close was an abort, its reason naming each aborted source's reason; else recovered when a recovery closed a
/// source; else closed. An aborted or recovered source may have lost items, and its straightened run says so as it
/// did.
fn end_of(inner: &crate::store::Inner, sources: &[RunId]) -> Result<SourcesEnd, StoreError> {
    let mut reasons: Vec<String> = Vec::new();
    let mut recovered = false;
    for s in sources {
        let index = inner.run_index(*s)?;
        let r = &index.reader;
        for c in std::iter::once(&r.events).chain(r.series.values()) {
            let last = c.last_close();
            recovered |= last.recovered;
            if c.end() == (ChainEnd::Closed { reason: CloseReason::Aborted }) {
                let reason = last.abort.as_deref().unwrap_or("no reason given");
                if !reasons.iter().any(|r| r == reason) {
                    reasons.push(reason.to_owned());
                }
            }
        }
    }
    Ok(match (reasons.is_empty(), recovered) {
        (false, _) => SourcesEnd::Aborted(format!("{STRAIGHTENED_FROM}{}", reasons.join("; "))),
        (true, true) => SourcesEnd::Recovered,
        (true, false) => SourcesEnd::Closed,
    })
}

/// How a straightened run ends, from its sources ([end_of]).
enum SourcesEnd {
    Closed,
    Recovered,
    Aborted(String),
}

impl SourcesEnd {
    fn ending(&self) -> Ending<'_> {
        match self {
            Self::Closed => Ending::Closed,
            Self::Recovered => Ending::Recovered,
            Self::Aborted(reason) => Ending::Aborted(reason),
        }
    }
}

/// How the abort reason of a straightened run starts when a run it was straightened from was aborted; the sources'
/// reasons follow.
pub const STRAIGHTENED_FROM: &str = "straightened from an aborted run: ";

/// Refused unless every chain of run `run` reads whole: none missing or failed, every piece read and linked from the
/// first to a closed end, nothing damaged, every finished piece verified ([ChainReader::verify_pieces](crate::ChainReader::verify_pieces)). A prefix
/// read passes over a piece whose index doesn't read, so a read of the run's items alone would not see it gone.
pub(crate) fn check_whole(r: &RunReader, dir: &RunDir) -> Result<(), StoreError> {
    let run = dir.id();
    let folder = |c: &ChainRef| match c {
        ChainRef::Series(id) => dir.series(*id),
        ChainRef::Events | ChainRef::Unknown(_) => dir.events(),
    };
    let not_whole = |path: PathBuf| Err(StoreError::Runs(RunRefused::NotWhole { run, path }));
    if let Some(c) = r.missing.first().or(r.failed.first().map(|(c, _)| c)) {
        return not_whole(folder(c));
    }
    let chains = std::iter::once((ChainRef::Events, &r.events)).chain(r.series.iter().map(|(id, c)| (ChainRef::Series(*id), c)));
    for (chain, c) in chains {
        let piece = |source: usize| c.sources().paths().get(source).cloned().unwrap_or_else(|| folder(&chain));
        if let Some(d) = c.damage().first() {
            return not_whole(piece(d.source));
        }
        if let Some((source, _)) = c.unread().first() {
            return not_whole(piece(*source));
        }
        if !ends_whole(c.report()) || c.end() == ChainEnd::Unclosed {
            return not_whole(folder(&chain));
        }
        if let Some(source) = c.verify_pieces()? {
            return not_whole(piece(source));
        }
    }
    Ok(())
}

/// Every piece there, linked, from the first to a close of the last, closed or aborted. A recovered run closes and holds
/// every item a reader takes of it.
fn ends_whole(report: &ww_tape::piece::ChainReport) -> bool {
    !report.head_cut
        && report.strays.is_empty()
        && matches!(report.end, ww_tape::piece::ChainEnd::Closed { .. })
        && report.links.iter().all(|l| *l == ww_tape::piece::ChainLink::Linked)
}
