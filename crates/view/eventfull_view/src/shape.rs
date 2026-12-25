//! Selections drawn as shapes over the lanes (TL-207): a rectangle, a lasso or a free stroke, beside the time range.
//!
//! A shape is kept in the timeline's own terms, never in points on the screen, so it survives zoom, a lane moved and a
//! group folded: one [ShapePiece] for each lane it crosses, with the lane's track, a span of time on the view's clock and
//! an extent across the lane (fractions of the lane, or values in a series lane), the outline in the unit square of
//! that span and extent. The widget builds a [Shape] from the pointer's path ([ShapePath::shape]) and lays each piece
//! back over its lane, wherever the lane is now.
//!
//! The [SelectTool] the pointer draws with is the widget's; the time range is a tool of its own, the shape spanning
//! whole lanes, and stays the selection's range ([Selection::range](crate::Selection::range)).

use std::sync::Arc;

use eventfull_core::{AnchorOwned, ClockKey, DrawOn, DrawingOwned, OnOwned, Place, Point, ShapeOwned, TrackId, ValueSpan};
use eventfull_time::{Tick, TickSpan};

/// The most points a drawn path keeps: a lasso or a stroke drawn longer keeps every second point of its path.
pub const PATH_POINTS_MAX: usize = 1024;
/// The most pieces a shape keeps: a stroke that leaves its lanes and comes back more often keeps its first pieces.
pub const PIECES_MAX: usize = 256;

/// What a drag over the lanes draws (TL-207).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SelectTool {
    /// A range of time over the lanes the drag crosses, each lane whole.
    #[default]
    Range,
    /// A rectangle: a span of time over part of a lane or over several lanes.
    Rect,
    /// A closed outline drawn free hand.
    Lasso,
    /// A free line: it selects what it crosses.
    Stroke,
}

impl SelectTool {
    /// Every tool, in the order a tool strip shows them.
    pub const ALL: [Self; 4] = [Self::Range, Self::Rect, Self::Lasso, Self::Stroke];

    /// The widget key ([WIDGET_KEYS](crate::WIDGET_KEYS)) that picks it.
    pub fn key_id(self) -> &'static str {
        match self {
            Self::Range => "select.range",
            Self::Rect => "select.rect",
            Self::Lasso => "select.lasso",
            Self::Stroke => "select.stroke",
        }
    }

    /// Its name in a tool strip or a menu.
    pub fn title(self) -> &'static str {
        match self {
            Self::Range => "Time range",
            Self::Rect => "Rectangle",
            Self::Lasso => "Lasso",
            Self::Stroke => "Free stroke",
        }
    }

    /// The shape it draws; none for the time range, which is the selection's range itself.
    pub fn kind(self) -> Option<ShapeKind> {
        match self {
            Self::Range => None,
            Self::Rect => Some(ShapeKind::Rect),
            Self::Lasso => Some(ShapeKind::Lasso),
            Self::Stroke => Some(ShapeKind::Stroke),
        }
    }
}

/// What a [Shape] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShapeKind {
    /// A rectangle: each piece is its lane's part of it.
    Rect,
    /// A closed outline.
    Lasso,
    /// An open line.
    Stroke,
}

impl ShapeKind {
    /// Whether its outline is closed: it covers what lies inside, not only what it crosses.
    pub fn closed(self) -> bool {
        !matches!(self, Self::Stroke)
    }
}

/// Where a piece lies across its lane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Across {
    /// Fractions of the lane, from its start across (the top of a horizontal lane) to its end: from and to.
    Lane(f64, f64),
    /// Values of a series lane's axis at the piece's start across and at its end: the higher first in a horizontal
    /// lane. A value range survives a change of the lane's range.
    Values(f64, f64),
}

/// A shape's part on one lane: its outline in the unit square of its span and its extent across.
#[derive(Debug, Clone, PartialEq)]
pub struct ShapePiece {
    /// The lane's track.
    pub track: TrackId,
    /// Its span of time on the view's reference clock; never an instant.
    pub span: TickSpan,
    /// Its extent across the lane.
    pub across: Across,
    /// Its outline, x from the span's start (0) to its end (1), y from the extent's start (0) to its end (1).
    pub outline: Arc<[[f64; 2]]>,
}

/// A selection drawn as a shape: its pieces, one for each lane it crosses, or several where a line leaves a lane and
/// comes back.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    kind: ShapeKind,
    pieces: Arc<[ShapePiece]>,
    /// The hull of the pieces' spans.
    span: TickSpan,
}

// a shape's numbers are finite: ShapePath::shape makes none other, and Shape::new refuses them
impl Eq for Shape {}

impl Shape {
    /// A shape of `pieces`; none when it has no piece, or a piece whose numbers are not finite or whose outline has
    /// too few points for its kind (3 closed, 2 open).
    pub fn new(kind: ShapeKind, pieces: Vec<ShapePiece>) -> Option<Self> {
        let least = if kind.closed() { 3 } else { 2 };
        let finite = |p: &ShapePiece| {
            let across = match p.across {
                Across::Lane(a, b) | Across::Values(a, b) => a.is_finite() && b.is_finite(),
            };
            across && p.outline.iter().flatten().all(|v| v.is_finite())
        };
        let span = pieces.iter().map(|p| p.span).reduce(TickSpan::hull)?;
        let fine = pieces.iter().all(|p| finite(p) && p.outline.len() >= least && !p.span.is_instant());
        fine.then(|| Self { kind, pieces: pieces.into(), span })
    }

    /// What it is.
    pub fn kind(&self) -> ShapeKind {
        self.kind
    }

    /// Its pieces.
    pub fn pieces(&self) -> &[ShapePiece] {
        &self.pieces
    }

    /// The tracks of its lanes, sorted, each once.
    pub fn tracks(&self) -> Vec<TrackId> {
        let mut t: Vec<TrackId> = self.pieces.iter().map(|p| p.track).collect();
        t.sort_unstable();
        t.dedup();
        t
    }

    /// The hull of its pieces' spans.
    pub fn span(&self) -> TickSpan {
        self.span
    }

    /// The shape `by` ticks later, or earlier for a negative `by`, its lanes and outline kept; none past the ends of
    /// the clock (TL-295).
    #[must_use]
    pub fn moved(&self, by: i64) -> Option<Self> {
        let pieces: Option<Vec<ShapePiece>> =
            self.pieces.iter().map(|p| Some(ShapePiece { span: shifted(p.span, by)?, ..p.clone() })).collect();
        Self::new(self.kind, pieces?)
    }

    /// The shape with each piece on a series lane given values across: `values(track, (from, to))` gives the values
    /// at those fractions of the lane `track` shows, none on a lane without a value axis, which keeps its fractions.
    #[must_use]
    pub fn with_values(&self, mut values: impl FnMut(TrackId, (f64, f64)) -> Option<(f64, f64)>) -> Self {
        let pieces = self
            .pieces
            .iter()
            .map(|p| {
                let across = match p.across {
                    Across::Lane(a, b) => match values(p.track, (a, b)) {
                        Some((va, vb)) if va.is_finite() && vb.is_finite() => Across::Values(va, vb),
                        _ => p.across,
                    },
                    Across::Values(..) => p.across,
                };
                ShapePiece { across, ..p.clone() }
            })
            .collect();
        Self { kind: self.kind, pieces, span: self.span }
    }

    /// Its outline as drawings on the rows of its lanes, one for each piece anchored to the piece's span on clock
    /// `clock` (the view's reference clock): what a comment on the shape keeps to show where it was drawn (TL-207). A
    /// piece over values names them ([DrawingOwned::values]).
    pub fn drawings(&self, clock: ClockKey) -> Vec<(AnchorOwned, DrawingOwned)> {
        self.pieces
            .iter()
            .map(|p| {
                let anchor = AnchorOwned {
                    clock,
                    place: Place::Span(p.span),
                    on: OnOwned::Track(p.track),
                    run: None,
                };
                // a piece's y runs across its extent: on the row, the lane's fractions it covers, else its values
                let (y0, y1, values) = match p.across {
                    Across::Lane(a, b) => (a, b, None),
                    Across::Values(top, bottom) => (0.0, 1.0, Some(ValueSpan { top, bottom })),
                };
                let point = |q: &[f64; 2]| Point::at(q[0], y0 + q[1] * (y1 - y0));
                let shape = match self.kind {
                    ShapeKind::Rect => {
                        let (lo, hi) = bounds(&p.outline);
                        ShapeOwned::Rect { a: point(&lo), b: point(&hi) }
                    }
                    ShapeKind::Lasso => ShapeOwned::Lasso(p.outline.iter().map(point).collect()),
                    ShapeKind::Stroke => ShapeOwned::Stroke(p.outline.iter().map(point).collect()),
                };
                (anchor, DrawingOwned { on: DrawOn::Row, shape, colour: None, width: 1, values })
            })
            .collect()
    }
}

/// `span` moved `by` ticks, its length kept; none past the ends of the clock.
pub fn shifted(span: TickSpan, by: i64) -> Option<TickSpan> {
    TickSpan::new(Tick(span.start().0.checked_add(by)?), Tick(span.end().0.checked_add(by)?))
}

/// The corners of the box around `points`, the least first.
fn bounds(points: &[[f64; 2]]) -> ([f64; 2], [f64; 2]) {
    points.iter().fold(([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]), |([lx, ly], [hx, hy]), &[x, y]| {
        ([lx.min(x), ly.min(y)], [hx.max(x), hy.max(y)])
    })
}

/// A lane a shape may cross while it is drawn: its track and its extent across, in the points the path counts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Band {
    /// The lane's track.
    pub track: TrackId,
    /// Its body across, from and to.
    pub across: (f64, f64),
}

/// The pointer's path while a shape is drawn: ticks along, points across the lanes' content (scrolling added), so a
/// pan or a scroll during the drag keeps what was drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapePath {
    kind: ShapeKind,
    origin: Tick,
    /// Ticks from `origin` and points across, as bits: f64 has no `Eq`.
    points: Vec<(i64, u64)>,
}

impl ShapePath {
    /// A path of a `kind` shape starting at `at`, `across` points across the lanes' content.
    pub fn new(kind: ShapeKind, at: Tick, across: f64) -> Self {
        Self { kind, origin: at, points: vec![(0, across.to_bits())] }
    }

    /// What it draws.
    pub fn kind(&self) -> ShapeKind {
        self.kind
    }

    /// The path's points: ticks and points across.
    pub fn points(&self) -> impl Iterator<Item = (Tick, f64)> + '_ {
        self.points.iter().map(|&(d, a)| (Tick(self.origin.0.saturating_add(d)), f64::from_bits(a)))
    }

    /// Goes on to `at`, `across`: a rectangle's second corner moves there, a lasso or a stroke adds the point; past
    /// [PATH_POINTS_MAX], every second point is let go.
    pub fn to(&mut self, at: Tick, across: f64) {
        let p = (at.0.saturating_sub(self.origin.0), across.to_bits());
        if self.points.last() == Some(&p) || !across.is_finite() {
            return;
        }
        if self.kind == ShapeKind::Rect {
            self.points.truncate(1);
        }
        self.points.push(p);
        if self.points.len() > PATH_POINTS_MAX {
            let mut k = 0;
            self.points.retain(|_| {
                k += 1;
                k % 2 == 1
            });
            // the point just pushed stays the path's last
            if self.points.last() != Some(&p) {
                self.points.push(p);
            }
        }
    }

    /// The path in the plane: ticks from the origin and points across.
    #[expect(clippy::cast_precision_loss, reason = "ticks of one drag, far below 2^53 apart")]
    fn plane(&self) -> Vec<[f64; 2]> {
        let pts: Vec<[f64; 2]> = self.points.iter().map(|&(d, a)| [d as f64, f64::from_bits(a)]).collect();
        match (self.kind, pts.as_slice()) {
            (ShapeKind::Rect, [a, .., b]) => vec![[a[0], a[1]], [b[0], a[1]], [b[0], b[1]], [a[0], b[1]]],
            _ => pts,
        }
    }

    /// The shape it draws over `bands`, each lane's part a piece, at most [PIECES_MAX]; none while it covers no lane yet.
    pub fn shape(&self, bands: impl IntoIterator<Item = Band>) -> Option<Shape> {
        let plane = self.plane();
        let mut pieces = Vec::new();
        for band in bands {
            let (b0, b1) = (band.across.0.min(band.across.1), band.across.0.max(band.across.1));
            if b1 - b0 <= 0.0 {
                continue;
            }
            let parts = if self.kind.closed() {
                vec![clip_polygon(&plane, b0, b1)]
            } else {
                clip_polyline(&plane, b0, b1)
            };
            for part in parts {
                if let Some(p) = self.piece(band.track, &part, (b0, b1))
                    && pieces.len() < PIECES_MAX
                {
                    pieces.push(p);
                }
            }
        }
        Shape::new(self.kind, pieces)
    }

    /// The piece of the plane's points `part`, clipped to the band from `b0` to `b1` across, on `track`.
    #[expect(clippy::cast_possible_truncation, reason = "ticks of the drag, rounded")]
    fn piece(&self, track: TrackId, part: &[[f64; 2]], (b0, b1): (f64, f64)) -> Option<ShapePiece> {
        let least = if self.kind.closed() { 3 } else { 2 };
        if part.len() < least {
            return None;
        }
        let (mut x0, mut x1, mut y0, mut y1) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        for p in part {
            x0 = x0.min(p[0]);
            x1 = x1.max(p[0]);
            y0 = y0.min(p[1]);
            y1 = y1.max(p[1]);
        }
        // a closed piece without area, a sliver along the band's edge, is no piece
        if self.kind.closed() && (y1 - y0 <= f64::EPSILON || x1 - x0 <= f64::EPSILON) {
            return None;
        }
        let start = Tick(self.origin.0.saturating_add(x0.floor() as i64));
        let end = Tick(self.origin.0.saturating_add(x1.ceil() as i64).max(start.0.saturating_add(1)));
        let span = TickSpan::new(start, end)?;
        #[expect(clippy::cast_precision_loss, reason = "a fraction of the span")]
        let (sx0, len) = ((start.0 - self.origin.0) as f64, (end.0 - start.0) as f64);
        let unit = |v: f64, a: f64, b: f64| if b - a > 0.0 { ((v - a) / (b - a)).clamp(0.0, 1.0) } else { 0.5 };
        let outline: Vec<[f64; 2]> = part.iter().map(|p| [unit(p[0], sx0, sx0 + len), unit(p[1], y0, y1)]).collect();
        let lane = b1 - b0;
        Some(ShapePiece {
            track,
            span,
            across: Across::Lane((y0 - b0) / lane, (y1 - b0) / lane),
            outline: outline.into(),
        })
    }
}

/// `poly` clipped to the band from `b0` to `b1` across (Sutherland and Hodgman, against the band's two edges).
fn clip_polygon(poly: &[[f64; 2]], b0: f64, b1: f64) -> Vec<[f64; 2]> {
    let below = clip_edge(poly, |p| p[1] >= b0, b0);
    clip_edge(&below, |p| p[1] <= b1, b1)
}

/// `poly` clipped to the side of the line across at `y` that `inside` keeps.
fn clip_edge(poly: &[[f64; 2]], inside: impl Fn(&[f64; 2]) -> bool, y: f64) -> Vec<[f64; 2]> {
    let mut out = Vec::with_capacity(poly.len() + 2);
    let Some(mut prev) = poly.last().copied() else {
        return out;
    };
    for &p in poly {
        match (inside(&prev), inside(&p)) {
            (true, true) => out.push(p),
            (true, false) => out.push(cross_at(prev, p, y)),
            (false, true) => {
                out.push(cross_at(prev, p, y));
                out.push(p);
            }
            (false, false) => {}
        }
        prev = p;
    }
    out
}

/// Where the segment from `a` to `b` crosses the line across at `y`.
fn cross_at(a: [f64; 2], b: [f64; 2], y: f64) -> [f64; 2] {
    let t = if b[1] == a[1] { 0.0 } else { (y - a[1]) / (b[1] - a[1]) };
    [a[0] + t * (b[0] - a[0]), y]
}

/// The runs of `line` inside the band from `b0` to `b1` across: a line that leaves the band and comes back is two.
fn clip_polyline(line: &[[f64; 2]], b0: f64, b1: f64) -> Vec<Vec<[f64; 2]>> {
    let mut runs: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut run: Vec<[f64; 2]> = Vec::new();
    for (&a, &b) in line.iter().zip(line.iter().skip(1)) {
        match clip_segment_across(a, b, b0, b1) {
            Some((p, q)) => {
                if run.last() != Some(&p) {
                    if !run.is_empty() {
                        runs.push(core::mem::take(&mut run));
                    }
                    run.push(p);
                }
                run.push(q);
            }
            None => {
                if !run.is_empty() {
                    runs.push(core::mem::take(&mut run));
                }
            }
        }
    }
    if !run.is_empty() {
        runs.push(run);
    }
    runs
}

/// The part of the segment from `a` to `b` between `b0` and `b1` across; none when it misses the band.
fn clip_segment_across(a: [f64; 2], b: [f64; 2], b0: f64, b1: f64) -> Option<([f64; 2], [f64; 2])> {
    let dy = b[1] - a[1];
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    if dy == 0.0 {
        if a[1] < b0 || a[1] > b1 {
            return None;
        }
    } else {
        let (ta, tb) = ((b0 - a[1]) / dy, (b1 - a[1]) / dy);
        t0 = t0.max(ta.min(tb));
        t1 = t1.min(ta.max(tb));
        if t0 > t1 {
            return None;
        }
    }
    let at = |t: f64| [a[0] + t * (b[0] - a[0]), a[1] + t * dy];
    Some((at(t0), at(t1)))
}

/// The parts of the outline `points` inside the rectangle from `r0` to `r1`: the one a closed outline covers, or a run
/// for each time an open one is inside. Empty where it lies outside.
pub fn clip_to_rect(points: &[[f64; 2]], closed: bool, r0: [f64; 2], r1: [f64; 2]) -> Vec<Vec<[f64; 2]>> {
    let ([x0, y0], [x1, y1]) = ([r0[0].min(r1[0]), r0[1].min(r1[1])], [r0[0].max(r1[0]), r0[1].max(r1[1])]);
    // the band clip counts across: the other side is clipped with the two turned round
    let turned = |line: &[[f64; 2]]| -> Vec<[f64; 2]> { line.iter().map(|&[x, y]| [y, x]).collect() };
    if closed {
        let part = turned(&clip_polygon(&turned(&clip_polygon(points, y0, y1)), x0, x1));
        return if part.is_empty() { Vec::new() } else { vec![part] };
    }
    clip_polyline(points, y0, y1)
        .iter()
        .flat_map(|run| clip_polyline(&turned(run), x0, x1))
        .map(|run| turned(&run))
        .collect()
}

/// Whether the outline `points` meets the rectangle from `r0` to `r1`: a closed outline covering any of it, an open one
/// crossing it. The widget asks it of each mark's box, in points on the screen.
pub fn meets_rect(points: &[[f64; 2]], closed: bool, r0: [f64; 2], r1: [f64; 2]) -> bool {
    let (lo, hi) = ([r0[0].min(r1[0]), r0[1].min(r1[1])], [r0[0].max(r1[0]), r0[1].max(r1[1])]);
    let inside = |p: &[f64; 2]| p[0] >= lo[0] && p[0] <= hi[0] && p[1] >= lo[1] && p[1] <= hi[1];
    if points.iter().any(inside) {
        return true;
    }
    let edges = points.iter().copied().zip(points.iter().copied().skip(1));
    let closing = closed.then(|| points.last().copied().zip(points.first().copied())).flatten();
    if edges.chain(closing).any(|(a, b)| segment_meets_box(a, b, lo, hi)) {
        return true;
    }
    closed && contains(points, [f64::midpoint(lo[0], hi[0]), f64::midpoint(lo[1], hi[1])])
}

/// Whether the closed outline `points` holds `p` (even and odd crossings).
pub fn contains(points: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut inside = false;
    let Some(mut prev) = points.last().copied() else {
        return false;
    };
    for &q in points {
        if (q[1] > p[1]) != (prev[1] > p[1]) && p[0] < (prev[0] - q[0]) * (p[1] - q[1]) / (prev[1] - q[1]) + q[0] {
            inside = !inside;
        }
        prev = q;
    }
    inside
}

/// Whether the segment from `a` to `b` meets the box from `lo` to `hi` (Liang and Barsky).
fn segment_meets_box(a: [f64; 2], b: [f64; 2], lo: [f64; 2], hi: [f64; 2]) -> bool {
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for ((a, b), (lo, hi)) in a.into_iter().zip(b).zip(lo.into_iter().zip(hi)) {
        let d = b - a;
        if d == 0.0 {
            if a < lo || a > hi {
                return false;
            }
            continue;
        }
        let (ta, tb) = ((lo - a) / d, (hi - a) / d);
        t0 = t0.max(ta.min(tb));
        t1 = t1.min(ta.max(tb));
        if t0 > t1 {
            return false;
        }
    }
    true
}
