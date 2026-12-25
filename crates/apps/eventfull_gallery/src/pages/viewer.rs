//! The frame view as the Video and Media pages host it (TL-168): the keys the gallery binds for fullscreen (IX-24).

use egui::{Key, Modifiers, Rect, Ui};
use eventfull_gpu::GpuPictures;
use eventfull_gpu::pictures::show_frame_view;
use eventfull_timeline::theme::Theme;
use eventfull_view::ViewState;
use eventfull_view::frames::FrameView;

/// The keys, for a page's line of help.
pub(super) const HELP: &str = "viewer: wheel zooms, drag pans, double-click fits · F: fullscreen, Esc leaves it";

/// F shows the viewer fullscreen and back, Esc leaves it; a text field taking the keyboard keeps both. Before the
/// page's timeline, which also hears Esc.
pub(super) fn keys(ui: &Ui, view: &mut ViewState) {
    if ui.ctx().egui_wants_keyboard_input() {
        return;
    }
    let full = view.viewer_fullscreen();
    let toggled = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F));
    let left = full && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    if toggled || left {
        view.set_viewer_fullscreen(!full);
    }
}

/// The viewer over `rect` with its line of help above it.
pub(super) fn show(ui: &mut Ui, rect: Rect, theme: &Theme, pictures: &mut GpuPictures, frames: &mut FrameView, view: &mut ViewState) {
    let (help, body) = rect.split_top_bottom_at_y(rect.top() + theme.sizes.text_ui_px * 1.5);
    ui.painter()
        .text(help.left_center(), egui::Align2::LEFT_CENTER, HELP, theme.ui_font(), theme.colors.ink2);
    show_frame_view(ui, body, theme, pictures, frames, view);
}
