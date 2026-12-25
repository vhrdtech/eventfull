//! A path of timed points with a hierarchy of boxes over runs of samples: what draws it at any zoom, finds the sample
//! under the pointer, and the samples of a time or a stretch of time.

use std::ops::Range;

use eventfull_time::{Tick, TickSpan};

use super::transform::XyTransform;

/// Samples under one box of the finest level of a path's hierarchy.
pub const LEAF_SAMPLES: usize = 16;
/// The most samples [XyPath::nearest_along] looks through each way from the sample it starts at: a robot standing still
/// for a minute at 1 kHz.
pub const ALONG_SAMPLES_MAX: usize = 60_000;

/// A rectangle of world points, its corners inclusive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    /// The corner of the least x and y.
    pub min: [f64; 2],
    /// The corner of the greatest x and y.
    pub max: [f64; 2],
}

impl Bounds {
    /// The rectangle from `min` to `max`.
    pub fn new(min: [f64; 2], max: [f64; 2]) -> Self {
        Self { min, max }
    }

    /// Its width.
    pub fn width(&self) -> f64 {
        self.max[0] - self.min[0]
    }

    /// Its height.
    pub fn height(&self) -> f64 {
        self.max[1] - self.min[1]
    }

    /// Its centre.
    pub fn center(&self) -> [f64; 2] {
        [f64::midpoint(self.min[0], self.max[0]), f64::midpoint(self.min[1], self.max[1])]
    }

    /// The rectangle holding both.
    pub fn union(self, other: Self) -> Self {
        Self::new(
            [self.min[0].min(other.min[0]), self.min[1].min(other.min[1])],
            [self.max[0].max(other.max[0]), self.max[1].max(other.max[1])],
        )
    }

    /// The rectangle `d` larger on each side.
    pub fn grown(self, d: f64) -> Self {
        Self::new([self.min[0] - d, self.min[1] - d], [self.max[0] + d, self.max[1] + d])
    }
}

/// A box of the hierarchy in f32, as the samples are kept.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Box2 {
    min: [f32; 2],
    max: [f32; 2],
}

impl Box2 {
    const EMPTY: Self = Self { min: [f32::INFINITY; 2], max: [f32::NEG_INFINITY; 2] };

    fn add(&mut self, x: f32, y: f32) {
        self.min = [self.min[0].min(x), self.min[1].min(y)];
        self.max = [self.max[0].max(x), self.max[1].max(y)];
    }

    fn union(self, o: Self) -> Self {
        Self {
            min: [self.min[0].min(o.min[0]), self.min[1].min(o.min[1])],
            max: [self.max[0].max(o.max[0]), self.max[1].max(o.max[1])],
        }
    }

    /// The square of the distance from `p` to the box, 0 inside.
    fn distance_sq(&self, p: [f64; 2]) -> f64 {
        let d = |v: f64, lo: f32, hi: f32| (f64::from(lo) - v).max(v - f64::from(hi)).max(0.0);
        let (dx, dy) = (d(p[0], self.min[0], self.max[0]), d(p[1], self.min[1], self.max[1]));
        dx * dx + dy * dy
    }

    fn meets(&self, b: &Bounds) -> bool {
        f64::from(self.min[0]) <= b.max[0]
            && f64::from(self.max[0]) >= b.min[0]
            && f64::from(self.min[1]) <= b.max[1]
            && f64::from(self.max[1]) >= b.min[1]
    }

    fn contains(&self, x: f32, y: f32) -> bool {
        self.min[0] <= x && x <= self.max[0] && self.min[1] <= y && y <= self.max[1]
    }

    fn within(&self, size: f64) -> bool {
        f64::from(self.max[0] - self.min[0]) <= size && f64::from(self.max[1] - self.min[1]) <= size
    }
}

/// Why a sample was not added to a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XyPathError {
    /// Its tick is not after the last sample's: a path's ticks ascend.
    Order {
        /// The last sample's tick.
        last: Tick,
        /// The sample's tick.
        tick: Tick,
    },
}

impl core::fmt::Display for XyPathError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Order { last, tick } => write!(f, "tick {} does not come after the last sample's {}", tick.0, last.0),
        }
    }
}

impl core::error::Error for XyPathError {}

/// A path of timed world points, with an optional heading per point, cut into pieces where its samples stop.
///
/// A hierarchy of boxes over runs of samples ([LEAF_SAMPLES] at the finest level, then pairs up to one) answers the
/// questions a view asks each frame in time that grows with what is on screen, not with the path's length: the points
/// to draw at a zoom ([Self::trace]) and the sample under the pointer ([Self::nearest], [Self::nearest_along]). The
/// boxes take one byte per sample.
///
/// A path only grows: [Self::push] adds a sample at its end and grows the boxes above it, so a live path takes its new
/// samples in time that grows with them, not with the path.
#[derive(Debug, Clone)]
pub struct XyPath {
    ticks: Vec<i64>,
    x: Vec<f32>,
    y: Vec<f32>,
    heading: Option<Vec<f32>>,
    /// The first sample of each piece, ascending, the first 0.
    starts: Vec<usize>,
    /// The boxes, finest first; the last level holds one box.
    levels: Vec<Vec<Box2>>,
    /// Whether the next sample starts a piece.
    cut: bool,
}

impl XyPath {
    /// An empty path; with `heading`, each sample keeps a heading.
    pub fn new(heading: bool) -> Self {
        Self {
            ticks: Vec::new(),
            x: Vec::new(),
            y: Vec::new(),
            heading: heading.then(Vec::new),
            starts: Vec::new(),
            levels: Vec::new(),
            cut: true,
        }
    }

    /// Adds a sample at `tick`, at world point (`x`, `y`) heading `heading_rad` from +x towards +y. A point that is not
    /// finite adds nothing and cuts the path there; a heading that is not finite, or none, shows none.
    pub fn push(&mut self, tick: Tick, x: f64, y: f64, heading_rad: Option<f64>) -> Result<(), XyPathError> {
        if let Some(&last) = self.ticks.last()
            && tick.0 <= last
        {
            return Err(XyPathError::Order { last: Tick(last), tick });
        }
        let (x, y) = (x as f32, y as f32);
        if !(x.is_finite() && y.is_finite()) {
            self.cut = true;
            return Ok(());
        }
        if self.cut {
            self.starts.push(self.ticks.len());
            self.cut = false;
        }
        self.grow_boxes(self.ticks.len(), x, y);
        self.ticks.push(tick.0);
        self.x.push(x);
        self.y.push(y);
        if let Some(h) = &mut self.heading {
            h.push(heading_rad.map_or(f32::NAN, |r| r as f32));
        }
        Ok(())
    }

    /// Cuts the path: the next sample starts a piece of its own, not joined to the one before.
    pub fn cut(&mut self) {
        self.cut = true;
    }

    /// Grows the boxes above sample `i` to hold point (`x`, `y`): from its leaf up to the first box that holds it
    /// already, as every box above holds it too, then a new top while the top level has two boxes.
    fn grow_boxes(&mut self, i: usize, x: f32, y: f32) {
        if self.levels.is_empty() {
            self.levels.push(Vec::new());
        }
        let mut j = i / LEAF_SAMPLES;
        for level in &mut self.levels {
            if j == level.len() {
                level.push(Box2::EMPTY);
            }
            let b = level.get_mut(j).expect("a box one past its level's last at most: samples come one at a time");
            if b.contains(x, y) {
                return;
            }
            b.add(x, y);
            j /= 2;
        }
        while let Some(top) = self.levels.last().filter(|l| l.len() > 1) {
            let up = top.chunks(2).map(|p| p.iter().copied().fold(Box2::EMPTY, Box2::union)).collect();
            self.levels.push(up);
        }
    }

    /// Its samples.
    pub fn len(&self) -> usize {
        self.ticks.len()
    }

    /// Whether it has no sample.
    pub fn is_empty(&self) -> bool {
        self.ticks.is_empty()
    }

    /// The ticks of its samples, ascending.
    pub fn ticks(&self) -> &[i64] {
        &self.ticks
    }

    /// The tick of sample `i`.
    pub fn tick(&self, i: usize) -> Option<Tick> {
        self.ticks.get(i).map(|t| Tick(*t))
    }

    /// The world point of sample `i`.
    pub fn point(&self, i: usize) -> Option<[f64; 2]> {
        Some([f64::from(*self.x.get(i)?), f64::from(*self.y.get(i)?)])
    }

    /// The heading of sample `i`, from +x towards +y; None without one.
    pub fn heading(&self, i: usize) -> Option<f64> {
        let h = *self.heading.as_ref()?.get(i)?;
        h.is_finite().then_some(f64::from(h))
    }

    /// Whether its samples keep a heading.
    pub fn has_heading(&self) -> bool {
        self.heading.is_some()
    }

    /// The first sample of each piece.
    pub fn pieces(&self) -> &[usize] {
        &self.starts
    }

    /// The ticks from its first sample to one past its last.
    pub fn extent(&self) -> Option<TickSpan> {
        TickSpan::new(Tick(*self.ticks.first()?), Tick(self.ticks.last()?.saturating_add(1)))
    }

    /// The rectangle holding every point.
    pub fn bounds(&self) -> Option<Bounds> {
        let b = self.levels.last()?.first()?;
        let f = |v: [f32; 2]| v.map(f64::from);
        Some(Bounds::new(f(b.min), f(b.max)))
    }

    /// The last sample at or before `t`; None before the first sample and after the last.
    pub fn sample_at(&self, t: Tick) -> Option<usize> {
        if self.ticks.last().is_none_or(|last| t.0 > *last) {
            return None;
        }
        self.ticks.partition_point(|x| *x <= t.0).checked_sub(1)
    }

    /// The samples whose ticks lie in `span`.
    pub fn samples_in(&self, span: TickSpan) -> Range<usize> {
        let a = self.ticks.partition_point(|x| *x < span.start().0);
        let b = self.ticks.partition_point(|x| *x < span.end().0);
        a..b.max(a)
    }

    /// The samples box `j` of level `k` covers.
    fn node(&self, k: usize, j: usize) -> Range<usize> {
        let per = LEAF_SAMPLES << k;
        let a = j.saturating_mul(per).min(self.len());
        a..a.saturating_add(per).min(self.len())
    }

    /// The top box: its level and index.
    fn top(&self) -> Option<(usize, usize)> {
        let k = self.levels.len().checked_sub(1)?;
        (!self.is_empty()).then_some((k, 0))
    }

    fn boxed(&self, k: usize, j: usize) -> Option<&Box2> {
        self.levels.get(k)?.get(j)
    }

    /// The sample nearest world point `p`, no farther than `reach`.
    pub fn nearest(&self, p: [f64; 2], reach: f64) -> Option<usize> {
        let mut best = (reach * reach, None);
        if let Some((k, j)) = self.top() {
            self.nearest_in(k, j, p, &mut best);
        }
        best.1
    }

    fn nearest_in(&self, k: usize, j: usize, p: [f64; 2], best: &mut (f64, Option<usize>)) {
        let Some(b) = self.boxed(k, j) else { return };
        if b.distance_sq(p) > best.0 {
            return;
        }
        if k == 0 {
            for i in self.node(0, j) {
                let d = self.distance_sq(i, p);
                if d <= best.0 {
                    *best = (d, Some(i));
                }
            }
            return;
        }
        let (a, c) = (2 * j, 2 * j + 1);
        let d = |c: usize| self.boxed(k - 1, c).map_or(f64::INFINITY, |b| b.distance_sq(p));
        let (first, second) = if d(a) <= d(c) { (a, c) } else { (c, a) };
        self.nearest_in(k - 1, first, p, best);
        self.nearest_in(k - 1, second, p, best);
    }

    /// The sample nearest world point `p` on the stretch of path within `reach` of it that comes nearest sample `from`
    /// in order: a drag along the path follows it through a crossing instead of jumping to the other branch.
    ///
    /// The stretch is the run of samples within reach around the one nearest `from` in order, looked through at most
    /// [ALONG_SAMPLES_MAX] samples each way.
    pub fn nearest_along(&self, p: [f64; 2], reach: f64, from: usize) -> Option<usize> {
        let reach_sq = reach * reach;
        let mut best = (usize::MAX, None);
        if let Some((k, j)) = self.top() {
            self.along_in(k, j, (p, reach_sq, from), &mut best);
        }
        let start = best.1?;
        let within = |i: &usize| self.distance_sq(*i, p) <= reach_sq;
        let after = (start..self.len()).take(ALONG_SAMPLES_MAX).take_while(within);
        let before = (0..start).rev().take(ALONG_SAMPLES_MAX).take_while(within);
        after.chain(before).min_by(|a, b| self.distance_sq(*a, p).total_cmp(&self.distance_sq(*b, p)))
    }

    fn along_in(&self, k: usize, j: usize, (p, reach_sq, from): ([f64; 2], f64, usize), best: &mut (usize, Option<usize>)) {
        let r = self.node(k, j);
        let gap = |r: &Range<usize>| r.start.saturating_sub(from).max(from.saturating_sub(r.end.saturating_sub(1)));
        if gap(&r) >= best.0 || self.boxed(k, j).is_none_or(|b| b.distance_sq(p) > reach_sq) {
            return;
        }
        if k == 0 {
            for i in r {
                let g = i.abs_diff(from);
                if g < best.0 && self.distance_sq(i, p) <= reach_sq {
                    *best = (g, Some(i));
                }
            }
            return;
        }
        let (a, c) = (2 * j, 2 * j + 1);
        let (first, second) = if gap(&self.node(k - 1, a)) <= gap(&self.node(k - 1, c)) {
            (a, c)
        } else {
            (c, a)
        };
        self.along_in(k - 1, first, (p, reach_sq, from), best);
        self.along_in(k - 1, second, (p, reach_sq, from), best);
    }

    fn distance_sq(&self, i: usize, p: [f64; 2]) -> f64 {
        self.point(i).map_or(f64::INFINITY, |q| (q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2))
    }

    /// The screen points that draw samples `range` in a view `size_px` points large, into `out`; the step it drew at.
    ///
    /// Points drawn lie at least the step apart, and a box of samples smaller than the step on screen, or wholly off
    /// screen, draws as its first and last sample, so the lines into and out of the view stay where they are; only boxes
    /// on screen and larger are opened. Every sample on screen lies within the step times the square root of 2 of the
    /// line drawn, and the points grow with the path's length on screen, not with its samples. A path retracing itself,
    /// lap after lap, is long on screen: past [TraceView::points_max] points the step grows until the trace fits, each
    /// try stopped at that many points, so a frame's cost stays bounded. Pieces stay apart, and each piece's ends and
    /// the range's are drawn exactly.
    pub fn trace(&self, view: &TraceView, range: Range<usize>, out: &mut Trace) -> f64 {
        let mut step = view.step_px.max(TRACE_STEP_MIN_PX);
        for _ in 0..TRACE_TRIES_MAX {
            let Some(drawn) = self.trace_at((view, step, view.points_max.max(2)), range.clone(), out) else {
                return step;
            };
            let share = (drawn.saturating_sub(range.start) + 1) as f64 / range.len().max(1) as f64;
            let whole = out.len() as f64 / share.clamp(1e-6, 1.0);
            step *= (whole / view.points_max.max(1) as f64 * TRACE_STEP_SPARE).max(2.0);
        }
        self.trace_at((view, step, usize::MAX), range, out);
        step
    }

    /// Extends `out`, a trace of samples `range.start..from` drawn in `view` at its step by [Self::trace] or this, to
    /// samples `range`, tracing only those from `from` on; false when it would pass [TraceView::points_max] points,
    /// `out` then partly extended: trace it again whole.
    ///
    /// A path grown since its last frame draws its new samples in time that grows with them, not with the path. The
    /// sample `from - 1` stays drawn as the end it was, so the line may keep one point more than a whole trace would.
    pub fn trace_on(&self, view: &TraceView, from: usize, range: Range<usize>, out: &mut Trace) -> bool {
        let Some((k, j)) = self.top() else { return out.is_empty() };
        if out.samples.last().is_none_or(|last| last + 1 != from) {
            return false;
        }
        let step = view.step_px.max(TRACE_STEP_MIN_PX);
        let world = step / view.transform.px_per_unit();
        let cap = view.points_max.max(2);
        let mut t = Tracing {
            path: self,
            transform: view.transform,
            visible: view.transform.visible(view.size_px).grown(world),
            world,
            step_sq: step * step,
            range: from..range.end,
            last: from.checked_sub(1),
            cap,
            visited: 0,
            out,
        };
        t.node(k, j);
        t.out.points.len() < cap
    }

    /// One try of [Self::trace] at `step` points, stopped at `cap` points: None when it drew all, else the last sample
    /// it drew.
    fn trace_at(&self, (view, step, cap): (&TraceView, f64, usize), range: Range<usize>, out: &mut Trace) -> Option<usize> {
        out.clear();
        let (k, j) = self.top()?;
        let world = step / view.transform.px_per_unit();
        let mut t = Tracing {
            path: self,
            transform: view.transform,
            visible: view.transform.visible(view.size_px).grown(world),
            world,
            step_sq: step * step,
            range,
            last: None,
            cap,
            visited: 0,
            out,
        };
        t.node(k, j);
        let stopped = t.out.points.len() >= cap;
        stopped.then_some(t.last).flatten()
    }

    /// Whether samples `range` draw within [TraceView::points_max] points at the view's own step: then `out` holds
    /// them, else a part of them.
    pub fn trace_fits(&self, view: &TraceView, range: Range<usize>, out: &mut Trace) -> bool {
        let step = view.step_px.max(TRACE_STEP_MIN_PX);
        self.trace_at((view, step, view.points_max.max(2)), range, out).is_none()
    }

    /// Traces the strokes from sample `range.start` to `range.end - 1` into `out`, whatever their number, those that
    /// reach within `margin_px` of the view drawn as they are: the samples it looked at.
    pub(super) fn trace_strokes(&self, (view, margin_px): (&TraceView, f64), range: Range<usize>, out: &mut Trace) -> usize {
        out.clear();
        let Some((k, j)) = self.top() else { return 0 };
        let step = view.step_px.max(TRACE_STEP_MIN_PX);
        let world = step / view.transform.px_per_unit();
        let margin = margin_px / view.transform.px_per_unit();
        let mut t = Tracing {
            path: self,
            transform: view.transform,
            visible: view.transform.visible(view.size_px).grown(world + margin),
            world,
            step_sq: step * step,
            range,
            last: None,
            cap: usize::MAX,
            visited: 0,
            out,
        };
        t.node(k, j);
        t.visited
    }

    /// The world point of the last sample when no stroke comes to it: a piece just begun.
    pub fn lone_end(&self) -> Option<[f64; 2]> {
        let last = self.len().checked_sub(1)?;
        self.point(last).filter(|_| self.starts_piece(last))
    }

    /// Whether sample `i` is a piece of its own; the last sample counts as one while none follows it.
    pub(super) fn is_alone(&self, i: usize) -> bool {
        self.starts_piece(i) && (i + 1 == self.len() || self.starts_piece(i + 1))
    }

    /// The first piece start after sample `a`.
    fn next_start(&self, a: usize) -> Option<usize> {
        self.starts.get(self.starts.partition_point(|s| *s <= a)).copied()
    }

    /// Whether sample `i` starts a piece.
    fn starts_piece(&self, i: usize) -> bool {
        self.starts.binary_search(&i).is_ok()
    }
}

/// The finest step a trace draws at, points.
pub const TRACE_STEP_MIN_PX: f64 = 0.25;
/// Tries a trace makes at growing steps before it draws at the last one whatever it costs.
const TRACE_TRIES_MAX: usize = 4;
/// How much finer than the estimate a retry's step is not: a step grown a little past it fits at the next try.
const TRACE_STEP_SPARE: f64 = 1.2;

/// Where a path is drawn: the transform, the view's size in points, and how far apart its points are drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TraceView {
    /// World to screen.
    pub transform: XyTransform,
    /// The view's width and height in points.
    pub size_px: [f64; 2],
    /// The least distance between points drawn, in points, at least [TRACE_STEP_MIN_PX]: how far a line drawn may stray
    /// from the path.
    pub step_px: f64,
    /// The most points a trace draws before it tries a coarser step.
    pub points_max: usize,
}

/// Screen points that draw a path, a polyline per piece; kept from frame to frame, so a frame allocates nothing once
/// its lists have grown.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Trace {
    /// The points, from the view's centre, x to the right and y down.
    points: Vec<[f32; 2]>,
    /// Where each polyline starts in [Self::points].
    starts: Vec<usize>,
    /// The sample of each point.
    samples: Vec<usize>,
}

impl Trace {
    /// Empties it, keeping its room.
    pub fn clear(&mut self) {
        self.points.clear();
        self.starts.clear();
        self.samples.clear();
    }

    /// All its points.
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// Whether it holds no point.
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// The sample each point draws, in order.
    pub fn samples(&self) -> &[usize] {
        &self.samples
    }

    /// Its points, those of a polyline after another's.
    pub(super) fn points(&self) -> &[[f32; 2]] {
        &self.points
    }

    /// Where each polyline starts in [Self::points].
    pub(super) fn starts(&self) -> &[usize] {
        &self.starts
    }

    /// The polylines, in order.
    pub fn polylines(&self) -> impl Iterator<Item = &[[f32; 2]]> + '_ {
        let ends = self.starts.iter().skip(1).copied().chain(core::iter::once(self.points.len()));
        self.starts.iter().zip(ends).filter_map(|(&a, b)| self.points.get(a..b))
    }
}

/// One try of [XyPath::trace].
struct Tracing<'a> {
    path: &'a XyPath,
    transform: XyTransform,
    /// The world the view shows, grown by the step.
    visible: Bounds,
    /// The step in world units.
    world: f64,
    /// The step in points, squared.
    step_sq: f64,
    range: Range<usize>,
    /// The last sample drawn.
    last: Option<usize>,
    /// The points this try draws before it stops.
    cap: usize,
    /// The samples looked at.
    visited: usize,
    out: &'a mut Trace,
}

impl Tracing<'_> {
    fn node(&mut self, k: usize, j: usize) {
        if self.out.points.len() >= self.cap {
            return;
        }
        let r = self.path.node(k, j);
        let (a, b) = (r.start.max(self.range.start), r.end.min(self.range.end));
        let Some(bx) = self.path.boxed(k, j).copied() else { return };
        if a >= b {
            return;
        }
        let whole = a == r.start && b == r.end;
        let cut = self.path.next_start(a).is_some_and(|s| s < b);
        if whole && !cut && (!bx.meets(&self.visible) || bx.within(self.world)) {
            self.emit(a);
            self.emit(b - 1);
            return;
        }
        if k == 0 {
            for i in a..b {
                self.emit(i);
            }
            return;
        }
        self.node(k - 1, 2 * j);
        self.node(k - 1, 2 * j + 1);
    }

    fn emit(&mut self, i: usize) {
        self.visited += 1;
        if self.last == Some(i) {
            return;
        }
        let Some(p) = self.path.point(i) else { return };
        let s = self.transform.to_screen(p);
        let s = [s[0] as f32, s[1] as f32];
        // a box with a piece's start inside is opened: a start only ever comes as the next sample drawn
        let starts = self.out.points.is_empty() || self.path.starts_piece(i);
        let ends = i + 1 == self.range.end || self.path.starts_piece(i + 1);
        let near = self.out.points.last().is_some_and(|q| {
            let (dx, dy) = (f64::from(s[0] - q[0]), f64::from(s[1] - q[1]));
            dx * dx + dy * dy < self.step_sq
        });
        if near && !starts && !ends {
            return;
        }
        if starts {
            self.out.starts.push(self.out.points.len());
        }
        self.out.points.push(s);
        self.out.samples.push(i);
        self.last = Some(i);
    }
}
