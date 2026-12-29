//! The strip of the lanes' heads (TL-314): the switch in the corner that steps full heads, names and icons, the header
//! column's edge a drag sets the width by, and what opens whole beside a strip.

use core::ops::Range;

use egui::layers::ShapeIdx;
use egui::{CursorIcon, Painter, Pos2, Rect, Response, Role, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};
use eventfull_view::arrange::{Arrangement, Corner, HeadStep, Raised};
use eventfull_view::ruler::{RulerLayout, RulerStyle};
use eventfull_view::{Orientation, ViewState, WindowError};

use super::{WindowInput, chrome, follow, rect};
use crate::ruler;
use crate::theme::Theme;

/// The switch's name to assistive tools, before the step it is at.
pub const HEADS_LABEL: &str = "Lane heads";
/// The switch's id within the window's.
pub(crate) const HEADS_KEY: &str = "eventfull-heads-step";
/// The switch's cell.
const SWITCH_PX: f32 = 20.0;
/// Between the switch and what follows it in the corner.
const SWITCH_GAP_PX: f32 = 4.0;
/// The glyph of the switch: a window's outline, and the share of its width the heads take at each step.
const GLYPH_PX: (f32, f32) = (14.0, 12.0);
const GLYPH_NAMES_SHARE: f32 = 0.36;
const GLYPH_ICONS_SHARE: f32 = 0.18;
const GLYPH_FULL_SHARE: f32 = 0.6;
/// Points before the header column's edge that grab it, and past it, where the lanes' own drags start.
const EDGE_GRAB_PX: (f32, f32) = (4.0, 1.0);

/// What a frame asked of the lanes' heads (TL-314): a host writes it into its layout's
/// [WindowSettings](eventfull_view::arrange::WindowSettings).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HeadsAsk {
    /// Show this much of each head.
    Step(HeadStep),
    /// The header column's edge was dragged to this far from the window's near edge
    /// ([WindowSettings::drag_heads](eventfull_view::arrange::WindowSettings::drag_heads)).
    Edge(f32),
    /// Full heads, as wide as the window's width gives.
    Reset,
}

/// What opened beside a strip, as painted.
#[derive(Debug, Clone)]
pub struct RaisedShown {
    /// The pointer on it, but for its own controls.
    pub response: Response,
    /// Its shapes in the window's layer.
    pub(crate) shapes: Range<usize>,
}

/// What the corner's cells asked this frame.
#[derive(Default)]
pub(super) struct CornerAsk {
    pub(super) orientation: Option<Orientation>,
    pub(super) style: Option<RulerStyle>,
    pub(super) settings: Option<Response>,
}

/// The corner's cells as `cells` places them: the orientation switch, the gear and the title, the marker column's name,
/// and the ruler's head with its styles and follow.
pub(super) fn corner(
    ui: &Ui,
    (painter, origin, theme): (&Painter, Pos2, &Theme),
    cells: &Corner,
    (input, laid): (&WindowInput, &RulerLayout),
    view: &mut ViewState,
) -> Result<CornerAsk, WindowError> {
    let a = input.arrangement;
    let head = rect(origin, cells.ruler_head);
    let mut style = laid.style;
    let clicks = ruler::show_head_follow(ui, (painter, head, theme), laid, input.clock_name, &mut style, follow::state(view));
    if clicks.follow {
        // off turns follow on, on turns it off, let go takes the view back
        view.toggle_following()?;
        // the button drew its old state this frame
        ui.ctx().request_repaint();
    }
    let markers = rect(origin, cells.markers_head);
    if a.is_strip() && markers.is_positive() {
        chrome::markers_title(painter, theme, markers, a);
    }
    // past the heads' switch, which with a strip stays in the strip's own corner
    let start = if a.is_strip() {
        chrome::PAD_PX
    } else {
        chrome::PAD_PX + SWITCH_PX + SWITCH_GAP_PX
    };
    let cell = (rect(origin, cells.brand), start, a.orientation);
    let (orientation, settings) = chrome::brand(ui, painter, theme, cell, (input.title, input.settings));
    Ok(CornerAsk { orientation, style: clicks.style.then_some(style), settings })
}

/// The corner beside a strip: its ground alone, the switch comes over it.
pub(super) fn blank(painter: &Painter, (origin, theme): (Pos2, &Theme), cells: &Corner) {
    let line = Stroke::new(theme.sizes.hairline_px, theme.colors.line);
    for cell in [cells.brand, cells.markers_head, cells.ruler_head] {
        let r = rect(origin, cell);
        if r.is_positive() {
            painter.rect_filled(r, 0.0, theme.colors.surface);
            painter.line_segment([pos2(r.left(), r.bottom() - 0.5), pos2(r.right(), r.bottom() - 0.5)], line);
        }
    }
}

/// The step in words.
fn step_word(step: HeadStep) -> &'static str {
    match step.known() {
        HeadStep::Names => "names",
        HeadStep::Icons => "icons",
        _ => "full",
    }
}

/// The switch at the start of the corner, on the same points at every step: a click asks for the next one.
pub(super) fn switch(ui: &Ui, painter: &Painter, (origin, theme): (Pos2, &Theme), a: &Arrangement) -> Option<HeadsAsk> {
    let cell = rect(origin, a.brand);
    if !cell.is_positive() {
        return None;
    }
    let c = &theme.colors;
    let r = Rect::from_center_size(pos2(cell.left() + chrome::PAD_PX + SWITCH_PX / 2.0, cell.center().y), vec2(SWITCH_PX, SWITCH_PX));
    let (step, next) = (a.head_step, a.head_step.next());
    let resp = ui.interact(r, ui.scope_id().with(HEADS_KEY), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{HEADS_LABEL}: {}", step_word(step))));
    let ink = if resp.hovered() || resp.has_focus() { c.ink } else { c.ink3 };
    let size = vec2(GLYPH_PX.0, GLYPH_PX.1);
    let outline = Rect::from_center_size(r.center(), size);
    let share = match step {
        HeadStep::Names => GLYPH_NAMES_SHARE,
        HeadStep::Icons => GLYPH_ICONS_SHARE,
        _ => GLYPH_FULL_SHARE,
    };
    let down = a.orientation == Orientation::Vertical;
    let heads = if down {
        outline.with_max_y(outline.top() + outline.height() * share)
    } else {
        outline.with_max_x(outline.left() + outline.width() * share)
    };
    painter.rect_filled(heads, 1.0, ink);
    painter.rect_stroke(outline, 2.0, Stroke::new(theme.sizes.emphasis_px, ink), StrokeKind::Inside);
    let clicked = resp.clicked();
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(format!(
        "Lane heads: {}. A click shows {}.",
        step_word(step),
        match next {
            HeadStep::Names => "icons and names",
            HeadStep::Icons => "icons alone",
            _ => "full heads",
        }
    ));
    clicked.then_some(HeadsAsk::Step(next))
}

/// The header column's edge toward the lanes with time across: a drag sets the column's width, a double-click lets the
/// window's width set it. Beside an open head only the strip's side of it takes the pointer.
pub(super) fn edge(ui: &Ui, painter: &Painter, (origin, theme): (Pos2, &Theme), a: &Arrangement) -> Option<HeadsAsk> {
    if a.orientation != Orientation::Horizontal {
        return None;
    }
    let heads = rect(origin, a.heads).union(rect(origin, a.pinned_head));
    let x = heads.right();
    let past = if a.raised.is_some() { 0.0 } else { EDGE_GRAB_PX.1 };
    let band = Rect::from_x_y_ranges(x - EDGE_GRAB_PX.0..=x + past, heads.y_range());
    let resp = ui.interact(band, ui.scope_id().with("eventfull-heads-edge"), Sense::CLICK | Sense::DRAG);
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        let line = Stroke::new(theme.sizes.selection_px, theme.colors.accent);
        painter.line_segment([pos2(x, heads.top()), pos2(x, heads.bottom())], line);
    }
    if resp.double_clicked() {
        return Some(HeadsAsk::Reset);
    }
    let to = resp.interact_pointer_pos().filter(|_| resp.dragged() && resp.drag_delta().x != 0.0)?;
    Some(HeadsAsk::Edge(to.x - origin.x))
}

/// The ground of `raised`: the painter cut to what shows of it, and the pointer on it, taken from the lanes under it.
pub(super) fn ground(ui: &Ui, painter: &Painter, (origin, theme): (Pos2, &Theme), raised: &Raised) -> (Painter, Response) {
    let shown = rect(origin, raised.shown);
    painter.add(ui.visuals().popup_shadow.as_shape(shown, theme.sizes.corner_px));
    painter.rect_filled(shown, 0.0, theme.colors.surface);
    let response = ui.interact(shown, ui.scope_id().with("eventfull-heads-raised"), Sense::CLICK | Sense::DRAG);
    (painter.with_clip_rect(shown), response)
}

/// The outline of `raised`, over its parts.
pub(super) fn border(painter: &Painter, (origin, theme): (Pos2, &Theme), raised: &Raised) {
    let line = Stroke::new(theme.sizes.hairline_px, theme.colors.line);
    painter.rect_stroke(rect(origin, raised.shown), 0.0, line, StrokeKind::Inside);
}

/// The number the next shape of `painter`'s layer gets.
pub(super) fn next_shape(painter: &Painter) -> usize {
    painter.ctx().graphics(|g| g.get(painter.layer_id()).map_or(0, |l| l.next_idx().0))
}

/// Moves what opened beside the strip over everything painted in its layer since.
pub(crate) fn lift(painter: &Painter, raised: &RaisedShown) {
    painter.ctx().graphics_mut(|g| {
        let list = g.entry(painter.layer_id());
        for i in raised.shapes.clone() {
            let mut taken = None;
            list.mutate_shape(ShapeIdx(i), |s| taken = Some((s.clip_rect, core::mem::replace(&mut s.shape, Shape::Noop))));
            if let Some((clip, shape)) = taken {
                list.add(clip, shape);
            }
        }
    });
}
