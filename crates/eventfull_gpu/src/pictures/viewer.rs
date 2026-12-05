//! The frame view as a widget: its zoom and pan (TL-168) and fullscreen (IX-24).

use egui::{
    Area, Context, CursorIcon, Id, Order, PointerButton, Rect, Sense, Ui, UiBuilder, ViewportCommand, WidgetInfo, WidgetType, vec2,
};
use eventfull_timeline::input;
use eventfull_timeline::theme::Theme;
use eventfull_view::ViewState;
use eventfull_view::frames::FrameView;

use super::{GpuPictures, paint_frame_view};

/// The accessibility label of the frame view.
pub const VIEWER_LABEL: &str = "Viewer";
/// The label of the button that leaves fullscreen.
pub const EXIT_FULLSCREEN_LABEL: &str = "Exit fullscreen";

/// The exit button's size and its distance from the view's corner.
const EXIT_SIZE_PX: [f32; 2] = [110.0, 22.0];
const EXIT_PAD_PX: f32 = 8.0;

/// Shows the frame view in `rect` and takes its input; fullscreen while `state` says so ([ViewState::viewer_fullscreen],
/// the `view.viewer_fullscreen` command, whose key the host binds).
///
/// | Input | Does |
/// |---|---|
/// | Wheel, pinch, the host's zoom key with the wheel | zooms the picture about the pointer |
/// | The wheel with the host's fast key | zooms five times as far a turn |
/// | Primary or middle drag | pans the zoomed picture |
/// | Double-click | fits the picture again |
/// | The exit button, while fullscreen | puts the viewer back |
///
/// Fullscreen covers the host's window above everything else in it and asks the window system for a fullscreen window;
/// leaving gives the window back as it was. The zoom is the view's own and stays through both.
pub fn show_frame_view(ui: &mut Ui, rect: Rect, theme: &Theme, pictures: &mut GpuPictures, view: &mut FrameView, state: &mut ViewState) {
    let id = ui.id().with("eventfull-viewer");
    let full = state.viewer_fullscreen();
    follow_window(ui.ctx(), id, full);
    if !full {
        body(ui, id, rect, theme, pictures, view);
        return;
    }
    let screen = ui.ctx().content_rect();
    Area::new(id.with("fullscreen"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .constrain(false)
        .show(ui.ctx(), |ui| {
            ui.set_clip_rect(screen);
            ui.allocate_rect(screen, Sense::hover());
            body(ui, id, screen, theme, pictures, view);
            exit_button(ui, screen, theme, state);
        });
}

/// Asks for a fullscreen window when the viewer goes fullscreen, and gives it back when it returns; a window that was
/// fullscreen before stays so.
fn follow_window(ctx: &Context, id: Id, full: bool) {
    let key = id.with("window");
    // some: the viewer is fullscreen, with what the window was before it
    let was: Option<bool> = ctx.data(|d| d.get_temp(key));
    match (was, full) {
        (None, true) => {
            let before = ctx.input(|i| i.viewport().fullscreen).unwrap_or(false);
            ctx.data_mut(|d| d.insert_temp(key, before));
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
        }
        (Some(before), false) => {
            ctx.data_mut(|d| d.remove::<bool>(key));
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(before));
        }
        _ => {}
    }
}

/// The picture in `rect` with the wheel, drags and the double-click over it.
fn body(ui: &mut Ui, id: Id, rect: Rect, theme: &Theme, pictures: &mut GpuPictures, view: &mut FrameView) {
    let response = ui.interact(rect, id.with("picture"), Sense::click_and_drag());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Image, true, VIEWER_LABEL));
    let size = view.shown().map(|s| [s.picture.width(), s.picture.height()]);
    if let Some(size) = size {
        let area = [f64::from(rect.width()), f64::from(rect.height())];
        let local = |p: egui::Pos2| [f64::from(p.x - rect.min.x), f64::from(p.y - rect.min.y)];
        if response.double_clicked() {
            view.zoom_mut().fit();
        }
        if response.dragged_by(PointerButton::Primary) || response.dragged_by(PointerButton::Middle) {
            let d = response.drag_delta();
            view.zoom_mut().pan(area, size, [f64::from(d.x), f64::from(d.y)]);
        }
        if let Some(p) = response.hover_pos() {
            let factor = input::zoom_factor(ui, id.with("wheel-turn"));
            if factor != 1.0 {
                view.zoom_mut().zoom_about(area, size, local(p), factor);
            }
        }
        if !view.zoom().is_fit() {
            response.on_hover_and_drag_cursor(if ui.input(|i| i.pointer.any_down()) {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            });
        }
    }
    paint_frame_view(&ui.painter_at(rect), rect, theme, pictures, view);
}

/// The button at the upper right that leaves fullscreen: a host need not bind a key to get back.
fn exit_button(ui: &mut Ui, screen: Rect, theme: &Theme, state: &mut ViewState) {
    let size = vec2(EXIT_SIZE_PX[0], EXIT_SIZE_PX[1]);
    let at = Rect::from_min_size(egui::pos2(screen.right() - EXIT_PAD_PX - size.x, screen.top() + EXIT_PAD_PX), size);
    let mut child = ui.new_child(UiBuilder::new().max_rect(at));
    let button = egui::Button::new(egui::RichText::new(EXIT_FULLSCREEN_LABEL).font(theme.ui_font())).min_size(size);
    if child.add(button).clicked() {
        state.set_viewer_fullscreen(false);
        ui.ctx().request_repaint();
    }
}
