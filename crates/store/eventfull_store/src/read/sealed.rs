//! Where each track's sealed data ends: [SealedEnd], what a run stopped, recovered or closed holds of a track for
//! good. A step that resumes a run continues each track from it ([RunReader::sealed_ends]). Where a stopped run ends
//! on each of its clocks ([RunReader::ends]): a track's value holds up to it and no further.

use std::collections::BTreeMap;

use eventfull_core::TrackId;
use eventfull_time::{ClockKey, Tick, TickSpan};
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
    /// its timeline for a series, which takes in the open frames the reader was given ([Self::set_open_series]). A track
    /// with no chunk ends at 0 items. [Refused::UnknownTrackId] for a track the chain neither defines nor holds chunks of.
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

    /// The ticks the sealed chunks of bank `track` take, first to last: up to where the levels are known, a change at
    /// that very tick with it. None for a bank with no chunk.
    pub(crate) fn levels_ticks(&self, track: TrackId) -> Result<Option<TickSpan>, StoreError> {
        let to = |c: &super::ChunkRef| c.latest_end.max(c.last_tick.saturating_add(1));
        let each = self.chunks(track)?.iter().map(|c| (c.first_tick, to(c)));
        let hull = each.reduce(|(a, b), (from, to)| (a.min(from), b.max(to)));
        Ok(hull.and_then(|(from, to)| TickSpan::new(Tick(from), Tick(to))))
    }
}

impl RunReader {
    /// Where each of the producer's tracks' sealed data ends, in the chain that holds it, by id: its events tracks,
    /// series and banks of digital signals. A state track's items are puts, read by tick, and the store's own tracks (live log, lineage) are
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
                match def.kind {
                    TrackKindOwned::Events(_) | TrackKindOwned::Series(_) | TrackKindOwned::Levels(_) => {
                        ends.insert(id, chain.sealed_end(id)?);
                    }
                    TrackKindOwned::Bytes | TrackKindOwned::Unknown(_) => {}
                }
            }
        }
        for id in self.streams.keys() {
            ends.entry(*id).or_default();
        }
        Ok(ends)
    }

    /// Where the run ends on each clock its tracks count, its last tick: the last of the span its record covers on
    /// that clock, else the furthest its producer's tracks reach there. A series reaches the tick before its next
    /// sample would be due, an events or a state track its items' latest end. A value holds up to it, inclusive, and
    /// no further (TRK-2).
    ///
    /// A state lasts to its run's end, which its start does not say: a clock that only state tracks count is not
    /// listed, nor one no track reaches. A track whose stream file is [missing](Self::missing) or
    /// [failed](Self::failed) reaches nowhere.
    pub fn ends(&self) -> Result<BTreeMap<ClockKey, Tick>, StoreError> {
        // per clock: the furthest tick, and whether a track other than a state reaches it
        let mut reach: BTreeMap<ClockKey, (i64, bool)> = BTreeMap::new();
        let chains = std::iter::once(&self.events).chain(self.streams.values());
        for chain in chains {
            let described = chain.described();
            for def in crate::project::resume::producer_tracks(described) {
                let id = crate::describe::track_def_id(&def);
                // a stream file's track defined in the project file too is read in its stream file
                if !std::ptr::eq(self.chain_of(id), chain) {
                    continue;
                }
                let Some(clock) = described.clocks.get(&def.clock.get()).map(eventfull_time::Clock::key) else {
                    continue;
                };
                let (to, state) = match &def.kind {
                    TrackKindOwned::Series(series) => (last_held_tick(chain, id, series.period)?, false),
                    TrackKindOwned::Events(_) => (chain.sealed_end(id)?.latest_end, def.repeat.state().is_some()),
                    // a bank is known up to where its last chunk ends
                    TrackKindOwned::Levels(_) => (chain.sealed_end(id)?.latest_end, false),
                    TrackKindOwned::Bytes | TrackKindOwned::Unknown(_) => continue,
                };
                if let Some(t) = to {
                    let r = reach.entry(clock).or_insert((t, false));
                    *r = (r.0.max(t), r.1 || !state);
                }
            }
        }
        let mut ends: BTreeMap<ClockKey, Tick> = reach.into_iter().filter(|(_, (_, s))| *s).map(|(c, (t, _))| (c, Tick(t))).collect();
        let covers = self.events.described().run.as_ref().and_then(|r| r.covers);
        if let Some(c) = covers.filter(|c| c.span.end().0 > c.span.start().0) {
            ends.insert(c.clock, Tick(c.span.end().0.saturating_sub(1)));
        }
        Ok(ends)
    }
}

/// The last tick series `track` of `chain` holds its last sample to: the one before its next sample would be due, its
/// samples `period` ticks apart. None without samples or past the tick line.
fn last_held_tick<P: PieceSources>(
    chain: &ChainReader<P>,
    track: TrackId,
    period: exact_units::Ratio64,
) -> Result<Option<i64>, StoreError> {
    let timeline = match chain.series_timeline(track) {
        Ok((t, _)) => t,
        Err(StoreError::Refused(Refused::UnknownTrackId { .. })) => return Ok(None),
        Err(e) => return Err(e),
    };
    let next = timeline.stretches().last().and_then(|last| last.grid.tick(period, last.end_item));
    Ok(next.map(|t| t.saturating_sub(1)))
}
