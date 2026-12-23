//! The stretches where no shown track has data (TL-50), which a view folds, and the whole span of the data, which Fit
//! all fits (TL-139): found from what the store's timeline says each track's layers own, never from items, once per
//! project call or catalogue change.
//!
//! A track's data is each stretch of its ticks a layer owns ([TimelineTrack::coverage]): its put's range, else what
//! its run covers, else the run's extent. A gap a producer recorded ([Store::gaps]) is owned by no layer, so it is
//! quiet too. The last stretch of a run being written reaches on past its end unless its put has a range: the live
//! edge never folds, and a producer's run shown over its input's span keeps the folds after it. A track with no
//! layer is its run alone, whose extent the timeline does not give: it holds every tick, so nothing folds. A track
//! on a clock with no map to the view's draws on its own axis and is left out. A run being written whose layer owns
//! no tick yet (no item, no range) is looked at again on its next items.

use std::collections::BTreeSet;
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_store::{Change, LaneTrack, Store, TimelineTrack, Tracks};
use eventfull_time::{ClockKey, ClockMap, Tick, TickSpan};
use eventfull_view::{LayoutOwned, Spans};

use super::routes::Routes;

/// The quiet stretches found last, and whether they are due again.
#[derive(Debug, Default)]
pub(crate) struct Quiet {
    /// The view's clock they were found on.
    on: Option<ClockKey>,
    /// A project call or a catalogue change happened since.
    due: bool,
    /// A layer of a run being written owned no tick when they were found: its first items will.
    waiting: bool,
    spans: Arc<Spans>,
    /// Where the data lies, found with the quiet stretches.
    data: Option<Data>,
    /// Where each lane has data, found with the quiet stretches (TL-359).
    lanes: Vec<(LaneTrack, Spans)>,
    merged: Merged,
}

/// The recorded stretches of some lanes as one (TL-359), and what they were merged from.
#[derive(Debug, Default)]
struct Merged {
    of: Vec<LaneTrack>,
    run: Option<TickSpan>,
    /// The lanes' stretches were found again since.
    due: bool,
    spans: Arc<Spans>,
}

/// Where the data of every track on the view's clock lies, from the first tick a layer owns to the last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Data {
    span: TickSpan,
    /// What is being written may own ticks past its end.
    open: bool,
}

impl Data {
    /// The span that covers `other` too.
    fn and(self, other: Self) -> Self {
        let (start, end) = (self.span.start().min(other.span.start()), self.span.end().max(other.span.end()));
        let span = TickSpan::new(start, end).unwrap_or(self.span);
        Self { span, open: self.open || other.open }
    }
}

/// What a look at the store's timeline found.
#[derive(Default)]
struct Found {
    quiet: Spans,
    data: Option<Data>,
    waiting: bool,
    lanes: Vec<(LaneTrack, Spans)>,
}

impl Quiet {
    /// Takes in what the store changed: a put, a withdrawal, a run begun or closed, the catalogue `moved`; new items
    /// only while a run being written owned no tick.
    pub(crate) fn changed(&mut self, moved: bool, changes: &[Change]) {
        let timeline = |c: &Change| match c {
            Change::Project { .. } | Change::Run { .. } => true,
            Change::Track { .. } => self.waiting,
        };
        self.due |= moved || changes.iter().any(timeline);
    }

    /// The quiet stretches of `tracks` on the view's clock `to`, found again when the timeline or the clock changed.
    pub(crate) fn spans(&mut self, store: &Store, tracks: &Tracks, routes: &mut Routes, to: ClockKey) -> &Arc<Spans> {
        if self.due || self.on != Some(to) {
            let found = find(store, tracks, routes, to);
            self.waiting = found.waiting;
            self.data = found.data;
            self.lanes = found.lanes;
            self.merged.due = true;
            if found.quiet != *self.spans {
                self.spans = Arc::new(found.quiet);
            }
            self.on = Some(to);
            self.due = false;
        }
        &self.spans
    }

    /// Where some lane of `picked`, else some lane of `tracks` that `layout` shows, has data, as last found, those that
    /// overlap or touch merged; found again only when the lanes or their data changed. `run`, the frame's, stands for
    /// the shown lanes where nothing is known of them.
    pub(crate) fn stretches(
        &mut self,
        tracks: &Tracks,
        layout: &LayoutOwned,
        (picked, run): (&[LaneTrack], Option<TickSpan>),
    ) -> &Arc<Spans> {
        let of: Vec<LaneTrack> = if picked.is_empty() {
            tracks.facts().filter(|f| !layout.hides(f.lane(), &f.hints)).map(|f| f.lane()).collect()
        } else {
            picked.to_vec()
        };
        let merged = &mut self.merged;
        // the run grows each frame while it is written: it counts only where it stands for the lanes
        let known = !picked.is_empty() || self.lanes.iter().any(|(lane, s)| of.contains(lane) && !s.is_empty());
        let run = run.filter(|_| !known);
        if merged.due || merged.of != of || merged.run != run {
            let on = self.lanes.iter().filter(|(lane, _)| of.contains(lane));
            let spans: Spans = on.flat_map(|(_, s)| s.as_slice().iter().copied()).chain(run).collect();
            if spans != *merged.spans {
                merged.spans = Arc::new(spans);
            }
            (merged.of, merged.run, merged.due) = (of, run, false);
        }
        &merged.spans
    }

    /// The whole span of the data as last found, a run being written reaching on to the end of `run`, the frame's; None
    /// without data, or while a track's extent is not known.
    pub(crate) fn data(&self, run: Option<TickSpan>) -> Option<TickSpan> {
        let data = self.data?;
        let end = run.filter(|_| data.open).map_or(data.span.end(), |r| r.end().max(data.span.end()));
        TickSpan::new(data.span.start(), end)
    }
}

/// Where no track of `tracks` has data on clock `to`, between the first data and the last, and the span between the
/// two; whether a layer of a run being written owned no tick; where each track has data. While a track's extent is not known,
/// only the last.
fn find(store: &Store, tracks: &Tracks, routes: &mut Routes, to: ClockKey) -> Found {
    let Ok(timeline) = store.timeline_apart(tracks.apart()) else {
        return Found::default();
    };
    let mut live: BTreeSet<RunId> = store.snapshot().map(|s| s.runs.keys().copied().collect()).unwrap_or_default();
    live.extend(tracks.facts().filter(|f| f.live).map(|f| f.run));
    let (mut lanes, mut data, mut waiting) = (Vec::new(), None, false);
    // whether every track's extent is known: only then what no track covers is quiet
    let mut known = true;
    for f in tracks.facts() {
        let layers = timeline.lane_layers(f.lane());
        let track = timeline.lane(f.lane()).ok().filter(|_| !layers.is_empty());
        let Some(track) = track else {
            known = false;
            continue;
        };
        let Ok(map) = routes.get(tracks.clock_graph(), track.clock.unwrap_or(f.clock), to) else {
            continue;
        };
        let mut stretches = Vec::new();
        let owners = owned(&track, &live, map.map(Arc::as_ref), (&mut stretches, &mut data));
        waiting |= layers.iter().any(|l| live.contains(&l.run) && !owners.contains(&l.run));
        lanes.push((f.lane(), Spans::new(stretches)));
    }
    if !known {
        return Found { lanes, ..Found::default() };
    }
    let every = lanes.iter().flat_map(|(_, s)| s.as_slice().iter().copied());
    Found { quiet: Spans::new(every).between(), data, waiting, lanes }
}

/// Pushes onto `out` each stretch of `track` a layer owns, on the view's clock through `map`, the last of a run in
/// `live` reaching on unless a range bounds it, and widens `data` to it; the runs owning some tick.
fn owned(
    track: &TimelineTrack,
    live: &BTreeSet<RunId>,
    map: Option<&ClockMap>,
    (out, data): (&mut Vec<TickSpan>, &mut Option<Data>),
) -> BTreeSet<RunId> {
    let every = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("the whole tick line is ordered");
    let covered = track.coverage(every);
    let last = covered.iter().rposition(|c| c.owner.is_some());
    let mut owners = BTreeSet::new();
    for (k, c) in covered.iter().enumerate() {
        let Some(owner) = c.owner else { continue };
        owners.insert(owner.run);
        let open = Some(k) == last && live.contains(&owner.run) && reaches_on(track, owner.run);
        let span = match map {
            None => Some(c.span),
            Some(m) => m.image(c.span).hull,
        };
        let Some(span) = span else { continue };
        // a put with no end, as a recorder's while it writes, says where its data starts only
        let endless = c.span.end() == Tick(i64::MAX);
        let found = Data {
            span: if endless { TickSpan::instant(span.start()) } else { span },
            open: open || endless,
        };
        *data = Some(data.map_or(found, |d| d.and(found)));
        let end = if open { Tick(i64::MAX) } else { span.end() };
        out.extend(TickSpan::new(span.start(), end));
    }
    owners
}

/// Whether run `run` may come to own ticks past what it owns now: its newest layer of `track` is put without a range.
/// A range bounds it, as a producer's run shown over its input's span.
fn reaches_on(track: &TimelineTrack, run: RunId) -> bool {
    track.layers.iter().rev().find(|l| l.run == run).is_none_or(|l| l.range.is_none())
}
