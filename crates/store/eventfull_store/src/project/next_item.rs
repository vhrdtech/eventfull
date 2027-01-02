//! Where a reopened run's tracks go on (CORE-19): at the item after the last one, also when that one is lost.
//!
//! A writer numbers its items on from the chunks a file holds. With the last chunk lost to damage, and the index that
//! listed it too, those chunks end too early: the next item would get the number of a lost one, and samples, placed by
//! their count, would lie too early. So the end is asked of all that names it:
//! - a tree block, or the index page of a chunk list that doesn't read, names the end of the items below it;
//! - a run's close states the end of each track. It holds only for a run closed once, whose later sessions, if any, are
//!   not lost with the damage: a reopen writes its entry and more, so with one block lost there was none.
//!
//! ww_tape's writer refuses a chunk whose number it can't prove ([ProjectInner::is_unproven]): bytes lost before it may have
//! held items of the track. There a tree block is no proof, for one written while the run went on ends before the newest
//! items. The number is stated only where no data was lost after the track's last chunk, or where the close says it.
//!
//! Where nothing names the end, the reopen is refused ([RunRefused::EndLost]); the run still reads.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{ChainRef, RunId, TrackEndOwned, TrackId};
use ww_tape::series::{SeriesGrid, SeriesStretch};
use ww_tape::{TrackDefOwned, TrackKindOwned};

use super::ProjectInner;
use super::resume::series_last;
use crate::describe::track_def_id;
use crate::error::{RunRefused, StoreError};
use crate::read::{EndTold, RunReader};

/// Where the tracks of a run being reopened go on, asked before anything of the reopen is written.
#[derive(Default)]
pub(super) struct Ends {
    /// The next item of each events track and bank, but those of state tracks: their puts have no number of their own
    items: BTreeMap<TrackId, u64>,
    /// The last stretch of each series' samples, those lost with it included
    stretches: BTreeMap<TrackId, SeriesStretch>,
    /// The tracks whose number a block names that may be older than lost items: no proof for a writer that asks for one
    unproven: BTreeSet<TrackId>,
    /// No block of data was lost, so the run has no track but those known
    pub(super) is_whole: bool,
}

impl Ends {
    /// Those of the tracks `defs` of run `run`, read as `reader`. Refused where a track's end can't be known.
    pub(super) fn of<'d>(
        project: &ProjectInner,
        (run, reader): (RunId, &RunReader),
        defs: impl Iterator<Item = &'d TrackDefOwned>,
    ) -> Result<Self, StoreError> {
        let closed_once = project.run(run).is_some_and(|r| r.closes == 1);
        let asked = Asked {
            reader,
            is_once: closed_once && reader.events.blocks_lost().is_some_and(|lost| lost <= 1),
        };
        // a writer goes on in a stream file's last piece, which its head names
        let has_head = |p: &ww_tape::PieceInfo| p.head_read().is_some_and(|h| h.head.is_some());
        let last = |c: &crate::ChainReader<_>| c.pieces().end().checked_sub(1).and_then(|p| c.piece_info(p)).is_some_and(has_head);
        if !reader.streams.values().all(last) {
            return Err(StoreError::Runs(RunRefused::Unreadable { run }));
        }
        let mut ends = Self {
            is_whole: reader.events.blocks_lost() == Some(0),
            ..Self::default()
        };
        let state = project.run(run);
        for def in defs {
            let track = track_def_id(def);
            // what a stop took with it from memory has numbers too, behind all that is in the files
            let holes = state
                .as_ref()
                .filter(|_| reader.streams.contains_key(&track))
                .and_then(|r| r.keep.holes.get(&track));
            let gone = holes.and_then(|h| h.last()).map(|h| h.gone);
            let gone_end = gone.map_or(0, |g| g.end);
            let lost = || StoreError::Runs(RunRefused::EndLost { run, track });
            match &def.kind {
                TrackKindOwned::Events(_) | TrackKindOwned::Levels(_) if def.repeat.state().is_none() => {
                    let next = asked.next_item(track, asked.listed(track)?)?.ok_or_else(lost)?;
                    ends.items.insert(track, next.item.max(gone_end));
                    ends.unproven.extend((!next.is_proven).then_some(track));
                }
                TrackKindOwned::Series(s) if s.axes.is_empty() => {
                    let last = match reader.streams.get(&track) {
                        Some(chain) => series_last(chain, track)?,
                        None => series_last(&reader.events, track)?,
                    };
                    let held = last.map_or(0, |l| l.end_item.get());
                    // a last chunk listed that doesn't read has no grid to go on with, and its samples keep their numbers
                    let next = asked.next_item(track, asked.listed(track)?.max(held))?.ok_or_else(lost)?;
                    ends.unproven.extend((!next.is_proven).then_some(track));
                    let last = if let Some(gone) = gone.filter(|g| g.end > next.item) {
                        let scale = last.map_or(s.scale, |l| l.grid.scale);
                        Some(SeriesStretch {
                            first_item: ww_tape::ItemNum::new(gone.end),
                            end_item: ww_tape::ItemNum::new(gone.end),
                            grid: SeriesGrid { grid_index: gone.end, grid_tick: gone.span.end().0, scale },
                        })
                    } else if next.item == held {
                        last
                    } else {
                        Some(asked.stated_stretch(track, next.item).ok_or_else(lost)?)
                    };
                    ends.stretches.extend(last.map(|l| (track, l)));
                }
                // a state track's puts have no number of their own, a grid of a reopened run takes no more time steps
                TrackKindOwned::Events(_)
                | TrackKindOwned::Series(_)
                | TrackKindOwned::Levels(_)
                | TrackKindOwned::Bytes
                | TrackKindOwned::Unknown(_) => {}
            }
            if !reader.streams.contains_key(&track) && project.is_unproven(run, track) {
                ends.prove(run, track)?;
            }
        }
        Ok(ends)
    }

    /// Refused ([RunRefused::EndLost]) where the number of `track`'s next item is not proven, asked for a track whose writer
    /// waits for it.
    pub(super) fn prove(&self, run: RunId, track: TrackId) -> Result<(), StoreError> {
        if self.unproven.contains(&track) {
            return Err(StoreError::Runs(RunRefused::EndLost { run, track }));
        }
        Ok(())
    }

    /// The number of the next item of `track`, an events track or a bank; None for a state track.
    pub(super) fn next_item(&self, track: TrackId) -> Option<u64> {
        self.items.get(&track).copied()
    }

    /// The last stretch of series `track`; None when it has no sample.
    pub(super) fn last_stretch(&self, track: TrackId) -> Option<SeriesStretch> {
        self.stretches.get(&track).copied()
    }
}

/// The number of a track's next item.
struct Next {
    item: u64,
    /// No item lost can have it
    is_proven: bool,
}

/// What the files of a run are asked.
struct Asked<'a> {
    reader: &'a RunReader,
    /// Whether the run was written in one session for certain: what its close states is its end
    is_once: bool,
}

impl Asked<'_> {
    /// Where the chunks of `track` that its indexes list end.
    fn listed(&self, track: TrackId) -> Result<u64, StoreError> {
        let chunks = match self.reader.streams.get(&track) {
            Some(chain) => chain.chunks(track)?,
            None => self.reader.events.chunks(track)?,
        };
        Ok(chunks.iter().map(crate::read::ChunkRef::end_item).max().unwrap_or(0))
    }

    /// The number of the item after the last of `track`, whose chunks that read end at `held`; None when it can't be known.
    fn next_item(&self, track: TrackId, held: u64) -> Result<Option<Next>, StoreError> {
        let EndTold { named, is_lost, is_lost_after_chunk } = match self.reader.streams.get(&track) {
            Some(chain) => chain.end_told(track)?,
            None => self.reader.events.end_told(track)?,
        };
        let stated = self.stated(track);
        if is_lost && stated.is_none() {
            return Ok(None);
        }
        Ok(Some(Next {
            item: held.max(named.unwrap_or(0)).max(stated.map_or(0, |s| s.end_item)),
            is_proven: !is_lost_after_chunk || stated.is_some(),
        }))
    }

    /// The end the one close of the run states of `track`.
    fn stated(&self, track: TrackId) -> Option<&TrackEndOwned> {
        let chain = if self.reader.streams.contains_key(&track) {
            ChainRef::Stream(track)
        } else {
            ChainRef::Shared
        };
        self.is_once.then(|| self.reader.events.described().stated_end(track, chain)).flatten()
    }

    /// The last stretch the close states of series `track`, when it ends at sample `next`.
    fn stated_stretch(&self, track: TrackId, next: u64) -> Option<SeriesStretch> {
        let s = self.stated(track)?.stretches.last().filter(|s| s.end_item == next)?;
        Some(SeriesStretch {
            first_item: ww_tape::ItemNum::new(s.first_item),
            end_item: ww_tape::ItemNum::new(s.end_item),
            grid: SeriesGrid { grid_index: s.grid_index, grid_tick: s.grid_tick, scale: s.scale },
        })
    }
}
