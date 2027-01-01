//! An events track's items over its layers: the runs that each own a stretch of its ticks, read as one track.
//!
//! A track's timeline is made of layers, a run each, and the newest layer reaching a tick owns it: an item shows
//! when its run owns its start ([eventfull_store::TimelineTrack::coverage]). A pass that writes a run per chunk of a
//! broadcast gives a track one layer per chunk; a rerun of one range gives a layer over an older run. An
//! [EventLayers] holds each owned stretch as a run's [JoinedReads] and the places of its items starting there. A run's
//! items lie in order of start, those that came late among them (TL-388), so the items starting in a stretch are a range
//! of places. A place names an item in one state of the track alone: what keeps an item keeps its run and its ordinal
//! there ([EventLayers::item], [EventLayers::ordinal_of]).
//!
//! The stretches follow each other in time, so the lane numbers their items on from one stretch to the next: the
//! first stretch keeps its run's ordinals, each next one goes on from where the one before ended. A lane, its
//! hover and its decoder speak these ordinals; [EventLayers::locate] gives the run's reads and its own ordinal back.
//! A track of one run is one layer of all its items, numbered as its run numbers them.
//!
//! A stretch keeps where it ends: an item holds nothing past it ([EventLayers::held_to]), so a state track's last
//! state of a run ends with the run's stretch and a gap between two runs shows nothing.
//!
//! A stretch also keeps the chunks of its items a read found damaged ([EventLayer::damaged], TL-232). The lane reads
//! around them: their items show nowhere, their ticks are a hole, and the items after them go on numbered from where
//! the ones before ended. A read that finds a chunk damaged for the first time still fails; the stretch taken again
//! reads around it.
//!
//! A run that counts the track on another clock is a layer placed by its route (TL-263): every read of it goes through
//! [LayerReads], whose times are the track's ticks.

use std::ops::Range;

use eventfull_core::RunId;
use eventfull_store::{DamagedChunk, Dropped, EventSummary, ItemTimes, JoinedReads, LackingTimes, LayerPlace, StoreError};

use super::layer_reads::LayerReads;
use crate::filter::LatePart;

/// A stretch of a track's ticks one run owns: its reads of the track and the ordinals of the items it shows.
pub struct EventLayer<'r> {
    /// The run's reads of the track, in its ticks: read through [Self::reads].
    reads: JoinedReads<'r>,
    /// Where the run lies on the track's clock; none for a run on the track's own.
    place: Option<LayerPlace>,
    /// The places of the items starting in the stretch, in the run's joined order.
    pub own: Range<u64>,
    /// The tick where the stretch ends, excluded; None for a stretch reaching the track's end.
    to: Option<i64>,
    /// The chunks of its items a read found damaged, in order.
    damaged: Vec<DamagedChunk>,
}

/// The most damaged chunks a stretch reads around; a read of the items of one past them fails.
pub const DAMAGED_CHUNKS_MAX: usize = 256;

impl<'r> EventLayer<'r> {
    /// The stretch of `reads` from tick `from` to `to`, `to` excluded; None for the end of the track. It reads around
    /// the first [DAMAGED_CHUNKS_MAX] chunks of its run a read found damaged.
    ///
    /// # Errors
    ///
    /// The store failed to find the items starting at either end.
    pub fn new(reads: JoinedReads<'r>, from: i64, to: Option<i64>) -> Result<Self, StoreError> {
        Self::placed(reads, None, from, to)
    }

    /// The stretch of `reads` from tick `from` to `to` of the track's clock, as [Self::new] takes it, of a run that
    /// `place` puts on the track's clock; none for a run on the track's own (TL-263).
    ///
    /// # Errors
    ///
    /// The store failed to find the items starting at either end.
    pub fn placed(reads: JoinedReads<'r>, place: Option<LayerPlace>, from: i64, to: Option<i64>) -> Result<Self, StoreError> {
        let all = reads.first().unwrap_or(0)..reads.end();
        let found = reads.found_damaged(all, DAMAGED_CHUNKS_MAX)?;
        let mut damaged: Vec<DamagedChunk> = match &place {
            // a chunk no segment holds any start of shows nowhere already
            Some(p) => found.into_iter().filter_map(|d| p.damaged(d)).collect(),
            None => found,
        };
        let on = LayerReads::new(&reads, place.as_ref());
        // an end inside a damaged chunk's starts leaves its items out, read nowhere
        let inside = |t: i64| damaged.iter().find(|d| d.first_tick < t && t <= d.last_tick).map(|d| d.items);
        let start = match inside(from) {
            Some(items) => items.past,
            None => on.lower_bound(from)?,
        };
        let end = match to {
            Some(t) => match inside(t) {
                Some(items) => items.first,
                None => on.lower_bound(t)?,
            },
            None => reads.end(),
        };
        let own = start..end.max(start);
        damaged.retain(|d| d.items.first < own.end && d.items.past > own.start);
        Ok(Self { reads, place, own, to, damaged })
    }

    /// The run's reads through its place: every time in the track's ticks.
    pub fn reads(&self) -> LayerReads<'_, 'r> {
        LayerReads::new(&self.reads, self.place.as_ref())
    }

    /// Whether it shows every item its reads hold.
    pub fn whole(&self) -> bool {
        self.damaged.is_empty() && whole(&self.reads, &self.own)
    }

    /// The chunks of its items a read found damaged as it was taken, in order: its items show nowhere.
    pub fn damaged(&self) -> &[DamagedChunk] {
        &self.damaged
    }
}

/// Whether `own` holds every item of `reads`.
fn whole(reads: &JoinedReads<'_>, own: &Range<u64>) -> bool {
    reads.first().is_none_or(|f| own.start <= f) && own.end >= reads.end()
}

/// An events track's items over its layers: one run's reads, or the stretches of several runs.
///
/// A stretch shows its run's items starting in the ticks the run owns. The lane numbers them on from one stretch to
/// the next: the first keeps its run's ordinals, each next one goes on where the one before ended.
#[derive(Clone, Copy)]
pub enum EventLayers<'a, 'r> {
    /// One run, every item it holds.
    One(&'a JoinedReads<'r>),
    /// The stretches of runs, in order of time, apart.
    Many(&'a [EventLayer<'r>]),
}

impl<'a, 'r> From<&'a JoinedReads<'r>> for EventLayers<'a, 'r> {
    fn from(reads: &'a JoinedReads<'r>) -> Self {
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

/// One layer, or the part of one between its damaged chunks, as a lane reads it: its run's reads, the places it
/// shows in the run's joined order, and the lane's ordinal of the first of them.
#[derive(Clone)]
pub(crate) struct Part<'a, 'r> {
    /// Its layer's index in the layers.
    pub index: usize,
    pub reads: LayerReads<'a, 'r>,
    pub own: Range<u64>,
    pub base: u64,
    /// Where it holds no more, excluded: its stretch's end or the next damaged chunk's first start; None for one
    /// reaching the track's end.
    pub to: Option<i64>,
    /// The last start of the damaged chunk before it and the first start of the one after it: a read reads neither.
    pub cut: (Option<i64>, Option<i64>),
}

impl Part<'_, '_> {
    /// The run's place of the first of its items starting at or after `t`, held to [Self::own]; reads no damaged
    /// chunk around it.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub(crate) fn lower_bound(&self, t: i64) -> Result<u64, StoreError> {
        match self.cut {
            (Some(before), _) if t <= before => Ok(self.own.start),
            (_, Some(after)) if t > after => Ok(self.own.end),
            _ => Ok(self.reads.lower_bound(t)?.clamp(self.own.start, self.own.end)),
        }
    }

    /// [Self::lower_bound] as near as the item tree tells it of a run on another PC ([LayerReads::bounds]).
    pub(crate) fn bounds(&self, t: i64, leaf_window: u64) -> Result<Range<u64>, StoreError> {
        let near = if self.is_cut() {
            let o = self.lower_bound(t)?;
            o..o
        } else {
            self.reads.bounds(t, leaf_window)?
        };
        let held = |o: u64| o.clamp(self.own.start, self.own.end);
        Ok(held(near.start)..held(near.end))
    }

    /// Whether a damaged chunk of its layer cuts it.
    pub(crate) fn is_cut(&self) -> bool {
        self.cut != (None, None)
    }

    /// The lane's ordinals of its items.
    pub(crate) fn ordinals(&self) -> Range<u64> {
        self.base..self.base + (self.own.end - self.own.start)
    }

    /// The lane's ordinal of the run's place `o`, one of [Self::own] or its end.
    pub(crate) fn lane(&self, o: u64) -> u64 {
        debug_assert!(self.own.start <= o, "an ordinal of the layer, not before it");
        debug_assert!(o <= self.own.end, "an ordinal of the layer, not past its end");
        o - self.own.start + self.base
    }

    /// The run's place of the lane's ordinal `o`, one of [Self::ordinals] or its end.
    pub(crate) fn run(&self, o: u64) -> u64 {
        debug_assert!(self.base <= o, "an ordinal of the layer");
        o - self.base + self.own.start
    }

    /// The run's places of the lane's ordinals `o`, held to the layer's.
    pub(crate) fn run_range(&self, o: &Range<u64>) -> Range<u64> {
        let r = self.ordinals();
        let (a, b) = (o.start.clamp(r.start, r.end), o.end.clamp(r.start, r.end));
        self.run(a)..self.run(b.max(a))
    }
}

/// What the lane's numbers of a layer's items stand on: equal ones, equal numbers of the items they both hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerNumbering {
    run: RunId,
    /// Its first item of those shown, by its place in the run.
    first: u64,
    /// The lane's number of it.
    base: u64,
    /// The version of its late items, and the run's first ordinal under them.
    late: Option<(u64, Option<u64>)>,
}

impl EventLayers<'_, '_> {
    /// What the lane's numbers of its items stand on, by layer: a view that keeps some asks again once it changed.
    pub fn numbering(self) -> Vec<LayerNumbering> {
        let of = |p: Part<'_, '_>| {
            let reads = p.reads.run_reads();
            LayerNumbering {
                run: reads.run(),
                first: p.own.start,
                base: p.base,
                late: reads.late().map(|l| (l.version(), reads.own().first_ordinal())),
            }
        };
        self.parts().map(of).collect()
    }

    /// What the lane shows of each run, for its filter: `is_live` says of each layer, in their order, whether its run is
    /// still being written. A layer it says nothing of is left out.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn item_parts(self, is_live: &[bool]) -> Result<Vec<crate::filter::ItemPart>, StoreError> {
        let mut out = Vec::new();
        for p in self.parts() {
            let Some(&is_live) = is_live.get(p.index) else { continue };
            let reads = p.reads.run_reads();
            let (own, ranks) = reads.split(&p.own)?;
            let late = reads
                .late()
                .filter(|_| !ranks.is_empty())
                .map(|l| LatePart::new(l, ranks, (p.index, p.own.clone())));
            out.push(crate::filter::ItemPart {
                run: reads.run(),
                own,
                late,
                lane: p.base,
                numbering: crate::filter::Numbering::Kept,
                is_live,
            });
        }
        Ok(out)
    }

    /// The run and the ordinal there of the item at the lane's ordinal `o`: what names it for good. None for an ordinal no
    /// layer has.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn item(self, o: u64) -> Result<Option<(RunId, u64)>, StoreError> {
        let Some((reads, at)) = self.locate(o) else { return Ok(None) };
        reads.run_reads().item(at)
    }

    /// The run and the ordinal there of each item at the lane's `ordinals`, in no order.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn items(self, ordinals: &Range<u64>) -> Result<Vec<(RunId, u64)>, StoreError> {
        let mut out = Vec::new();
        for p in self.parts().filter(|p| p.base < ordinals.end && ordinals.start < p.ordinals().end) {
            let reads = p.reads.run_reads();
            let (own, ranks) = reads.split(&p.run_range(ordinals))?;
            out.extend(own.map(|o| (reads.run(), o)));
            out.extend(reads.late().into_iter().flat_map(|l| l.names(ranks.clone())));
        }
        Ok(out)
    }

    /// The lane's ordinal of item `ordinal` of run `run`; None where no layer shows it.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn ordinal_of(self, run: RunId, ordinal: u64) -> Result<Option<u64>, StoreError> {
        let mut asked: Option<(usize, Option<u64>)> = None;
        for p in self.parts() {
            // the parts of a layer around its damaged chunks read alike
            let at = match asked {
                Some((index, at)) if index == p.index => at,
                _ => p.reads.run_reads().place_of(run, ordinal)?,
            };
            asked = Some((p.index, at));
            if let Some(at) = at.filter(|at| p.own.contains(at)) {
                return Ok(Some(p.lane(at)));
            }
        }
        Ok(None)
    }

    /// What of the lane's items came late and is not among them: read on, not readable, or too many to sort in; each layer's
    /// in their order, those without any left out.
    pub fn late(&self) -> impl Iterator<Item = &std::sync::Arc<eventfull_store::Late>> {
        let (one, many) = match self {
            Self::One(reads) => (reads.late(), &[][..]),
            Self::Many(layers) => (None, *layers),
        };
        one.into_iter().chain(many.iter().filter_map(|l| l.reads.late()))
    }
}

/// The parts of an [EventLayers] that hold items, in order: each layer, cut at its damaged chunks.
pub(crate) struct Parts<'a, 'r> {
    layers: EventLayers<'a, 'r>,
    next: usize,
    /// The part of layer `next` to give: the one after its damaged chunk `piece - 1`.
    piece: usize,
    base: Option<u64>,
}

impl<'a, 'r> Iterator for Parts<'a, 'r> {
    type Item = Part<'a, 'r>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let (reads, own, to, damaged) = match self.layers {
                EventLayers::One(reads) => {
                    if self.next > 0 {
                        return None;
                    }
                    (LayerReads::new(reads, None), reads.first()?..reads.end(), None, &[][..])
                }
                EventLayers::Many(layers) => {
                    let l = layers.get(self.next)?;
                    (l.reads(), l.own.clone(), l.to, l.damaged.as_slice())
                }
            };
            let index = self.next;
            let before = self.piece.checked_sub(1).and_then(|k| damaged.get(k));
            let after = damaged.get(self.piece);
            if after.is_some() {
                self.piece += 1;
            } else {
                (self.next, self.piece) = (self.next + 1, 0);
            }
            let own = before.map_or(own.start, |d| d.items.past.max(own.start))..after.map_or(own.end, |d| d.items.first.min(own.end));
            if own.is_empty() {
                continue;
            }
            let base = *self.base.get_or_insert(own.start);
            self.base = Some(base + (own.end - own.start));
            let to = match after {
                Some(d) => Some(to.map_or(d.first_tick, |t| t.min(d.first_tick))),
                None => to,
            };
            let cut = (before.map(|d| d.last_tick), after.map(|d| d.first_tick));
            return Some(Part { index, reads, own, base, to, cut });
        }
    }
}

impl<'a, 'r> EventLayers<'a, 'r> {
    /// Its layers that hold items, in order.
    pub(crate) fn parts(self) -> Parts<'a, 'r> {
        Parts { layers: self, next: 0, piece: 0, base: None }
    }

    /// Whether no layer holds an item.
    pub fn is_empty(self) -> bool {
        self.parts().next().is_none()
    }

    /// The run's reads of layer `index`.
    pub(crate) fn joined(self, index: usize) -> Option<&'a JoinedReads<'r>> {
        match self {
            Self::One(reads) => (index == 0).then_some(reads),
            Self::Many(layers) => layers.get(index).map(|l| &l.reads),
        }
    }

    /// The layer holding the lane's ordinal `o`.
    fn part_of(self, o: u64) -> Option<Part<'a, 'r>> {
        self.parts().take_while(|p| p.base <= o).find(|p| p.ordinals().contains(&o))
    }

    /// The reads of the layer holding the lane's ordinal `o`, and its place there; None for an ordinal no layer has.
    pub(crate) fn locate(self, o: u64) -> Option<(LayerReads<'a, 'r>, u64)> {
        let p = self.part_of(o)?;
        Some((p.reads, p.run(o)))
    }

    /// The layer holding the lane's ordinal `o`, the run holding the item where that is not the layer's own, and its
    /// ordinal there, when the item is sealed: they name the same item while the layer keeps its run. None for an open
    /// item, whose ordinal a later read may change, for an ordinal no layer has, and one that does not read.
    pub(crate) fn sealed_at(self, o: u64) -> Option<(usize, Option<RunId>, u64)> {
        let p = self.part_of(o)?;
        let reads = p.reads.run_reads();
        let (run, at) = reads.settled_item(p.run(o)).ok()??;
        Some((p.index, (run != reads.run()).then_some(run), at))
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
            Self::One(reads) => reads.end(),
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
            let o = p.lower_bound(t)?;
            if o < p.own.end {
                return Ok(p.lane(o));
            }
            end = Some(p.ordinals().end);
        }
        Ok(end.unwrap_or_else(|| self.end_ordinal()))
    }

    /// [Self::lower_bound] as near as the item trees tell it of runs on another PC: every item before the range starts
    /// before `t`, every one from its end on at or after it.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn bounds(self, t: i64, leaf_window: u64) -> Result<Range<u64>, StoreError> {
        let mut end = None;
        for p in self.parts() {
            let b = p.bounds(t, leaf_window)?;
            if b.start < p.own.end {
                return Ok(p.lane(b.start)..p.lane(b.end));
            }
            end = Some(p.ordinals().end);
        }
        let end = end.unwrap_or_else(|| self.end_ordinal());
        Ok(end..end)
    }

    /// The chunks of the lane's items `ordinals` whose times are on another PC and not here
    /// ([JoinedReads::lacking_times]), their items the lane's.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn lacking_times(self, ordinals: &Range<u64>) -> Result<Vec<LackingTimes>, StoreError> {
        let mut out = Vec::new();
        for p in self.parts() {
            for c in p.reads.lacking_times(p.run_range(ordinals))? {
                let held = |o: u64| p.lane(o.clamp(p.own.start, p.own.end));
                out.push(LackingTimes { items: held(c.items.start)..held(c.items.end), bytes: c.bytes });
            }
        }
        Ok(out)
    }

    /// The run and the ordinal there of the late item a mark of one item with several `ordinals` shows: which of them is its
    /// own is known once the times there came from the other PC ([JoinedReads::unplaced]).
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn unplaced(self, ordinals: &Range<u64>) -> Result<Option<(RunId, u64)>, StoreError> {
        let part = self.parts().find(|p| p.ordinals().contains(&ordinals.start));
        Ok(part.map(|p| p.reads.run_reads().unplaced(&p.run_range(ordinals))).transpose()?.flatten())
    }

    /// Brings the times of `chunks`, which [Self::lacking_times] gave, in the background, for the
    /// [ReadView](eventfull_store::ReadView) the thread reads in ([JoinedReads::bring_times]).
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn bring_times(self, chunks: &[LackingTimes]) -> Result<(), StoreError> {
        for p in self.parts() {
            let of_part = |c: &&LackingTimes| p.ordinals().contains(&c.items.start);
            let own = |c: &LackingTimes| LackingTimes { items: p.run_range(&c.items), bytes: c.bytes };
            let chunks: Vec<_> = chunks.iter().filter(of_part).map(own).collect();
            // the asks go with the view read in
            drop(p.reads.bring_times(&chunks)?);
        }
        Ok(())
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

    /// The summary of the items at the lane's `ordinals`, from the stored item tree and without reading them: an item
    /// ends where its stretch ends at the latest. None where no layer holds one of them.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn node(self, ordinals: &Range<u64>) -> Result<Option<EventSummary>, StoreError> {
        let mut all: Option<EventSummary> = None;
        for p in self
            .parts()
            .skip_while(|p| p.ordinals().end <= ordinals.start)
            .take_while(|p| p.base < ordinals.end)
        {
            let Some(s) = p.reads.node(p.run_range(ordinals))? else { continue };
            let latest_end = p.to.map_or(s.latest_end, |to| s.latest_end.min(to)).max(s.last_start);
            all = Some(match all {
                Some(a) => EventSummary {
                    first_start: a.first_start.min(s.first_start),
                    last_start: a.last_start.max(s.last_start),
                    flags: a.flags | s.flags,
                    latest_end: a.latest_end.max(latest_end),
                    unread: a.unread.saturating_add(s.unread),
                },
                None => EventSummary { latest_end, ..s },
            });
        }
        Ok(all)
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

    /// What a run kept in memory dropped of the newest layer's items; see [EventReads::dropped](eventfull_store::EventReads::dropped).
    pub fn dropped(self) -> Option<Dropped> {
        match self {
            Self::One(reads) => reads.own().dropped(),
            Self::Many(layers) => layers.last()?.reads().dropped(),
        }
    }
}
