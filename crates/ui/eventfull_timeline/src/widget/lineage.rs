//! A derived lane shows its source (TL-240): while the pointer rests on a lane head's i button, a line runs from it to
//! the head of each track it derives from, an arrow at the source, and from each lane derived from it, its arrow at the
//! lane hovered. The heads at both ends light up as a hover link does (`ve_basics::hover_link`'s look). A lane scrolled
//! away ends its line at the edge of the lanes' heads, its name there.
//!
//! A span relation, a track derived from ranges of its source, draws in [Colors::span_link](crate::theme::Colors)
//! instead of the accent; hovering the derived lane's i button also dims the source's lane outside those ranges.
//!
//! The relations are the runs' recorded inputs, read again when the project or the catalogue moves, and those the host
//! names ([Timeline::name_sources]).

use std::sync::Arc;

use egui::epaint::CubicBezierShape;
use egui::{Align2, Color32, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2, pos2, vec2};
use eventfull_core::{ClockSpan, RunId, TrackId};
use eventfull_store::{LaneTrack, Store, Tracks};
use eventfull_view::arrange::{Arrangement, Hit, Slot};
use eventfull_view::lineage::{End, Lineage, Link, Role};
use eventfull_view::{Orientation, TimeAxis, ViewState};

use super::Timeline;
use super::lane_id::LaneId;
use crate::lane::routes::Routes;
use crate::theme::Theme;
use crate::window;

/// A link line's width, in points.
const LINE_PX: f32 = 1.5;
/// An arrowhead's length along its line, in points.
const ARROW_PX: f32 = 7.0;
/// How far a line bows into the heads at least, in points.
const BOW_MIN_PX: f32 = 10.0;
/// Of the distance between a line's ends, how far it bows into the heads.
const BOW_SHARE: f32 = 0.3;
/// Of a head's thickness across time's other axis, the furthest a line bows into it.
const BOW_MAX_SHARE: f32 = 0.5;
/// Around a name at the heads' edge, in points.
const LABEL_PAD_PX: f32 = 3.0;

/// A link line drawn last frame (TL-240).
#[derive(Debug, Clone, PartialEq)]
pub struct LinkDrawn {
    /// The lane hovered.
    pub hovered: LaneTrack,
    /// The track at the far end.
    pub other: TrackId,
    /// What it is to the lane hovered.
    pub role: Role,
    /// Where the line starts, on the hovered head.
    pub from: Pos2,
    /// Where it ends: on the far head, or at the edge of the lanes' heads.
    pub to: Pos2,
    /// The far lane's head, lit up; none when it is scrolled away.
    pub head: Option<Rect>,
    /// The far lane's name at the heads' edge and where it went, when it is scrolled away.
    pub label: Option<(String, Rect)>,
    /// The lane hovered derives from ranges of the far one: the line is drawn in the span colour.
    pub span: bool,
    /// The stretches of the far lane's body dimmed outside the ranges read, for a span source shown.
    pub dimmed: Vec<Rect>,
}

/// The relations read and the lines drawn.
#[derive(Debug, Default)]
pub(super) struct Links {
    /// Shared with the reads of the info windows.
    lineage: Arc<Lineage>,
    /// The project's and the catalogue's versions the relations were read at.
    read_at: Option<(u64, u64)>,
    drawn: Vec<LinkDrawn>,
    /// The maps from a span's clock to the view's.
    routes: Routes,
}

impl Links {
    /// Names `sources` as what `derived` derives from, in place of the host's names before (TL-240).
    pub(super) fn name(&mut self, derived: TrackId, sources: Vec<TrackId>) {
        Arc::make_mut(&mut self.lineage).name(derived, sources);
    }

    /// The relations as last read.
    pub(super) fn lineage(&self) -> &Arc<Lineage> {
        &self.lineage
    }

    /// The lines drawn last frame.
    pub(super) fn drawn(&self) -> &[LinkDrawn] {
        &self.drawn
    }

    /// Draws the lines of the head under `pointer` with `painter`, over `a` placed at `origin`, while the pointer is on
    /// that head's i button among `buttons`: the relations read again when `store`'s project or `tracks` moved. A span
    /// source's lane is dimmed outside its ranges, placed by `view` on `axis`.
    pub(super) fn frame(
        &mut self,
        painter: &Painter,
        theme: &Theme,
        (store, tracks): (&Store, &Tracks),
        (origin, a, view, axis): (Pos2, &Arrangement, &ViewState, &TimeAxis),
        pointer: Option<(&Hit, Pos2)>,
        buttons: &[(LaneId, Rect)],
    ) {
        self.drawn.clear();
        let Some((&Hit::Head(slot), pos)) = pointer else { return };
        let track = a.slots.get(slot).and_then(Slot::track);
        if !buttons.iter().any(|(l, r)| l.track().is_some() && l.track() == track && r.contains(pos)) {
            return;
        }
        let at = (store.project().version(), tracks.version());
        if self.read_at != Some(at) {
            Arc::make_mut(&mut self.lineage).reread(store, tracks);
            self.read_at = Some(at);
        }
        if self.lineage.is_empty() {
            return;
        }
        let links = eventfull_view::lineage::links(a, slot, &self.lineage);
        let Some(hovered) = a.slots.get(slot).filter(|_| !links.is_empty()) else {
            return;
        };
        // a head scrolled part way out lights up only where it shows, a line runs only over the heads
        let heads = window::rect(origin, a.heads);
        let pinned = window::rect(origin, a.pinned_head);
        let lines =
            painter.with_clip_rect(painter.clip_rect().intersect(if a.pinned_head.is_empty() { heads } else { heads.union(pinned) }));
        let lit = |s: &Slot, colour: Color32| {
            let clip = painter.clip_rect().intersect(if s.pinned { pinned } else { heads });
            let stroke = Stroke::new(LINE_PX, colour);
            painter
                .with_clip_rect(clip)
                .rect_stroke(window::rect(origin, s.head).shrink(1.0), 3.0, stroke, StrokeKind::Inside);
        };
        lit(hovered, theme.colors.accent);
        let mut edges = (0_usize, 0_usize);
        for link in &links {
            let colour = if link.span { theme.colors.span_link } else { theme.colors.accent };
            let mut d = draw(&lines, colour, (origin, a), link);
            match link.to {
                End::Head { slot, .. } => {
                    let Some(far) = a.slots.get(slot) else { continue };
                    lit(far, colour);
                    if link.span && link.role == Role::Source {
                        let spans = self.lineage.spans(link.hovered.track, link.other);
                        let place = Place { origin, a, view, axis, tracks };
                        d.dimmed = dim(painter, theme, (&place, &mut self.routes), far, spans);
                    }
                }
                End::Before(_) | End::After(_) => {
                    let n = if let End::Before(_) = link.to { &mut edges.0 } else { &mut edges.1 };
                    d.label = Some(label(&lines, (theme, colour), (a.orientation, link.to), (d.to, *n), name(tracks, link.other)));
                    *n += 1;
                }
            }
            self.drawn.push(d);
        }
    }
}

/// Where lanes lie on screen and in time.
struct Place<'a> {
    origin: Pos2,
    a: &'a Arrangement,
    view: &'a ViewState,
    axis: &'a TimeAxis,
    tracks: &'a Tracks,
}

/// Dims the body of `slot` outside `spans`, each mapped onto the view's clock through `routes`; the rects dimmed. A
/// span whose clock has no route to the view's leaves the lane undimmed: where it lies is unknown.
fn dim(painter: &Painter, theme: &Theme, (p, routes): (&Place<'_>, &mut Routes), slot: &Slot, spans: &[(RunId, ClockSpan)]) -> Vec<Rect> {
    let mut kept: Vec<(f64, f64)> = Vec::with_capacity(spans.len());
    let to = p.view.clock().key();
    for (run, s) in spans {
        let Ok(map) = routes.get(p.tracks.clock_graph(), *run, s.clock, to) else {
            return Vec::new();
        };
        let span = match map {
            None => Some(s.span),
            Some(m) => m.image(s.span).hull,
        };
        let Some(span) = span else { continue };
        let along = |t| p.axis.offset_of(p.view.clock(), t).map(|v| p.axis.along_clamped(v));
        if let Some(r) = along(span.start()).zip(along(span.end())) {
            kept.push(r);
        }
    }
    kept.sort_by(|x, y| x.0.total_cmp(&y.0));
    let len = f64::from(p.a.along_len());
    let mut outside = Vec::new();
    let mut from = 0.0_f64;
    for (s0, s1) in kept.into_iter().chain([(len, len)]) {
        if s0 > from {
            outside.push((from, s0));
        }
        from = from.max(s1);
    }
    // a sweep draws each part of the window shifted: a stretch shows where it meets a part
    let shown: Vec<(f64, f64)> = match p.a.sweep {
        None => outside,
        Some(sweep) => sweep
            .parts()
            .into_iter()
            .flat_map(|q| {
                outside
                    .iter()
                    .map(move |&(s0, s1)| ((s0 + q.shift_px).max(q.from_px), (s1 + q.shift_px).min(q.to_px)))
            })
            .filter(|(s0, s1)| s1 > s0)
            .collect(),
    };
    let (lanes, body) = (window::rect(p.origin, p.a.body), window::rect(p.origin, slot.body));
    let out: Vec<Rect> = shown.into_iter().map(|r| stretch(p.a.orientation, (lanes, body), r)).collect();
    let fill = theme.colors.bg.gamma_multiply(1.0 - theme.colors.dim);
    let clipped = painter.with_clip_rect(painter.clip_rect().intersect(body));
    for r in &out {
        clipped.rect_filled(*r, 0.0, fill);
    }
    out
}

/// The stretch of `body` from `s0` to `s1` points along time from the near edge of the lanes' area `lanes`.
#[expect(clippy::cast_possible_truncation, reason = "points along a lane fit an f32")]
fn stretch(o: Orientation, (lanes, body): (Rect, Rect), (s0, s1): (f64, f64)) -> Rect {
    let (s0, s1) = (s0 as f32, s1 as f32);
    match o {
        Orientation::Horizontal => Rect::from_x_y_ranges(lanes.left() + s0..=lanes.left() + s1, body.y_range()),
        Orientation::Vertical => Rect::from_x_y_ranges(body.x_range(), lanes.top() + s0..=lanes.top() + s1),
    }
}

/// Draws `link`'s line and its arrowhead at the source's end.
fn draw(painter: &Painter, colour: Color32, (origin, a): (Pos2, &Arrangement), link: &Link) -> LinkDrawn {
    let o = a.orientation;
    let point = |(x, y): (f32, f32)| origin + vec2(x, y);
    let (from, to) = (point(link.from), point(link.to.at()));
    let into = match o {
        Orientation::Horizontal => Vec2::X,
        Orientation::Vertical => Vec2::Y,
    };
    let thick = match o {
        Orientation::Horizontal => a.heads.width(),
        Orientation::Vertical => a.heads.height(),
    };
    let bow = (from.distance(to) * BOW_SHARE).clamp(BOW_MIN_PX, (thick * BOW_MAX_SHARE).max(BOW_MIN_PX));
    let (c1, c2) = (from + into * bow, to + into * bow);
    let stroke = Stroke::new(LINE_PX, colour);
    painter.add(CubicBezierShape::from_points_stroke([from, c1, c2, to], false, Color32::TRANSPARENT, stroke));
    match link.role {
        Role::Source => arrow(painter, colour, to, c2),
        Role::Derived => arrow(painter, colour, from, c1),
    }
    let head = match link.to {
        End::Head { slot, .. } => a.slots.get(slot).map(|s| window::rect(origin, s.head)),
        End::Before(_) | End::After(_) => None,
    };
    LinkDrawn {
        hovered: link.hovered,
        other: link.other,
        role: link.role,
        from,
        to,
        head,
        label: None,
        span: link.span,
        dimmed: Vec::new(),
    }
}

/// An arrowhead with its tip at `tip`, pointing away from `back`.
fn arrow(painter: &Painter, colour: Color32, tip: Pos2, back: Pos2) {
    let dir = (tip - back).normalized();
    let dir = if dir.is_finite() && dir != Vec2::ZERO { dir } else { Vec2::X };
    let side = dir.rot90() * (ARROW_PX * 0.45);
    let base = tip - dir * ARROW_PX;
    let points = vec![tip, base + side, base - side];
    painter.add(egui::Shape::convex_polygon(points, colour, Stroke::NONE));
}

/// The name of `track` for a line's end: its display, else its id in hex.
fn name(tracks: &Tracks, track: TrackId) -> String {
    tracks.parts(track).next().map_or_else(|| format!("{:016x}", track.0), |f| f.display.clone())
}

/// Paints `text` at `at`, the end of a line at the heads' edge `end`, inside the heads, the `n`th at that edge; where
/// it went.
fn label(
    painter: &Painter,
    (theme, colour): (&Theme, Color32),
    (o, end): (Orientation, End),
    (at, n): (Pos2, usize),
    text: String,
) -> (String, Rect) {
    let font = theme.tick_font();
    let galley = painter.layout_no_wrap(text.clone(), font, theme.colors.ink);
    let size = galley.size() + Vec2::splat(2.0 * LABEL_PAD_PX);
    let step = match o {
        Orientation::Horizontal => vec2(0.0, size.y + 2.0),
        Orientation::Vertical => vec2(size.x + 2.0, 0.0),
    };
    // a nudge off the edge, the stack growing inward
    let (anchor, toward) = match (o, end) {
        (_, End::Before(_)) => (Align2::LEFT_TOP, step),
        (Orientation::Horizontal, _) => (Align2::LEFT_BOTTOM, -step),
        (Orientation::Vertical, _) => (Align2::RIGHT_TOP, -step),
    };
    #[expect(clippy::cast_precision_loss, reason = "a handful of names at one edge")]
    let corner = at + toward * n as f32;
    let rect = anchor.anchor_size(pos2(corner.x, corner.y), size);
    painter.rect(rect, 3.0, theme.colors.raised, Stroke::new(1.0, colour), StrokeKind::Inside);
    painter.galley(rect.min + Vec2::splat(LABEL_PAD_PX), galley, theme.colors.ink);
    (text, rect)
}

impl Timeline {
    /// Names `sources` as the tracks `derived` derives from, beside what its runs recorded, in place of what was named
    /// for it before; none drops the names (TL-240). Hovering either lane's head draws a line between them.
    pub fn name_sources(&mut self, derived: TrackId, sources: Vec<TrackId>) {
        self.links.name(derived, sources);
    }

    /// The lines a hovered head drew last frame to the lanes it derives from and those derived from it (TL-240).
    pub fn lineage_links(&self) -> &[LinkDrawn] {
        self.links.drawn()
    }
}
