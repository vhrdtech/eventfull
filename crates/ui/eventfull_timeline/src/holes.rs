//! How each kind of hole is drawn (TL-230): its fill, hatch and edges from the theme's tokens, and the word over it.
//!
//! The kinds read apart at a glance: a hatch leaning back for what is missing, damaged or may be incomplete, leaning
//! forward for what a memory bound dropped (as a run's dropped stretch is drawn), edges alone for a stretch with
//! nothing recorded, and a plain stripe for pruned items. What a keep rule let go of (CORE-277) has edges: a hatch leaning
//! forward for data past the window, the same in the warning ink for data no judge saw, a crossed one for data that was to
//! be kept. The surface provider draws the look; `paint_words` names it
//! with the word of [Absence].

use egui::{Color32, Painter, Rect};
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
    };
    HoleLook { fill, hatch, edges, word: Absence::Hole(kind).word() }
}

/// Where `mark` is drawn along the axis: its own reach, at least [HOLE_MIN_PX] long.
pub fn reach(mark: &HoleMark) -> (f64, f64) {
    (mark.along.0, mark.along.1.max(mark.along.0 + HOLE_MIN_PX))
}

/// Room kept on each side of a hole's word, in points.
const WORD_INSET_PX: f32 = 4.0;

/// Names each of `holes` with its kind's word over it, centred where it fits, on its fill. A hole a run's `dropped`
/// stretch overlaps is left unnamed: that stretch's count says it.
pub(crate) fn paint_words(painter: &Painter, f: &Frame, theme: &Theme, holes: &[HoleMark], dropped: Option<&DroppedMark>) {
    for m in holes {
        if dropped.is_some_and(|d| d.along.0 < m.along.1 && m.along.0 < d.along.1) {
            continue;
        }
        let l = look(&theme.colors, m.kind());
        let r = f.rect(m.along.0, m.along.1, 0.0, f.thick());
        let galley = painter.layout_no_wrap(l.word.to_owned(), theme.tick_font(), theme.colors.ink3);
        let room = match f.o {
            Orientation::Horizontal => r.width(),
            Orientation::Vertical => r.height(),
        };
        if galley.size().x + 2.0 * WORD_INSET_PX > room || galley.size().y > r.height().min(r.width()) {
            continue;
        }
        let at = r.center() - galley.size() / 2.0;
        let backing = if l.fill == Color32::TRANSPARENT { theme.colors.bg } else { l.fill };
        painter.rect_filled(Rect::from_min_size(at, galley.size()), egui::CornerRadius::ZERO, backing);
        painter.galley(at, galley, theme.colors.ink3);
    }
}
