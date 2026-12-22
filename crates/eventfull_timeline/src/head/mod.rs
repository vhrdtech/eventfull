//! A lane's head (TL-312): one grid and one painter for every kind of lane, for groups and for clocks.
//!
//! From the head's near edge: the rail, the kind's icon, the name, the gear and the i button, the light, and the scale
//! at the edge toward the lane ([HeadGrid]). Under the name, where the head is high enough: the chips of overlaid layers
//! and the source badge, the state in words with the lane's facts, and a heat map's colours. A narrow head lets go of
//! the colours, the facts and the chips' words before it cuts the name. A head of one line has a value or its state's
//! word in the scale's place (TL-313).
//!
//! [paint] draws a [LaneHead] and answers where its parts went; taking the pointer is the caller's.

mod badge;
pub mod grid;
mod kind;
mod light;
pub mod scale;

use std::f32::consts::FRAC_PI_2;

use egui::epaint::TextShape;
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};
use eventfull_view::Orientation;
use eventfull_view::heatmap::ColourMap;

pub use badge::HeadBadge;
pub use grid::HeadGrid;
pub use kind::{HeadIcon, ICON_PX};
pub use light::{HeadState, LIGHT_PX};

use crate::cut::{self, Cut};
use crate::theme::Theme;

/// The legend of a heat map shows in heads higher than this, and with more room along its line than
/// [LEGEND_ROOM_PX].
const LEGEND_FROM_PX: f32 = 84.0;
const LEGEND_ROOM_PX: f32 = 115.0;
/// Colours along a legend.
const LEGEND_STEPS: u16 = 48;
/// Between two parts of one line.
const PART_GAP_PX: f32 = 4.0;
/// Between the stripes of the unsaved hatch, along the rail.
const HATCH_STEP_PX: f32 = 5.0;
/// The square of a chip's colour, and the room round a chip's parts.
const SWATCH_PX: f32 = 7.0;
const CHIP_PAD_PX: f32 = 4.0;
/// The room of a chip's value: at least enough for a short number, at most two.
const VALUE_ROOM_PX: (f32, f32) = (30.0, 96.0);

/// Down a column, less room than this leaves the name out.
const COLUMN_NAME_FROM_PX: f32 = 14.0;

/// The rail at a head's near edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rail {
    /// Nothing to say.
    #[default]
    None,
    /// The lane's project, in the host's colour (TRK-22).
    Project(Color32),
    /// The lane's run is kept in RAM only (CORE-188): hatched.
    Unsaved,
}

/// Whether a head's gear and i button show; their places are the same either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Buttons {
    /// Not painted: the pointer is elsewhere.
    #[default]
    Hidden,
    /// Painted, the i button lit while `info` is open.
    Shown {
        /// The lane's info window is open.
        info: bool,
    },
}

/// A chip of an overlaid layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeadChip<'a> {
    /// The layer's name.
    pub name: &'a str,
    /// Its value at the cursor; empty without one.
    pub value: &'a str,
    /// Its colour in the lane; faint for a layer not drawn.
    pub colour: Color32,
    /// The lane's pointer reads this layer.
    pub active: bool,
    /// The layer is drawn.
    pub drawn: bool,
}

/// What a head shows.
#[derive(Debug, Clone, Copy)]
pub struct LaneHead<'a> {
    /// What the lane shows.
    pub icon: HeadIcon,
    /// The lane's name.
    pub name: &'a str,
    /// The name's font; none: a lane's.
    pub font: Option<&'a FontId>,
    /// The lane's colour, for its icon; none: a neutral one.
    pub colour: Option<Color32>,
    /// The lane has nothing to show yet, or its layer is hidden: its name is faint.
    pub muted: bool,
    /// How many groups it lies in.
    pub depth: u8,
    /// It has a scale: with time down the head keeps its foot free for it.
    pub scaled: bool,
    /// Its state, for its light and its words.
    pub state: Option<HeadState>,
    /// The rail at its near edge.
    pub rail: Rail,
    /// Whether its buttons show.
    pub buttons: Buttons,
    /// The left edge of the host's widgets before the gear (TL-215).
    pub extras: Option<f32>,
    /// The layers overlaid in it; empty for a lane of one track.
    pub chips: &'a [HeadChip<'a>],
    /// Where its layers come from, when it has something to say (TL-204).
    pub badge: Option<HeadBadge<'a>>,
    /// What the lane's data is, in a few words.
    pub facts: &'a str,
    /// A heat map's lowest and highest level in words, and its colours.
    pub legend: Option<(&'a str, &'a str, ColourMap)>,
    /// What a head too low for a scale says in the scale's column, and its ink (TL-313).
    pub value: Option<(&'a str, Color32)>,
}

impl<'a> LaneHead<'a> {
    /// The head of a lane `name` that shows `icon`, with nothing else to say.
    pub fn new(icon: HeadIcon, name: &'a str) -> Self {
        Self {
            icon,
            name,
            font: None,
            colour: None,
            muted: false,
            depth: 0,
            scaled: false,
            state: None,
            rail: Rail::None,
            buttons: Buttons::Hidden,
            extras: None,
            chips: &[],
            badge: None,
            facts: "",
            legend: None,
            value: None,
        }
    }
}

/// Where a painted head put its parts.
#[derive(Debug, Clone, PartialEq)]
pub struct PaintedHead {
    /// The places of its fixed parts.
    pub grid: HeadGrid,
    /// The name as drawn.
    pub name: Rect,
    /// The name as cut to fit; none where it shows whole.
    pub cut: Option<Cut>,
    /// Each chip painted, by its number in [LaneHead::chips].
    pub chips: Vec<(usize, Rect)>,
    /// The badge and the text it shows; empty for its icon alone.
    pub badge: Option<(Rect, String)>,
    /// The value in the scale's column.
    pub value: Option<Cut>,
}

/// Paints `head` in `rect` with time along `o`. The ground under it is the caller's.
pub fn paint(painter: &Painter, theme: &Theme, head: &LaneHead<'_>, (rect, o): (Rect, Orientation)) -> PaintedHead {
    let c = &theme.colors;
    let grid = HeadGrid::new(rect, o, head.depth, head.scaled);
    paint_rail(painter, theme, grid.rail, head.rail);
    let icon_ink = match (head.muted, head.colour) {
        (true, _) => c.ink4,
        (false, Some(colour)) => colour,
        (false, None) => c.ink3,
    };
    head.icon.paint(painter, grid.icon, icon_ink);
    let mut next = if head.state.is_some() { grid.light.left() } else { grid.end };
    if let Some(state) = head.state {
        state.paint(painter, theme, grid.light.center(), LIGHT_PX);
    }
    if let (Buttons::Shown { info }, Some((gear, i))) = (head.buttons, grid.buttons()) {
        paint_button(painter, theme, (HeadIcon::Gear, gear), false);
        paint_button(painter, theme, (HeadIcon::Info, i), info);
        next = next.min(gear.left());
    }
    if let Some(x) = head.extras {
        next = next.min(x);
    }
    let font = head.font.cloned().unwrap_or_else(|| theme.label_font());
    let room = grid.name_room(next);
    let (text, cut) = if grid.column && room < COLUMN_NAME_FROM_PX {
        // an open group's cell over one folded lane has room for its chevron alone
        (String::new(), true)
    } else {
        cut::fit(painter, head.name, &font, room)
    };
    let ink = if head.muted { c.ink3 } else { c.ink };
    let name = if grid.column {
        name_down(painter, &text, font, (grid.name, ink))
    } else {
        painter.text(pos2(grid.name.x, grid.icon.center().y), Align2::LEFT_CENTER, &text, font, ink)
    };
    let cut = cut.then(|| Cut { rect: name, shown: text, full: head.name.to_owned() });
    let mut out = PaintedHead { grid, name, cut, chips: Vec::new(), badge: None, value: None };
    out.value = head.value.and_then(|v| scale::paint_value(painter, &grid, o, theme, v));
    lines(painter, theme, head, &mut out);
    out
}

/// Paints `text` down a column from `at`, the middle of its start. Where it went.
fn name_down(painter: &Painter, text: &str, font: FontId, (at, ink): (Pos2, Color32)) -> Rect {
    let galley = painter.layout_no_wrap(text.to_owned(), font, ink);
    let size = galley.size();
    let from = pos2(at.x + size.y / 2.0, at.y);
    painter.add(TextShape::new(from, galley, ink).with_angle(FRAC_PI_2));
    Rect::from_min_size(pos2(from.x - size.y, from.y), vec2(size.y, size.x))
}

/// Paints the lines under the first: the controls, the facts and the legend, each on the next line there is.
fn lines(painter: &Painter, theme: &Theme, head: &LaneHead<'_>, out: &mut PaintedHead) {
    let grid = out.grid;
    let mut rows = (0..grid.lines()).filter_map(|k| grid.line(k));
    if !head.chips.is_empty() || head.badge.is_some() {
        let Some(mut row) = rows.next() else { return };
        if grid.lines() < 3 {
            row.min.x = state_first(painter, theme, head, row);
        }
        let x = chips(painter, theme, head.chips, row, &mut out.chips);
        if let Some(b) = &head.badge {
            // beside the chips where one of its texts fits, else on a line of its own, else its icon at the row's end
            let own = badge::form(painter, theme, b.badge, row.width());
            let beside = badge::form(painter, theme, b.badge, row.right() - x);
            let placed = match beside {
                Some((t, w)) if x <= row.left() || !t.is_empty() => Some((pos2(x, row.top()), t, w)),
                _ => match rows.next() {
                    Some(r) => own.map(|(t, w)| (r.min, t, w)),
                    None => beside.map(|(t, w)| (pos2(x, row.top()), t, w)),
                },
            };
            out.badge = placed.map(|(at, t, w)| (badge::paint(painter, theme, b, (at, w), t), t.to_owned()));
        }
    }
    let words = head.state.and_then(HeadState::words);
    if (words.is_some() || !head.facts.is_empty())
        && let Some(row) = rows.next()
    {
        facts(painter, theme, row, (words.as_deref().zip(head.state), head.facts));
    }
    if let Some(l) = head.legend
        && grid.rail.height() > LEGEND_FROM_PX
        && grid.end - grid.name.x > LEGEND_ROOM_PX
        && let Some(row) = rows.next()
    {
        legend(painter, theme, row, l);
    }
}

/// The state's words at the start of `row`, the one line the chips and the badge have too: whole or short, as leaves
/// room for the chips' colours and the badge's icon. Where the row's next part starts.
fn state_first(painter: &Painter, theme: &Theme, head: &LaneHead<'_>, row: Rect) -> f32 {
    // what has no words the badge says
    let Some((state, words)) = head.state.and_then(|s| Some((s, s.words()?))) else {
        return row.left();
    };
    let font = theme.tick_font();
    let badge = head.badge.as_ref().map_or(0.0, |_| badge::ICON_ALONE_PX);
    let room = row.width() - bare_width(head.chips) - badge - 2.0 * PART_GAP_PX;
    for text in std::iter::once(words).chain(state.short()) {
        let galley = painter.layout_no_wrap(text, font.clone(), state.ink(theme));
        let size = galley.size();
        if size.x <= room {
            painter.galley(pos2(row.left(), row.center().y - size.y / 2.0), galley, state.ink(theme));
            return row.left() + size.x + 2.0 * PART_GAP_PX;
        }
    }
    row.left()
}

/// The room `chips` take as their colours alone.
fn bare_width(chips: &[HeadChip<'_>]) -> f32 {
    let one = SWATCH_PX + 2.0 * CHIP_PAD_PX + PART_GAP_PX;
    chips.iter().map(|_| one).sum::<f32>()
}

/// The state's words in its ink, then the lane's facts, in `row`: the facts cut to fit.
fn facts(painter: &Painter, theme: &Theme, row: Rect, (words, facts): (Option<(&str, HeadState)>, &str)) {
    let font = theme.tick_font();
    let mut x = row.left();
    if let Some((w, state)) = words {
        let (text, _) = cut::fit(painter, w, &font, row.right() - x);
        x = painter
            .text(pos2(x, row.center().y), Align2::LEFT_CENTER, text, font.clone(), state.ink(theme))
            .right();
    }
    if facts.is_empty() {
        return;
    }
    let text = if words.is_some() {
        format!(" · {facts}")
    } else {
        facts.to_owned()
    };
    let (text, cut) = cut::fit(painter, &text, &font, row.right() - x);
    // after the state, a separator with nothing or a letter after it says nothing
    if words.is_none() || !cut || text.chars().count() > 6 {
        painter.text(pos2(x, row.center().y), Align2::LEFT_CENTER, text, font, theme.colors.ink3);
    }
}

/// A heat map's colours from its lowest to its highest level in `row`, between their words.
fn legend(painter: &Painter, theme: &Theme, row: Rect, (lo, hi, map): (&str, &str, ColourMap)) {
    let font = theme.tick_font();
    let y = row.center().y;
    let from = painter.text(pos2(row.left(), y), Align2::LEFT_CENTER, lo, font.clone(), theme.colors.ink3);
    let to = painter.text(pos2(row.right() - PART_GAP_PX, y), Align2::RIGHT_CENTER, hi, font, theme.colors.ink3);
    let strip = Rect::from_min_max(pos2(from.right() + PART_GAP_PX, y - 3.0), pos2(to.left() - PART_GAP_PX, y + 3.0));
    if !strip.is_positive() {
        return;
    }
    let step = strip.width() / f32::from(LEGEND_STEPS);
    for k in 0..LEGEND_STEPS {
        let share = (f64::from(k) + 0.5) / f64::from(LEGEND_STEPS);
        let Some([r, g, b]) = map.colour(share) else { continue };
        let x = strip.left() + f32::from(k) * step;
        // each a little over the next, so no seam shows
        let cell = Rect::from_min_max(pos2(x, strip.top()), pos2((x + step + 0.5).min(strip.right()), strip.bottom()));
        painter.rect_filled(cell, 0.0, Color32::from_rgb(r, g, b));
    }
}

/// How much a row of chips says.
#[derive(Clone, Copy, PartialEq)]
enum ChipForm {
    /// Names, each with room for its value.
    Values(f32),
    Names,
    Colours,
}

/// Paints `chips` in `row`, all in the longest form that fits; where the next part of the row starts.
fn chips(painter: &Painter, theme: &Theme, chips: &[HeadChip<'_>], row: Rect, out: &mut Vec<(usize, Rect)>) -> f32 {
    if chips.is_empty() {
        return row.left();
    }
    let font = theme.tick_font();
    let c = &theme.colors;
    let text_w = |t: &str| painter.layout_no_wrap(t.to_owned(), font.clone(), c.ink).size().x;
    let count = chips.iter().fold(0.0_f32, |n, _| n + 1.0);
    let named = bare_width(chips) - PART_GAP_PX + chips.iter().map(|k| text_w(k.name) + CHIP_PAD_PX).sum::<f32>();
    let value = ((row.width() - named) / count - CHIP_PAD_PX).min(VALUE_ROOM_PX.1);
    let form = if named > row.width() {
        ChipForm::Colours
    } else if value >= VALUE_ROOM_PX.0 && chips.iter().any(|k| !k.value.is_empty()) {
        ChipForm::Values(value)
    } else {
        ChipForm::Names
    };
    let mut x = row.left();
    for (n, chip) in chips.iter().enumerate() {
        let ink = if chip.drawn { c.ink } else { c.ink3 };
        let mut wide = SWATCH_PX + 2.0 * CHIP_PAD_PX;
        let name_w = text_w(chip.name);
        if form != ChipForm::Colours {
            wide += name_w + CHIP_PAD_PX;
        }
        if let ChipForm::Values(v) = form {
            wide += v + CHIP_PAD_PX;
        }
        let r = Rect::from_min_size(pos2(x, row.top()), vec2(wide, row.height()));
        if r.right() > row.right() + 0.5 {
            break;
        }
        let edge = Stroke::new(theme.sizes.hairline_px, if chip.active { c.accent } else { c.ink4 });
        painter.rect(r, theme.sizes.corner_px, c.bg, edge, StrokeKind::Inside);
        let y = r.center().y;
        let swatch = Rect::from_center_size(pos2(r.left() + CHIP_PAD_PX + SWATCH_PX / 2.0, y), vec2(SWATCH_PX, SWATCH_PX));
        painter.rect_filled(swatch, 1.0, if chip.drawn { chip.colour } else { c.ink4 });
        let text_x = swatch.right() + CHIP_PAD_PX;
        if form != ChipForm::Colours {
            painter.text(pos2(text_x, y), Align2::LEFT_CENTER, chip.name, font.clone(), ink);
        }
        if let ChipForm::Values(v) = form {
            let (t, _) = cut::fit(painter, chip.value, &font, v);
            painter.text(pos2(text_x + name_w + CHIP_PAD_PX, y), Align2::LEFT_CENTER, t, font.clone(), ink);
        }
        out.push((n, r));
        x = r.right() + PART_GAP_PX;
    }
    x
}

/// Paints one of a head's buttons, dark while the pointer is over it or while it is `lit`.
fn paint_button(painter: &Painter, theme: &Theme, (icon, r): (HeadIcon, Rect), lit: bool) {
    let hover = painter.ctx().pointer_hover_pos().is_some_and(|p| r.contains(p));
    let ink = if hover || lit { theme.colors.ink } else { theme.colors.ink3 };
    icon.paint(painter, Rect::from_center_size(r.center(), vec2(ICON_PX, ICON_PX)), ink);
}

/// Paints `rail` in `r`.
fn paint_rail(painter: &Painter, theme: &Theme, r: Rect, rail: Rail) {
    match rail {
        Rail::None => {}
        Rail::Project(colour) => {
            painter.rect_filled(r, 0.0, colour);
        }
        Rail::Unsaved => {
            painter.rect_filled(r, 0.0, theme.colors.warn_bg);
            let hatch = painter.with_clip_rect(r.intersect(painter.clip_rect()));
            let stroke = Stroke::new(2.0, theme.colors.warn);
            // stripes rising to the right, from the rail's top to below its foot
            let mut y = r.top();
            while y < r.bottom() + r.width() {
                let ends: [Pos2; 2] = [pos2(r.left() - 1.0, y + 1.0), pos2(r.right() + 1.0, y - r.width() - 1.0)];
                hatch.add(Shape::LineSegment { points: ends, stroke });
                y += HATCH_STEP_PX;
            }
        }
    }
}
