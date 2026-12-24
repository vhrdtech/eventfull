//! The items under the pointer: which were asked for, and what the store says of them (TL-219).

use core::ops::Range;
use std::sync::Arc;

use eventfull_store::{ItemTimes, LaneTrack, LayerPlace, Store, Tracks};
use eventfull_time::{Clock, Rounding, Tick, TickSpan};
use eventfull_view::card::GroupCard;
use eventfull_view::decode::{Group, LaneDecoder, Tooltip, listed_near};
use eventfull_view::events::{EventLayers, Focus};
use eventfull_view::series::Digits;
use eventfull_view::{TimeAxis, Window};

use super::list::{OwnAxis, OwnClock, Request};
use super::reads::Readers;
use super::routes::Routes;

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
}

impl HoverAsk {
    /// The mark of `track` holding `ordinals`, the pointer `along` the lane.
    pub fn new(track: LaneTrack, (ordinals, alone): (Range<u64>, bool), along: f64) -> Self {
        // a lone item's card is the same wherever the pointer is on it
        let group = ordinals.end.saturating_sub(ordinals.start) > 1;
        Self { track, ordinals, alone, along: if group { along } else { 0.0 } }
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

/// The items under the pointer, read.
#[derive(Debug, Default)]
pub(crate) struct Hovered {
    /// What was asked; none when nothing is under the pointer.
    pub ask: Option<HoverAsk>,
    /// Those of them listed: the ones nearest the pointer ([listed_near]).
    pub items: Vec<ItemTimes>,
    /// The item nearest the pointer; the first where none is pointed at.
    pub near: u64,
    /// Where each shows when its decoder says that is not its start: a packet's presentation tick (TL-142).
    pub shown: Vec<Option<Tick>>,
    /// Their decoded lines.
    pub tooltip: Tooltip,
    /// What a group holds of each kind; none for a lone item.
    pub group: Option<GroupCard>,
}

impl Hovered {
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
        let place = place_of(tracks, track, &r.clock, routes)?;
        Some(Self { axis: main, clock: &r.clock, window: r.window, place })
    }

    /// The tick of the axis' clock `along` it; none where it has none there.
    fn tick(&self, along: f64) -> Option<i64> {
        let at = self.window.tick_at(self.clock, self.axis.offset_at(along), Rounding::NearestEven);
        at.ok().map(|t| t.0)
    }
}

/// Where the clock of `track` lies on `view`, the view's clock: none for the view's own. None where no map leads there.
pub(super) fn place_of(tracks: &Tracks, track: LaneTrack, view: &Clock, routes: &mut Routes) -> Option<Option<LayerPlace>> {
    let map = routes.get(tracks.clock_graph(), tracks.get(track)?.clock, view.key()).ok()?;
    Some(map.map(|m| LayerPlace::new(Arc::clone(m))))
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
    out.group = None;
    out.ask = ask.cloned();
    let (Some(ask), Some(at)) = (ask, at) else { return };
    let Some(facts) = tracks.get(ask.track) else { return };
    let Ok(described) = readers.described(store, facts.run) else {
        return;
    };
    let Some(clock) = described.clocks.values().find(|k| k.key() == facts.clock).cloned() else {
        return;
    };
    let Ok(decoders) = readers.decoders(store, facts, (&r.decoders.0, digits)) else {
        return;
    };
    let Ok(layers) = readers.reads(store, facts) else { return };
    let reads = EventLayers::Many(layers);
    let group = ask.lone().is_none();
    let (place, tick) = match &at {
        HoverAt::Pointer(axis) => (axis.place.as_ref(), axis.tick(ask.along)),
        HoverAt::Named(place) => (place.as_ref(), None),
    };
    let near = tick.filter(|_| group).and_then(|t| nearest(reads, &ask.ordinals, place, t));
    out.near = near.unwrap_or(ask.ordinals.start);
    // an item that does not read is left out of the list
    out.items
        .extend(listed_near(&ask.ordinals, out.near).filter_map(|o| placed(place, reads.times(o).ok().flatten()?)));
    let lane = LaneDecoder::new(&*decoders, reads);
    let on_axis = |t: Tick| place.map_or(Some(t), |p| p.start(t.0).map(Tick));
    if lane.moves() {
        out.shown.extend(out.items.iter().map(|t| lane.shown_at(t.ordinal).and_then(on_axis)));
    }
    // lines that do not read are left out; the items' times still show
    lane.tooltip(ask.ordinals.clone(), out.near, &mut out.tooltip).ok();
    out.tooltip.place_last(on_axis);
    if group {
        let mut group = Group::default();
        lane.group(&ask.ordinals, &mut group);
        // rates and gaps count the track's own ticks
        let card = GroupCard::of(&group, &clock);
        let time = card.time.and_then(|t| {
            let ends = ItemTimes { ordinal: 0, start: t.start().0, end: t.end().0, flags: 0 };
            placed(place, ends).and_then(|t| TickSpan::new(Tick(t.start), Tick(t.end)))
        });
        out.group = Some(GroupCard { time, ..card });
    }
}
