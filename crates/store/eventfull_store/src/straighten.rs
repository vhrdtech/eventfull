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
//! - Series tracks and banks of digital signals take nothing late and are not copied ([Straightened::series_left]); they stay in the run.
//! - An item's ordinal in the new run is its place in order of start, not the one it had in the run or its backfill
//!   run. Each events track gets two origin tracks ([origin](crate::origin)): one
//!   [OriginStretch](eventfull_core::OriginStretch) per stretch of items that came from consecutive items of one
//!   run, in order of the new ordinal ([StoreNote::OriginMap]) and of the source ([StoreNote::OriginBySource]). A
//!   reference taken before resolves to the item after with [Store::item_straightened], and back with
//!   [Store::item_origin], each a binary search over an origin track's chunks. The new run's note names the run, so a
//!   reference resolves after the run is hidden.
//!
//! Nothing is hidden or put by a straighten. [Store::set_current] of the new run shows it over its events tracks
//! only ([Straightened::events]). Origin tracks take no put and are no timeline tracks: they are read through the new
//! run ([RunRefused::OriginTrack]). A series track or a bank stays shown from the run, and a put of one to the new
//! run is refused.

use std::path::PathBuf;

use eventfull_core::{CallOwned, RunId, RunOnly, StoreNote, TrackId};
use ww_tape::{TrackDefOwned, TrackKindOwned};

use crate::close_waits::OnRefused;
use crate::error::{Refused, RunRefused, StoreError};
use crate::origin::{OriginDefs, SCRATCH_DIR, copy_track, origin_defs};
use crate::read::RunReader;
use crate::store::{Store, backfill_of, run_of};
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
    /// The run's series tracks and banks of digital signals, sorted, not copied: they stay in the run, and deleting the run deletes them.
    pub series_left: Vec<TrackId>,
}

impl Store {
    /// Write run `run`'s events tracks, merged with its backfill runs, as one strictly ordered run, see the
    /// [module docs](crate::straighten). None when the run has no backfill run: it is ordered already. A call the
    /// application makes on the user's command, never on its own: it reads every item of the run.
    ///
    /// A run whose last close was an abort, or one with such a backfill run, may be straightened: the new run ends
    /// aborted too, its reason [STRAIGHTENED_FROM] and the sources' reasons, and a put shows it only as
    /// [Aborted::Allow](crate::Aborted::Allow) lets it.
    ///
    /// # Errors
    ///
    /// [RunRefused::Writing] while a writer holds the run, [RunRefused::Unclosed] for one whose writer stopped before its
    /// close, [RunRefused::IsBackfill] for a
    /// backfill run, [RunRefused::Unreadable] when a backfill run is gone or a chunk doesn't read: a straighten
    /// copies every item or none, [RunRefused::NotWhole] when a chain of the run or a backfill run doesn't read whole.
    /// A failed write is aborted and deleted; a straighten of the run after a failed or stopped one is refused with
    /// [Refused::Exists], as the project holds a run of that id.
    pub fn straighten(&self, run: RunId) -> Result<Option<Straightened>, StoreError> {
        let refused = |r| Err(StoreError::Runs(r));
        if self.inner.writes(run) {
            return refused(RunRefused::Writing { run });
        }
        let Some(state) = self.inner.run_state(run) else {
            return refused(RunRefused::NotFound { run });
        };
        if state.closes == 0 {
            return refused(RunRefused::Unclosed { run });
        }
        let index = self.inner.run_index(run)?;
        if let Some(of) = backfill_of(&index.reader) {
            return refused(RunRefused::IsBackfill { run, of });
        }
        let Some(record) = run_of(&index.reader).cloned() else {
            return refused(RunRefused::Unreadable { run });
        };
        let described = index.reader.events.described();
        let timeline = self.timeline()?;
        let mut events = Vec::new();
        let mut series_left: Vec<TrackId> = index.reader.streams.keys().copied().collect();
        let mut backfilled = false;
        check_whole(&index.reader, run)?;
        let mut checked = vec![run];
        for def in described.tracks.values() {
            let id = crate::describe::track_def_id(def);
            match def.kind {
                TrackKindOwned::Series(_) | TrackKindOwned::Levels(_) => {
                    series_left.push(id);
                    continue;
                }
                TrackKindOwned::Events(_) | TrackKindOwned::Bytes | TrackKindOwned::Unknown(_) => {}
            }
            let track = timeline.run_track(run, id)?;
            for (_, state, sources) in track.source_runs() {
                match state {
                    TrackState::Present => backfilled |= sources.len() > 1,
                    TrackState::Partial { backfill, .. } => return refused(RunRefused::Unreadable { run: backfill }),
                    TrackState::Missing(_) => return refused(RunRefused::Unreadable { run }),
                    TrackState::Pruned => return refused(RunRefused::Pruned { run, track: id }),
                }
                // a backfill run's lost piece gives no hole to a read: its files are checked whole, as the run's
                for s in sources {
                    if !checked.contains(&s) {
                        check_whole(&self.inner.run_index(s)?.reader, s)?;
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
        // the copy read what its run read, not what the inputs hold now
        let is_read = |n: &&StoreNote| matches!(n, StoreNote::ReadUpTo { .. });
        let read: Vec<StoreNote> = described.notes.iter().filter(is_read).copied().collect();
        // origin tracks take numbers past every number of the run, series tracks' too
        let numbers = std::iter::once(&index.reader.events).chain(index.reader.streams.values());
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
        if self.straightened_before(id, run)? {
            return Ok(Some(Straightened {
                run: id,
                written: false,
                events: copied_tracks,
                origins,
                origins_by_source,
                series_left,
            }));
        }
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
        // a memory project has no folder: its straighten sorts in memory
        let scratch = self
            .inner
            .project
            .inner()
            .files_dir()
            .map(|f| f.join(SCRATCH_DIR).join(crate::layout::run_name(&id)));
        if let Some(s) = &scratch {
            remove_scratch(s)?;
        }
        let copied = (|| {
            // a run's files define only the clocks its data counts: the new run numbers them anew, by key
            let mut numbers = std::collections::BTreeMap::new();
            if described.by_module() {
                w.mark_by_module()?;
            }
            for look in described.items.iter().filter(|item| crate::describe::is_look(item)) {
                if let Some(bytes) = described.bundles.get(&look.ty.bundle) {
                    w.add_bundle(&look.ty.bundle, bytes)?;
                }
                w.typed_item(look)?;
            }
            for (number, clock) in &described.clocks {
                numbers.insert(*number, w.add_clock(clock)?);
            }
            for map in described.maps.values() {
                w.add_map(map)?;
            }
            let renumbered = |d: &TrackDefOwned| -> Result<TrackDefOwned, StoreError> {
                let clock = numbers.get(&d.clock.get()).ok_or(StoreError::Runs(RunRefused::Unreadable { run }))?;
                Ok(TrackDefOwned { clock: ww_tape::ClockNum::new(*clock), ..d.clone() })
            };
            for (id, def, origins, track) in &copies {
                let origins = OriginDefs {
                    map: renumbered(&origins.map)?,
                    by_source: renumbered(&origins.by_source)?,
                };
                copy_track(
                    &mut w,
                    &renumbered(def)?,
                    &origins,
                    track,
                    *id,
                    scratch.as_ref().map(|s| s.join(id.0.to_string())).as_deref(),
                )?;
                if let Some(source) = track.run_at(run) {
                    w.copy_gaps(*id, source)?;
                }
            }
            Ok(())
        })();
        let removed = scratch.as_deref().map_or(Ok(()), remove_scratch);
        match copied {
            Ok(()) => {
                w.end_noting((end.ending(), OnRefused::Wait), &read)?;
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
                self.inner.project.call(CallOwned::DeleteRun(RunOnly { run: id }))?;
                Err(e)
            }
        }
    }
}

impl Store {
    /// Whether an earlier straighten of `of` wrote run `id` whole and closed it. Refused when the project holds `id`
    /// otherwise: a straighten that stopped part way, hidden or not.
    fn straightened_before(&self, id: RunId, of: RunId) -> Result<bool, StoreError> {
        let Some(state) = self.inner.run_state(id) else {
            return Ok(false);
        };
        if self.inner.writes(id) {
            return Err(StoreError::Runs(RunRefused::Writing { run: id }));
        }
        let index = self.inner.run_index(id)?;
        let noted = index.reader.events.described().notes.contains(&StoreNote::Straightened { of });
        if noted && state.closes > 0 && !state.hidden && check_whole(&index.reader, id).is_ok() {
            return Ok(true);
        }
        Err(StoreError::Refused(Refused::Exists))
    }
}

fn remove_scratch(dir: &std::path::Path) -> Result<(), StoreError> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(crate::error::io("removing a scratch folder", dir)(e)),
        _ => Ok(()),
    }
}

/// How the straightened run ends, from how its sources ended.
fn end_of(inner: &crate::store::Inner, sources: &[RunId]) -> Result<SourcesEnd, StoreError> {
    let (mut reasons, mut recovered) = (Vec::new(), false);
    for s in sources {
        let state = inner.run_state(*s).ok_or(StoreError::Runs(RunRefused::NotFound { run: *s }))?;
        // a run and its backfill run aborted together give one reason
        if let Some(r) = state.abort.filter(|r| state.aborted && !reasons.contains(r)) {
            reasons.push(r);
        }
        recovered |= state.recovered;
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

/// Refused unless run `run`, read as `r`, reads whole: every stream file there, every piece of each chain linked to
/// the next from the first, no damage, nothing unread, every piece holding it verified. The last piece may be open:
/// the project file is written on.
pub(crate) fn check_whole(r: &RunReader, run: RunId) -> Result<(), StoreError> {
    let not_whole = |path: PathBuf| Err(StoreError::Runs(RunRefused::NotWhole { run, path }));
    if let Some(c) = r.missing.first().or(r.failed.first().map(|(c, _)| c)) {
        let path = r.events.sources().paths().first().cloned().unwrap_or_default();
        return not_whole(match c {
            eventfull_core::ChainRef::Stream(id) => crate::layout::stream_file(&crate::layout::files_dir(&path), run, *id),
            _ => path,
        });
    }
    // a memory-only track is no file of the run, its oldest pieces dropped by its bound: nothing to check
    let files = r.streams.iter().filter(|(t, _)| !r.memory.contains(t)).map(|(_, c)| c);
    for c in std::iter::once(&r.events).chain(files) {
        let piece = |source: usize| crate::PieceSources::path(c.sources(), source).map(std::path::Path::to_path_buf).unwrap_or_default();
        if !links_whole(c.report()) {
            return not_whole(piece(0));
        }
        if let Some(d) = c.damage().first() {
            return not_whole(piece(d.source));
        }
        if let Some((source, _)) = c.unread().first() {
            return not_whole(piece(*source));
        }
        if let Some(source) = c.verify_pieces()? {
            return not_whole(piece(source));
        }
    }
    Ok(())
}

/// Every piece there and linked to the next from the first; the last may be open or closed.
fn links_whole(report: &ww_tape::piece::ChainReport) -> bool {
    use ww_tape::piece::{ChainEnd, ChainLink};
    !report.head_cut
        && report.end != ChainEnd::TailCut
        && report
            .links
            .iter()
            .all(|l| matches!(l, ChainLink::Linked | ChainLink::Unproven | ChainLink::Removed { .. }))
}
