//! Where each track's sealed data ends: [SealedEnd], what a run stopped, recovered or closed holds of a track for
//! good. A step that resumes a run continues each track from it ([RunReader::sealed_ends]).

use std::collections::BTreeMap;

use eventfull_core::TrackId;
use ww_tape::{ItemNum, TrackKindOwned};

use super::{ChainReader, RunReader};
use crate::error::{Refused, StoreError};
use crate::sources::PieceSources;

/// Where a track's sealed items (a series' sealed samples) end in the files.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SealedEnd {
    /// Items sealed, the next item's ordinal; for a series, samples sealed, the next sample's index.
    pub items: u64,
    /// The start of the newest sealed item, or the tick of the last sealed sample; None with none sealed.
    pub last_tick: Option<i64>,
    /// The latest end of any sealed item, or the tick of the last sealed sample; None with none sealed.
    pub latest_end: Option<i64>,
}

impl<P: PieceSources> ChainReader<P> {
    /// Where track `track`'s sealed data ends in this chain: from its chunks' index entries for an events track, from
    /// its timeline for a series. A track with no chunk ends at 0 items. [Refused::UnknownTrackId] for a track the
    /// chain neither defines nor holds chunks of.
    pub fn sealed_end(&self, track: TrackId) -> Result<SealedEnd, StoreError> {
        let def = self.described().track_by_id(track);
        if let Some(d) = def
            && let TrackKindOwned::Series(series) = &d.kind
        {
            let (timeline, _) = match self.series_timeline(track) {
                Ok(t) => t,
                // a series with no chunk
                Err(StoreError::Refused(Refused::UnknownTrackId { .. })) => return Ok(SealedEnd::default()),
                Err(e) => return Err(e),
            };
            let Some(last) = timeline.stretches().last() else {
                return Ok(SealedEnd::default());
            };
            let items = last.end_item.get();
            let tick = items.checked_sub(1).and_then(|i| last.grid.tick(series.period, ItemNum::new(i)));
            return Ok(SealedEnd { items, last_tick: tick, latest_end: tick });
        }
        let chunks = self.chunks(track)?;
        if def.is_none() && chunks.is_empty() {
            return Err(StoreError::Refused(Refused::UnknownTrackId { id: track }));
        }
        // a backfill run's chunks may overlap and come in any order: the furthest of each
        let mut end = SealedEnd::default();
        for c in chunks {
            end.items = end.items.max(c.first_item.saturating_add(c.count));
            end.last_tick = Some(end.last_tick.map_or(c.last_tick, |t| t.max(c.last_tick)));
            end.latest_end = Some(end.latest_end.map_or(c.latest_end, |t| t.max(c.latest_end)));
        }
        Ok(end)
    }
}

impl RunReader {
    /// Where each of the producer's tracks' sealed data ends, in the chain that holds it, by id: its events tracks
    /// and series. A state track's items are puts, read by tick, and the store's own tracks (live log, lineage) are
    /// not the producer's: neither is listed. A track whose stream file is [missing](Self::missing) or
    /// [failed](Self::failed) is not listed either; one whose stream file holds nothing of it yet, not even its
    /// definition (a writer stopped as it made the file), ends at 0 items.
    pub fn sealed_ends(&self) -> Result<BTreeMap<TrackId, SealedEnd>, StoreError> {
        let mut ends = BTreeMap::new();
        let chains = std::iter::once(&self.events).chain(self.streams.values());
        for chain in chains {
            for def in crate::project::resume::producer_tracks(chain.described()) {
                let id = crate::describe::track_def_id(&def);
                let state = def.repeat.state().is_some();
                // a stream file's track defined in the project file too is read in its stream file
                if state || ends.contains_key(&id) || !std::ptr::eq(self.chain_of(id), chain) {
                    continue;
                }
                if matches!(def.kind, TrackKindOwned::Events(_) | TrackKindOwned::Series(_)) {
                    ends.insert(id, chain.sealed_end(id)?);
                }
            }
        }
        for id in self.streams.keys() {
            ends.entry(*id).or_default();
        }
        Ok(ends)
    }
}
