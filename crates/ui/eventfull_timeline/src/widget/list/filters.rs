//! The filters of a list's lanes (TL-387): read against what each lane shows, beside the layout, which they never change.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_store::{LaneTrack, Store, Tracks};
use eventfull_time::Moment;
use eventfull_view::TimeAxis;
use eventfull_view::events::EventLayers;
use eventfull_view::filter::{LaneFilter, LaneParts, MatchEnds, NoMatch, Shading, item_match_moments, stretch_match_moments};
use eventfull_view::jump::StepMoment;

use super::{DrawList, ListLayout, OwnAxis, Request, counts, jump, said, step_of};
use crate::lane::layout::{LaneAsk, LaneBody, LayerBins};
use crate::lane::reads::Readers;
use crate::lane::reads::filter::FilteredLane;
use crate::lane::routes::Routes;
use crate::lane::shade::{Filtered, ShadeOn};

/// The filter of a lane, as a request asks for it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FilterAsk {
    /// The lane.
    pub track: LaneTrack,
    /// Its filter.
    pub filter: LaneFilter,
    /// The lane is drawn over another in the same place.
    pub is_over: bool,
}

/// The lane of `track` as `r` asks for it, for its filter.
fn lane_of<'a>((r, tracks): (&Request, &'a Tracks), track: LaneTrack) -> FilteredLane<'a> {
    let instead = r.instead.iter().find(|(t, _)| *t == track || Some(*t) == tracks.field(track).map(|f| f.of));
    FilteredLane {
        tracks,
        track,
        pictures: r.framed.binary_search(&track).is_ok(),
        instead: instead.map(|(_, run)| *run),
    }
}

/// Reads the filters `r` asks for against the lanes of `list` as they are laid out. A lane whose bytes are not all here
/// keeps what it was read against with the body it still draws.
pub(super) fn filter(
    store: &Store,
    readers: &mut Readers,
    (r, tracks, axis): (&Request, &Tracks, &TimeAxis),
    (own, routes, bins): (&[OwnAxis], &mut Routes, &BTreeMap<LaneTrack, LayerBins>),
    list: &mut DrawList,
) {
    list.filters.retain(|t, _| r.filters.iter().any(|f| f.track == *t));
    for ask in &r.filters {
        let lane = (&lane_of((r, tracks), ask.track), ask.is_over);
        let held = list.filters.remove(&ask.track);
        let mut is_done = false;
        let filtered = match held {
            Some(mut f) => {
                let is_kept = list.away.contains_key(&ask.track);
                if !f.is_of(&ask.filter) {
                    f.set(&ask.filter);
                    f.renew(store, readers, lane);
                } else if is_kept {
                    is_done = !f.go_on();
                } else {
                    f.renew(store, readers, lane);
                }
                f
            }
            None => Filtered::read(store, readers, lane, ask.filter.clone()),
        };
        // late items it did not come to yet: the next frame looks at some more
        list.pending |= !is_done && filtered.is_looking();
        list.filters.insert(ask.track, filtered);
        if let Some(on) = r.lanes.iter().find(|a| a.track == ask.track) {
            shade((store, readers), (r, tracks, axis), (own, routes, bins), on, list);
        }
    }
}

/// Reads the verdicts of the lane `ask` asks for as `list` holds it.
fn shade(
    (store, readers): (&Store, &mut Readers),
    (r, tracks, main): (&Request, &Tracks, &TimeAxis),
    (own, routes, bins): (&[OwnAxis], &mut Routes, &BTreeMap<LaneTrack, LayerBins>),
    ask: &LaneAsk,
    list: &mut DrawList,
) {
    let DrawList { filters, lanes, icon_rows, away, clocks, .. } = list;
    let (Some(f), Some(facts)) = (filters.get_mut(&ask.track), tracks.stored(ask.track)) else {
        return;
    };
    let axis = match ask.clock {
        None => Some(main),
        Some(k) => own.iter().find(|o| o.key == k).and_then(|o| o.axis.as_ref()),
    };
    let Some(axis) = axis else { return };
    let to = if ask.clock.is_none() { r.clock.key() } else { facts.clock };
    let on = ShadeOn {
        axis,
        axis_clock: counts(ask, r, clocks),
        map: routes.get(tracks.clock_graph(), facts.run, facts.clock, to).ok().flatten(),
        rows: bins.get(&ask.track).map(|b| &b.rows),
    };
    let (body, icons) = (core::mem::take(&mut f.body), core::mem::take(&mut f.icons));
    let mut kept = core::mem::take(&mut f.pieces).into_iter();
    let pieces = away.get(&ask.track).map_or(&[][..], |a| a.parts.as_slice());
    let read = |f: &Filtered, layers: EventLayers<'_, '_>| {
        let into = |body: Option<&LaneBody>, mut out: Shading| {
            f.shade(body.unwrap_or(&LaneBody::Empty), layers, on, &mut out);
            out
        };
        let body = into(lanes.get(&ask.track), body);
        let icons = into(icon_rows.get(&ask.track), icons);
        let pieces = pieces.iter().map(|(_, _, body)| into(Some(body), kept.next().unwrap_or_default())).collect();
        (body, icons, pieces)
    };
    let lane = lane_of((r, tracks), ask.track);
    let alone = lane.track.run.or(lane.instead);
    // a lane that does not read is drawn as one without a filter
    let shaded = if f.is_of_items() {
        readers.with_layers(store, (facts, alone), |layers| read(f, layers)).unwrap_or_default()
    } else {
        read(f, EventLayers::Many(&[]))
    };
    (f.body, f.icons, f.pieces) = shaded;
}

/// The matches of the filter of `track` on both sides of `step`; None without a filter in `r`.
pub(super) fn matches(
    store: &Store,
    (readers, tracks): (&mut Readers, &Tracks),
    r: &Request,
    track: LaneTrack,
    step: &Result<StepMoment<'_>, String>,
) -> Option<Result<MatchEnds, NoMatch>> {
    let ask = r.filters.iter().find(|f| f.track == track)?;
    Some(find(store, readers, (&lane_of((r, tracks), track), ask), step))
}

fn find(
    store: &Store,
    readers: &mut Readers,
    (lane, ask): (&FilteredLane<'_>, &FilterAsk),
    step: &Result<StepMoment<'_>, String>,
) -> Result<MatchEnds, NoMatch> {
    let step = step.as_ref().map_err(|e| NoMatch::Unread(e.clone()))?;
    let mut filtered = Filtered::read(store, readers, (lane, ask.is_over), ask.filter.clone());
    // asked once, not in every frame
    while filtered.go_on() {}
    let by = filtered.taken().map_err(NoMatch::Refused)?;
    let LaneParts::Items(_) = by.0 else {
        return Ok(stretch_match_moments(by, step));
    };
    let failed = |e| NoMatch::Unread(said(&e));
    let facts = lane.tracks.stored(lane.track).ok_or(NoMatch::NoFilter)?;
    let alone = lane.track.run.or(lane.instead);
    let found = readers.with_layers(store, (facts, alone), |layers| item_match_moments(filtered.items(layers), step));
    found.map_err(failed)?.map_err(|e| failed(e.into()))
}

impl ListLayout {
    /// Reads the filters of `r` against the lanes of `list`, which stay as they are.
    pub(super) fn filter_again(&mut self, store: &Store, r: &Request, list: &mut DrawList) {
        let Self { epoch, axis, own, routes, bins, .. } = self;
        let Some(axis) = axis.as_ref() else { return };
        let tracks = &Arc::clone(&list.tracks);
        epoch.with_dependent_mut(|_, readers| {
            filter(store, readers, (r, tracks, axis), (own, routes, bins), list);
            list.jump = jump(store, (readers, tracks), (r, &list.clocks), routes, r.jump);
        });
    }

    /// The matches of `ask`'s lane on both sides of `from`, a place on the clock of `r`; the lane need not be in sight.
    pub(crate) fn matches(
        &mut self,
        store: &Store,
        r: &Request,
        (ask, from): (&FilterAsk, Moment),
        list: &DrawList,
    ) -> Result<MatchEnds, NoMatch> {
        let tracks = &*list.tracks;
        let not_here = || NoMatch::Unread("The track is not in the store yet".to_owned());
        let facts = tracks.stored(ask.track).ok_or_else(not_here)?;
        let reads = self.reads();
        let Self { epoch, routes, .. } = self;
        reads.read(|| {
            epoch.with_dependent_mut(|_, readers| {
                let step = step_of(store, (&mut *readers, tracks), (r, &list.clocks), routes, (facts, from));
                find(store, readers, (&lane_of((r, tracks), ask.track), ask), &step)
            })
        })
    }
}
