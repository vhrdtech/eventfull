//! A lane's head (TL-312): one grid and one painter for every kind of lane, for groups and for clocks.
//!
//! From the head's near edge: the rail, the kind's icon, the name, the gear and the i button, the light, and the scale
//! at the edge toward the lane ([HeadGrid]). Under the name, where the head is high enough: the chips of overlaid layers
//! and the source badge, the state in words with the lane's facts, and a heat map's colours. A narrow head lets go of
//! the colours, the facts and the chips' words before it cuts the name. A head of one line has a value or its state's
//! word in the scale's place (TL-313), and the icon of a badge that tells of hidden or missing layers before its gear.
//!
//! In a high head the chips and the facts go on in further lines before anything of them is left out; the name keeps to
//! its one line. Every text cut answers its full form ([PaintedHead::cuts]).
//!
//! [paint] draws a [LaneHead] and answers where its parts went; taking the pointer is the caller's.

mod badge;
pub mod grid;
mod kind;
mod light;
mod lines;
pub mod scale;

use std::f32::consts::FRAC_PI_2;

use egui::epaint::TextShape;
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use eventfull_view::Orientation;
use eventfull_view::arrange::HeadStep;
use eventfull_view::heatmap::ColourMap;

pub use badge::HeadBadge;
pub use grid::HeadGrid;
pub(crate) use grid::LINE_PX;
pub use kind::{HeadIcon, ICON_PX};
pub use light::{CORNER_LIGHT_PX, HeadState, LIGHT_PX};

use crate::cut::{self, Cut};
use crate::theme::Theme;

/// Between the stripes of the unsaved hatch, along the rail.
const HATCH_STEP_PX: f32 = 5.0;
/// Between the sign of a keep rule and what follows it.
const KEEP_GAP_PX: f32 = 4.0;
/// Less room than this leaves the name out.
pub(crate) const NAME_FROM_PX: f32 = 14.0;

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
    /// It keeps room for a value while it has none, as with the cursor between two events: the chips hold still.
    pub keeps_room: bool,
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
    /// How much of the head shows: all of it, or a strip's part (TL-314).
    pub step: HeadStep,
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
    /// Where the host's widgets are (TL-215).
    pub extras: Option<ExtrasAt>,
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
    /// The sign of the lane's keep rule (TL-395); none without a rule.
    pub keep: Option<KeepMark>,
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
            step: HeadStep::Full,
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
            keep: None,
        }
    }
}

/// How the sign of a lane's keep rule is drawn (TL-395).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepMark {
    /// All is well.
    Quiet,
    /// Something needs a look: in the warning colour.
    Warning,
}

/// Where a host's widgets start on a head: the parts before them on their line end there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ExtrasAt {
    /// On the first line, after the name.
    First(f32),
    /// On the line under it.
    Under(f32),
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
    /// The sign of the keep rule; none without a rule, and where it would leave the name no room.
    pub keep: Option<Rect>,
    /// The value in the scale's column.
    pub value: Option<Cut>,
    /// Where the state's words and the facts went; none where the facts have no room.
    pub facts: Option<Rect>,
    /// The other texts cut to fit: the state and the facts, the chips' values.
    pub cuts: Vec<Cut>,
}

/// Paints `head` in `rect` with time along `o`. The ground under it is the caller's.
pub fn paint(painter: &Painter, theme: &Theme, head: &LaneHead<'_>, (rect, o): (Rect, Orientation)) -> PaintedHead {
    let c = &theme.colors;
    let grid = HeadGrid::of(head.step, (rect, o), head.depth, head.scaled);
    paint_rail(painter, theme, grid.rail, head.rail);
    let icon_ink = match (head.muted, head.colour) {
        (true, _) => c.ink4,
        (false, Some(colour)) => colour,
        (false, None) => c.ink3,
    };
    head.icon.paint(painter, grid.icon, icon_ink);
    let mut next = if head.state.is_some() { grid.light.left() } else { grid.end };
    if let Some(state) = head.state {
        state.paint(
            painter,
            theme,
            grid.light.center(),
            if head.step.known() == HeadStep::Icons {
                CORNER_LIGHT_PX
            } else {
                LIGHT_PX
            },
        );
    }
    if let (Buttons::Shown { info }, Some((gear, i))) = (head.buttons, grid.buttons()) {
        paint_button(painter, theme, (HeadIcon::Gear, gear), false);
        paint_button(painter, theme, (HeadIcon::Info, i), info);
        next = next.min(gear.left());
    }
    if let Some(ExtrasAt::First(x)) = head.extras {
        next = next.min(x);
    }
    let badge = badge::on_the_first_line(&grid, head).map(|(b, at)| {
        next = next.min(at.x);
        (badge::paint(painter, theme, b, (at, badge::ICON_ALONE_PX), ""), String::new())
    });
    let keep = head.keep.and_then(|mark| paint_keep(painter, theme, (&grid, head.step), (mark, next)));
    if let Some(r) = keep {
        next = r.left();
    }
    let font = head.font.cloned().unwrap_or_else(|| theme.label_font());
    let room = grid.name_room(next);
    let (text, cut) = if room < NAME_FROM_PX {
        // a strip of icons, a lane deep in groups in a narrow header, an open group's cell over one folded lane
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
    let mut out = PaintedHead {
        grid,
        name,
        cut,
        chips: Vec::new(),
        badge,
        keep,
        value: None,
        facts: None,
        cuts: Vec::new(),
    };
    out.value = head.value.and_then(|v| scale::paint_value(painter, &grid, o, theme, v));
    lines::paint(painter, theme, head, &mut out);
    out
}

/// Paints the sign of a keep rule on the first line of `grid`, before `next`, what follows it there. Where it went; none in a
/// strip's head, and where it would leave the name no room.
fn paint_keep(painter: &Painter, theme: &Theme, (grid, step): (&HeadGrid, HeadStep), (mark, next): (KeepMark, f32)) -> Option<Rect> {
    if grid.column || matches!(step.known(), HeadStep::Names | HeadStep::Icons) {
        return None;
    }
    // before the gear's place also while the gear does not show, so it stays where it is
    let right = grid.buttons().map_or(next, |(gear, _)| next.min(gear.left()));
    let at = pos2(right - KEEP_GAP_PX - ICON_PX, grid.icon.top());
    if grid.name_room(at.x) < NAME_FROM_PX {
        return None;
    }
    let r = Rect::from_min_size(at, vec2(ICON_PX, ICON_PX));
    let ink = match mark {
        KeepMark::Quiet => theme.colors.ink3,
        KeepMark::Warning => theme.colors.warn,
    };
    HeadIcon::Keep.paint(painter, r, ink);
    Some(r)
}

/// Paints `text` down a column from `at`, the middle of its start. Where it went.
fn name_down(painter: &Painter, text: &str, font: FontId, (at, ink): (Pos2, Color32)) -> Rect {
    let galley = painter.layout_no_wrap(text.to_owned(), font, ink);
    let size = galley.size();
    let from = pos2(at.x + size.y / 2.0, at.y);
    painter.add(TextShape::new(from, galley, ink).with_angle(FRAC_PI_2));
    Rect::from_min_size(pos2(from.x - size.y, from.y), vec2(size.y, size.x))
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
