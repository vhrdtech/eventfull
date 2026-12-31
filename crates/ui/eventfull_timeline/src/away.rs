//! How a lane draws what is still on another PC (TL-378): a quiet band over each stretch with nothing to draw, named
//! where the word fits.
//!
//! The band is the one a computation still has to fill takes, without its edge: something comes here. A lane drawn whole
//! by an older or a coarser picture has the word alone, at its end.

use egui::{CornerRadius, Painter, Rect, pos2, vec2};
use eventfull_view::Orientation;
use eventfull_view::away::{Lacking, words};
use eventfull_view::events::CoarseMark;

use crate::frame::{Frame, PixelGrid};
use crate::theme::Theme;

/// Room kept around the word, in points.
const WORD_INSET_PX: f32 = 4.0;

/// What a coarse block says of itself: its items are counted, not placed.
const COARSE: &str = "coarse";

/// Draws which blocks of the lane in `body`, time running `o`, are coarse: a quiet band over them with the word where it
/// fits, else at the lane's end. The items under it stay in view.
pub(crate) fn paint_coarse(painter: &Painter, at: (Rect, Orientation), theme: &Theme, coarse: &[CoarseMark]) {
    let mut stretches: Vec<(f64, f64)> = Vec::new();
    for c in coarse {
        match stretches.last_mut() {
            Some(last) if c.along.0 - last.1 < 1.0 => last.1 = last.1.max(c.along.1),
            _ => stretches.push(c.along),
        }
    }
    if !stretches.is_empty() {
        bands(painter, at, theme, (COARSE, &stretches));
    }
}

/// Draws what the lane in `body`, time running `o`, lacks.
pub(crate) fn paint(painter: &Painter, at: (Rect, Orientation), theme: &Theme, lacking: &Lacking) {
    bands(painter, at, theme, (words(lacking.why), &lacking.stretches));
}

/// A band over each of `stretches`, named `word` where that fits, else at the lane's end.
fn bands(painter: &Painter, (body, o): (Rect, Orientation), theme: &Theme, (word, stretches): (&str, &[(f64, f64)])) {
    let f = Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
    let c = &theme.colors;
    let galley = painter.layout_no_wrap(word.to_owned(), theme.tick_font(), c.ink3);
    let size = galley.size();
    let fits = |r: Rect| size.x + 2.0 * WORD_INSET_PX <= r.width() && size.y <= r.height();
    let mut named = false;
    for (from, to) in stretches {
        let r = f.rect(*from, *to, 0.0, f.thick()).intersect(painter.clip_rect());
        if !r.is_positive() {
            continue;
        }
        painter.rect_filled(r, CornerRadius::ZERO, c.wash);
        if fits(r) {
            painter.galley(r.center() - size / 2.0, galley.clone(), c.ink3);
            named = true;
        }
    }
    let shown = body.intersect(painter.clip_rect());
    if !named && fits(shown) {
        let min = pos2(shown.right() - size.x - WORD_INSET_PX, shown.bottom() - size.y);
        painter.rect_filled(Rect::from_min_size(min, size).expand2(vec2(WORD_INSET_PX, 0.0)), CornerRadius::ZERO, c.stripe);
        painter.galley(min, galley, c.ink3);
    }
}
