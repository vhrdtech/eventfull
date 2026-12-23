//! The scale of a lane's head (TL-312), at the edge toward the lane.
//!
//! One column for a series' values, a heat map's frequencies, the names of bits and the keys of rows. With time down it
//! runs along the head's foot.

use egui::{Color32, FontId, Painter, Rect, Stroke, pos2, vec2};
use eventfull_view::Orientation;

use super::grid::{HeadGrid, SCALE_PX};
use crate::cut::{self, Cut};
use crate::theme::Theme;

/// A tick's length.
const TICK_PX: f32 = 4.0;
/// Between a tick and its text, and between a text and the head's edge.
const TEXT_GAP_PX: f32 = 3.0;
/// A lane thinner than this has no scale.
pub const SCALE_FROM_PX: f32 = 34.0;
/// A text wider than its room is drawn this small before it is cut.
const SMALL_TEXT_PX: f32 = 8.0;

/// A value wider than the column runs on over the blank beside the light, this far, and over the tick's room: a head's
/// value has no tick.
const VALUE_PAST_PX: f32 = 3.0;

/// How far the blank above and below two rows' names may lap, so rows as thick as a line all have theirs.
const ROWS_LAP_PX: f32 = 2.0;

/// One mark of a scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScaleMark<'a> {
    /// Where it lies across the lane, in points from the lane's start.
    pub across: f32,
    /// Its text; empty for a tick alone.
    pub text: &'a str,
    /// What it marks.
    pub kind: ScaleMarkKind,
}

/// What a mark of a scale stands for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScaleMarkKind {
    /// A value: a tick at the lane's edge, its text beside it.
    Value {
        /// The row of the lane it is a value of, in points across from the lane's start: its text stays inside.
        within: (f32, f32),
    },
    /// A row as thick as `px`, named in `ink` at its middle.
    Row {
        /// The row's size across the lane, in points.
        px: f32,
        /// The name's colour.
        ink: Color32,
    },
}

/// A text a scale drew.
#[derive(Debug, Clone, PartialEq)]
pub struct ScaleText {
    /// Its mark, counted from the first given.
    pub mark: usize,
    /// Where it is, and its full form where it was cut.
    pub cut: Cut,
}

/// Paints `marks` as the scale of the head `head`, whose thickness across is its lane's, with time along `o`. The texts
/// drawn; a text that would lie on one drawn before it is left out.
pub fn paint<'m>(
    painter: &Painter,
    (head, o): (Rect, Orientation),
    theme: &Theme,
    marks: impl IntoIterator<Item = ScaleMark<'m>>,
) -> Vec<ScaleText> {
    let mut out: Vec<ScaleText> = Vec::new();
    if o == Orientation::Horizontal && head.height() < SCALE_FROM_PX {
        return out;
    }
    for (mark, m) in marks.into_iter().enumerate() {
        let value = matches!(m.kind, ScaleMarkKind::Value { .. });
        if value {
            tick(painter, (head, o), theme, m.across);
        }
        if m.text.is_empty() {
            continue;
        }
        let Some((cut, font, ink)) = place(painter, (head, o), theme, &m) else {
            continue;
        };
        // rows stand a line apart by themselves; values may fall anywhere
        let lap = if value { -1.0 } else { ROWS_LAP_PX };
        let clear = |t: &ScaleText| match o {
            Orientation::Horizontal => t.cut.rect.bottom() - lap <= cut.rect.top() || cut.rect.bottom() - lap <= t.cut.rect.top(),
            Orientation::Vertical => t.cut.rect.right() + 1.0 <= cut.rect.left() || cut.rect.right() + 1.0 <= t.cut.rect.left(),
        };
        if !out.iter().all(clear) {
            continue;
        }
        painter.text(cut.rect.min, egui::Align2::LEFT_TOP, &cut.shown, font, ink);
        out.push(ScaleText { mark, cut });
    }
    out
}

/// Paints `text` in `ink` in the scale's column of `grid`, on its one line, smaller or cut to fit.
///
/// It is what a head too low for a scale says in its place (TL-313). Where it is and its full form; none where it has no room, with time down
/// or in a head with a scale.
pub fn paint_value(painter: &Painter, grid: &HeadGrid, o: Orientation, theme: &Theme, (text, ink): (&str, Color32)) -> Option<Cut> {
    if o == Orientation::Vertical || grid.head.height() >= SCALE_FROM_PX || text.is_empty() {
        return None;
    }
    let mark = ScaleMark {
        across: grid.icon.center().y - grid.head.top(),
        text,
        kind: ScaleMarkKind::Row { px: grid.head.height(), ink },
    };
    let (mut cut, font, ink) = place(painter, (grid.head, o), theme, &mark)?;
    if cut.shown != cut.full {
        let room = (SCALE_PX + VALUE_PAST_PX).min(grid.head.width()) - TEXT_GAP_PX;
        cut.shown = cut::fit(painter, text, &font, room).0;
        let size = painter.layout_no_wrap(cut.shown.clone(), font.clone(), ink).size();
        cut.rect = Rect::from_min_size(pos2(grid.head.right() - TEXT_GAP_PX - size.x, cut.rect.top()), size);
    }
    painter.text(cut.rect.min, egui::Align2::LEFT_TOP, &cut.shown, font, ink);
    Some(cut)
}

/// The tick of a value `across` the lane.
fn tick(painter: &Painter, (head, o): (Rect, Orientation), theme: &Theme, across: f32) {
    let (p, q) = match o {
        Orientation::Horizontal => {
            let y = (head.top() + across).round().min(head.bottom() - 1.0) + 0.5;
            (pos2(head.right() - TICK_PX, y), pos2(head.right(), y))
        }
        Orientation::Vertical => {
            let x = (head.left() + across).round().min(head.right() - 1.0) + 0.5;
            (pos2(x, head.bottom() - TICK_PX), pos2(x, head.bottom()))
        }
    };
    painter.line_segment([p, q], Stroke::new(theme.sizes.hairline_px, theme.colors.ink4));
}

/// Where the text of `m` goes, held inside the head: smaller where it is wider than its room, then cut.
fn place(painter: &Painter, (head, o): (Rect, Orientation), theme: &Theme, m: &ScaleMark<'_>) -> Option<(Cut, FontId, Color32)> {
    let ink = match m.kind {
        ScaleMarkKind::Value { .. } => theme.colors.ink3,
        ScaleMarkKind::Row { ink, .. } => ink,
    };
    let room = match (o, m.kind) {
        (Orientation::Horizontal, _) => SCALE_PX.min(head.width()) - TICK_PX - TEXT_GAP_PX,
        (Orientation::Vertical, ScaleMarkKind::Row { px, .. }) => px - 2.0,
        (Orientation::Vertical, ScaleMarkKind::Value { .. }) => head.width() - 2.0 * TEXT_GAP_PX,
    };
    if room <= 0.0 {
        return None;
    }
    let measure = |font: &FontId, t: &str| painter.layout_no_wrap(t.to_owned(), font.clone(), ink).size();
    let mut font = theme.tick_font();
    if measure(&font, m.text).x > room {
        font.size = SMALL_TEXT_PX;
    }
    let (shown, _) = cut::fit(painter, m.text, &font, room);
    let s = measure(&font, &shown);
    let (thick, size) = if o == Orientation::Horizontal {
        (head.height(), s.y)
    } else {
        (head.width(), s.x)
    };
    let across = match m.kind {
        ScaleMarkKind::Value { within: (a, b) } => (m.across - size / 2.0).min(b.min(thick) - size).max(a),
        ScaleMarkKind::Row { .. } => m.across - size / 2.0,
    };
    let min = match o {
        Orientation::Horizontal => {
            let y = (head.top() + across).max(head.top() + 1.0).min(head.bottom() - 1.0 - s.y);
            pos2(head.right() - TICK_PX - TEXT_GAP_PX - s.x, y)
        }
        Orientation::Vertical => {
            let x = head.left() + across;
            let x = x.min(head.right() - TEXT_GAP_PX - s.x).max(head.left() + TEXT_GAP_PX);
            pos2(x, head.bottom() - TICK_PX - s.y)
        }
    };
    let rect = Rect::from_min_size(min, vec2(s.x, s.y));
    Some((Cut { rect, shown, full: m.text.to_owned() }, font, ink))
}

/// The texts of `texts` drawn shorter than they are, for [cut::show].
pub(crate) fn cuts(texts: Vec<ScaleText>) -> Vec<Cut> {
    texts.into_iter().map(|t| t.cut).filter(|c| c.shown != c.full).collect()
}
