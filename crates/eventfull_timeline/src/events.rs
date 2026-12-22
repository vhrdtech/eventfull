//! The event lane's texts (E3, frame 2), with time across or down.
//!
//! An [EventLane]'s labels and the count of a dropped stretch are drawn over the lane's glyphs, which the
//! [surface](crate::surface) provider draws on the GPU. A label the lane's edge cuts comes back as a [Cut], for
//! [crate::cut::show].
//!
//! The layout answers along the axis and across the lane; [Frame] turns both into screen points by [Orientation].
//! Text never turns.

use egui::{Align2, Color32, Painter, Rect};
use eventfull_view::events::{EventLane, Focus, Label, LabelKind, Mark, RowMark, Severity};
use eventfull_view::tape::TapeEnds;
use eventfull_view::{DroppedMark, Orientation};

use crate::cut::Cut;
use crate::frame::{Frame, PixelGrid};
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

/// Paints `lane`'s texts over `body`: its labels, its holes' words (TL-230), the count of its dropped stretch and its
/// rows' heads (TL-199).
///
/// The body's length along the axis and thickness across are the layout's; the texts go over the glyphs the surface
/// provider drew. With a `focus`, the labels of the marks outside it are dimmed ([crate::surface::dimmed]).
pub fn paint_texts(painter: &Painter, at: (Rect, Orientation), theme: &Theme, lane: &EventLane, focus: Option<Focus>) -> Vec<Cut> {
    paint_texts_in(painter, at, theme, lane, (focus, None))
}

/// [paint_texts] with the labels held inside the project's torn `ends` (TL-311).
pub(crate) fn paint_texts_in(
    painter: &Painter,
    (body, o): (Rect, Orientation),
    theme: &Theme,
    lane: &EventLane,
    (focus, ends): (Option<Focus>, Option<&TapeEnds>),
) -> Vec<Cut> {
    let painter = painter.with_clip_rect(body.intersect(painter.clip_rect()));
    let f = Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
    crate::holes::paint_words(&painter, &f, theme, &lane.holes, lane.dropped.as_ref());
    if let Some(d) = &lane.dropped {
        dropped_text(&painter, &f, theme, d, (0.0, f.thick()));
    }
    let heads: Vec<Head> = lane.rows.iter().filter_map(|r| place_head(&painter, &f, theme, (lane, r))).collect();
    let mut cuts = labels(&painter, &f, theme, (lane, &heads), (focus, ends));
    cuts.extend(paint_heads(&painter, theme, heads));
    cuts
}

/// Room between a row's head and the lane's start and its row's edges, in points.
const HEAD_PAD_PX: f32 = 2.0;

/// Paints the heads of a lane's rows at its start, each on a backing within its row: a key, or what a folded row
/// holds. The cuts where a row is too short or thin for its head.
fn paint_heads(painter: &Painter, theme: &Theme, heads: Vec<Head>) -> Vec<Cut> {
    let mut cuts = Vec::new();
    for head in heads {
        painter.rect_filled(head.rect.expand(1.0), theme.sizes.corner_px, theme.colors.bg.gamma_multiply(BACKING_ALPHA));
        let text = head.galley.text().to_owned();
        painter
            .with_clip_rect(head.rect.intersect(painter.clip_rect()))
            .galley(head.rect.min, head.galley, head.colour);
        if head.cut {
            cuts.push(Cut { rect: head.rect, shown: text.clone(), full: text });
        }
    }
    cuts
}

/// Where the head of `lane`'s folded row lies in `body`, its lane's body drawn with time along `o` (TL-199): what a
/// click opens the fold on. None for a lane without a folded row.
pub(crate) fn fold_head(painter: &Painter, (body, o): (Rect, Orientation), theme: &Theme, lane: &EventLane) -> Option<Rect> {
    let f = Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
    let r = lane.rows.iter().find(|r| r.folded())?;
    place_head(painter, &f, theme, (lane, r)).map(|h| h.rect)
}

/// A row's head laid out: its text, where it goes, its colour, and whether the row cuts it.
struct Head {
    galley: std::sync::Arc<egui::Galley>,
    rect: Rect,
    colour: egui::Color32,
    cut: bool,
}

/// The head of `row`, a row of `lane`, at the lane's start; None for a row without one. With time down it wraps
/// within its column, as a head with time across stays on one line.
fn place_head(painter: &Painter, f: &Frame, theme: &Theme, (lane, row): (&EventLane, &RowMark)) -> Option<Head> {
    let c = &theme.colors;
    let text = lane.head(row);
    if text.is_empty() {
        return None;
    }
    let colour = if row.folded() { c.ink } else { c.ink2 };
    let (c0, c1) = (row.across.0 as f32 + HEAD_PAD_PX, row.across.1 as f32 - HEAD_PAD_PX);
    let galley = match f.o {
        Orientation::Horizontal => painter.layout_no_wrap(text.to_owned(), theme.tick_font(), colour),
        Orientation::Vertical => painter.layout(text.to_owned(), theme.tick_font(), colour, (c1 - c0).max(1.0)),
    };
    let (gx, gy) = (galley.size().x, galley.size().y);
    let (along, across) = match f.o {
        Orientation::Horizontal => (gx, ((c0 + c1 - gy) / 2.0, (c0 + c1 + gy) / 2.0)),
        Orientation::Vertical => (gy, (c0, (c0 + gx).min(c1))),
    };
    let a0 = f64::from(HEAD_PAD_PX);
    let a1 = (a0 + f64::from(along)).min(f.len() - a0);
    // too long for the lane, or with time down a word wider than its column
    let cut = a1 < a0 + f64::from(along) - 0.5 || f.o == Orientation::Vertical && gx > c1 - c0 + 0.5;
    Some(Head { galley, rect: f.rect(a0, a1, across.0, across.1), colour, cut })
}

/// Paints the labels of `lane` but those under one of its rows' `heads`, whose item the head's row names or which
/// the fold opens on; the cuts where the lane's edge cuts one.
fn labels(
    painter: &Painter,
    f: &Frame,
    theme: &Theme,
    (lane, heads): (&EventLane, &[Head]),
    (focus, ends): (Option<Focus>, Option<&TapeEnds>),
) -> Vec<Cut> {
    let under = |l: &Label| {
        let r = f.rect(l.along0, l.along1, l.across0 as f32, l.across1 as f32);
        heads.iter().any(|h| h.rect.intersects(r))
    };
    lane.labels
        .iter()
        .filter(|l| !under(l))
        .filter_map(|l| {
            let dim = crate::surface::dimmed(focus, &l.ordinals);
            let text = lane.text(l);
            match ends.map_or(Hold::Whole, |e| crate::tape::hold(painter, theme, (l, text), (f.o, e))) {
                Hold::Whole => label(painter, f, theme, (l, dim), text),
                Hold::Moved(l) => label(painter, f, theme, (&l, dim), text),
                Hold::Short(l, shown) => {
                    label(painter, f, theme, (&l, dim), &shown);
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

/// Paints `l`; the cut where the lane's edge cuts it.
fn label(painter: &Painter, f: &Frame, theme: &Theme, (l, dim): (&Label, bool), text: &str) -> Option<Cut> {
    let c = &theme.colors;
    let fade = if dim { 1.0 - crate::surface::FOCUS_DIM_ALPHA } else { 1.0 };
    let colour = match (l.severity, l.kind, l.inside) {
        (Severity::Error, LabelKind::Item, true) => c.on_accent,
        (Severity::Error, ..) => c.error,
        (_, LabelKind::Count, _) | (_, LabelKind::Item, true) => c.ink,
        (_, LabelKind::Item, false) => c.ink2,
    }
    .gamma_multiply(fade);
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
