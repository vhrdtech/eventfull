//! Follow in the window (TL-140): the button after the ruler's A B C switch turns it on and off and shows when a pan
//! or drag let go; the triangle handle on the ruler's edge at the lanes marks where the followed time stands, and a
//! drag along the ruler moves it ([Transport::set_follow_place](eventfull_view::Transport::set_follow_place)).

use egui::{Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2};
use eventfull_view::arrange::Arrangement;
use eventfull_view::{Follow, Orientation, ViewState, WindowError};

use super::rect;
use crate::ruler::FollowButton;
use crate::theme::Theme;

/// What the handle is named for assistive technology.
pub const HANDLE_LABEL: &str = "follow place";
/// The handle's width along time and its depth into the ruler, in points.
const HANDLE_PX: (f32, f32) = (13.0, 9.0);
/// Points around the handle that take a drag.
const GRAB_PX: f32 = 4.0;
/// The dashes of the line across the lanes while the handle is dragged or hovered.
const DASH_PX: (f32, f32) = (2.0, 3.0);

/// The follow button's state for `view`.
pub(super) fn state(view: &ViewState) -> FollowButton {
    let t = view.transport();
    match (t.is_following(), t.is_detached()) {
        (false, _) => FollowButton::Off,
        (true, false) => FollowButton::On,
        (true, true) => FollowButton::LetGo,
    }
}

/// A click on the button in `state`: off turns follow on, on turns it off, let go takes the view back.
pub(super) fn clicked(view: &mut ViewState, state: FollowButton) {
    view.transport_mut().set_following(state != FollowButton::On);
}

/// The handle on the ruler's edge at the lanes, while follow holds the time at a place: painted, and a drag along the
/// ruler moves the place.
///
/// # Errors
///
/// None in practice: the place a drag gives is finite.
pub(super) fn handle(
    ui: &Ui,
    painter: &Painter,
    (origin, theme): (Pos2, &Theme),
    a: &Arrangement,
    view: &mut ViewState,
) -> Result<(), WindowError> {
    let t = view.transport();
    if !t.is_following() || t.follow() != Follow::Place {
        return Ok(());
    }
    let len = a.along_len();
    if len <= 0.0 {
        return Ok(());
    }
    let parts = (rect(origin, a.ruler), rect(origin, a.body));
    let along = (t.follow_place() as f32 * len).round();
    let (tip, base) = triangle(a.orientation, parts, along);
    let grab = Rect::from_points(&[tip, base[0], base[1]]).expand(GRAB_PX);
    let resp = ui.interact(grab, ui.id().with("eventfull-window-follow-handle"), Sense::drag());
    let place = view.transport().follow_place();
    resp.widget_info(|| egui::WidgetInfo::slider(true, place * 100.0, HANDLE_LABEL));
    let resp = resp.on_hover_text("Where follow holds the cursor: drag along the ruler");
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(match a.orientation {
            Orientation::Horizontal => egui::CursorIcon::ResizeHorizontal,
            Orientation::Vertical => egui::CursorIcon::ResizeVertical,
        });
    }
    if resp.dragged()
        && let Some(p) = resp.interact_pointer_pos()
    {
        view.transport_mut().set_follow_place(f64::from(a.along_at(p.x - origin.x, p.y - origin.y) / len))?;
    }
    let c = &theme.colors;
    let along = (view.transport().follow_place() as f32 * len).round();
    let (tip, base) = triangle(a.orientation, parts, along);
    let shape = vec![base[0], base[1], tip];
    if view.transport().is_detached() {
        painter.add(Shape::convex_polygon(shape, c.bg, Stroke::new(theme.sizes.emphasis_px, c.accent)));
    } else {
        painter.add(Shape::convex_polygon(shape, c.accent, Stroke::new(theme.sizes.hairline_px, c.bg)));
    }
    if resp.hovered() || resp.dragged() {
        let body = parts.1;
        let line = match a.orientation {
            Orientation::Horizontal => [
                pos2(body.left() + along + 0.5, body.top()),
                pos2(body.left() + along + 0.5, body.bottom()),
            ],
            Orientation::Vertical => [
                pos2(body.left(), body.top() + along + 0.5),
                pos2(body.right(), body.top() + along + 0.5),
            ],
        };
        let clip = painter.with_clip_rect(body);
        clip.extend(Shape::dashed_line(&line, Stroke::new(theme.sizes.hairline_px, c.accent), DASH_PX.0, DASH_PX.1));
    }
    Ok(())
}

/// The handle's tip on the ruler's edge at the lanes, `along` points along time from the lanes' start, and its base
/// inside the ruler.
fn triangle(o: Orientation, (ruler, body): (Rect, Rect), along: f32) -> (Pos2, [Pos2; 2]) {
    let (w, d) = (HANDLE_PX.0 / 2.0, HANDLE_PX.1);
    match o {
        Orientation::Horizontal => {
            let x = body.left() + along + 0.5;
            (pos2(x, ruler.bottom()), [pos2(x - w, ruler.bottom() - d), pos2(x + w, ruler.bottom() - d)])
        }
        Orientation::Vertical => {
            let y = body.top() + along + 0.5;
            (pos2(ruler.right(), y), [pos2(ruler.right() - d, y - w), pos2(ruler.right() - d, y + w)])
        }
    }
}
