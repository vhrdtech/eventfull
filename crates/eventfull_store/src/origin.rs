//! Origin tracks: where each item of a straightened run came from ([Store::item_origin]), and what an item of a run
//! became once straightened ([Store::item_straightened]). A [straighten](crate::straighten) writes them.

use std::num::NonZeroUsize;
use std::sync::Arc;

use eventfull_core::{Ends, EventsDef, ItemRef, OriginStretch, RunId, StoreNote, TrackId};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::{DimensionOwned, TrackDefOwned, TrackKindOwned, TypeRefOwned};

use crate::error::{RunRefused, StoreError};
use crate::events::EventsWriter;
use crate::store::{Store, StoreWriter};
use crate::timeline::TimelineTrack;

/// Items a straighten reads in one batch.
const BATCH_ITEMS: usize = 4096;

/// The dimension that sets an origin track apart from the events track it maps: name and value.
pub const ORIGIN_DIMENSION: (&str, &str) = ("eventfull.origin", "items");

/// Path of [OriginStretch] in `eventfull_core`'s bundle: the item type of an origin track.
const ORIGIN_PATH: &str = "OriginStretch";

/// The origin track, numbered `number`, of events track `def`: its key, clock and dimensions with
/// [ORIGIN_DIMENSION], spans of [OriginStretch] items, typed by `eventfull_core`'s bundle.
pub(crate) fn origin_def(def: &TrackDefOwned, number: u32) -> TrackDefOwned {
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
pub(crate) fn copy_track(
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
