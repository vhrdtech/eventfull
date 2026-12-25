//! Which texts of a value scale have room (TL-308): none is drawn over another.

use egui::{Align2, Painter, Pos2};
use eventfull_view::series::{Lane, SeriesLane};

use crate::theme::Theme;

/// Least room between two texts of a scale, in points.
const TEXTS_APART_PX: f32 = 1.0;

/// Whether each tick of lane `l` of `drawn` draws its text, the last tick's first, then in order each clear of
/// those drawn: on a linear scale both bounds before zero. `place` gives a tick's text its point and
/// alignment from its place across. A tick without a text has none to draw.
pub(crate) fn texts_with_room(
    painter: &Painter,
    theme: &Theme,
    (drawn, l): (&SeriesLane, &Lane),
    place: impl Fn(f32) -> (Pos2, Align2),
) -> Vec<bool> {
    let ticks = drawn.ticks_of(l);
    let mut shown = vec![false; ticks.len()];
    let mut taken = Vec::with_capacity(ticks.len());
    let last = ticks.len().saturating_sub(1);
    for k in std::iter::once(last).chain(0..last) {
        let (Some(t), Some(shows)) = (ticks.get(k), shown.get_mut(k)) else {
            continue;
        };
        let text = drawn.text(t.text);
        if text.is_empty() {
            continue;
        }
        let (at, align) = place(t.across as f32);
        let size = painter.layout_no_wrap(text.to_owned(), theme.tick_font(), theme.colors.ink3).size();
        let r = align.anchor_size(at, size);
        *shows = !taken.iter().any(|o| r.expand(TEXTS_APART_PX / 2.0).intersects(*o));
        if *shows {
            taken.push(r.expand(TEXTS_APART_PX / 2.0));
        }
    }
    shown
}
