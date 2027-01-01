//! Lanes over a store whose files are on another PC (TL-378), or whose runs are still being opened (CORE-250): no read of
//! theirs waits, and what is not here yet is asked for.
//!
//! A run that is not open leaves out only its own stretches of a lane ([Waits]); the others are drawn.
//!
//! A lane is laid out beside the one drawn, and takes its place once whole. Until then the lane drawn moves with the
//! view, the stretches it does not cover are laid out alone where their bytes are here, and the rest is marked. A heat
//! map is laid out in place: it keeps what it read and says itself which columns it lacks.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_store::{LaneTrack, LayerPlace, Missed, ReadView};
use eventfull_time::{Clock, ClockMap, Tick, TickSpan};
use eventfull_view::absence::Absence;
use eventfull_view::away::{Lacking, missed};
use eventfull_view::events::EventLaneError;
use eventfull_view::heatmap::HeatmapError;
use eventfull_view::series::{Extents, SeriesLaneError};
use eventfull_view::{AxisMove, IdleMode, NO_SPANS, TimeAxis, Viewport, Window};

use crate::lane::layout::LaneBody;
use crate::lane::reads::{LaneError, Waiting, WaitsFor};
use crate::widget::clips::Shows;

/// The most stretches of a lane laid out alone in one list while the lane is not whole.
const PARTS_MAX: usize = 6;

/// The shortest stretch laid out alone, in points.
const PART_MIN_PX: f64 = 16.0;

/// A lane laid out for a view this many times nearer or further is not shown any more.
const STRETCH_MAX: f64 = 16.0;

/// What is drawn of a lane that is not whole.
#[derive(Debug)]
pub(crate) struct AwayLane {
    /// What it lacks, and why.
    pub lacking: Lacking,
    /// The stretches along the lane its body covers, in order.
    pub covered: Vec<(f64, f64)>,
    /// The stretches beside them laid out alone: from, to and the body, its points counted from its own start.
    pub parts: Vec<(f64, f64, LaneBody)>,
}

impl AwayLane {
    /// What the lane lacks where only its body is drawn: the stretches laid out alone too.
    pub(crate) fn body_lacks(self) -> Lacking {
        let Lacking { why, mut stretches } = self.lacking;
        stretches.extend(self.parts.iter().map(|(from, to, _)| (*from, *to)));
        stretches.sort_by(|a, b| a.0.total_cmp(&b.0));
        Lacking { why, stretches }
    }
}

/// The stretches of a lane whose runs are not open yet, along the axis it is drawn on.
#[derive(Debug, Default)]
pub(crate) struct Waits {
    /// What they wait for; none without a stretch.
    pub why: Option<Missed>,
    /// Where they lie, in order.
    pub stretches: Vec<(f64, f64)>,
}

impl Waits {
    /// Those of the ticks `waiting` of a track that counts `clock`, or `view` through `map`, on `axis`; their runs are
    /// added to `runs`.
    pub(crate) fn of(
        waiting: &[Waiting],
        (axis, view, map): (&TimeAxis, &Clock, Option<&Arc<ClockMap>>),
        runs: &mut BTreeSet<RunId>,
    ) -> Self {
        let mut out = Self::default();
        if waiting.is_empty() {
            return out;
        }
        let Some(aff) = axis.anchor().same_clock(view) else { return out };
        let place = map.map(|map| LayerPlace::new(Arc::clone(map)));
        let at = |t: Tick| place.as_ref().map_or(t, |p| Tick(p.bound(t.0)));
        let mut marks = Vec::new();
        for w in waiting {
            let Some(span) = TickSpan::new(at(w.span.start()), at(w.span.end())) else {
                continue;
            };
            eventfull_view::unrecorded::marks((&[span], Absence::NotRecording), axis, &aff, &mut marks);
            for m in marks.iter().filter(|m| m.along.1 > m.along.0) {
                out.why = out.why.max(Some(w.why));
                runs.insert(w.run);
                match out.stretches.last_mut() {
                    Some(last) if m.along.0 - last.1 < 0.5 => last.1 = last.1.max(m.along.1),
                    _ => out.stretches.push(m.along),
                }
            }
        }
        out
    }

    /// Whether a stretch overlaps `from` to `to` by more than a point.
    fn overlap(&self, (from, to): (f64, f64)) -> bool {
        self.stretches.iter().any(|s| s.1.min(to) - s.0.max(from) > 1.0)
    }

    /// The rest of an axis `len` points long.
    fn beside(&self, len: f64) -> Vec<(f64, f64)> {
        let starts = self.stretches.iter().map(|s| s.0).chain([len]);
        let ends = [0.0].into_iter().chain(self.stretches.iter().map(|s| s.1));
        ends.zip(starts).filter(|(from, to)| to > from).collect()
    }

    /// What `body`, laid out on `axis` but for these stretches, lacks; None for nothing.
    fn beside_body(self, body: &LaneBody, axis: &TimeAxis) -> Option<AwayLane> {
        let own = partial(body, axis);
        let Some(why) = self.why else { return own };
        let covered = self.beside(axis.len_px());
        let mut stretches = self.stretches;
        let mut worst = why;
        if let Some(own) = own {
            stretches.extend(own.lacking.stretches);
            stretches.sort_by(|a, b| a.0.total_cmp(&b.0));
            worst = why.max(own.lacking.why);
        }
        Some(AwayLane {
            lacking: Lacking { why: worst, stretches },
            covered,
            parts: Vec::new(),
        })
    }
}

/// Lays a lane out along an axis into a body; its value range fits the data given, where another part of the lane says so.
pub(crate) type Lay<'a> = dyn FnMut(&TimeAxis, &mut LaneBody, Option<&Extents>) -> Result<(), LaneError> + 'a;

/// What is kept of the lanes of a list over files of another PC, or while runs are being opened.
#[derive(Debug, Default)]
pub(crate) struct Remotes {
    /// The lanes themselves.
    pub lanes: BTreeMap<LaneTrack, RemoteLane>,
    /// Their icon rows.
    pub rows: BTreeMap<LaneTrack, RemoteLane>,
}

impl Remotes {
    /// The worst answer about bytes that are away a read of each lane's last layout got, or one made in `reads` since the
    /// last call.
    pub(super) fn missed(&mut self, reads: &ReadView) -> Option<Missed> {
        let lanes = self.lanes.values_mut().chain(self.rows.values_mut());
        lanes.filter_map(RemoteLane::missed).max().max(reads.take_missed())
    }

    /// Takes in that the lanes `is_due` names, and their icon rows, are laid out now ([RemoteLane::begin_reads]).
    pub(super) fn begin_reads(&mut self, is_due: impl Fn(LaneTrack) -> bool) {
        let lanes = self.lanes.iter_mut().chain(&mut self.rows);
        lanes.filter(|(t, _)| is_due(**t)).for_each(|(_, lane)| lane.begin_reads());
    }

    /// Runs `read`, whose reads are those of lane `track` where it is kept here.
    pub(crate) fn read<R>(of: Option<&Self>, track: LaneTrack, read: impl FnOnce() -> R) -> R {
        match of.and_then(|kept| kept.lanes.get(&track)) {
            Some(lane) => lane.view().read(read),
            None => read(),
        }
    }
}

/// What is kept of a lane over files of another PC, from list to list.
#[derive(Default)]
pub(crate) struct RemoteLane {
    /// What the lane reads for: what it asked for goes with it.
    view: ReadView,
    /// The axis the lane was last asked for on.
    shows: Option<TimeAxis>,
    /// The axis the lane's body lies on, and the stretches of it the body covers; none without a body.
    laid: Option<(TimeAxis, Vec<(f64, f64)>)>,
    /// The body the next layout goes into.
    spare: LaneBody,
    /// [ReadView::answered] when the last layout began, and the worst that its reads lacked.
    answered: u64,
    missed: Option<Missed>,
    /// What of the lane was not open at the last layout, and the runs of it in view.
    waits: WaitsFor,
    front: BTreeSet<RunId>,
    /// The next frame lays the lane out again: its bins are not all built, or its value range is on its way.
    pub(super) is_moving: bool,
}

impl core::fmt::Debug for RemoteLane {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RemoteLane").field("laid", &self.laid).finish_non_exhaustive()
    }
}

/// Whether what was asked for on `from` serves `to` no more: another scale, or a window elsewhere.
pub(crate) fn jumped(from: &TimeAxis, to: &TimeAxis) -> bool {
    let Some(by) = AxisMove::new(from, to) else { return true };
    let mut kept = vec![(0.0, from.len_px())];
    by.covered(&mut kept);
    (by.scale() - 1.0).abs() > 1e-6 || kept.is_empty()
}

impl RemoteLane {
    /// The view the lane's reads are made in, on whichever thread.
    pub(crate) fn view(&self) -> &ReadView {
        &self.view
    }

    /// Takes in that the lane is laid out now: what it lacks is noted anew.
    pub(crate) fn begin_reads(&mut self) {
        self.answered = self.view.answered();
        self.missed = None;
        self.view.take_missed();
    }

    /// Whether something the lane lacked may have come since its last layout began.
    pub(crate) fn is_answered(&self) -> bool {
        self.view.answered() != self.answered
    }

    /// Whether runs that opened give the lane, which lacks something if it `is_away`, more than its last layout found.
    /// `waits` is what of it is not open now.
    pub(crate) fn may_show_opened(&self, waits: &WaitsFor, is_away: bool) -> bool {
        let others = match self.missed {
            Some(missed) => missed == Missed::Opening,
            // it does not say what it waits for
            None => is_away && self.waits.is_none(),
        };
        self.waits != *waits || (others && !waits.is_of_its_run())
    }

    /// Notes what of the lane is not open, and its runs in view, `front`.
    pub(crate) fn wait_for(&mut self, waits: WaitsFor, front: BTreeSet<RunId>) {
        (self.waits, self.front) = (waits, front);
    }

    /// The runs of the lane in view that were not open at its last layout.
    pub(super) fn front(&self) -> &BTreeSet<RunId> {
        &self.front
    }

    /// The worst that the lane's reads lacked since its last layout began.
    pub(crate) fn missed(&mut self) -> Option<Missed> {
        self.missed = self.missed.max(self.view.take_missed());
        self.missed
    }

    /// Whether what the lane asked for last serves `axis` no more.
    pub(super) fn left(&self, axis: &TimeAxis) -> bool {
        self.shows.as_ref().is_some_and(|shown| shown != axis && jumped(shown, axis))
    }

    /// Takes in that the lane is drawn on `axis` now: after a jump or a zoom, what it asked for before is not fetched
    /// ahead of what it asks for next.
    pub(crate) fn turn_to(&mut self, axis: &TimeAxis) {
        if self.shows.as_ref() == Some(axis) {
            return;
        }
        if self.left(axis) {
            self.view.renew();
        }
        self.shows = Some(axis.clone());
    }

    /// Takes `body`, drawn on `axis` before anything of the lane was away, as what this keeps of the lane.
    pub(crate) fn begin(&mut self, axis: &TimeAxis, body: &LaneBody) {
        if self.laid.is_none() && !matches!(body, LaneBody::Empty | LaneBody::Failed(_)) {
            self.laid = Some((axis.clone(), vec![(0.0, axis.len_px())]));
        }
    }

    /// Lays the lane out on `axis` by `lay` and leaves in `body` what is drawn of it. None when it is whole.
    ///
    /// `lay` takes the axis, the room to lay out into and the data its value range is to fit, where another part of the
    /// lane says so. `opened` is why the lane's run could not be opened, where bytes of another PC are why, and `waits`
    /// the stretches of its other runs that are not open. A stretch drawn before stays until its run is open.
    ///
    /// # Errors
    ///
    /// What `lay` failed with, unless the bytes are on another PC.
    pub(crate) fn lay_out(
        &mut self,
        (axis, clock): (&TimeAxis, &Clock),
        body: &mut LaneBody,
        (opened, waits): (Option<Missed>, Waits),
        lay: &mut Lay<'_>,
    ) -> Result<Option<AwayLane>, LaneError> {
        let view = self.view.clone();
        view.read(|| {
            if matches!(body, LaneBody::Heatmap(_)) {
                return match lay(axis, body, None) {
                    Ok(()) => Ok(waits.beside_body(body, axis)),
                    Err(e) => {
                        let why = e.away(opened).ok_or(e)?;
                        Ok(Some(AwayLane {
                            lacking: Lacking { why, stretches: vec![(0.0, axis.len_px())] },
                            covered: Vec::new(),
                            parts: Vec::new(),
                        }))
                    }
                };
            }
            let laid = lay(axis, &mut self.spare, None);
            let why = match laid {
                Ok(()) if !self.shows_more(axis, &waits) => {
                    core::mem::swap(body, &mut self.spare);
                    self.laid = Some((axis.clone(), waits.beside(axis.len_px())));
                    return Ok(waits.beside_body(body, axis));
                }
                Ok(()) => waits.why.unwrap_or(Missed::Opening),
                Err(e) => {
                    if let Some(why) = e.away(opened) {
                        why
                    } else {
                        self.laid = None;
                        return Err(e);
                    }
                }
            };
            self.move_to(axis, body);
            let covered = self.laid.as_ref().map(|(_, c)| c.clone()).unwrap_or_default();
            let mut away = AwayLane {
                lacking: Lacking { why, stretches: Vec::new() },
                covered,
                parts: Vec::new(),
            };
            // a heat map lays itself out in place once its first layout has a body
            if matches!(self.spare, LaneBody::Heatmap(_)) {
                away.lacking.stretches.push((0.0, axis.len_px()));
                return Ok(Some(away));
            }
            let mut fits = match &*body {
                LaneBody::Series(lane) if !away.covered.is_empty() => Some(lane.shown().clone()),
                _ => None,
            };
            let mut left = PARTS_MAX;
            for (from, to) in beside(&away.covered, axis) {
                let part = (left > 0 && !waits.overlap((from, to)) && to - from >= PART_MIN_PX)
                    .then(|| part_axis(axis, clock, (from, to)))
                    .flatten();
                let mut alone = LaneBody::default();
                let read = part.is_some_and(|part| {
                    left -= 1;
                    lay(&part, &mut alone, fits.as_ref()).is_ok()
                });
                if read {
                    if let (None, LaneBody::Series(lane)) = (&fits, &alone) {
                        fits = Some(lane.shown().clone()).filter(|e| e.whole().is_some());
                    }
                    away.parts.push((from, to, alone));
                } else {
                    match away.lacking.stretches.last_mut() {
                        Some(last) if from - last.1 < 0.5 => last.1 = to,
                        _ => away.lacking.stretches.push((from, to)),
                    }
                }
            }
            Ok(Some(away))
        })
    }

    /// Whether what is drawn of the lane shows on `axis` some of the stretches `waits`.
    fn shows_more(&self, axis: &TimeAxis, waits: &Waits) -> bool {
        let Some((from, covered)) = self.laid.as_ref().filter(|_| waits.why.is_some()) else {
            return false;
        };
        let Some(by) = AxisMove::new(from, axis).filter(|by| (1.0 / STRETCH_MAX..=STRETCH_MAX).contains(&by.scale())) else {
            return false;
        };
        let mut covered = covered.clone();
        by.covered(&mut covered);
        covered.into_iter().any(|c| waits.overlap(c))
    }

    /// Moves the lane's `body` from the axis it lies on to `axis`; let go where it shows nothing of it.
    fn move_to(&mut self, axis: &TimeAxis, body: &mut LaneBody) {
        if let Some((from, covered)) = &mut self.laid {
            match AxisMove::new(from, axis) {
                Some(by) if by.is_still() => return,
                Some(by) if (1.0 / STRETCH_MAX..=STRETCH_MAX).contains(&by.scale()) => {
                    by.covered(covered);
                    if !covered.is_empty() {
                        body.move_along(&by);
                        *from = axis.clone();
                        return;
                    }
                }
                _ => {}
            }
        }
        self.laid = None;
        *body = LaneBody::Empty;
    }
}

/// What `body`, laid out whole on `axis`, still lacks by its own word; None for most.
fn partial(body: &LaneBody, axis: &TimeAxis) -> Option<AwayLane> {
    let LaneBody::Heatmap(lane) = body else { return None };
    lane.away.as_ref().map(|lacking| AwayLane {
        lacking: lacking.clone(),
        covered: vec![(0.0, axis.len_px())],
        parts: Vec::new(),
    })
}

/// The stretches of true time of `axis` beside `covered`, each at most a quarter of the axis long, in order.
fn beside(covered: &[(f64, f64)], axis: &TimeAxis) -> Vec<(f64, f64)> {
    let len = axis.len_px();
    let quarter = len / 4.0;
    let mut out = Vec::new();
    let starts = covered.iter().map(|c| c.0).chain([len]);
    let ends = [0.0].into_iter().chain(covered.iter().map(|c| c.1));
    for (gap0, gap1) in ends.zip(starts) {
        for p in axis.pieces() {
            let (mut from, to) = (gap0.max(p.along0), gap1.min(p.along1));
            while to - from > 1e-6 {
                // cut at the quarters, so a pan does not move every stretch
                let cut = (((from + 1e-6) / quarter).floor() + 1.0) * quarter;
                let end = cut.min(to);
                out.push((from, end));
                from = end;
            }
        }
    }
    out
}

/// The axis of the stretch `from` to `to` of `axis` alone, counting `clock` and starting at 0.
fn part_axis(axis: &TimeAxis, clock: &Clock, (from, to): (f64, f64)) -> Option<TimeAxis> {
    let piece = axis.pieces().iter().find(|p| p.along0 <= from && to <= p.along1 + 1e-6)?;
    let start = piece.offset_at(from);
    let window = Window::new(axis.anchor(), start, piece.offset_at(to) - start).ok()?;
    TimeAxis::new(clock, window, Viewport::new(to - from)?, NO_SPANS, IdleMode::TrueTime).ok()
}

impl LaneBody {
    /// Moves what the lane shows as `by` says.
    fn move_along(&mut self, by: &AxisMove<'_>) {
        match self {
            Self::Events(l) => l.move_along(by),
            Self::Series(l) => l.move_along(by),
            Self::Packets(l) => l.move_along(by),
            Self::Icons(l) => l.move_along(by),
            Self::Clips(l) => {
                for (_, shows) in &mut l.clips {
                    if let Shows::Wave(wave) = shows {
                        wave.move_along(by);
                    }
                }
            }
            // a picture lane is tiled each frame on the frame's axis, and a heat map keeps its place by itself
            Self::Pictures(_) | Self::Heatmap(_) | Self::Empty => {}
            Self::Failed(_) => *self = Self::Empty,
        }
    }
}

impl LaneError {
    /// Why the lane lacks bytes of another PC; None for an error that says something of the lane or of its data. A run
    /// that is not open says nothing itself: `opened` is why it could not be opened.
    pub(crate) fn away(&self, opened: Option<Missed>) -> Option<Missed> {
        match self {
            Self::Store(e)
            | Self::Events(EventLaneError::Store(e))
            | Self::Series(SeriesLaneError::Store(e))
            | Self::Heatmap(HeatmapError::Store(e)) => missed(e),
            Self::NotReadable | Self::RunFailed | Self::NoClock => opened,
            _ => None,
        }
    }
}

/// `body` with why it could not be laid out.
pub(super) fn fail(body: &mut LaneBody, e: LaneError) {
    *body = LaneBody::Failed(Arc::new(e));
}

#[cfg(test)]
mod tests {
    use super::*;
    use eventfull_time::{AxisAnchor, FloatSecs, Tick};

    fn clock() -> Clock {
        eventfull_samples::ns_clock().expect("a clock")
    }

    fn axis(clock: &Clock, (start, span): (f64, f64)) -> TimeAxis {
        let anchor = AxisAnchor::new(clock.key(), Tick(0));
        let window = Window::new(anchor, FloatSecs::of(start), FloatSecs::of(span)).unwrap();
        TimeAxis::new(clock, window, Viewport::new(400.0).unwrap(), NO_SPANS, IdleMode::TrueTime).unwrap()
    }

    /// What lies beside the covered stretch is cut at the lane's quarters, in order.
    #[test]
    fn the_rest_is_cut_at_the_quarters() {
        let axis = axis(&clock(), (0.0, 4.0));
        assert_eq!(beside(&[(50.0, 150.0)], &axis), [(0.0, 50.0), (150.0, 200.0), (200.0, 300.0), (300.0, 400.0)]);
        assert_eq!(beside(&[(0.0, 400.0)], &axis), []);
    }

    /// A stretch's own axis shows the same times as the lane's does there.
    #[test]
    fn a_part_shows_the_lanes_times() {
        let clock = clock();
        let axis = axis(&clock, (2.0, 4.0));
        let part = part_axis(&axis, &clock, (100.0, 200.0)).unwrap();
        assert!((part.start().get() - 3.0).abs() < 1e-9);
        assert!((part.s_per_px() - axis.s_per_px()).abs() < 1e-12);
    }

    /// A small pan keeps what was asked for; a zoom and a jump past the window do not.
    #[test]
    fn a_pan_is_no_jump() {
        let clock = clock();
        let shown = axis(&clock, (0.0, 4.0));
        assert!(!jumped(&shown, &axis(&clock, (1.0, 4.0))));
        assert!(jumped(&shown, &axis(&clock, (0.0, 2.0))));
        assert!(jumped(&shown, &axis(&clock, (9.0, 4.0))));
    }
}
