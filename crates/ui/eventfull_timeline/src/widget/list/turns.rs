//! How an orientation's track stands at the pointer and at the playhead, read for the cards that show it turned (TL-390).
//!
//! The tick is taken where the lane is drawn: on the view's axis and through the track's clock map, or on the axis of a lane
//! group's own clock.

use eventfull_store::{LaneTrack, Store};
use eventfull_time::{Clock, ClockMap, Rounding, Tick, TickSpan};
use eventfull_view::TimeAxis;
use eventfull_view::icons::{IconLane, IconValue};

use super::{OwnAxis, OwnClock, Request};
use crate::lane::layout::{Common, LaneBody, lay_out_icon_at};
use crate::lane::reads::Readers;
use crate::lane::routes::Routes;

/// Where along a lane its orientation is asked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TurnAt {
    /// Points along the lanes, the pointer's place.
    Along(f64),
    /// A tick of the view's clock, the playhead's.
    View(Tick),
}

/// A track and where its orientation is asked.
pub(crate) type TurnAsk = (LaneTrack, TurnAt);

/// One orientation read alone, its room kept between lists.
#[derive(Debug, Default)]
pub(crate) struct TurnRead {
    /// What was read; none where nothing was asked or the track does not read: its lane says why.
    ask: Option<TurnAsk>,
    /// The tick asked, on the clock its lane is drawn on.
    tick: Tick,
    /// That clock where it is the lane group's own; none for the view's.
    own: Option<Clock>,
    body: LaneBody,
}

/// How a thing stood where it was asked.
pub(crate) struct TurnValue<'a> {
    /// The lane that holds the value.
    pub lane: &'a IconLane,
    pub value: IconValue<'a>,
    /// The tick asked, on `own` or on the view's clock.
    pub tick: Tick,
    /// The clock of the lane's group where it has one of its own.
    pub own: Option<&'a Clock>,
}

impl TurnRead {
    /// The value read for `ask`; none where there is none there.
    pub(crate) fn value(&self, ask: TurnAsk) -> Option<TurnValue<'_>> {
        let LaneBody::Icons(lane) = &self.body else { return None };
        let icon = lane.icons.first().filter(|_| self.ask == Some(ask))?;
        Some(TurnValue {
            lane,
            value: lane.value(icon)?,
            tick: self.tick,
            own: self.own.as_ref(),
        })
    }
}

/// The axes the lanes are drawn along, and the routes to the view's clock.
pub(super) struct Axes<'a> {
    pub(super) main: &'a TimeAxis,
    pub(super) own: &'a [OwnAxis],
    pub(super) clocks: &'a [OwnClock],
    pub(super) routes: &'a mut Routes,
}

/// Reads what `r` asks into `reads`, each as the lane of its track reads it at the cursor.
pub(super) fn read(
    store: &Store,
    readers: &mut Readers,
    (common, mut axes): (&Common<'_>, Axes<'_>),
    r: &Request,
    reads: &mut [TurnRead; 2],
) {
    for (asked, read) in r.turned.iter().zip(reads) {
        read.ask = None;
        if let Some(ask) = *asked
            && read_one(store, readers, (common, &mut axes), (r, ask), read).is_some()
        {
            read.ask = *asked;
        }
    }
}

/// Reads `ask` of `r` into `read`; none where its track has no tick there or does not read.
fn read_one(
    store: &Store,
    readers: &mut Readers,
    (common, axes): (&Common<'_>, &mut Axes<'_>),
    (r, (track, at)): (&Request, TurnAsk),
    read: &mut TurnRead,
) -> Option<()> {
    let facts = common.tracks.stored(track)?;
    let lane = r.lanes.iter().find(|a| a.track == track)?;
    let own = match lane.clock {
        None => None,
        Some(key) => {
            let axis = axes.own.iter().find(|o| o.key == key)?.axis.as_ref()?;
            Some((axis, axes.clocks.iter().find(|c| c.clock.key() == key)?))
        }
    };
    let (axis, clock, window) = own.map_or((axes.main, &r.clock, r.window), |(axis, c)| (axis, &c.clock, c.window));
    let along = |px: f64| window.tick_at(clock, axis.offset_at(px), Rounding::NearestEven).ok();
    let tick = match at {
        TurnAt::Along(px) => along(px)?,
        TurnAt::View(tick) if own.is_none() => tick,
        // the playhead's line crosses the group at the same place on screen
        TurnAt::View(tick) => along(axes.main.along_at(axes.main.offset_of(&r.clock, tick)?)?)?,
    };
    let on_track = if facts.clock == clock.key() {
        tick
    } else {
        let map = axes.routes.get(common.tracks.clock_graph(), facts.run, facts.clock, clock.key()).ok()??;
        before(map, tick)?
    };
    let of = (facts, f64::from(lane.across_px), None, lane.readout);
    lay_out_icon_at(store, readers, (common, axis, clock), of, on_track, &mut read.body).ok()?;
    read.tick = tick;
    match own {
        Some((_, c)) if read.own.as_ref() != Some(&c.clock) => read.own = Some(c.clock.clone()),
        Some(_) => {}
        None => read.own = None,
    }
    Some(())
}

/// The last tick of `map`'s source that lands at or before `tick` of its target; none in a hole, and for a one-way map,
/// through which no lane is drawn.
fn before(map: &ClockMap, tick: Tick) -> Option<Tick> {
    let at = TickSpan::new(tick, Tick(tick.0.checked_add(1)?)).filter(|_| !map.is_one_way())?;
    map.pieces(at).first().map(|piece| piece.source.start())
}
