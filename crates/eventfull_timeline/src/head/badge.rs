//! The badge of a lane's sources on its head (TL-204): two sheets and a text in its tone's colours, with a strip of the
//! lane's project (TRK-22).

use egui::{Color32, Painter, Pos2, Rect, Stroke, StrokeKind, vec2};
use eventfull_view::sources::{Badge, Tone};

use super::grid::LINE_PX;
use super::{ExtrasAt, HeadGrid, HeadState, LaneHead, NAME_FROM_PX};
use crate::theme::Theme;

const PAD_PX: f32 = 4.0;
const ICON_PX: f32 = 10.0;
/// Between the badge on the first line and what follows it.
const GAP_PX: f32 = 4.0;

/// The badge of a head, and its project's colour.
#[derive(Debug, Clone, Copy)]
pub struct HeadBadge<'a> {
    /// What it says and how pressing it is.
    pub badge: &'a Badge,
    /// The colour of the lane's own project, painted inside its near edge; none for a lane without one.
    pub project: Option<Color32>,
}

/// The colours of `tone`: its ink and its fill.
fn tone_colours(theme: &Theme, tone: Tone) -> (Color32, Color32) {
    let c = &theme.colors;
    match tone {
        Tone::Missing => (c.error, c.error_bg),
        Tone::Hidden => (c.warn, c.warn_bg),
        Tone::Referenced | Tone::Runs => (c.ink2, c.raised),
    }
}

/// The room a badge with `text` takes.
fn width(painter: &Painter, theme: &Theme, text: &str) -> f32 {
    if text.is_empty() {
        ICON_ALONE_PX
    } else {
        let g = painter.layout_no_wrap(text.to_owned(), theme.tick_font(), theme.colors.ink);
        ICON_PX + 3.0 * PAD_PX + g.size().x
    }
}

/// The room a badge's icon alone takes.
pub(super) const ICON_ALONE_PX: f32 = ICON_PX + 2.0 * PAD_PX;

/// The longest form of `badge` that fits in `room` and its width; the empty one is the icon alone. None where not even
/// that fits.
pub(super) fn form<'b>(painter: &Painter, theme: &Theme, badge: &'b Badge, room: f32) -> Option<(&'b str, f32)> {
    let forms = badge.forms.iter().map(String::as_str).chain(std::iter::once(""));
    forms.map(|f| (f, width(painter, theme, f))).find(|(_, w)| *w <= room)
}

/// The badge of `head` and its icon's top left on the first line of `grid`, before the host's widgets and the gear: on a
/// head with no line under the name, for hidden layers, and missing ones the light does not tell of. None where it
/// would leave the name no room.
pub(super) fn on_the_first_line<'h, 'a>(grid: &HeadGrid, head: &'h LaneHead<'a>) -> Option<(&'h HeadBadge<'a>, Pos2)> {
    let badge = head.badge.as_ref()?;
    let says = match badge.badge.tone {
        Tone::Hidden => true,
        Tone::Missing => head.state != Some(HeadState::Missing),
        Tone::Referenced | Tone::Runs => false,
    };
    if !says || grid.column || grid.line(0).is_some() {
        return None;
    }
    // before the gear's place also while the gear does not show, so the badge stays where it is
    let mut right = grid.buttons().map_or(grid.light.left(), |(gear, _)| gear.left());
    if let Some(ExtrasAt::First(x)) = head.extras {
        right = right.min(x);
    }
    let left = right - GAP_PX - ICON_ALONE_PX;
    (grid.name_room(left) >= NAME_FROM_PX).then(|| (badge, Pos2::new(left, grid.icon.center().y - LINE_PX / 2.0)))
}

/// Paints `badge` saying `text` at `at`, its top left, `wide` across.
pub(super) fn paint(painter: &Painter, theme: &Theme, badge: &HeadBadge<'_>, (at, wide): (Pos2, f32), text: &str) -> Rect {
    let rect = Rect::from_min_size(at, vec2(wide, LINE_PX));
    let (ink, fill) = tone_colours(theme, badge.badge.tone);
    let stroke = Stroke::new(theme.sizes.hairline_px, ink);
    painter.rect(rect, theme.sizes.corner_px, fill, stroke, StrokeKind::Inside);
    if let Some(colour) = badge.project {
        let w = theme.sizes.project_band_badge_px.min(PAD_PX - 1.0);
        let strip = Rect::from_min_size(rect.left_top() + vec2(1.0, 1.0), vec2(w, rect.height() - 2.0));
        painter.rect_filled(strip, 0.0, colour);
    }
    let icon = Rect::from_min_size(Pos2::new(rect.left() + PAD_PX, rect.center().y - 4.5), vec2(ICON_PX, 9.0));
    let sheet = vec2(7.0, 6.0);
    painter.rect(Rect::from_min_size(icon.min + vec2(3.0, 0.0), sheet), 1.0, fill, stroke, StrokeKind::Inside);
    painter.rect(Rect::from_min_size(icon.min + vec2(0.0, 3.0), sheet), 1.0, ink, stroke, StrokeKind::Inside);
    if !text.is_empty() {
        let g = painter.layout_no_wrap(text.to_owned(), theme.tick_font(), ink);
        painter.galley(Pos2::new(icon.right() + PAD_PX, rect.center().y - g.size().y / 2.0), g, ink);
    }
    rect
}
