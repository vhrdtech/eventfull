//! Straighten: a run's events tracks merged with its backfill runs and written again as one run, strictly ordered,
//! on the user's command ([Store::straighten]).
//!
//! A backfill run keeps every late item, but its chunks may overlap, and a read merges them with the run's on every
//! read ([Cursor](crate::Cursor)). A straighten reads each events track of a finished run through that merge and writes
//! the items, in order of start, to a new run: the run's record with the run's nonce, the run's clocks and maps, each
//! events track's definition, and [StoreNote::Straightened] naming the run. Bundles embedded in the run are not
//! copied, each track's definition names its own; `eventfull_core`'s is embedded.
//!
//! A straightened run replaces the run's events tracks only, not the run:
//!
//! - Series tracks take no late samples and are not copied ([Straightened::series_left]); they stay in the run.
//! - An item's ordinal in the new run is its place in order of start, not the one it had in the run or its backfill
//!   run. Each events track gets an origin track, a map: one [OriginStretch] per stretch of items that came from
//!   consecutive items of one run, typed by `eventfull_core`'s bundle and noted with [StoreNote::OriginMap]. A
//!   reference taken before resolves to the item after with [Store::item_straightened], and back with
//!   [Store::item_origin]. A completed straighten is journalled
//!   ([JournalKind::Straightened](eventfull_core::JournalKind::Straightened)), so a reference resolves after the run
//!   is deleted and collected.
//!
//! Nothing is deleted or pointed at by a straighten. [Store::set_current] of the new run moves the pointers of its
//! events tracks only ([Straightened::events]). Origin tracks take no pointer and are no timeline tracks: they are
//! read through the new run ([RunRefused::OriginTrack]). A series track's pointer
//! stays on the run, and [Store::set_pointer] of a series track to the new run is refused.
//! The run, with its series data, stays until the application deletes it; [Store::delete] refuses while a pointer
//! names it.

use std::num::NonZeroUsize;

use std::path::PathBuf;
use std::sync::Arc;

use eventfull_core::{ChainRef, Ends, EventsDef, ItemRef, JournalKindOwned, OriginStretch, RunId, StoreNote, TrackId};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::{DimensionOwned, FinishState, TrackDefOwned, TrackKindOwned, TypeRefOwned};

use crate::error::{RunRefused, StoreError};
use crate::events::EventsWriter;
use crate::layout::RunDir;
use crate::pointers::{backfill_of, run_of};
use crate::read::RunReader;
use crate::store::{Store, StoreWriter};
use crate::timeline::{TimelineTrack, TrackState};
use crate::write::{RunOptions, run_id_of};

/// Items a straighten reads in one batch.
const BATCH_ITEMS: usize = 4096;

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
    /// The origin track of each of [Self::events], in its order: where each item came from
    /// ([StoreNote::OriginMap], [Store::item_origin]). They take no pointer.
    pub origins: Vec<TrackId>,
    /// The run's series tracks, sorted, not copied: they stay in the run, and deleting the run deletes them.
    pub series_left: Vec<TrackId>,
}

impl Store {
    /// Write run `run`'s events tracks, merged with its backfill runs, as one strictly ordered run, see the
    /// [module docs](crate::straighten). None when the run has no backfill run: it is ordered already. A call the
    /// application makes on the user's command, never on its own: it reads every item of the run.
    ///
    /// An aborted or recovered run, or one with an aborted backfill run, may be straightened: the new run ends
    /// aborted too, its reason [STRAIGHTENED_FROM] and the sources' reasons, and a pointer names it only as
    /// [Aborted::Allow](crate::Aborted::Allow) lets it.
    ///
    /// # Errors
    ///
    /// [RunRefused::NotFinished] for a run still written or with unfinished files, [RunRefused::IsBackfill] for a
    /// backfill run, [RunRefused::Unreadable] when a backfill run is gone or a chunk doesn't read: a straighten
    /// copies every item or none, [RunRefused::NotWhole] when a chain of the run or a backfill run doesn't read whole.
    /// A failed write is aborted and deleted; its id is free again once gc collects it.
    pub fn straighten(&self, run: RunId) -> Result<Option<Straightened>, StoreError> {
        let refused = |r| Err(StoreError::Runs(r));
        if self.inner.live_of(run).is_some() {
            return refused(RunRefused::NotFinished { run });
        }
        let index = self.inner.run_index(run)?;
        if !index.finished() {
            return refused(RunRefused::NotFinished { run });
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
        let mut copies: Vec<(TrackId, &TrackDefOwned, TrackDefOwned, _)> = Vec::with_capacity(events.len());
        for ((def, track), number) in events.into_iter().zip(past.saturating_add(1)..) {
            copies.push((crate::describe::track_def_id(def), def, origin_def(def, number), track));
        }
        copies.sort_unstable_by_key(|c| c.0);
        let copied_tracks: Vec<TrackId> = copies.iter().map(|c| c.0).collect();
        let origins: Vec<TrackId> = copies.iter().map(|c| crate::describe::track_def_id(&c.2)).collect();
        series_left.sort_unstable();
        series_left.dedup();
        let note = StoreNote::Straightened { of: run };
        let id = run_id_of(&record, run.nonce, Some(&note))?;
        if self.straightened_before(id, run, end.as_deref())? {
            // the entry is missing when the store stopped between the finish and it
            self.journal_straightened(id, &checked)?;
            return Ok(Some(Straightened {
                run: id,
                written: false,
                events: copied_tracks,
                origins,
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
        debug_assert_eq!(w.dir().id(), id, "the writer derives the same id");
        let copied = (|| {
            for (number, clock) in &described.clocks {
                if w.add_clock(clock)? != *number {
                    // the definitions name clocks by number: a run whose numbers have gaps can't be copied as is
                    return Err(StoreError::Runs(RunRefused::Unreadable { run }));
                }
            }
            for map in described.maps.values() {
                w.add_map(map)?;
            }
            for (id, def, origin, track) in &copies {
                copy_track(&mut w, def, origin, track, *id)?;
            }
            Ok(())
        })();
        match copied {
            Ok(()) => {
                match &end {
                    None => w.finish()?,
                    Some(reason) => w.abort(reason)?,
                };
                self.journal_straightened(id, &checked)?;
                Ok(Some(Straightened {
                    run: id,
                    written: true,
                    events: copied_tracks,
                    origins,
                    series_left,
                }))
            }
            Err(e) => {
                // a part copy is no straightened run: it goes, and the error says why
                w.abort("straighten failed")?;
                self.delete(id)?;
                Err(e)
            }
        }
    }
}

impl Store {
    /// Whether run `id` is a whole straighten of run `of` that ended as a completed straighten ends it, finished when
    /// `end` is None, else aborted with reason `end` ([end_of]), not deleted: a straighten done before. A part left
    /// by a failed one ends otherwise: aborted with another reason, or not finished.
    fn straightened_before(&self, id: RunId, of: RunId, end: Option<&str>) -> Result<bool, StoreError> {
        if !RunDir::new(&self.inner.roots.runs, id).path().is_dir() || self.inner.lock_state().status(id) != eventfull_core::RunStatus::Live
        {
            return Ok(false);
        }
        let index = self.inner.run_index(id)?;
        let noted = index.reader.events.described().notes.contains(&StoreNote::Straightened { of });
        let r = &index.reader;
        let ended = std::iter::once(&r.events).chain(r.series.values()).all(|c| {
            let reason = c.described().abort.as_ref().map(|a| a.reason.as_str());
            let state = if end.is_some() {
                FinishState::Aborted
            } else {
                FinishState::Complete
            };
            c.finish_state() == Some(state) && reason == end
        });
        Ok(noted && ended && check_whole(r, &RunDir::new(&self.inner.roots.runs, id)).is_ok())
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

/// How a straighten of the runs `sources` (a run and its backfill runs) ends its run: None, finished, when every
/// source finished complete; else the abort reason, which names each aborted source's reason. An aborted source may
/// have lost items, and its straightened run says so as it did.
fn end_of(inner: &crate::store::Inner, sources: &[RunId]) -> Result<Option<String>, StoreError> {
    let mut reasons: Vec<String> = Vec::new();
    for s in sources {
        let index = inner.run_index(*s)?;
        let r = &index.reader;
        for c in std::iter::once(&r.events).chain(r.series.values()) {
            if c.finish_state() == Some(FinishState::Aborted) {
                let reason = c.described().abort.as_ref().map_or("no reason given", |a| a.reason.as_str());
                if !reasons.iter().any(|r| r == reason) {
                    reasons.push(reason.to_owned());
                }
            }
        }
    }
    Ok((!reasons.is_empty()).then(|| format!("{STRAIGHTENED_FROM}{}", reasons.join("; "))))
}

/// How the abort reason of a straightened run starts when a run it was straightened from was aborted; the sources'
/// reasons follow.
pub const STRAIGHTENED_FROM: &str = "straightened from an aborted run: ";

/// Refused unless every chain of run `run` reads whole: none missing or failed, every piece read and linked from the
/// first to a finished end, nothing damaged. A prefix read passes over a piece whose index doesn't read, so a read
/// of the run's items alone would not see it gone.
fn check_whole(r: &RunReader, dir: &RunDir) -> Result<(), StoreError> {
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
        if !ends_whole(c.report()) || c.finish_state().is_none() {
            return not_whole(folder(&chain));
        }
    }
    Ok(())
}

/// Every piece there, linked, from the first to an end: complete, or aborted. A recovered run ends aborted and holds
/// every item a reader takes of it.
fn ends_whole(report: &ww_tape::piece::ChainReport) -> bool {
    !report.head_cut
        && report.strays.is_empty()
        && matches!(report.end, ww_tape::piece::ChainEnd::Complete | ww_tape::piece::ChainEnd::Aborted)
        && report.links.iter().all(|l| *l == ww_tape::piece::ChainLink::Linked)
}

/// The dimension that sets an origin track apart from the events track it maps: name and value.
pub const ORIGIN_DIMENSION: (&str, &str) = ("eventfull.origin", "items");

/// Path of [OriginStretch] in `eventfull_core`'s bundle: the item type of an origin track.
const ORIGIN_PATH: &str = "OriginStretch";

/// The origin track, numbered `number`, of events track `def`: its key, clock and dimensions with
/// [ORIGIN_DIMENSION], spans of [OriginStretch] items, typed by `eventfull_core`'s bundle.
fn origin_def(def: &TrackDefOwned, number: u32) -> TrackDefOwned {
    let mut dimensions = def.dimensions.clone();
    dimensions.push(DimensionOwned {
        name: ORIGIN_DIMENSION.0.to_owned(),
        value: ORIGIN_DIMENSION.1.to_owned(),
    });
    dimensions.sort_by(|a, b| a.name.cmp(&b.name));
    let krate = eventfull_core::crate_version().make_owned();
    TrackDefOwned {
        number: UNib32(number),
        key: def.key,
        clock: def.clock,
        dimensions,
        api: krate.clone(),
        bundle: eventfull_core::API_HASH.to_vec(),
        path: Vec::new(),
        keys: Vec::new(),
        item: Some(TypeRefOwned {
            bundle: eventfull_core::API_HASH.to_vec(),
            krate,
            path: ORIGIN_PATH.to_owned(),
        }),
        label: format!("{}.origin", def.label),
        sticky: false,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: false }),
    }
}

/// Copy events track `id` (`def`), read through `track`, to `w` in order of start, and where each item came from to
/// its origin track `origin`.
fn copy_track(
    w: &mut StoreWriter,
    def: &TrackDefOwned,
    origin: &TrackDefOwned,
    track: &Arc<TimelineTrack>,
    id: TrackId,
) -> Result<(), StoreError> {
    let mut h = w.add_events_track(def)?;
    let mut o = w.add_events_track_noted(origin, StoreNote::OriginMap { map: crate::describe::track_def_id(origin), of: id })?;
    let mut stretch: Option<(OriginStretch, i64, i64)> = None;
    let mut next = 0u64;
    let step = NonZeroUsize::new(BATCH_ITEMS).expect("not zero");
    let mut cursor = track.cursor(None)?;
    while let Some(batch) = cursor.next_batch(step)? {
        if let Some(hole) = batch.holes.first() {
            return Err(StoreError::Runs(RunRefused::Unreadable { run: hole.run }));
        }
        for i in batch.items {
            h.push(Tick(i.item.start), Tick(i.item.end), i.item.flags, &i.item.payload)?;
            match &mut stretch {
                Some((s, _, last)) if s.source == i.run && s.source_first + s.count == i.item.ordinal => {
                    s.count += 1;
                    *last = i.item.start;
                }
                _ => {
                    if let Some(done) = stretch.take() {
                        push_stretch(&mut o, done)?;
                    }
                    let s = OriginStretch {
                        first: next,
                        count: 1,
                        source: i.run,
                        source_first: i.item.ordinal,
                    };
                    stretch = Some((s, i.item.start, i.item.start));
                }
            }
            next += 1;
        }
    }
    stretch.map_or(Ok(()), |done| push_stretch(&mut o, done))
}

/// Stretch `s`, from the start of its first item to that of its last, as an item of an origin track.
fn push_stretch(o: &mut EventsWriter, (s, first, last): (OriginStretch, i64, i64)) -> Result<(), StoreError> {
    o.push(Tick(first), Tick(last), 0, &s.to_ww_bytes_owned().map_err(StoreError::Encode)?)
}

/// Most origin maps a store keeps read.
pub(crate) const ORIGIN_MAPS_MAX: usize = 16;

/// A straightened track's origin track, read whole: its stretches by first ordinal, and their places by source.
#[derive(Debug)]
pub(crate) struct OriginMap {
    stretches: Vec<OriginStretch>,
    by_source: Vec<usize>,
}

impl OriginMap {
    fn new(mut stretches: Vec<OriginStretch>) -> Self {
        stretches.sort_unstable_by_key(|s| s.first);
        let mut by_source: Vec<usize> = (0..stretches.len()).collect();
        by_source.sort_unstable_by_key(|i| stretches.get(*i).map(|s| (s.source, s.source_first)));
        OriginMap { stretches, by_source }
    }

    /// The run and ordinal item `ordinal` of the straightened track came from.
    fn origin(&self, ordinal: u64) -> Option<(RunId, u64)> {
        let i = self.stretches.partition_point(|s| s.first + s.count <= ordinal);
        let s = self.stretches.get(i).filter(|s| s.first <= ordinal)?;
        Some((s.source, s.source_first + (ordinal - s.first)))
    }

    /// The ordinal in the straightened track of item `ordinal` of run `source`.
    fn straightened(&self, source: RunId, ordinal: u64) -> Option<u64> {
        let at = |i: &usize| self.stretches.get(*i).expect("by_source names stretches");
        let i = self.by_source.partition_point(|i| (at(i).source, at(i).source_first) <= (source, ordinal));
        let s = at(self.by_source.get(i.checked_sub(1)?)?);
        (s.source == source && ordinal < s.source_first + s.count).then(|| s.first + (ordinal - s.source_first))
    }
}

impl Store {
    /// The item that item `item` of a straightened run came from: of the run straightened or one of its backfill
    /// runs ([StoreNote::OriginMap]). None when its run is no straightened run or has no such item.
    ///
    /// # Errors
    ///
    /// When the run doesn't read, or its origin track doesn't read whole ([RunRefused::Unreadable]).
    pub fn item_origin(&self, item: ItemRef) -> Result<Option<ItemRef>, StoreError> {
        let Some(map) = self.origin_map(item.run, item.track)? else {
            return Ok(None);
        };
        Ok(map.origin(item.ordinal).map(|(run, ordinal)| ItemRef { run, track: item.track, ordinal }))
    }

    /// The item of the straightened run that item `item` of a run or of one of its backfill runs became: the
    /// reference taken before a [straighten](Self::straighten), resolved after it through the journal
    /// ([JournalKind::Straightened](eventfull_core::JournalKind::Straightened)) and the straightened run's origin
    /// tracks: it needs no file of the run, which may be deleted and collected. None when no straighten of the run
    /// completed, the straightened run is deleted or gone, or it holds no such item.
    ///
    /// # Errors
    ///
    /// When the straightened run doesn't read, or its origin track doesn't read whole ([RunRefused::Unreadable]).
    pub fn item_straightened(&self, item: ItemRef) -> Result<Option<ItemRef>, StoreError> {
        let id = {
            let mut state = self.inner.lock_state();
            self.inner.refresh_journal(&mut state)?;
            match state.straightened_into(item.run) {
                Some(id) if state.status(id) == eventfull_core::RunStatus::Live => id,
                _ => return Ok(None),
            }
        };
        let Some(map) = self.origin_map(id, item.track)? else {
            return Ok(None);
        };
        Ok(map
            .straightened(item.run, item.ordinal)
            .map(|ordinal| ItemRef { run: id, track: item.track, ordinal }))
    }

    /// The origin map of events track `track` of run `run`, kept once read; None when the run has none for it.
    fn origin_map(&self, run: RunId, track: TrackId) -> Result<Option<Arc<OriginMap>>, StoreError> {
        if let Some(m) = self.inner.lock_origin_maps().get(&(run, track)) {
            return Ok(Some(Arc::clone(m)));
        }
        let index = self.inner.run_index(run)?;
        let events = &index.reader.events;
        let Some(map) = events.described().notes.iter().find_map(|n| match n {
            StoreNote::OriginMap { map, of } if *of == track => Some(*map),
            _ => None,
        }) else {
            return Ok(None);
        };
        let read = events.items(map, None)?;
        if read.stopped.is_some() {
            return Err(StoreError::Runs(RunRefused::Unreadable { run }));
        }
        let mut stretches = Vec::with_capacity(read.items.len());
        for i in read.items {
            stretches.push(OriginStretch::from_ww_bytes(&i.payload).map_err(StoreError::Encode)?);
        }
        let map = Arc::new(OriginMap::new(stretches));
        let mut maps = self.inner.lock_origin_maps();
        if maps.len() >= ORIGIN_MAPS_MAX {
            maps.pop_first();
        }
        maps.insert((run, track), Arc::clone(&map));
        Ok(Some(map))
    }
}
