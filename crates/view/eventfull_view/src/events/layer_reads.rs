//! A layer's reads as its lane reads them: its run's [JoinedReads], late items in place (TL-388), through the layer's
//! place on the track's clock (TL-263).
//!
//! An item is asked for by its place in the joined order, which is the run's ordinal while no item came late.
//!
//! A run that counts the track on another clock than the track's is a layer placed by the route of the clock graph.
//! Its reads count the run's ticks; through its [LayerPlace] times come out in the track's, and a tick of the track's
//! goes back to the run's for a lower bound. An item whose start no segment holds shows nowhere: a read of times skips
//! it. A layer on the track's own clock reads as its run does.
//!
//! The store's segments and a layer's bins are read in the run's ticks, over the span that maps into the asked one, at
//! as many of the run's ticks a point as the route gives there; each comes out moved onto the track's clock. A layer's
//! bins stay in its run's ticks, so moving the run keeps them.

use std::any::Any;
use std::ops::Range;

use eventfull_store::{
    ChunksExplain, Dropped, EventSummary, ItemTimes, JoinedReads, LackingTimes, LayerPlace, Segment, StoreError, TrackBytes,
};
use eventfull_time::{ClockKey, Tick, TickSpan};

use super::bins::BinCache;

/// A layer's run's reads, with its place on the track's clock: every time in the track's ticks.
#[derive(Clone, Copy)]
pub struct LayerReads<'a, 'r> {
    reads: &'a JoinedReads<'r>,
    /// None for a layer on the track's own clock.
    place: Option<&'a LayerPlace>,
}

impl<'a, 'r> LayerReads<'a, 'r> {
    /// `reads` of a run placed by `place` on the track's clock; none for a run on the track's own.
    pub fn new(reads: &'a JoinedReads<'r>, place: Option<&'a LayerPlace>) -> Self {
        Self { reads, place }
    }

    /// The run's own reads, in its ticks.
    pub fn run_reads(self) -> &'a JoinedReads<'r> {
        self.reads
    }

    /// The layer's place; none on the track's own clock.
    pub fn place(self) -> Option<&'a LayerPlace> {
        self.place
    }

    /// The times of the item at the run's place `o` on the track's clock; None for one it lacks and one that maps
    /// nowhere.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn times(self, o: u64) -> Result<Option<ItemTimes>, StoreError> {
        let t = self.reads.times(o)?;
        Ok(match self.place {
            Some(p) => t.and_then(|t| p.times(t)),
            None => t,
        })
    }

    /// The start of the item at the run's place `o` on the track's clock; None for one it lacks and one that maps
    /// nowhere.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn start(self, o: u64) -> Result<Option<i64>, StoreError> {
        let t = self.reads.start(o)?;
        Ok(match self.place {
            Some(p) => t.and_then(|t| p.start(t)),
            None => t,
        })
    }

    /// The run's place of the first item starting at or after `t` of the track's clock.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn lower_bound(self, t: i64) -> Result<u64, StoreError> {
        match self.place {
            Some(p) => self.reads.lower_bound(p.from_track(t)),
            None => self.reads.lower_bound(t),
        }
    }

    /// The lower bound of the track's tick `t` as near as the item tree tells it where that spares a chunk its way from
    /// another PC ([JoinedReads::bounds]), `leaf_window` in the track's ticks.
    pub fn bounds(self, t: i64, leaf_window: u64) -> Result<Range<u64>, StoreError> {
        if !self.may_be_away() {
            let o = self.lower_bound(t)?;
            return Ok(o..o);
        }
        let Some(p) = self.place else {
            return self.reads.bounds(t, leaf_window);
        };
        let range = TickSpan::new(Tick(t), Tick(t.saturating_add_unsigned(leaf_window)));
        // a stretch that maps nowhere has no width there: the bound is exact
        let window = range.and_then(|r| Some(scaled(leaf_window, ratio(r, p.source(r)?)))).unwrap_or(0);
        self.reads.bounds(p.from_track(t), window)
    }

    /// Each item at the run's places `ordinals`, in order: its place and its times on the track's clock, None for one
    /// that maps nowhere.
    ///
    /// # Errors
    ///
    /// The store failed a read at an end of `ordinals`.
    pub fn iter_times(
        self,
        ordinals: Range<u64>,
    ) -> Result<impl DoubleEndedIterator<Item = Result<(u64, Option<ItemTimes>), StoreError>> + 'a, StoreError> {
        let place = self.place;
        Ok(self.reads.iter_times(ordinals)?.map(move |t| {
            t.map(|t| match place {
                Some(p) => (t.ordinal, p.times(t)),
                None => (t.ordinal, Some(t)),
            })
        }))
    }

    /// The summary of the items at the run's places `ordinals` on the track's clock; None where it has none or it maps
    /// nowhere.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn node(self, ordinals: Range<u64>) -> Result<Option<EventSummary>, StoreError> {
        let s = self.reads.node(ordinals)?;
        Ok(match self.place {
            Some(p) => s.and_then(|s| p.summary(s)),
            None => s,
        })
    }

    /// Where the items at the run's places `ordinals` start and end on the track's clock, their flags not read
    /// ([JoinedReads::node_extent]); None where it has none or it maps nowhere.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn extent(self, ordinals: Range<u64>) -> Result<Option<EventSummary>, StoreError> {
        let s = self.reads.node_extent(ordinals)?;
        Ok(match self.place {
            Some(p) => s.and_then(|s| p.summary(s)),
            None => s,
        })
    }

    /// The run's own chunks whose starts reach `range` of the track's clock, at the resolution of `columns` columns of the
    /// run's ticks it maps back to ([EventReads::explain](eventfull_store::EventReads::explain)); none where it maps back to none.
    pub fn explain(self, range: TickSpan, columns: usize) -> ChunksExplain {
        match self.place {
            Some(p) => p.source(range).map(|r| self.reads.own().explain(r, columns)).unwrap_or_default(),
            None => self.reads.own().explain(range, columns),
        }
    }

    /// The store's segments of the items starting in `range` of the track's clock, at `window` of its ticks
    /// ([JoinedReads::segments]), each on the track's clock; one that maps nowhere is left out.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn segments(self, range: TickSpan, window: u64) -> Result<impl Iterator<Item = Result<Segment, StoreError>> + 'a, StoreError> {
        self.segments_by_leaf(range, window, window)
    }

    /// [Self::segments], leaf blocks narrower than `leaf_window` ticks given whole ([JoinedReads::segments_by_leaf]).
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn segments_by_leaf(
        self,
        range: TickSpan,
        window: u64,
        leaf_window: u64,
    ) -> Result<impl Iterator<Item = Result<Segment, StoreError>> + 'a, StoreError> {
        let run = match self.place {
            Some(p) => p.source(range).map(|r| (r, scaled(window, ratio(range, r)), scaled(leaf_window, ratio(range, r)))),
            None => Some((range, window, leaf_window)),
        };
        let read = run.map(|(r, w, l)| self.reads.segments_by_leaf(r, w, l)).transpose()?;
        let place = self.place;
        Ok(read.into_iter().flatten().filter_map(move |s| match (s, place) {
            (Ok(s), Some(p)) => p.segment(s).map(Ok),
            (s, _) => Some(s),
        }))
    }

    /// The bins of `cache` over `ticks` of the track's clock at `tpp` of its ticks a point, laid out as segments after
    /// what `out` holds ([BinCache::columns]), on the track's clock. False, nothing laid out, when the budget ran out.
    pub(super) fn columns(
        self,
        cache: &mut BinCache,
        clock: ClockKey,
        (ticks, tpp): (Range<i64>, f64),
        out: &mut Vec<Segment>,
    ) -> Result<bool, StoreError> {
        let Some(p) = self.place else {
            return cache.columns(self.reads, clock, ticks, tpp, out);
        };
        let Some(range) = TickSpan::new(Tick(ticks.start), Tick(ticks.end)) else {
            return Ok(true);
        };
        let Some(run) = p.source(range) else { return Ok(true) };
        let from = out.len();
        let built = cache.columns(self.reads, clock, run.start().0..run.end().0, tpp * ratio(range, run), out)?;
        let mut kept = from;
        for i in from..out.len() {
            if let Some(s) = out.get(i).and_then(|s| p.segment(*s)) {
                if let Some(slot) = out.get_mut(kept) {
                    *slot = s;
                }
                kept += 1;
            }
        }
        out.truncate(kept);
        Ok(built)
    }

    /// [JoinedReads::is_pruned].
    pub fn is_pruned(self) -> bool {
        self.reads.is_pruned()
    }

    /// [JoinedReads::lacking_times].
    pub fn lacking_times(self, ordinals: Range<u64>) -> Result<Vec<LackingTimes>, StoreError> {
        self.reads.lacking_times(ordinals)
    }

    /// [JoinedReads::bring_times].
    pub fn bring_times(self, chunks: &[LackingTimes]) -> Result<Box<dyn Any + Send + Sync>, StoreError> {
        self.reads.bring_times(chunks)
    }

    /// [JoinedReads::may_be_away].
    pub fn may_be_away(self) -> bool {
        self.reads.may_be_away()
    }

    /// [JoinedReads::first].
    pub fn first(self) -> Option<u64> {
        self.reads.first()
    }

    /// [JoinedReads::end].
    pub fn end(self) -> u64 {
        self.reads.end()
    }

    /// [JoinedReads::settled_end].
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn settled_end(self) -> Result<u64, StoreError> {
        self.reads.settled_end()
    }

    /// [JoinedReads::with_payload].
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn with_payload<R>(self, o: u64, f: impl FnOnce(&[u8]) -> R) -> Result<Option<R>, StoreError> {
        self.reads.with_payload(o, f)
    }

    /// What a run kept in memory dropped ([EventReads::dropped](eventfull_store::EventReads::dropped)), its ticks on the track's clock.
    pub fn dropped(self) -> Option<Dropped> {
        let d = self.reads.own().dropped()?;
        let Some(p) = self.place else { return Some(d) };
        Some(Dropped {
            // the last dropped may lie before every segment: the first tick past it bounds what was dropped
            last_tick_dropped: p.start(d.last_tick_dropped).unwrap_or_else(|| p.bound(d.last_tick_dropped).saturating_sub(1)),
            first_tick_held: d.first_tick_held.and_then(|t| p.start(t)),
            ..d
        })
    }

    /// [EventReads::bytes](eventfull_store::EventReads::bytes).
    pub fn bytes(self) -> TrackBytes {
        self.reads.own().bytes()
    }
}

/// The run's ticks to one of the track's over `range` of the track's clock, which maps back to `run`: 1 where either
/// is an instant.
#[expect(clippy::cast_precision_loss, reason = "a scale between two clocks")]
fn ratio(range: TickSpan, run: TickSpan) -> f64 {
    match (range.len(), run.len()) {
        (Some(a), Some(b)) if a.0 > 0 && b.0 > 0 => b.0 as f64 / a.0 as f64,
        _ => 1.0,
    }
}

/// `window` ticks of the track's as the run's, `ratio` of them to one: one at least.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a window from a drawn scale, saturated"
)]
fn scaled(window: u64, ratio: f64) -> u64 {
    ((window as f64 * ratio).round() as u64).max(1)
}
