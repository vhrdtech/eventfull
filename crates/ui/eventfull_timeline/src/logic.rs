//! The looks and the texts of a signal lane (TL-394): what the surface provider draws its pieces with, and the values of
//! its buses, the words of its gaps and its rows' names with egui's painter.

use egui::{Align2, Color32, Painter, Rect, Ui, vec2};
pub use eventfull_signal::GapCause;
use eventfull_signal_view::{LogicLane, LogicPiece, Look, MARK_MIN_PX, MarkKind, ScopeStrip, StripRun};
use eventfull_view::Orientation;
use eventfull_view::holes::HoleKind;

use crate::frame::{Frame, PixelGrid};
use crate::kept::Kept;
use crate::theme::Theme;

/// Opacity of changes too close to tell apart, as of a series of bits zoomed out.
pub const MIXED_ALPHA: f32 = 0.45;
/// Opacity of a weak level beside a strong one.
pub const WEAK_ALPHA: f32 = 0.4;
/// Opacity of a bus' ground.
pub const BAND_ALPHA: f32 = 0.16;
/// Points between a row's name and the lane's start, and around the name.
const NAME_INSET_PX: f32 = 3.0;
/// Points between the cursor's line and a value beside it.
const CURSOR_TEXT_GAP_PX: f32 = 4.0;
/// Points a folded scope's strip stays off the edges of its row.
const STRIP_INSET_PX: f32 = 4.0;
/// How thick the line under a strip's unknown stretches is, in points.
const STRIP_EDGE_PX: f32 = 3.0;

/// The hole a gap of a signal draws as; None for a stretch that shows nothing.
pub fn hole_of(cause: Option<GapCause>) -> Option<HoleKind> {
    match cause {
        Some(GapCause::NotStarted) => None,
        Some(GapCause::NotRecorded) => Some(HoleKind::Gap),
        Some(GapCause::Damaged) => Some(HoleKind::Damaged),
        Some(GapCause::Dropped) => Some(HoleKind::Evicted),
        _ => Some(HoleKind::Missing),
    }
}

/// The colour of a mark over a row whose signal draws in `own`.
pub fn mark_colour(theme: &Theme, kind: MarkKind, own: Color32) -> Color32 {
    match kind {
        MarkKind::Pulse => own,
        MarkKind::Open => theme.colors.warn,
        MarkKind::Unknown => theme.colors.error,
    }
}

/// How long a character of a bus' value is, in points: what a lane is laid out with.
pub fn char_px(ui: &Ui, theme: &Theme) -> f64 {
    f64::from(ui.ctx().fonts_mut(|f| f.glyph_width(&theme.tick_font(), '0')))
}

/// Paints the texts of `lane` over its body `rect`: each bus' values, the words of its gaps where they fit, and the names
/// of its rows where it has several.
pub fn paint_texts(painter: &Painter, (rect, o): (Rect, Orientation), theme: &Theme, lane: &LogicLane) {
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let f = Frame { rect, o, k: 1.0, pixels: PixelGrid::POINTS };
    for piece in lane.pieces() {
        let Some(row) = lane.rows().get(piece.row) else { continue };
        let area = f.rect(piece.along0, piece.along1, row.across0 as f32, row.across1 as f32);
        match piece.look {
            Look::Gap(cause) => word(&painter, theme, area, cause),
            _ if !piece.value.is_empty() => value(&painter, theme, area, (lane, piece)),
            _ => {}
        }
    }
    if lane.rows().len() > 1 {
        names(&painter, &f, theme, lane);
    }
}

/// Beside the cursor's line, what each row is there, on the side every lane of the timeline keeps.
pub(crate) fn paint_cursor(painter: &Painter, (rect, o): (Rect, Orientation), theme: &Theme, (lane, kept): (&LogicLane, &Kept)) {
    let Some(cursor) = lane.cursor() else { return };
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let f = Frame { rect, o, k: 1.0, pixels: PixelGrid::POINTS };
    let after = crate::series::cursor_after(kept, &f, theme, cursor.along);
    for (i, row) in lane.rows().iter().enumerate() {
        let text = lane.at_cursor(i);
        if text.is_empty() {
            continue;
        }
        let galley = painter.layout_no_wrap(text.to_owned(), theme.tick_font(), theme.colors.ink);
        let gap = f64::from(CURSOR_TEXT_GAP_PX);
        let at = f.pt(
            if after { cursor.along + gap } else { cursor.along - gap },
            f64::midpoint(row.across0, row.across1) as f32,
        );
        let align = match (o, after) {
            (Orientation::Horizontal, true) => Align2::LEFT_CENTER,
            (Orientation::Horizontal, false) => Align2::RIGHT_CENTER,
            (Orientation::Vertical, true) => Align2::CENTER_TOP,
            (Orientation::Vertical, false) => Align2::CENTER_BOTTOM,
        };
        let at = align.anchor_size(at, galley.size());
        painter.rect_filled(at.expand(1.0), theme.sizes.corner_px, theme.colors.bg);
        painter.galley(at.min, galley, theme.colors.ink);
    }
}

/// Paints `strip`, what the signals of a folded scope do, into its group's row `rect`: a faint line where they are
/// known, a block where one changes, and marks where one is unknown or has a gap.
pub(crate) fn paint_strip(painter: &Painter, (rect, o): (Rect, Orientation), theme: &Theme, strip: &ScopeStrip) {
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let f = Frame { rect, o, k: 1.0, pixels: PixelGrid::POINTS };
    let thick = f.thick();
    let colour = crate::series::channel_colour(theme, 0);
    let (near, far) = (STRIP_INSET_PX, thick - STRIP_INSET_PX);
    let middle = thick / 2.0;
    let ends = |run: &StripRun| (run.along0, run.along1.max(run.along0 + MARK_MIN_PX));
    for run in strip.runs() {
        let (from, to) = ends(run);
        if run.is_changed {
            painter.rect_filled(f.rect(from, to, near, far), 0.0, colour.gamma_multiply(MIXED_ALPHA));
        } else {
            painter.rect_filled(f.rect(run.along0, run.along1, middle - 0.5, middle + 0.5), 0.0, colour.gamma_multiply(WEAK_ALPHA));
        }
    }
    // over every change: what is not known is never hidden by what goes on beside it
    for run in strip.runs().iter().filter(|r| r.is_unknown || r.has_gap) {
        let (from, to) = ends(run);
        let edge = if run.is_unknown { theme.colors.error } else { theme.colors.ink4 };
        painter.rect_filled(f.rect(from, to, far - STRIP_EDGE_PX, far), 0.0, edge);
    }
}

/// The value of `piece` in the middle of `area`; on a hatch it stands on the lane's ground.
fn value(painter: &Painter, theme: &Theme, area: Rect, (lane, piece): (&LogicLane, &LogicPiece)) {
    let text = lane.texts().get(piece.value);
    let galley = painter.layout_no_wrap(text.to_owned(), theme.tick_font(), theme.colors.ink);
    if galley.size().x > area.width() {
        return;
    }
    let at = Align2::CENTER_CENTER.anchor_size(area.center(), galley.size());
    if matches!(piece.look, Look::Unknown | Look::WeakUnknown) {
        painter.rect_filled(at.expand2(vec2(1.0, 0.0)).intersect(area), 0.0, theme.colors.bg);
    }
    painter.galley(at.min, galley, theme.colors.ink);
}

/// Why the signal is not known, in the middle of its gap where it fits.
fn word(painter: &Painter, theme: &Theme, area: Rect, cause: Option<GapCause>) {
    let Some(kind) = hole_of(cause) else { return };
    let look = crate::holes::look(&theme.colors, kind);
    let galley = painter.layout_no_wrap(look.word.to_owned(), theme.tick_font(), theme.colors.ink3);
    let at = Align2::CENTER_CENTER.anchor_size(area.center(), galley.size());
    if area.contains_rect(at) {
        let ground = if look.fill == Color32::TRANSPARENT {
            theme.colors.bg
        } else {
            look.fill
        };
        painter.rect_filled(at, 0.0, ground);
        painter.galley(at.min, galley, theme.colors.ink3);
    }
}

/// Each row's name at its start, on the lane's ground; cut to its row with time running down.
fn names(painter: &Painter, f: &Frame, theme: &Theme, lane: &LogicLane) {
    for row in lane.rows() {
        let area = f.rect(0.0, f.len(), row.across0 as f32, row.across1 as f32);
        let name = lane.texts().get(row.name);
        let name = match f.o {
            Orientation::Horizontal => name.to_owned(),
            Orientation::Vertical => crate::cut::fit(painter, name, &theme.tick_font(), area.width()).0,
        };
        let galley = painter.layout_no_wrap(name, theme.tick_font(), theme.colors.ink2);
        let (from, align) = match f.o {
            Orientation::Horizontal => (area.left_center() + vec2(NAME_INSET_PX, 0.0), Align2::LEFT_CENTER),
            Orientation::Vertical => (area.center_top() + vec2(0.0, NAME_INSET_PX), Align2::CENTER_TOP),
        };
        let at = align.anchor_size(from, galley.size());
        painter.rect_filled(at.expand2(vec2(2.0, 0.0)).intersect(area), 0.0, theme.colors.bg);
        painter.galley(at.min, galley, theme.colors.ink2);
    }
}
