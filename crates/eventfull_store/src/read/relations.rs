//! Relations between tracks as their definitions name them (CORE-53): the parent track whose items a track's items
//! nest under, and the state tracks a track is read with (its context).
//!
//! A child item's parent item is found by span containment: of the parent track's items that enclose the child's
//! span, the one with the newest start. The walk goes back over the parent items starting at or before the child,
//! so it costs the items between the parent and the child; the parent and first-child ordinal columns
//! (TODO(CORE-53)) will make it one load. Item `p` encloses item `c` when `c` starts at or after `p`'s start and
//! ends at or before its end, inside `p`'s ticks `[start, end)`; an instant encloses only an instant at its tick.

use core::ops::ControlFlow;

use eventfull_core::TrackId;
use eventfull_time::{Tick, TickSpan};
use ww_tape::{TrackDefOwned, TrackKindOwned};

use super::{ChainReader, EventReads, ItemTimes, RunReader, StateAt};
use crate::describe::track_def_id;
use crate::error::{Refused, StoreError};
use crate::sources::PieceSources;

/// Whether an item spanning `ps..pe` encloses one spanning `cs..ce`, see the [module docs](self).
fn encloses(ps: i64, pe: i64, cs: i64, ce: i64) -> bool {
    match ps == pe {
        true => cs == ps && ce == cs,
        false => ps <= cs && ce <= pe && cs < pe,
    }
}

impl EventReads<'_> {
    /// The ordinal of the item enclosing `span`: of the items that enclose it, the one with the newest start, the
    /// last written of those with the same start. None when no item encloses it.
    pub fn enclosing(&self, span: TickSpan) -> Result<Option<u64>, StoreError> {
        self.enclosing_ticks(span.start().0, span.end().0)
    }

    fn enclosing_ticks(&self, start: i64, end: i64) -> Result<Option<u64>, StoreError> {
        let Some(last) = self.last_at_or_before(start)? else {
            return Ok(None);
        };
        // no item up to `last` reaches the span's end: none encloses it
        match self.node(0..last + 1)? {
            Some(n) if n.latest_end >= end => {}
            _ => return Ok(None),
        }
        let mut found = None;
        self.scan(0..last + 1, true, |b| {
            let hit = (0..b.starts.len()).rev().find(|&i| match (b.starts.get(i), b.ends.get(i)) {
                (Some(s), Some(e)) => encloses(*s, *e, start, end),
                _ => false,
            });
            match hit {
                Some(i) => {
                    found = Some(b.first + i as u64);
                    ControlFlow::Break(())
                }
                None => ControlFlow::Continue(()),
            }
        })?;
        Ok(found)
    }

    /// The times of the items `span` encloses, in order: the children of a parent item that spans it.
    pub fn within(&self, span: TickSpan) -> Result<Vec<ItemTimes>, StoreError> {
        let (ps, pe) = (span.start().0, span.end().0);
        let mut out = Vec::new();
        for t in self.iter_range(span)? {
            let t = t?;
            if encloses(ps, pe, t.start, t.end) {
                out.push(t);
            }
        }
        Ok(out)
    }
}

impl<P: PieceSources> ChainReader<P> {
    fn def_of(&self, track: TrackId) -> Result<&TrackDefOwned, StoreError> {
        self.described.track_by_id(track).ok_or(StoreError::Refused(Refused::UnknownTrackId { id: track }))
    }

    fn def_numbered(&self, number: u32) -> Result<&TrackDefOwned, StoreError> {
        self.described.tracks.get(&number).ok_or(StoreError::Refused(Refused::UnknownTrack { number }))
    }

    /// The events track whose items `track`'s items nest under, as its definition names it; None for a track at the
    /// top. Refuses a parent the definitions don't hold or that is not an events track.
    pub fn parent_track(&self, track: TrackId) -> Result<Option<TrackId>, StoreError> {
        let Some(parent) = self.def_of(track)?.parent else {
            return Ok(None);
        };
        let def = self.def_numbered(parent.0)?;
        match def.kind {
            TrackKindOwned::Events(_) => Ok(Some(track_def_id(def))),
            _ => Err(StoreError::Refused(Refused::WrongKind { number: parent.0 })),
        }
    }

    /// The tracks whose definitions name events track `track` as their parent, in order of number.
    pub fn child_tracks(&self, track: TrackId) -> Result<Vec<TrackId>, StoreError> {
        let number = self.events_number(track)?;
        Ok(self
            .described
            .tracks
            .values()
            .filter(|d| d.parent.is_some_and(|p| p.0 == number))
            .map(track_def_id)
            .collect())
    }

    /// The ordinal of the parent item of item `ordinal` of `track`, see the [module docs](self); None for a track at
    /// the top, an item the track doesn't hold, or one no parent item encloses. Opens the reads of both tracks:
    /// for many items, take [Self::event_reads] once and ask [EventReads::enclosing].
    pub fn parent_item(&self, track: TrackId, ordinal: u64) -> Result<Option<u64>, StoreError>
    where
        P: Sync,
    {
        let Some(parent) = self.parent_track(track)? else { return Ok(None) };
        let Some(t) = self.event_reads(track)?.times(ordinal)? else {
            return Ok(None);
        };
        self.event_reads(parent)?.enclosing_ticks(t.start, t.end)
    }

    /// The items of each child track ([Self::child_tracks]) that item `ordinal` of `track` encloses; empty when the
    /// track doesn't hold the item.
    pub fn children(&self, track: TrackId, ordinal: u64) -> Result<Vec<(TrackId, Vec<ItemTimes>)>, StoreError>
    where
        P: Sync,
    {
        let tracks = self.child_tracks(track)?;
        let Some(t) = self.event_reads(track)?.times(ordinal)? else {
            return Ok(Vec::new());
        };
        let Some(span) = TickSpan::new(Tick(t.start), Tick(t.end)) else {
            return Ok(Vec::new());
        };
        tracks.into_iter().map(|c| Ok((c, self.event_reads(c)?.within(span)?))).collect()
    }

    /// The state track numbered `number` with its item in force at `at`. Refuses a number the definitions don't
    /// hold and a track that is not a state events track.
    fn state_numbered(&self, number: u32, at: Tick) -> Result<(TrackId, StateAt), StoreError> {
        let id = track_def_id(self.def_numbered(number)?);
        let state = self.state_at(id, at).ok_or(StoreError::Refused(Refused::WrongKind { number }))?;
        Ok((id, state))
    }

    /// What `track` is read with at tick `at`: each context track its definition names, in its order, with the item
    /// in force there ([Self::state_at]). A series' context tracks are in the run's shared chain: ask
    /// [RunReader::context_at].
    pub fn context_at(&self, track: TrackId, at: Tick) -> Result<Vec<(TrackId, StateAt)>, StoreError> {
        self.def_of(track)?.context.iter().map(|n| self.state_numbered(n.0, at)).collect()
    }
}

impl RunReader {
    /// What `track` is read with at tick `at`, as [ChainReader::context_at]: the track's definition from its own
    /// chain, the context tracks' items from the shared one.
    pub fn context_at(&self, track: TrackId, at: Tick) -> Result<Vec<(TrackId, StateAt)>, StoreError> {
        let def = self.chain_of(track).def_of(track)?;
        def.context.iter().map(|n| self.events.state_numbered(n.0, at)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::encloses;

    #[test]
    fn a_span_encloses_what_lies_inside_its_ticks() {
        assert!(encloses(0, 10, 0, 10));
        assert!(encloses(0, 10, 2, 5));
        assert!(encloses(0, 10, 9, 9), "an instant inside");
        assert!(!encloses(0, 10, 10, 10), "an instant at the end is past it");
        assert!(!encloses(0, 10, 5, 11));
        assert!(!encloses(2, 10, 1, 5));
        assert!(encloses(4, 4, 4, 4), "an instant encloses an instant at its tick");
        assert!(!encloses(4, 4, 4, 5));
    }
}
