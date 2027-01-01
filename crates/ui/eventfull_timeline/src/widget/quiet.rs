//! The stretches where no shown track has data (TL-50), which a view folds, and the whole span of the data, which Fit
//! all fits (TL-139): found from what the store's timeline says each track's layers own, never from items, once per
//! project call or catalogue change.
//!
//! A track's data is each stretch of its ticks it was recorded over ([Runs::reach]), as the marks not recording and the
//! tape go by. A gap a producer recorded ([Store::gaps](eventfull_store::Store::gaps)) is owned by no layer, so it is
//! quiet too. The last stretch of a run being written reaches on past its end unless its put has a range: the live edge
//! never folds, and a producer's run shown over its input's span keeps the folds after it. A track no put shows is its
//! run alone, whose start is not looked up: it holds every tick, so nothing folds. A track on a clock with no map to the
//! view's draws on its own axis and is left out. Banks of digital signals count as tracks do ([super::bank_reach]).

use std::sync::Arc;

use eventfull_store::{LaneTrack, LayerPlace, TrackFacts, Tracks};
use eventfull_time::{ClockKey, Tick, TickSpan};
use eventfull_view::{LaneEdges, LayoutOwned, Spans};

use super::bank_reach::{BankData, BankReach};
use crate::lane::reads::{Reach, Runs};
use crate::lane::routes::Routes;

/// The quiet stretches found last, and whether they are due again.
#[derive(Debug, Default)]
pub(crate) struct Quiet {
    /// The view's clock they were found on.
    on: Option<ClockKey>,
    /// The runs were opened again since.
    due: bool,
    spans: Arc<Spans>,
    /// Where the data lies, found with the quiet stretches.
    data: Option<Data>,
    /// Where each lane has data, found with the quiet stretches (TL-359).
    lanes: Vec<(LaneTrack, Spans)>,
    /// The banks of digital signals as they were then, and where each has data
    banks: (Vec<BankData>, Vec<Spans>),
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
    /// Where any one of the lanes starts and ends.
    edges: Arc<LaneEdges>,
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
    lanes: Vec<(LaneTrack, Spans)>,
    banks: Vec<Spans>,
}

impl Quiet {
    /// The runs were opened again: a put, a withdrawal, a run begun or closed, a layer's first item.
    pub(crate) fn changed(&mut self) {
        self.due = true;
    }

    /// The quiet stretches of `tracks` and `banks` on the view's clock `to`, found again when the runs, the banks or the
    /// clock changed.
    pub(crate) fn spans(&mut self, (runs, tracks, banks): (&Runs, &Tracks, &[BankData]), routes: &mut Routes, to: ClockKey) -> &Arc<Spans> {
        if self.due || self.on != Some(to) || self.banks.0 != banks {
            let found = find((runs, tracks, banks), routes, to);
            self.banks = (banks.to_vec(), found.banks);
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
    /// overlap or touch merged, and where any one of them starts and ends; found again only when the lanes or their data
    /// changed. `run`, the frame's, stands for the shown lanes where nothing is known of them.
    pub(crate) fn stretches(
        &mut self,
        tracks: &Tracks,
        layout: &LayoutOwned,
        (picked, run): (&[LaneTrack], Option<TickSpan>),
    ) -> (&Arc<Spans>, &Arc<LaneEdges>) {
        let of: Vec<LaneTrack> = if picked.is_empty() {
            tracks.facts().filter(|f| !layout.hides(f.lane(), &f.hints)).map(|f| f.lane()).collect()
        } else {
            picked.to_vec()
        };
        let merged = &mut self.merged;
        // the run grows each frame while it is written: it counts only where it stands for the lanes
        let banks = if picked.is_empty() { self.banks.1.as_slice() } else { &[] };
        let known = !picked.is_empty()
            || banks.iter().any(|s| !s.is_empty())
            || self.lanes.iter().any(|(lane, s)| of.contains(lane) && !s.is_empty());
        let run = run.filter(|_| !known);
        if merged.due || merged.of != of || merged.run != run {
            let run_span = Spans::new(run);
            let on = self.lanes.iter().filter(|(lane, _)| of.contains(lane)).map(|(_, s)| s);
            let on = on.chain(banks).chain(std::iter::once(&run_span));
            let spans: Spans = on.clone().flat_map(|s| s.as_slice().iter().copied()).collect();
            let edges = LaneEdges::new(on, &spans);
            if edges != *merged.edges {
                merged.edges = Arc::new(edges);
            }
            if spans != *merged.spans {
                merged.spans = Arc::new(spans);
            }
            (merged.of, merged.run, merged.due) = (of, run, false);
        }
        (&merged.spans, &merged.edges)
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
/// two; where each track has data. While a track's extent is not known, only the last.
fn find((runs, tracks, banks): (&Runs, &Tracks, &[BankData]), routes: &mut Routes, to: ClockKey) -> Found {
    let (mut lanes, mut data, mut reach) = (Vec::new(), None, Vec::new());
    let mut in_banks = Vec::new();
    // whether every track's extent is known: only then what no track covers is quiet
    let mut known = true;
    // rows of a table are no time: they neither fill a quiet stretch nor leave one unknown (DATA-2)
    for f in tracks.facts().filter(|f| f.counts_time) {
        if !runs.is_put(f.lane()) {
            known = false;
            continue;
        }
        let Ok(map) = routes.get(tracks.clock_graph(), f.run, f.clock, to) else {
            continue;
        };
        let place = map.map(|m| LayerPlace::new(Arc::clone(m)));
        recorded((runs, f), &mut reach);
        lanes.push((f.lane(), stretches_on(&reach, place.as_ref(), &mut data)));
    }
    for bank in banks {
        let reach = match bank.reach {
            BankReach::At(reach) => reach,
            BankReach::Nothing => continue,
            BankReach::NotKnown => {
                known = false;
                continue;
            }
        };
        let Ok(map) = routes.get(tracks.clock_graph(), bank.run, bank.clock, to) else {
            continue;
        };
        let place = map.map(|m| LayerPlace::new(Arc::clone(m)));
        in_banks.push(stretches_on(&[reach], place.as_ref(), &mut data));
    }
    if !known {
        return Found { lanes, banks: in_banks, ..Found::default() };
    }
    let every = lanes.iter().map(|(_, s)| s).chain(&in_banks).flat_map(|s| s.as_slice().iter().copied());
    Found { quiet: Spans::new(every).between(), data, lanes, banks: in_banks }
}

/// The stretches `reach` of a track on the view's clock, through `place` where it counts another; `data` covers them then.
fn stretches_on(reach: &[Reach], place: Option<&LayerPlace>, data: &mut Option<Data>) -> Spans {
    let mut stretches = Vec::with_capacity(reach.len());
    for (span, open) in reach.iter().filter_map(|r| on_view(r, place)) {
        // one with no end says where its data starts only
        let found = Data {
            span: if open { TickSpan::instant(span.start()) } else { span },
            open,
        };
        *data = Some(data.map_or(found, |d: Data| d.and(found)));
        stretches.push(span);
    }
    Spans::new(stretches)
}

/// Fills `out` with how far the stretches of `facts`' track reach ([Runs::reach]); none where no layer owns a tick yet.
fn recorded((runs, facts): (&Runs, &TrackFacts), out: &mut Vec<Reach>) {
    out.clear();
    if runs.is_owned(facts.lane()) {
        runs.reach(facts, out);
    }
}

/// The ticks of `r` on the view's clock, through `place` from a track's that counts another, and whether it has no end:
/// it reaches on. None where no part of it lies on that clock.
fn on_view(r: &Reach, place: Option<&LayerPlace>) -> Option<(TickSpan, bool)> {
    let on = |t: Tick| place.map_or(t, |p| Tick(p.bound(t.0)));
    let from = r.from.map_or(Tick(i64::MIN), on);
    let to = r.to.map(on);
    let lost = to.is_some_and(|t| t <= from) && r.to > r.from;
    let span = TickSpan::new(from, to.unwrap_or(Tick(i64::MAX))).filter(|_| !lost)?;
    Some((span, to.is_none()))
}
