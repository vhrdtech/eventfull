//! The items under the pointer: which were asked for, and what the store says of them (TL-219).

use core::ops::Range;
use std::sync::Arc;

use eventfull_core::{ItemRef, RunId};
use eventfull_store::{ItemTimes, LaneTrack, LayerPlace, Store, Tracks};
use eventfull_time::{Clock, Rounding, Tick, TickSpan};
use eventfull_view::card::GroupCard;
use eventfull_view::decode::{Group, LaneDecoder, Tooltip, listed_near};
use eventfull_view::events::{EventLayers, Focus};
use eventfull_view::series::Digits;
use eventfull_view::{TimeAxis, Window};

use super::list::{OwnAxis, OwnClock, Request};
use crate::lane::reads::{LaneError, Readers};
use crate::lane::routes::Routes;

/// The items under the pointer, as [Timeline::items_under_pointer](super::Timeline::items_under_pointer) tells them.
#[derive(Debug, Clone, PartialEq)]
pub struct PointedItems {
    /// The lane they are drawn in.
    pub lane: LaneTrack,
    /// Those read, in the lane's order.
    pub items: Vec<ItemRef>,
    /// A read is still out: of items not yet listed, of bytes on another PC, or of what a group holds.
    pub is_reading: bool,
}

/// Items under the pointer: a mark of an event lane.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HoverAsk {
    /// The lane's track.
    pub track: LaneTrack,
    /// The mark's items.
    pub ordinals: Range<u64>,
    /// One item picked alone: only its mark lights (TL-206). Else the beam over the mark's items.
    pub alone: bool,
    /// Where on a group the pointer is, in points from the lanes' start: its card lists the items there (TL-219). 0 on
    /// a lone item.
    pub along: f64,
    /// The part of a wide group at the pointer that its card tells, in points from the lanes' start (TL-55).
    pub torch: Option<(f64, f64)>,
}

impl HoverAsk {
    /// The mark of `track` holding `ordinals`, the pointer `along` the lane.
    pub fn new(track: LaneTrack, (ordinals, alone): (Range<u64>, bool), along: f64) -> Self {
        // a lone item's card is the same wherever the pointer is on it
        let group = ordinals.end.saturating_sub(ordinals.start) > 1;
        Self {
            track,
            ordinals,
            alone,
            along: if group { along } else { 0.0 },
            torch: None,
        }
    }

    /// Its item where the mark holds one alone.
    pub fn lone(&self) -> Option<u64> {
        (self.ordinals.end.checked_sub(self.ordinals.start) == Some(1)).then_some(self.ordinals.start)
    }

    /// What its lane draws in focus.
    pub fn focus(&self) -> Focus {
        Focus { alone: self.alone, ..Focus::beam(&self.ordinals) }
    }

    /// What its card is about: it stays the same while the pointer moves over one mark and while a group's newest items
    /// join it (TL-219).
    pub fn subject(&self) -> ItemsSubject {
        ItemsSubject {
            track: self.track,
            first: self.ordinals.start,
            group: self.ordinals.end.saturating_sub(self.ordinals.start) > 1,
        }
    }
}

/// The mark of an event lane that a card is about, by its first item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ItemsSubject {
    /// The lane's track.
    pub track: LaneTrack,
    /// The mark's first item.
    pub first: u64,
    /// The mark holds more items than that one.
    pub group: bool,
}

/// What all the items of a group are, kept while the pointer moves over it.
#[derive(Debug)]
pub(super) struct WholeRead {
    track: LaneTrack,
    ordinals: Range<u64>,
    group: Group,
}

/// The items under the pointer, read.
#[derive(Debug, Default)]
pub(crate) struct Hovered {
    /// What was asked; none when nothing is under the pointer.
    pub ask: Option<HoverAsk>,
    /// Those of them listed: the ones nearest the pointer ([listed_near]).
    pub items: Vec<ItemTimes>,
    /// The item nearest the pointer; the first where none is pointed at.
    pub near: u64,
    /// The run of each listed item and its ordinal there, what names it for good, one per [Self::items]; None where it did
    /// not read.
    pub names: Vec<Option<(RunId, u64)>>,
    /// A read of the ask lacked bytes of another PC or waits for a run being opened: a later frame says more.
    pub away: bool,
    /// Where each shows when its decoder says that is not its start: a packet's presentation tick (TL-142).
    pub shown: Vec<Option<Tick>>,
    /// Their decoded lines.
    pub tooltip: Tooltip,
    /// What a group holds of each kind; none for a lone item.
    pub group: Option<GroupCard>,
    /// The items its card tells: all of them, or those of a wide group in reach of the pointer (TL-55).
    pub lit: Range<u64>,
    /// What all the items of the group are.
    pub(super) whole: Option<WholeRead>,
}

impl Hovered {
    /// The name of the item nearest the pointer, of the first listed where that one did not read.
    pub fn item(&self) -> Option<(RunId, u64)> {
        let near = self.items.iter().position(|i| i.ordinal == self.near).unwrap_or(0);
        self.names.get(near).copied().flatten()
    }

    /// Whether a read about the mark that `now` names is still out: not made yet, short of bytes, or an answer about the
    /// group on its way.
    pub fn is_reading(&self, now: &HoverAsk) -> bool {
        let waits = self.whole.as_ref().is_some_and(|w| w.track == now.track && w.group.waits);
        self.read_for(Some(now)).is_none() || self.away || waits
    }

    /// What was read when it is about the mark that `now` names: the pointer may have moved over it and its group
    /// may have grown since.
    pub fn read_for(&self, now: Option<&HoverAsk>) -> Option<&HoverAsk> {
        self.ask.as_ref().filter(|a| now.is_some_and(|n| n.subject() == a.subject()))
    }
}

/// The time axis the lane hovered is drawn along, and how its track's ticks lie on it.
#[derive(Debug)]
pub(super) struct HoverAxis<'a> {
    axis: &'a TimeAxis,
    /// The clock the axis counts: the view's, or its group's own.
    clock: &'a Clock,
    window: Window,
    /// The map from the track's clock to that one; none where they are one.
    place: Option<LayerPlace>,
}

impl<'a> HoverAxis<'a> {
    /// The axis of the lane `r` hovers: the view's, or its group's own, whose windows `clocks` lists. None without a
    /// hover, and where the track's clock has no place on it.
    pub(super) fn of(
        r: &'a Request,
        tracks: &Tracks,
        (main, own): (&'a TimeAxis, &'a [OwnAxis]),
        (clocks, routes): (&'a [OwnClock], &mut Routes),
    ) -> Option<Self> {
        let track = r.hover.as_ref()?.track;
        let lane = r.lanes.iter().find(|l| l.track == track)?;
        if let Some(key) = lane.clock {
            let c = clocks.iter().find(|c| c.clock.key() == key)?;
            let axis = own.iter().find(|o| o.key == key)?.axis.as_ref()?;
            return Some(Self { axis, clock: &c.clock, window: c.window, place: None });
        }
        let place = place_of(tracks, track, &r.clock, routes).ok()?;
        Some(Self { axis: main, clock: &r.clock, window: r.window, place })
    }

    /// The tick of the axis' clock `along` it; none where it has none there.
    fn tick(&self, along: f64) -> Option<i64> {
        let at = self.window.tick_at(self.clock, self.axis.offset_at(along), Rounding::NearestEven);
        at.ok().map(|t| t.0)
    }
}

/// No map leads from a track's clock to the view's, or the track is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NoPlace;

/// Where the clock of `track` lies on `view`, the view's clock: none for the view's own.
pub(super) fn place_of(tracks: &Tracks, track: LaneTrack, view: &Clock, routes: &mut Routes) -> Result<Option<LayerPlace>, NoPlace> {
    let facts = tracks.get(track).ok_or(NoPlace)?;
    let Ok(map) = routes.get(tracks.clock_graph(), facts.run, facts.clock, view.key()) else {
        return Err(NoPlace);
    };
    Ok(map.map(|m| LayerPlace::new(Arc::clone(m))))
}

/// The times of an item on the clock `place` leads to; none where no segment of it holds the item.
fn placed(place: Option<&LayerPlace>, t: ItemTimes) -> Option<ItemTimes> {
    place.map_or(Some(t), |p| p.times(t))
}

/// The first of `ordinals` starting at tick `t` of the axis' clock or later, their end when none does.
fn first_from(
    reads: EventLayers<'_, '_>,
    ordinals: &Range<u64>,
    place: Option<&LayerPlace>,
    t: i64,
) -> Result<u64, eventfull_store::StoreError> {
    let t = place.map_or(t, |p| p.from_track(t));
    Ok(reads.lower_bound(t)?.clamp(ordinals.start, ordinals.end))
}

/// The item of `ordinals` nearest tick `at` of the axis' clock: the one it lies in or the last before it, or the next
/// one where that is nearer. None where they do not read.
fn nearest(reads: EventLayers<'_, '_>, ordinals: &Range<u64>, place: Option<&LayerPlace>, at: i64) -> Option<u64> {
    let next = first_from(reads, ordinals, place, at.saturating_add(1)).ok()?;
    let times = |o: u64| placed(place, reads.times(o).ok().flatten()?);
    let before = next.checked_sub(1).filter(|o| ordinals.contains(o));
    let far_before = before.and_then(|o| Some((at.saturating_sub(times(o)?.end).max(0), o)));
    let far_next = Some(next)
        .filter(|o| ordinals.contains(o))
        .and_then(|o| Some((times(o)?.start.saturating_sub(at), o)));
    // of two as far, the one before
    far_before.into_iter().chain(far_next).min_by_key(|(far, _)| *far).map(|(_, o)| o)
}

/// Where the items of a hover lie: on `axis` under a pointer, or by `place` alone for items named, not pointed at.
#[derive(Debug)]
pub(super) enum HoverAt<'a> {
    Pointer(HoverAxis<'a>),
    Named(Option<LayerPlace>),
}

/// What `read` gave; None where it failed, `away` set where it may succeed later.
fn read_or_note<T>(read: Result<T, LaneError>, away: &mut bool) -> Option<T> {
    read.inspect_err(|e| *away |= matches!(e, LaneError::Store(e) if e.is_away())).ok()
}

/// Reads the items `ask` names into `out`, those nearest the pointer of a group, with their decoded lines as `r`
/// decodes them, values with `digits`, their times on the clock their lane is drawn on; nothing when they do not read
/// or have no place there (`at`).
pub(super) fn hover(
    store: &Store,
    (readers, tracks): (&mut Readers, &Tracks),
    (r, digits): (&Request, Digits),
    (ask, at): (Option<&HoverAsk>, Option<HoverAt<'_>>),
    out: &mut Hovered,
) {
    out.items.clear();
    out.shown.clear();
    out.tooltip.clear();
    out.names.clear();
    (out.group, out.away) = (None, false);
    out.ask = ask.cloned();
    let (Some(ask), Some(at)) = (ask, at) else { return };
    let Some(facts) = tracks.stored(ask.track) else { return };
    let Some(described) = read_or_note(readers.described(store, facts.run), &mut out.away) else {
        return;
    };
    let Some(clock) = described.clocks.values().find(|k| k.key() == facts.clock).cloned() else {
        return;
    };
    let Some(decoders) = read_or_note(readers.decoders(store, facts, (&r.decoders.0, digits)), &mut out.away) else {
        return;
    };
    let Some(layers) = read_or_note(readers.reads(store, facts), &mut out.away) else {
        return;
    };
    let reads = EventLayers::Many(layers);
    let group = ask.lone().is_none();
    let (place, tick) = match &at {
        HoverAt::Pointer(axis) => (axis.place.as_ref(), axis.tick(ask.along)),
        HoverAt::Named(place) => (place.as_ref(), None),
    };
    let near = tick.filter(|_| group).and_then(|t| nearest(reads, &ask.ordinals, place, t));
    out.near = near.unwrap_or(ask.ordinals.start);
    let reach = match &at {
        HoverAt::Pointer(axis) => ask.torch.and_then(|torch| Reach::of(reads, &ask.ordinals, axis, torch)),
        HoverAt::Named(_) => None,
    };
    // nothing in reach leaves the item nearest it
    out.lit = match &reach {
        Some(r) if r.ordinals.is_empty() => out.near..out.near.saturating_add(1),
        Some(r) => r.ordinals.clone(),
        None => ask.ordinals.clone(),
    };
    // an item that does not read is left out of the list
    for o in listed_near(&out.lit, out.near) {
        let times = reads.times(o).inspect_err(|e| out.away |= e.is_away()).ok().flatten();
        out.items.extend(times.and_then(|t| placed(place, t)));
    }
    for i in &out.items {
        let name = reads.item(i.ordinal).inspect_err(|e| out.away |= e.is_away());
        out.names.push(name.ok().flatten());
    }
    let lane = LaneDecoder::new(&*decoders, reads);
    let on_axis = |t: Tick| place.map_or(Some(t), |p| p.start(t.0).map(Tick));
    if lane.moves() {
        out.shown.extend(out.items.iter().map(|t| lane.shown_at(t.ordinal).and_then(on_axis)));
    }
    // lines that do not read are left out; the items' times still show
    lane.tooltip(out.lit.clone(), out.near, &mut out.tooltip).ok();
    out.tooltip.place_last(on_axis);
    if !group {
        return;
    }
    let span_on = |t: TickSpan| {
        let ends = ItemTimes { ordinal: 0, start: t.start().0, end: t.end().0, flags: 0 };
        placed(place, ends).and_then(|t| TickSpan::new(Tick(t.start), Tick(t.end)))
    };
    let whole = out.whole.take().filter(|w| w.track == ask.track && w.ordinals == ask.ordinals && !w.group.waits);
    let whole = whole.unwrap_or_else(|| {
        let mut group = Group::default();
        lane.group(&ask.ordinals, &mut group);
        lane.summary(&ask.ordinals, &mut group);
        WholeRead { track: ask.track, ordinals: ask.ordinals.clone(), group }
    });
    // rates and gaps count the track's own ticks
    let mut card = if let Some(reach) = &reach {
        let mut part = Group::default();
        if !reach.ordinals.is_empty() {
            lane.group(&reach.ordinals, &mut part);
        }
        GroupCard::lit(&part, &whole.group, &clock)
    } else {
        GroupCard::of(&whole.group, &clock)
    };
    card.time = card.time.and_then(span_on);
    if let Some(w) = &mut card.whole {
        w.time = w.time.and_then(span_on);
    }
    if let (Some(reach), HoverAt::Pointer(axis), Some(at)) = (reach.filter(|r| r.ordinals.is_empty()), &at, tick)
        && let Some(near) = out.items.iter().find(|i| i.ordinal == out.near)
    {
        let off = if near.start > at {
            near.start.saturating_sub(at)
        } else {
            near.end.saturating_sub(at).min(0)
        };
        card.set_far(reach.time, (axis.clock, off));
    }
    out.group = Some(card);
    out.whole = Some(whole);
}

/// The items of a group in the torch.
#[derive(Debug)]
struct Reach {
    /// Those that lie in it; empty where none does.
    ordinals: Range<u64>,
    /// Its stretch, on the axis' clock.
    time: Option<TickSpan>,
}

impl Reach {
    /// The items of `group` in the stretch `from` to `to` along `axis`; none where it has no ticks or they do not read.
    fn of(reads: EventLayers<'_, '_>, group: &Range<u64>, axis: &HoverAxis<'_>, (from, to): (f64, f64)) -> Option<Self> {
        let place = axis.place.as_ref();
        let (t0, t1) = (axis.tick(from)?, axis.tick(to)?);
        let mut first = first_from(reads, group, place, t0).ok()?;
        let end = first_from(reads, group, place, t1.saturating_add(1)).ok()?;
        // the item before them may still last into it
        if let Some(before) = first.checked_sub(1).filter(|o| group.contains(o))
            && let Some(t) = reads.times(before).ok().flatten().and_then(|t| placed(place, t))
            && t.end > t0
        {
            first = before;
        }
        Some(Self {
            ordinals: first..end.max(first),
            time: TickSpan::new(Tick(t0), Tick(t1)),
        })
    }
}
