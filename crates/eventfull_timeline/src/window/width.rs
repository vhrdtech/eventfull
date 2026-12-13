//! The width button at the readout bar's right end (TL-139): it shows the window's width, and a click lists the
//! standard widths ([VIEW_WIDTHS]); picking one zooms about the cursor where the window shows it, else about its
//! middle. A width the view does not show is listed disabled with the reason.

use egui::{Align2, Color32, Painter, Rect, RectAlign, Sense, Stroke, Ui, pos2, vec2};
use eventfull_view::arrange::{span_text, view_width};
use eventfull_view::{VIEW_WIDTHS, ViewState, WindowError};

use crate::theme::Theme;
use eventfull_time::FloatSecs;

/// What the width button is named for assistive technology, before the width.
pub const WIDTH_LABEL: &str = "view width";
/// Room inside the button before its text, and between it and the bar's end.
const PAD_PX: f32 = 6.0;
/// The menu's gap over the button.
const MENU_GAP_PX: f32 = 2.0;
/// The menu's width.
const MENU_PX: f32 = 120.0;
/// A width counts as the window's within this fraction of it.
const SAME_WIDTH: f64 = 1e-6;

/// The button's text: the window's width and a caret, "150 ms ⌃".
fn text(view: &ViewState) -> String {
    format!("{} ⌃", view_width(view).unwrap_or_else(|| "width".to_owned()))
}

/// Where the button sits at the right end of `bar`.
pub(super) fn place(painter: &Painter, theme: &Theme, bar: Rect, view: &ViewState) -> Rect {
    let size = painter.layout_no_wrap(text(view), theme.label_font(), Color32::PLACEHOLDER).size();
    let at = pos2(bar.right() - PAD_PX * 2.0, bar.center().y);
    Align2::RIGHT_CENTER.anchor_size(at, size).expand2(vec2(PAD_PX, 2.0))
}

/// The id of the button of a window shown in `ui`.
fn button_id(ui: &Ui) -> egui::Id {
    ui.id().with("eventfull-window-width")
}

/// Opens the width menu of the window [super::show] draws next in `ui`: a key's or a host's way to it.
pub fn open_menu(ui: &Ui) {
    egui::Popup::open_id(ui.ctx(), button_id(ui).with("popup"));
}

/// Paints the button at `r` and takes its click and its menu's pick.
///
/// # Errors
///
/// A width the view refuses.
pub(super) fn show(ui: &Ui, painter: &Painter, theme: &Theme, r: Rect, view: &mut ViewState) -> Result<(), WindowError> {
    let c = &theme.colors;
    let label = text(view);
    let resp = ui
        .interact(r, button_id(ui), Sense::click())
        .on_hover_text("Set the window's width to a standard span");
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{WIDTH_LABEL} {label}")));
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    let (line, ink) = if resp.hovered() || open {
        (c.accent, c.ink)
    } else {
        (c.line, c.ink2)
    };
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    painter.rect(r, 3.0, c.raised, Stroke::new(theme.sizes.hairline_px, line), egui::StrokeKind::Inside);
    painter.text(r.center(), Align2::CENTER_CENTER, &label, theme.label_font(), ink);
    let span = view.window().span();
    let picked = egui::Popup::menu(&resp)
        .align(RectAlign::TOP_END)
        .gap(MENU_GAP_PX)
        .width(MENU_PX)
        .show(|ui| {
            let mut picked = None;
            for w in &VIEW_WIDTHS {
                let current = (w.span - span).get().abs() <= span.get() * SAME_WIDTH;
                let item = egui::Button::selectable(current, egui::RichText::new(w.label).font(theme.label_font()));
                let r = ui.add_enabled(view.shows_span(w.span), item);
                let r = r.on_disabled_hover_text(why_not(view, w.span));
                if r.clicked() {
                    picked = Some(w.span);
                }
            }
            picked
        })
        .and_then(|r| r.inner);
    match picked {
        Some(s) => view.set_span(s),
        None => Ok(()),
    }
}

/// Why `view` does not show a window `span` long, and what would.
fn why_not(view: &ViewState, span: FloatSecs) -> String {
    let (min, max) = (view.settings().span_min(), view.span_max());
    let text = |s: FloatSecs| span_text(view, s).unwrap_or_else(|| format!("{} s", s.get()));
    if span.get() < min.get() {
        format!("Shorter than this view's shortest width, {}", text(min))
    } else {
        format!("Longer than this view's longest width, {}", text(max))
    }
}
