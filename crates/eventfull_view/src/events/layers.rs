//! An events track's items over its layers: the runs that each own a stretch of its ticks, read as one track.
//!
//! A track's timeline is made of layers, a run each, and the newest layer reaching a tick owns it: an item shows
//! when its run owns its start ([eventfull_store::TimelineTrack::coverage]). A pass that writes a run per chunk of a
//! broadcast gives a track one layer per chunk; a rerun of one range gives a layer over an older run. An
//! [EventLayers] holds each owned stretch as a run's [EventReads] and the ordinals of its items starting there. A
//! run's items are sorted by start, so the items starting in a stretch are a range of its ordinals.
//!
//! The stretches follow each other in time, so the lane numbers their items on from one stretch to the next: the
//! first stretch keeps its run's ordinals, each next one goes on from where the one before ended. A lane, its
//! hover and its decoder speak these ordinals; [EventLayers::locate] gives the run's reads and its own ordinal back.
//! A track of one run is one layer of all its items, numbered as its run numbers them.
//!
//! A stretch keeps where it ends: an item holds nothing past it ([EventLayers::held_to]), so a state track's last
//! state of a run ends with the run's stretch and a gap between two runs shows nothing.

use std::ops::Range;

use eventfull_store::{Dropped, EventReads, ItemTimes, StoreError};

/// A stretch of a track's ticks one run owns: its reads of the track and the ordinals of the items it shows.
pub struct EventLayer<'r> {
    /// The run's reads of the track.
    pub reads: EventReads<'r>,
    /// The ordinals of the items starting in the stretch, in the run's numbering.
    pub own: Range<u64>,
    /// The tick where the stretch ends, excluded; None for a stretch reaching the track's end.
    to: Option<i64>,
}

impl<'r> EventLayer<'r> {
    /// The stretch of `reads` from tick `from` to `to`, `to` excluded; None for the end of the track.
    ///
    /// # Errors
    ///
    /// The store failed to find the items starting at either end.
    pub fn new(reads: EventReads<'r>, from: i64, to: Option<i64>) -> Result<Self, StoreError> {
        let start = reads.lower_bound(from)?;
        let end = match to {
            Some(t) => reads.lower_bound(t)?,
            None => reads.end_ordinal(),
        };
        Ok(Self { own: start..end.max(start), reads, to })
    }

    /// Whether it shows every item its reads hold.
    pub fn whole(&self) -> bool {
        whole(&self.reads, &self.own)
    }
}

/// Whether `own` holds every item of `reads`.
fn whole(reads: &EventReads<'_>, own: &Range<u64>) -> bool {
    reads.first_ordinal().is_none_or(|f| own.start <= f) && own.end >= reads.end_ordinal()
}

/// An events track's items over its layers: one run's reads, or the stretches of several runs.
///
/// A stretch shows its run's items starting in the ticks the run owns. The lane numbers them on from one stretch to
/// the next: the first keeps its run's ordinals, each next one goes on where the one before ended.
#[derive(Clone, Copy)]
pub enum EventLayers<'a, 'r> {
    /// One run, every item it holds.
    One(&'a EventReads<'r>),
    /// The stretches of runs, in order of time, apart.
    Many(&'a [EventLayer<'r>]),
}

impl<'a, 'r> From<&'a EventReads<'r>> for EventLayers<'a, 'r> {
    fn from(reads: &'a EventReads<'r>) -> Self {
        Self::One(reads)
    }
}

impl<'a, 'r> From<&'a [EventLayer<'r>]> for EventLayers<'a, 'r> {
    fn from(layers: &'a [EventLayer<'r>]) -> Self {
        Self::Many(layers)
    }
}

impl<'a, 'r> From<&'a Vec<EventLayer<'r>>> for EventLayers<'a, 'r> {
    fn from(layers: &'a Vec<EventLayer<'r>>) -> Self {
        Self::Many(layers)
    }
}

/// One layer as a lane reads it: its run's reads, the ordinals it shows in the run's numbering, and the lane's
/// ordinal of the first of them.
#[derive(Clone)]
pub(crate) struct Part<'a, 'r> {
    /// Its index in the layers.
    pub index: usize,
    pub reads: &'a EventReads<'r>,
    pub own: Range<u64>,
    pub base: u64,
    /// Where its stretch ends, excluded; None for one reaching the track's end.
    pub to: Option<i64>,
}

impl Part<'_, '_> {
    /// The lane's ordinals of its items.
    pub(crate) fn ordinals(&self) -> Range<u64> {
        self.base..self.base + (self.own.end - self.own.start)
    }

    /// The lane's ordinal of the run's ordinal `o`, one of [Self::own] or its end.
    pub(crate) fn lane(&self, o: u64) -> u64 {
        debug_assert!(self.own.start <= o, "an ordinal of the layer, not before it");
        debug_assert!(o <= self.own.end, "an ordinal of the layer, not past its end");
        o - self.own.start + self.base
    }

    /// The run's ordinal of the lane's ordinal `o`, one of [Self::ordinals] or its end.
    pub(crate) fn run(&self, o: u64) -> u64 {
        debug_assert!(self.base <= o, "an ordinal of the layer");
        o - self.base + self.own.start
    }

    /// The run's ordinals of the lane's ordinals `o`, held to the layer's.
    pub(crate) fn run_range(&self, o: &Range<u64>) -> Range<u64> {
        let r = self.ordinals();
        let (a, b) = (o.start.clamp(r.start, r.end), o.end.clamp(r.start, r.end));
        self.run(a)..self.run(b.max(a))
    }

    /// Whether it shows every item its reads hold.
    pub(crate) fn whole(&self) -> bool {
        whole(self.reads, &self.own)
    }
}

/// The layers of an [EventLayers] that hold items, in order.
pub(crate) struct Parts<'a, 'r> {
    layers: EventLayers<'a, 'r>,
    next: usize,
    base: Option<u64>,
}

impl<'a, 'r> Iterator for Parts<'a, 'r> {
    type Item = Part<'a, 'r>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let (reads, own, to) = match self.layers {
                EventLayers::One(reads) => {
                    if self.next > 0 {
                        return None;
                    }
                    (reads, reads.first_ordinal()?..reads.end_ordinal(), None)
                }
                EventLayers::Many(layers) => {
                    let l = layers.get(self.next)?;
                    (&l.reads, l.own.clone(), l.to)
                }
            };
            let index = self.next;
            self.next += 1;
            if own.is_empty() {
                continue;
            }
            let base = *self.base.get_or_insert(own.start);
            self.base = Some(base + (own.end - own.start));
            return Some(Part { index, reads, own, base, to });
        }
    }
}

impl<'a, 'r> EventLayers<'a, 'r> {
    /// Its layers that hold items, in order.
    pub(crate) fn parts(self) -> Parts<'a, 'r> {
        Parts { layers: self, next: 0, base: None }
    }

    /// The layer holding the lane's ordinal `o`.
    fn part_of(self, o: u64) -> Option<Part<'a, 'r>> {
        self.parts().take_while(|p| p.base <= o).find(|p| p.ordinals().contains(&o))
    }

    /// The reads of the run holding the lane's ordinal `o`, and its ordinal there; None for an ordinal no layer has.
    pub fn locate(self, o: u64) -> Option<(&'a EventReads<'r>, u64)> {
        let p = self.part_of(o)?;
        Some((p.reads, p.run(o)))
    }

    /// The layer holding the lane's ordinal `o` and the item's ordinal in its run, when the item is sealed: a place
    /// that names the same item while the layer keeps its run. None for an open item, whose ordinal a later read may
    /// change, and for an ordinal no layer has.
    pub fn sealed_at(self, o: u64) -> Option<(usize, u64)> {
        let p = self.part_of(o)?;
        let at = p.run(o);
        (at < p.reads.open_first()).then_some((p.index, at))
    }

    /// The tick where the item at the lane's ordinal `o` holds no more, excluded: the end of the stretch its run owns.
    /// None for an item of a layer reaching the track's end, of one run alone, and for an ordinal no layer has.
    pub fn held_to(self, o: u64) -> Option<i64> {
        self.part_of(o)?.to
    }

    /// The lane's ordinal of the first item shown; None when no layer holds one.
    pub fn first_ordinal(self) -> Option<u64> {
        self.parts().next().map(|p| p.base)
    }

    /// The lane's ordinal past the last item shown.
    pub fn end_ordinal(self) -> u64 {
        match self {
            Self::One(reads) => reads.end_ordinal(),
            Self::Many(_) => self.parts().last().map_or(0, |p| p.ordinals().end),
        }
    }

    /// The lane's ordinal of the first item starting at or after `t`; [Self::end_ordinal] when none does.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn lower_bound(self, t: i64) -> Result<u64, StoreError> {
        let mut end = None;
        for p in self.parts() {
            let o = p.reads.lower_bound(t)?.clamp(p.own.start, p.own.end);
            if o < p.own.end {
                return Ok(p.lane(o));
            }
            end = Some(p.ordinals().end);
        }
        Ok(end.unwrap_or_else(|| self.end_ordinal()))
    }

    /// The times of the item at the lane's ordinal `o`, its ordinal the lane's; None for one no layer holds.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn times(self, o: u64) -> Result<Option<ItemTimes>, StoreError> {
        let Some((reads, at)) = self.locate(o) else { return Ok(None) };
        Ok(reads.times(at)?.map(|t| ItemTimes { ordinal: o, ..t }))
    }

    /// The start of the item at the lane's ordinal `o`; None for one no layer holds.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn start(self, o: u64) -> Result<Option<i64>, StoreError> {
        let Some((reads, at)) = self.locate(o) else { return Ok(None) };
        reads.start(at)
    }

    /// `f` of the payload of the item at the lane's ordinal `o`; None for one no layer holds.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn with_payload<R>(self, o: u64, f: impl FnOnce(&[u8]) -> R) -> Result<Option<R>, StoreError> {
        let Some((reads, at)) = self.locate(o) else { return Ok(None) };
        reads.with_payload(at, f)
    }

    /// `f` of the index of the layer holding the item at the lane's ordinal `o` and of its payload, for the decoder
    /// of that layer's run; None for one no layer holds.
    pub(crate) fn with_layer_payload<R>(self, o: u64, f: impl FnOnce(usize, &[u8]) -> R) -> Result<Option<R>, StoreError> {
        let Some(p) = self.part_of(o) else { return Ok(None) };
        p.reads.with_payload(p.run(o), |payload| f(p.index, payload))
    }

    /// The start of the first item shown; None when no layer holds one.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn first_start(self) -> Result<Option<i64>, StoreError> {
        match self.parts().next() {
            Some(p) => p.reads.start(p.own.start),
            None => Ok(None),
        }
    }

    /// What a run kept in memory dropped of the newest layer's items; see [EventReads::dropped].
    pub fn dropped(self) -> Option<Dropped> {
        match self {
            Self::One(reads) => reads.dropped(),
            Self::Many(layers) => layers.last()?.reads.dropped(),
        }
    }
}
