//! What the ruler marks under its spine: the spine's data and selection, the selection's extent and edges, and
//! numbered markers.

use exact_units::format::FIGURE_SPACE;

use super::{
    Clock, FloatSecs, Instant, LabelFit, Landmark, LandmarkKind, NBSP, Orientation, RULER_LEN_PX_MAX, Rounding, RulerInput, Sel, Slots,
    Spans, SpineKind, SpineRun, THIN_SPACE, TimeAxis, gallop, in_window, wrap,
};

/// The spine's data stretches, at least a point long, those closer than a point merged, and the selection over them.
/// Stretches that end within a point of the spine drawn so far are passed over: the spine is exact to a point.
pub(super) fn spine(axis: &TimeAxis, clock: &Clock, data: &Spans, sel: Option<Sel>, out: &mut Vec<SpineRun>) {
    let spans = in_window(axis, clock, data);
    let mut i = 0;
    while let Some(d) = spans.get(i) {
        i += 1;
        let (Some(a), Some(b)) = (axis.offset_of(clock, d.start()), axis.offset_of(clock, d.end())) else {
            continue;
        };
        for p in axis.pieces() {
            let (a, b) = (FloatSecs::of(a.get().max(p.t0.get())), FloatSecs::of(b.get().min(p.t1.get())));
            if b.get() < a.get() || p.along(a) >= RULER_LEN_PX_MAX {
                continue;
            }
            let (xa, xb) = (p.along(a), p.along(b));
            let xb = xb.max(xa + 1.0);
            match out.last_mut() {
                Some(last) if xa - last.along1 < 1.0 => last.along1 = last.along1.max(xb),
                _ => out.push(SpineRun { along0: xa, along1: xb, kind: SpineKind::Data }),
            }
        }
        if let Some(last) = out.last()
            && let Some(t) = axis.anchor().tick_at(clock, axis.offset_at(last.along1 + 1.0), Rounding::Floor)
        {
            i = gallop(spans, i, |s| s.end() <= t);
        }
    }
    if let Some(s) = sel {
        out.push(SpineRun { along0: s.along0, along1: s.along1, kind: SpineKind::Selection });
    }
}

/// What landmarks are placed in: the fit, the axis' length and the room across a vertical ruler.
pub(super) struct Lm<'a> {
    pub(super) fit: &'a LabelFit<'a>,
    pub(super) len: f64,
    pub(super) room_v: f64,
}

/// The selection's extent inside it, with its rate when that fits too (on a second line vertically), keeping
/// `pad` points spare; false when neither fits.
pub(super) fn span_landmark(lm: &Lm, s: Sel, pad: f64, taken: &mut Slots, out: &mut Vec<Landmark>) -> bool {
    let Some((short, rate)) = extent(s) else {
        return false;
    };
    let vertical = lm.fit.orientation == Orientation::Vertical;
    // vertically the extent breaks where it is too wide across, never between a number and its unit
    let short = match (vertical, short.rsplit_once(' ')) {
        (true, Some((num, unit))) => {
            let fits = |l: &str| (lm.fit.width)(l, true) <= lm.room_v;
            wrap(&format!("{num}{NBSP}{unit}"), &fits, false).replace(NBSP, " ")
        }
        _ => short,
    };
    let long = rate.map(|r| {
        if vertical {
            format!("{short}\n{r}")
        } else {
            format!("{short} · {r}")
        }
    });
    for text in long.into_iter().chain([short]) {
        let w = lm.fit.size(&text, true);
        if w + pad >= s.along1 - s.along0 || !lm.fit.fits_across(&text, true, lm.room_v) {
            continue;
        }
        // the middle, else as near either end as the room taken allows
        let (lo, hi) = (s.along0 + pad / 2.0 + w / 2.0, s.along1 - pad / 2.0 - w / 2.0);
        if let Some(c) = [f64::midpoint(s.along0, s.along1), lo, hi]
            .into_iter()
            .find(|c| taken.free(c - w / 2.0, c + w / 2.0))
        {
            taken.take(c - w / 2.0, c + w / 2.0);
            out.push(Landmark { along: c, at: c, text, kind: LandmarkKind::Span, alpha: 1.0 });
            return true;
        }
    }
    false
}

/// The selection's extent, to three decimals under an hour, and rate texts. Their unit and decimals stay while an end is dragged; the
/// spaces that keep their width are left out, as the text stands midway between two ends that move.
fn extent(s: Sel) -> Option<(String, Option<String>)> {
    let units = s.units?;
    let mut held = s.held;
    let bare = |t: String| t.trim_matches([FIGURE_SPACE, THIN_SPACE]).to_owned();
    let rate = held.rate(units, s.per_s).map(|r| bare(r.to_string()));
    Some((format!("Δ {}", bare(held.short(units, s.per_s).to_string())), rate))
}

/// Points a pushed-aside marker label may move from its tick, in steps of this many points each way.
const MARKER_STEP_PX: f64 = 6.0;
/// Steps a marker label may move each way.
const MARKER_STEPS: usize = 6;
/// Points between a selection edge and its offset label.
const EDGE_GAP_PX: f64 = 5.0;

/// The instrument style's selection landmarks: its extent inside it (with its rate when it fits), its edges' offsets
/// just outside.
pub(super) fn selection_landmarks(lm: &Lm, s: Sel, off: &dyn Fn(Instant) -> Option<String>, taken: &mut Slots, out: &mut Vec<Landmark>) {
    let placed = span_landmark(lm, s, 10.0, taken, out);
    let (Some(left), Some(right)) = (off(s.start), off(s.end)) else {
        return;
    };
    // too narrow for the extent: it follows the right edge's offset
    let right = match (placed, extent(s)) {
        (false, Some((short, _))) => format!("{right}  {short}"),
        _ => right,
    };
    let fit = lm.fit;
    let wl = fit.size(&left, false);
    let (a, b) = (s.along0 - EDGE_GAP_PX - wl, s.along0 - EDGE_GAP_PX);
    if a >= 1.0 && taken.free(a, b) && fit.fits_across(&left, false, lm.room_v) {
        taken.take(a, b);
        out.push(Landmark {
            along: f64::midpoint(a, b),
            at: s.along0,
            text: left,
            kind: LandmarkKind::Edge,
            alpha: 1.0,
        });
    }
    let wr = fit.size(&right, false);
    let (a, b) = (s.along1 + EDGE_GAP_PX, s.along1 + EDGE_GAP_PX + wr);
    if b <= lm.len - 1.0 && taken.free(a, b) && fit.fits_across(&right, false, lm.room_v) {
        taken.take(a, b);
        out.push(Landmark {
            along: f64::midpoint(a, b),
            at: s.along1,
            text: right,
            kind: LandmarkKind::Edge,
            alpha: 1.0,
        });
    }
}

/// Markers on their tick or pushed aside, "M1 −59.4 ms"; where that is too wide across, "M1"; else none.
pub(super) fn marker_landmarks(
    lm: &Lm,
    axis: &TimeAxis,
    input: &RulerInput,
    off: &dyn Fn(Instant) -> Option<String>,
    taken: &mut Slots,
    out: &mut Vec<Landmark>,
) {
    let g = axis.grid();
    for &(t, num) in input.markers {
        let Some(x) = axis.offset_of(input.clock, t).and_then(|s| axis.along_at(s)) else {
            continue;
        };
        let short = format!("M{num}");
        let long = off(g.tick(t)).map(|o| format!("{short} {o}"));
        let Some(text) = long.into_iter().chain([short]).find(|t| lm.fit.fits_across(t, false, lm.room_v)) else {
            continue;
        };
        let w = lm.fit.size(&text, false);
        let spot = (0..MARKER_STEPS)
            .flat_map(|k| [1.0, -1.0].map(|dir| x + dir * k as f64 * MARKER_STEP_PX))
            .find(|c| c - w / 2.0 >= 1.0 && c + w / 2.0 <= lm.len - 1.0 && taken.free(c - w / 2.0, c + w / 2.0));
        if let Some(c) = spot {
            taken.take(c - w / 2.0, c + w / 2.0);
            out.push(Landmark { along: c, at: x, text, kind: LandmarkKind::Marker, alpha: 1.0 });
        }
    }
}
