//! How each kind of hole is drawn (TL-230): its fill, hatch and edges from the theme's tokens, and the word over it.
//!
//! The kinds read apart at a glance: a hatch leaning back for what is missing, damaged or may be incomplete, leaning
//! forward for what a memory bound dropped (as a run's dropped stretch is drawn), edges alone for a stretch with
//! nothing recorded, and a plain stripe for pruned items. What a keep rule let go of (CORE-277) has edges: a hatch leaning
//! forward for data past the window, the same in the warning ink for data no judge saw, a crossed one for data that was to
//! be kept. The surface provider draws the look; `paint_words` names it
//! with the word of [Absence].

use std::sync::Arc;

use egui::{Color32, Galley, Painter, Pos2, Rect, Vec2};
use eventfull_view::absence::Absence;
use eventfull_view::holes::{HoleKind, HoleMark};
use eventfull_view::{DroppedMark, Orientation};

use crate::frame::Frame;
use crate::theme::{Colors, Theme};

/// Which way a hole's hatch leans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lean {
    /// Up to the right: data dropped on purpose, as a dropped stretch.
    Rising,
    /// Down to the right: data that should be there and is not.
    Falling,
    /// Both ways: data that was to be kept and is not.
    Crossed,
}

/// How a hole of one kind is drawn across its lane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoleLook {
    /// The fill under the hole; transparent for none.
    pub fill: Color32,
    /// Its hatch, if any, and the hatch's colour.
    pub hatch: Option<(Lean, Color32)>,
    /// A hairline across the lane at each end, if any, in this colour.
    pub edges: Option<Color32>,
    /// The word over it where it fits.
    pub word: &'static str,
}

/// The least length of a hole's mark along the axis, in points: a hole shorter than a point still shows.
pub const HOLE_MIN_PX: f64 = 1.0;

/// The look of holes of `kind` in `colors`.
pub fn look(colors: &Colors, kind: HoleKind) -> HoleLook {
    let c = colors;
    let (fill, hatch, edges) = match kind {
        HoleKind::Missing => (c.stripe, Some((Lean::Falling, c.ink4)), None),
        HoleKind::Backfill => (c.warn_bg, Some((Lean::Falling, c.warn)), None),
        HoleKind::Damaged => (c.error_bg, Some((Lean::Falling, c.error)), Some(c.error)),
        HoleKind::Pruned => (c.stripe, None, Some(c.ink4)),
        HoleKind::Gap => (Color32::TRANSPARENT, None, Some(c.ink4)),
        HoleKind::Evicted => (c.stripe, Some((Lean::Rising, c.ink4)), None),
        HoleKind::PastWindow => (c.stripe, Some((Lean::Rising, c.ink4)), Some(c.ink4)),
        HoleKind::Unjudged => (c.warn_bg, Some((Lean::Rising, c.warn)), Some(c.warn)),
        HoleKind::KeptFull => (c.stripe, Some((Lean::Crossed, c.warn)), Some(c.warn)),
        HoleKind::LetGo => (c.stripe, Some((Lean::Crossed, c.ink4)), Some(c.ink4)),
        HoleKind::NotOnDisk => (c.error_bg, Some((Lean::Crossed, c.error)), Some(c.error)),
    };
    HoleLook { fill, hatch, edges, word: Absence::Hole(kind).word() }
}

/// Where `mark` is drawn along the axis: its own reach, at least [HOLE_MIN_PX] long.
pub fn reach(mark: &HoleMark) -> (f64, f64) {
    (mark.along.0, mark.along.1.max(mark.along.0 + HOLE_MIN_PX))
}

/// What follows the word of a hole whose lane draws what is left of its data: nothing there is a sample or an item.
const OVERVIEW_ONLY: &str = " \u{b7} overview only";

/// Room kept on each side of a hole's word, in points.
const WORD_INSET_PX: f32 = 4.0;

/// Names each of `holes` with its kind's word over it, centred where it fits, on its fill. A hole a run's `dropped`
/// stretch overlaps is left unnamed: that stretch's count says it. A word keeps clear of the lane's `labels`, as that of a
/// group beside the hole, in the longer part beside them; where it does not fit there it is left out.
pub(crate) fn paint_words(
    painter: &Painter,
    f: &Frame,
    theme: &Theme,
    (holes, dropped): (&[HoleMark], Option<&DroppedMark>),
    labels: &(impl Iterator<Item = Rect> + Clone),
) {
    for m in holes {
        if dropped.is_some_and(|d| d.along.0 < m.along.1 && m.along.0 < d.along.1) {
            continue;
        }
        let l = look(&theme.colors, m.kind());
        let r = f.rect(m.along.0, m.along.1, 0.0, f.thick());
        let galley = |word: String| painter.layout_no_wrap(word, theme.tick_font(), theme.colors.ink3);
        let long = m.has_overview.then(|| galley(format!("{}{OVERVIEW_ONLY}", l.word)));
        let room = match f.o {
            Orientation::Horizontal => r.width(),
            Orientation::Vertical => r.height(),
        };
        // the longer words lie across a lane whose time runs down: its width is their room
        let across = r.width();
        let placed = |galley: Arc<Galley>, room: f32| {
            let size = galley.size();
            if size.x + 2.0 * WORD_INSET_PX > room || size.y > r.height().min(r.width()) {
                return None;
            }
            clear_of(labels.clone(), (r, f.o), size).map(|centre| (galley, centre))
        };
        let Some((galley, centre)) = long.and_then(|g| placed(g, across)).or_else(|| placed(galley(l.word.to_owned()), room)) else {
            continue;
        };
        let at = centre - galley.size() / 2.0;
        let backing = if l.fill == Color32::TRANSPARENT { theme.colors.bg } else { l.fill };
        painter.rect_filled(Rect::from_min_size(at, galley.size()), egui::CornerRadius::ZERO, backing);
        painter.galley(at, galley, theme.colors.ink3);
    }
}

/// Where the middle of a word of `size` goes in the hole `r` of a lane running `o`, clear of `labels`; none where no part is
/// long enough.
fn clear_of(labels: impl Iterator<Item = Rect> + Clone, (r, o): (Rect, Orientation), size: Vec2) -> Option<Pos2> {
    let word = Rect::from_center_size(r.center(), size);
    if !labels.clone().any(|l| l.intersects(word)) {
        return Some(r.center());
    }
    // the word may move along the lane alone: what it meets on its way counts
    let (way, axis) = match o {
        Orientation::Horizontal => (Rect::from_x_y_ranges(r.x_range(), word.y_range()), 0),
        Orientation::Vertical => (Rect::from_x_y_ranges(word.x_range(), r.y_range()), 1),
    };
    let (mut from, mut to) = (way.min[axis], way.max[axis]);
    for l in labels.filter(|l| l.intersects(way)) {
        let (before, after) = (l.min[axis] - from, to - l.max[axis]);
        if before > after {
            to = to.min(l.min[axis]);
        } else {
            from = from.max(l.max[axis]);
        }
    }
    let mut centre = r.center();
    centre[axis] = f32::midpoint(from, to);
    (to - from >= size[axis] + 2.0 * WORD_INSET_PX).then_some(centre)
}

#[cfg(test)]
mod tests {
    use egui::{pos2, vec2};

    use super::*;

    /// A word stays in the middle of its hole unless a label lies there, then goes to the longer part left free.
    #[test]
    fn a_word_keeps_clear_of_labels() {
        let rect = |x0: f32, x1: f32, y0: f32, y1: f32| Rect::from_min_max(pos2(x0, y0), pos2(x1, y1));
        let hole = (rect(100.0, 300.0, 0.0, 48.0), Orientation::Horizontal);
        let size = vec2(90.0, 12.0);
        let centre = |labels: &[Rect]| clear_of(labels.iter().copied(), hole, size);
        let middle = Some(pos2(200.0, 24.0));
        assert_eq!(centre(&[]), middle);
        assert_eq!(centre(&[rect(110.0, 150.0, 18.0, 30.0)]), middle, "a label beside the word");
        assert_eq!(centre(&[rect(150.0, 190.0, 0.0, 12.0)]), middle, "one in another row");
        assert_eq!(centre(&[rect(110.0, 160.0, 18.0, 30.0)]), Some(pos2(230.0, 24.0)), "one at its start");
        assert_eq!(centre(&[rect(240.0, 290.0, 18.0, 30.0)]), Some(pos2(170.0, 24.0)), "one at its end");
        assert_eq!(centre(&[rect(180.0, 220.0, 18.0, 30.0)]), None, "no part is long enough");

        let down = (rect(0.0, 110.0, 100.0, 300.0), Orientation::Vertical);
        let label = rect(10.0, 100.0, 190.0, 204.0);
        assert_eq!(clear_of([label].into_iter(), down, size), Some(pos2(55.0, 252.0)), "time running down");
    }
}
