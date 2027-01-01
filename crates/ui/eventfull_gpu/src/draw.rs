//! The batch's shapes as the timeline draws them: rects, lines and hatches placed on pixels as egui's tessellator
//! places its shapes, so a lane looks as it did drawn with egui's painter.

use egui::{Color32, Pos2, Rect, Stroke};
use eventfull_timeline::frame::Frame;
use eventfull_timeline::holes::Lean;
use eventfull_view::Orientation;
use ve_gpu::{Axis, Batch, Dash, Hatch, LineStyle, RectStyle};

/// A dash of a dashed line and the gap after it, in points.
pub(crate) const DASH_PX: f32 = 3.0;
pub(crate) const DASH_GAP_PX: f32 = 3.0;
/// The spacing of a hatch's lines, in points.
const HATCH_STEP_PX: f32 = 4.0;

/// The screen axis time runs along.
pub(crate) fn axis(o: Orientation) -> Axis {
    match o {
        Orientation::Horizontal => Axis::X,
        Orientation::Vertical => Axis::Y,
    }
}

/// A rect with corners of `radius`, its fill and an inner stroke, as egui's `tessellate_rect` draws it: a stroke
/// that leaves no room inside fills the rect with the stroke's colour, and a filled rect at most 2 points thin is a
/// line through its middle.
pub(crate) fn rect(b: &mut Batch, r: Rect, radius: f32, mut fill: Color32, mut stroke: Stroke) {
    if stroke.width > 0.0 && r.size().min_elem() <= 2.0 * stroke.width + 0.5 {
        (fill, stroke) = (stroke.color, Stroke::NONE);
    }
    if stroke.is_empty() {
        if r.width() <= 2.0 {
            return line(b, [r.center_top(), r.center_bottom()], Stroke::new(r.width(), fill));
        }
        if r.height() <= 2.0 {
            return line(b, [r.left_center(), r.right_center()], Stroke::new(r.height(), fill));
        }
    }
    b.rect(r, &RectStyle { fill, stroke, corner_radius: radius, snap: true });
}

/// A filled rect with corners of `radius`.
pub(crate) fn fill(b: &mut Batch, r: Rect, radius: f32, colour: Color32) {
    rect(b, r, radius, colour, Stroke::NONE);
}

/// A solid line segment.
pub(crate) fn line(b: &mut Batch, points: [Pos2; 2], stroke: Stroke) {
    b.segment(points, &LineStyle::solid(stroke));
}

/// The length in pixels under which an axis-aligned segment may round to nothing: [line] takes a quarter pixel off each
/// end, then rounds both to pixel centres.
const SHORT_PX: f32 = 1.5;

/// A solid segment of a line through several points, at `ppp` pixels a point: as [line], but a short one along an axis
/// still reaches both its ends, so a line of small steps has no holes.
pub(crate) fn link(b: &mut Batch, [mut p, mut q]: [Pos2; 2], stroke: Stroke, ppp: f32) {
    let is_level = p.y == q.y;
    if !(is_level || p.x == q.x) || p.distance(q) * ppp >= SHORT_PX {
        return line(b, [p, q], stroke);
    }
    let width_px = stroke.width * ppp;
    let is_odd = width_px <= 1.0 || width_px.round() % 2.0 == 1.0;
    // across, on the pixels a longer segment beside it takes
    let sharp = |v: f32| {
        if is_odd {
            ((v * ppp).floor() + 0.5) / ppp
        } else {
            (v * ppp).round() / ppp
        }
    };
    if is_level {
        (p.y, q.y) = (sharp(p.y), sharp(q.y));
    } else {
        (p.x, q.x) = (sharp(p.x), sharp(q.x));
    }
    b.segment([p, q], &LineStyle { snap: false, ..LineStyle::solid(stroke) });
}

/// A dashed line segment, its dashes from `points[0]`.
pub(crate) fn dashed(b: &mut Batch, points: [Pos2; 2], stroke: Stroke) {
    b.segment(points, &LineStyle::dashed(stroke, Dash { length: DASH_PX, gap: DASH_GAP_PX }));
}

/// Which way a hatch's lines lean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slant {
    /// Up to the right: a hatched group's own glyph.
    Rising,
    /// Down to the right: unknown, unread or past the read bound, so it crosses a hatched group's lines.
    Falling,
}

impl Slant {
    /// Those of a hole's hatch that leans `lean`.
    fn of(lean: Lean) -> &'static [Self] {
        match lean {
            Lean::Rising => &[Self::Rising],
            Lean::Falling => &[Self::Falling],
            Lean::Crossed => &[Self::Rising, Self::Falling],
        }
    }

    /// How much `y` adds to `x` along a line's normal: lines are where `x + k y` is constant.
    fn k(self) -> f32 {
        match self {
            Self::Rising => 1.0,
            Self::Falling => -1.0,
        }
    }
}

/// A hatch's line spacing in pixels at `ppp` pixels a point.
fn hatch_step(ppp: f32) -> f32 {
    (HATCH_STEP_PX * ppp).round().max(1.0)
}

/// Where a hatch over the glyph reaching `reach` along and `band` across takes its phase: the whole glyph's corner at
/// the foot of its start (the bottom left on screen), moved along by whole periods of the hatch to within one period
/// of the window's start, so a glyph far outside the window keeps exact points.
pub(crate) fn hatch_anchor(f: &Frame, reach: (f64, f64), band: (f32, f32), ppp: f32) -> Pos2 {
    anchor_every(f, (reach, band), hatch_step(ppp) / ppp)
}

/// [hatch_anchor] of a hatch whose lines are `step_px` points apart.
fn anchor_every(f: &Frame, (reach, band): ((f64, f64), (f32, f32)), step_px: f32) -> Pos2 {
    let period = f64::from(step_px);
    match f.o {
        Orientation::Horizontal => f.pt(reach.0.rem_euclid(period), band.1),
        Orientation::Vertical => f.pt(reach.1.rem_euclid(period), band.0),
    }
}

/// Lines at 45 degrees every [HATCH_STEP_PX] across `shown`, in phase with `anchor`: bands of whole pixels a pixel
/// wide for each point, so every renderer covers the same pixels, and a hatch moves with its glyph whatever part of
/// it is shown.
pub(crate) fn hatch(b: &mut Batch, shown: Rect, anchor: Pos2, slant: Slant, colour: Color32, ppp: f32) {
    b.hatch(shown, &lines(anchor, slant, (hatch_step(ppp) / ppp, colour), ppp));
}

/// The lines of [hatch], `period` points apart.
fn lines(anchor: Pos2, slant: Slant, (period, colour): (f32, Color32), ppp: f32) -> Hatch {
    let stroke = Stroke::new(ppp.round().max(1.0) / ppp, colour);
    Hatch { stroke, period, slant: slant.k(), anchor }
}

/// The hatch of a hole over `reach` along and `band` across, leaning `lean`: as [hatch], one that leans both ways with each
/// way's lines twice as far apart, so that it covers no more of the hole's fill than the others.
pub(crate) fn hole_hatch(b: &mut Batch, f: &Frame, at: ((f64, f64), (f32, f32)), (lean, colour): (Lean, Color32), ppp: f32) {
    let (reach, band) = at;
    let slants = Slant::of(lean);
    let period = hatch_step(ppp) / ppp * slants.len() as f32;
    for slant in slants {
        let lines = lines(anchor_every(f, at, period), *slant, (period, colour), ppp);
        b.hatch(f.rect(reach.0, reach.1, band.0, band.1), &lines);
    }
}

#[cfg(test)]
mod tests {
    use egui::{Rect, pos2};
    use eventfull_timeline::frame::Frame;
    use eventfull_view::Orientation;

    use super::hatch_anchor;

    /// A pan of whole hatch periods leaves a glyph's hatch anchor where it was; a pan of a point moves it by a point,
    /// in both orientations, so the hatch moves with the glyph.
    #[test]
    fn a_hatch_anchor_moves_with_its_glyph() {
        let band = (4.0, 30.0);
        for o in [Orientation::Horizontal, Orientation::Vertical] {
            let f = Frame {
                rect: Rect::from_min_max(pos2(20.0, 10.0), pos2(420.0, 410.0)),
                o,
                k: 1.0,
                pixels: eventfull_timeline::frame::PixelGrid::POINTS,
            };
            for ppp in [1.0f32, 2.0] {
                let at = |d: f64| hatch_anchor(&f, (-30.0 + d, 50.0 + d), band, ppp);
                assert_eq!(at(0.0), at(4.0), "{o:?} at {ppp}: a whole period");
                let step = at(1.0) - at(0.0);
                assert!(step.length() == 1.0 || step.length() == 3.0, "{o:?} at {ppp}: {step:?}");
            }
        }
    }
}
