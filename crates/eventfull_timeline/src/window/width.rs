//! The width button at the readout bar's right end (TL-139): it shows the window's width, and a click lists Fit all
//! and the standard widths ([VIEW_WIDTHS]). Fit all fits the data's whole span; a width zooms about the cursor where
//! the window shows it, else about its middle. Both glide (TL-60). A width the view does not show, and Fit all without
//! data, are listed disabled with the reason.

use egui::{Align2, Color32, Painter, Rect, RectAlign, Sense, Stroke, Ui, pos2, vec2};
use eventfull_view::arrange::{span_text, view_width};
use eventfull_view::{VIEW_WIDTHS, ViewState, WindowError};

use crate::theme::Theme;
use eventfull_time::{FloatSecs, TickSpan};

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
/// The menu's first entry.
pub const FIT_ALL_LABEL: &str = "Fit all";
/// Why Fit all is off.
const NO_DATA: &str = "No data to fit";

/// What the width menu picked.
#[derive(Debug, Clone, Copy)]
pub enum WidthPick {
    /// Fit all: the window fits the data's whole span, [WindowInput::fits](super::WindowInput::fits).
    All,
    /// A standard width.
    Span(FloatSecs),
}

impl PartialEq for WidthPick {
    /// The same entry, a width's span as `f64` compares it.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::All, Self::All) => true,
            (Self::Span(a), Self::Span(b)) => a.get() == b.get(),
            _ => false,
        }
    }
}

impl WidthPick {
    /// Applies the pick to `view`, `all` the data's whole span: a jump, which glides ([ViewState::glide_length]).
    /// Fit all without data changes nothing, as its entry is off then.
    ///
    /// # Errors
    ///
    /// A width the view does not show.
    pub(crate) fn apply(self, view: &mut ViewState, all: Option<TickSpan>) -> Result<(), WindowError> {
        match (self, all) {
            (Self::All, Some(all)) => view.fit(all),
            (Self::All, None) => Ok(()),
            (Self::Span(s), _) => view.set_span(s),
        }
    }
}

/// The width button's state, taken from a view (TL-233).
///
/// It holds the button's text and the menu's widths, each with why the view does not show it where it does not. The
/// window builds one each frame; a host that draws the button elsewhere keeps one.
#[derive(Debug, Clone)]
pub struct WidthMenu {
    /// The button's text: the window's width and a caret, "150 ms ⌃".
    text: String,
    /// The window's width.
    span: FloatSecs,
    /// The data's whole span, which Fit all fits; none disables it.
    pub(super) all: Option<TickSpan>,
    /// The standard widths, in [VIEW_WIDTHS]' order: their span, name and why the view does not show them.
    widths: Vec<(FloatSecs, &'static str, Option<String>)>,
}

impl PartialEq for WidthMenu {
    /// The same text and widths, the spans as `f64` compares them.
    fn eq(&self, other: &Self) -> bool {
        let same = |(a, la, wa): &(FloatSecs, &str, Option<String>), (b, lb, wb): &(FloatSecs, &str, Option<String>)| {
            a.get() == b.get() && la == lb && wa == wb
        };
        self.text == other.text
            && self.span.get() == other.span.get()
            && self.all == other.all
            && self.widths.len() == other.widths.len()
            && self.widths.iter().zip(&other.widths).all(|(a, b)| same(a, b))
    }
}

impl WidthMenu {
    /// The button and menu of `view`, Fit all fitting `all`, the data's whole span.
    pub fn of(view: &ViewState, all: Option<TickSpan>) -> Self {
        Self {
            text: format!("{} ⌃", view_width(view).unwrap_or_else(|| "width".to_owned())),
            span: view.window().span(),
            all,
            widths: VIEW_WIDTHS
                .iter()
                .map(|w| (w.span, w.label, (!view.shows_span(w.span)).then(|| why_not(view, w.span))))
                .collect(),
        }
    }

    /// The button's size at `theme`.
    pub(super) fn size(&self, painter: &Painter, theme: &Theme) -> egui::Vec2 {
        painter.layout_no_wrap(self.text.clone(), theme.label_font(), Color32::PLACEHOLDER).size() + vec2(PAD_PX, 2.0) * 2.0
    }

    /// Where the button sits with its right edge at `right`, centred on `y`.
    pub(super) fn place(&self, painter: &Painter, theme: &Theme, right: f32, y: f32) -> Rect {
        Align2::RIGHT_CENTER.anchor_size(pos2(right, y), self.size(painter, theme))
    }

    /// Paints the button at `r` and takes its click; the width picked in its menu.
    pub(super) fn show(&self, ui: &Ui, painter: &Painter, theme: &Theme, r: Rect) -> Option<WidthPick> {
        let c = &theme.colors;
        let resp = ui
            .interact(r, button_id(ui), Sense::click())
            .on_hover_text("Set the window's width to a standard span");
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{WIDTH_LABEL} {}", self.text)));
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
        painter.text(r.center(), Align2::CENTER_CENTER, &self.text, theme.label_font(), ink);
        let span = self.span;
        egui::Popup::menu(&resp)
            .align(RectAlign::TOP_END)
            .gap(MENU_GAP_PX)
            .width(MENU_PX)
            .show(|ui| {
                let font = |t: &str| egui::RichText::new(t).font(theme.label_font());
                let all = ui.add_enabled(self.all.is_some(), egui::Button::selectable(false, font(FIT_ALL_LABEL)));
                let mut picked = all
                    .on_hover_text("Fit the window to all the data")
                    .on_disabled_hover_text(NO_DATA)
                    .clicked()
                    .then_some(WidthPick::All);
                ui.separator();
                for (w, label, why) in &self.widths {
                    let current = (*w - span).get().abs() <= span.get() * SAME_WIDTH;
                    let item = egui::Button::selectable(current, font(label));
                    let r = ui.add_enabled(why.is_none(), item);
                    let r = match why {
                        Some(why) => r.on_disabled_hover_text(why),
                        None => r,
                    };
                    if r.clicked() {
                        picked = Some(WidthPick::Span(*w));
                    }
                }
                picked
            })
            .and_then(|r| r.inner)
    }
}

/// The id of the button of a window shown in `ui`.
fn button_id(ui: &Ui) -> egui::Id {
    ui.id().with("eventfull-window-width")
}

/// Opens the width menu of the window [super::show] draws next in `ui`: a key's or a host's way to it.
pub fn open_menu(ui: &Ui) {
    egui::Popup::open_id(ui.ctx(), button_id(ui).with("popup"));
}

/// Where the window's button sits at the right end of `bar`.
pub(super) fn place(painter: &Painter, theme: &Theme, bar: Rect, menu: &WidthMenu) -> Rect {
    menu.place(painter, theme, bar.right() - PAD_PX, bar.center().y)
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
