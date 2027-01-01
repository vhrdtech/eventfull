//! The event lane's texts (E3, frame 2), with time across or down.
//!
//! An [EventLane]'s labels and the count of a dropped stretch are drawn over the lane's glyphs, which the
//! [surface](crate::surface) provider draws on the GPU. A label the lane's edge cuts comes back as a [Cut], for
//! [crate::cut::show].
//!
//! The layout answers along the axis and across the lane; [Frame] turns both into screen points by [Orientation].
//! Text never turns.

use egui::{Align2, Color32, Painter, Rect};
use eventfull_view::events::{EventLane, Label, LabelKind, Mark, Severity};
use eventfull_view::filter::{Shading, Verdict};
use eventfull_view::tape::TapeEnds;
use eventfull_view::{DroppedMark, Orientation};

use crate::cut::Cut;
use crate::frame::{Frame, PixelGrid};
use crate::head::scale::{self, ScaleMark, ScaleMarkKind};
use crate::surface::Spotlight;
use crate::tape::Hold;
use crate::theme::Theme;

/// Between a label line's text and the next line, in points.
const LINE_GAP_PX: f32 = 3.0;
/// Opacity of the backing under a count inside a group.
const BACKING_ALPHA: f32 = 0.85;
/// The backing reaches this far past its text, in points.
const BACKING_PAD_PX: f32 = 2.0;

/// The height of a label line, for the layout's `line_px`.
pub fn line_px(theme: &Theme) -> f64 {
    f64::from(theme.sizes.text_label_px + LINE_GAP_PX)
}

/// The width of a label in the theme's label font, for the layout's `width`.
pub fn label_width<'a>(painter: &'a Painter, theme: &'a Theme) -> impl Fn(&str) -> f64 + 'a {
    move |text: &str| f64::from(painter.layout_no_wrap(text.to_owned(), theme.label_font(), Color32::PLACEHOLDER).size().x)
}

/// Paints `lane`'s texts over `body`: its labels, its holes' words (TL-230) and the count of its dropped stretch.
///
/// The body's length along the axis and thickness across are the layout's; the texts go over the glyphs the surface
/// provider drew. With a `focus`, the labels of the marks outside it are dimmed ([crate::surface::dimmed]).
pub fn paint_texts(painter: &Painter, at: (Rect, Orientation), theme: &Theme, lane: &EventLane, focus: Option<Spotlight>) -> Vec<Cut> {
    paint_texts_filtered(painter, at, theme, lane, (focus, None))
}

/// [paint_texts] for a lane behind a filter: its labels dimmed as `filter` says (TL-387).
pub fn paint_texts_filtered(
    painter: &Painter,
    at: (Rect, Orientation),
    theme: &Theme,
    lane: &EventLane,
    (focus, filter): (Option<Spotlight>, Option<&Shading>),
) -> Vec<Cut> {
    paint_texts_in(painter, at, theme, lane, (focus, None, filter))
}

/// What dims a lane's labels and what cuts them: the item lit, the project's torn ends (TL-311), the lane's filter
/// (TL-387).
pub(crate) type LabelsBy<'a> = (Option<Spotlight>, Option<&'a TapeEnds>, Option<&'a Shading>);

/// [paint_texts] with the labels held inside the project's torn ends, and dimmed as the lane's filter says.
pub(crate) fn paint_texts_in(
    painter: &Painter,
    (body, o): (Rect, Orientation),
    theme: &Theme,
    lane: &EventLane,
    (focus, ends, filter): LabelsBy<'_>,
) -> Vec<Cut> {
    let painter = painter.with_clip_rect(body.intersect(painter.clip_rect()));
    let f = Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
    let taken = label_rects((body, o), lane);
    crate::holes::paint_words(&painter, &f, theme, (&lane.holes, lane.dropped.as_ref()), &taken);
    if let Some(d) = &lane.dropped {
        dropped_text(&painter, &f, theme, d, (0.0, f.thick()));
    }
    labels(&painter, &f, theme, lane, (focus, ends, filter))
}

/// The names of `lane`'s rows in the scale of its head `head`, whose thickness across is the lane's (TL-199).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RowScale {
    /// The names cut or shortened, for [crate::cut::show].
    pub cuts: Vec<Cut>,
    /// Where the folded row says how many it holds: what a click opens the fold on.
    pub fold: Option<Rect>,
}

/// Paints the keys of `lane`'s rows in the scale of its head `head`, each at its row's middle; a folded row says how
/// many rows it holds, its whole text the tooltip.
pub fn paint_row_scale(painter: &Painter, (head, o): (Rect, Orientation), theme: &Theme, lane: &EventLane) -> RowScale {
    let texts: Vec<String> = lane
        .rows
        .iter()
        .map(|r| {
            if r.folded() {
                format!("+{} ›", r.rows.end - r.rows.start)
            } else {
                lane.head(r).to_owned()
            }
        })
        .collect();
    let marks = lane.rows.iter().zip(&texts).map(|(r, text)| ScaleMark {
        across: f64::midpoint(r.across.0, r.across.1) as f32,
        text,
        kind: ScaleMarkKind::Row {
            px: (r.across.1 - r.across.0) as f32,
            ink: if r.folded() { theme.colors.ink } else { theme.colors.ink3 },
        },
    });
    let mut out = RowScale::default();
    for t in scale::paint(painter, (head, o), theme, marks) {
        let Some(row) = lane.rows.get(t.mark) else { continue };
        if row.folded() {
            out.fold = Some(t.cut.rect);
        }
        let full = lane.head(row);
        if t.cut.shown != full {
            out.cuts.push(Cut { full: full.to_owned(), ..t.cut });
        }
    }
    out
}

/// Where the labels of `lane` lie over `body`.
pub(crate) fn label_rects((body, o): (Rect, Orientation), lane: &EventLane) -> impl Iterator<Item = Rect> + Clone + '_ {
    let f = Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
    lane.labels.iter().map(move |l| f.rect(l.along0, l.along1, l.across0 as f32, l.across1 as f32))
}

/// Paints the labels of `lane`; the cuts where the lane's edge or one of the tape's `ends` cuts one.
fn labels(painter: &Painter, f: &Frame, theme: &Theme, lane: &EventLane, (focus, ends, filter): LabelsBy<'_>) -> Vec<Cut> {
    lane.labels
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            let verdict = filter.map_or(Verdict::Match, |f| f.label(i));
            let dim = focus.filter(|_| crate::surface::dimmed(focus, &l.ordinals)).map_or(0.0, Spotlight::dim_alpha);
            let text = lane.text(l);
            match ends.map_or(Hold::Whole, |e| crate::tape::hold(painter, theme, (l, text), (f.o, e))) {
                Hold::Whole => label(painter, f, theme, (l, dim, verdict), text),
                Hold::Moved(l) => label(painter, f, theme, (&l, dim, verdict), text),
                Hold::Short(l, shown) => {
                    label(painter, f, theme, (&l, dim, verdict), &shown);
                    let rect = f.rect(l.along0, l.along1, l.across0 as f32, l.across1 as f32);
                    Some(Cut { rect, shown, full: text.to_owned() })
                }
                Hold::Out => None,
            }
        })
        .collect()
}

/// The number of items a run kept in memory dropped, named over their stretch `band` across where the text fits, on
/// the stripe colour; never drawn as empty or as zero. The stretch's glyph is the surface provider's.
pub(crate) fn dropped_text(painter: &Painter, f: &Frame, theme: &Theme, d: &DroppedMark, band: (f32, f32)) {
    let r = f.rect(d.along.0, dropped_solid_end(d), band.0, band.1);
    let text = format!("{} dropped", d.items);
    let galley = painter.layout_no_wrap(text, theme.tick_font(), theme.colors.ink3);
    let room = match f.o {
        Orientation::Horizontal => r.width(),
        Orientation::Vertical => r.height(),
    };
    if galley.size().x + 2.0 * DROPPED_TEXT_INSET_PX <= room && galley.size().y <= r.height().min(r.width()) {
        let at = r.center() - galley.size() / 2.0;
        painter.rect_filled(Rect::from_min_size(at, galley.size()), egui::CornerRadius::ZERO, theme.colors.stripe);
        painter.galley(at, galley, theme.colors.ink3);
    }
}

/// Where a dropped stretch's solid part ends along the axis: its open end fades out over the last
/// [DROPPED_OPEN_END_PX], as the last item dropped may run past it.
pub fn dropped_solid_end(d: &DroppedMark) -> f64 {
    (d.along.1 - f64::from(DROPPED_OPEN_END_PX)).max(d.along.0)
}

/// The length over which a dropped stretch's open end fades out, in points.
pub const DROPPED_OPEN_END_PX: f32 = 8.0;

/// Room kept on each side of a dropped stretch's text, in points.
const DROPPED_TEXT_INSET_PX: f32 = 4.0;

/// Where along the axis the chevron of `m` sits: the middle of the whole glyph, so a pan never moves it against the
/// group, held to the part of the glyph the lane shows.
pub fn over_at(m: &Mark) -> f64 {
    f64::midpoint(m.reach.0, m.reach.1).clamp(m.along0, m.along1)
}

/// Paints `l`, its opacity less by `dim`; the cut where the lane's edge cuts it.
fn label(painter: &Painter, f: &Frame, theme: &Theme, (l, dim, verdict): (&Label, f32, Verdict), text: &str) -> Option<Cut> {
    let c = &theme.colors;
    let fade = 1.0 - dim;
    let colour = match (l.severity, l.kind, l.inside) {
        (Severity::Error, LabelKind::Item, true) => c.on_accent,
        (Severity::Error, ..) => c.error,
        (_, LabelKind::Count, _) | (_, LabelKind::Item, true) => c.ink,
        (_, LabelKind::Item, false) => c.ink2,
    };
    let colour = theme.text_by_verdict(colour, verdict).gamma_multiply(fade);
    let r = f.rect(l.along0, l.along1, l.across0 as f32, l.across1 as f32);
    // a count over its bars, and an error's label over the glyphs it passes, read on a backing
    let over = (l.inside && l.kind == LabelKind::Count) || (l.severity == Severity::Error && !l.inside);
    if l.backed || over {
        painter.rect_filled(r.expand(BACKING_PAD_PX), theme.sizes.corner_px, c.bg.gamma_multiply(BACKING_ALPHA * fade));
    }
    // drawn from its anchor, cut by its box where the lane's edge cuts it
    let whole = f.rect(l.reach.0, l.reach.1, l.across0 as f32, l.across1 as f32);
    let p = painter.with_clip_rect(r.expand(BACKING_PAD_PX).intersect(painter.clip_rect()));
    p.text(whole.left_center(), Align2::LEFT_CENTER, text, theme.label_font(), colour);
    (l.reach.0 < l.along0 || l.reach.1 > l.along1).then(|| Cut { rect: r, shown: text.to_owned(), full: text.to_owned() })
}

#[cfg(test)]
mod tests {
    use eventfull_time::Tick;
    use eventfull_view::events::{Glyph, Mark, Severity};

    use super::over_at;

    fn mark(reach: (f64, f64), len: f64) -> Mark {
        Mark {
            along0: reach.0.clamp(0.0, len),
            along1: reach.1.clamp(0.0, len),
            reach,
            start: Tick(0),
            end: Tick(1),
            ordinals: 0..20_000,
            count: 20_000,
            flags: 0,
            flags_known: true,
            unread: 0,
            unknown: false,
            severity: Severity::Normal,
            category: None,
            glyph: Glyph::Span,
            band: (5.0, 55.0),
            row: 0,
        }
    }

    /// A group the lane's edge cuts keeps its chevron at the middle of the whole group while a pan moves it, and the
    /// chevron stays on the part the lane shows.
    #[test]
    fn the_chevron_moves_with_its_group() {
        for d in 0..40 {
            let shift = f64::from(d) * 0.5;
            let m = mark((-30.0 - shift, 90.0 - shift), 400.0);
            assert_eq!(over_at(&m), 30.0 - shift, "{m:?}");
        }
        let gone = mark((-200.0, 20.0), 400.0);
        assert_eq!(over_at(&gone), 0.0, "held to the lane: {gone:?}");
    }
}
