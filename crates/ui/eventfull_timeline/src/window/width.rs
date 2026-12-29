//! The width button at the readout bar's right end (TL-139): it shows the window's width, and a click lists Fit all
//! and the standard widths ([VIEW_WIDTHS]). A right click on the overview strip lists the same (TL-21). Fit all fits
//! the data's whole span; a width zooms about the cursor where the window shows it, else about its middle. Both glide
//! (TL-60). A width the view does not show, and Fit all without data, are listed disabled with the reason.

use egui::{Painter, Rect, RectAlign, Ui};
use eventfull_view::arrange::{span_text, view_width};
use eventfull_view::{VIEW_WIDTHS, ViewState, WindowError};
use ve_theme::Tip;
use ve_theme::segments::{Segment, Segments};

use crate::theme::Theme;
use eventfull_time::{FloatSecs, TickSpan};

/// What the width button is named for assistive technology, before the width.
pub const WIDTH_LABEL: &str = "view width";
/// The menu's gap over the button.
const MENU_GAP_PX: f32 = 2.0;
/// The menu's width.
const MENU_PX: f32 = 120.0;
/// A width counts as the window's within this fraction of it.
const SAME_WIDTH: f64 = 1e-6;
/// The menu's first entry.
pub const FIT_ALL_LABEL: &str = "Fit all";
/// Why Fit all is off.
const NO_DATA: &str = "there is no data to fit yet";
/// The button's longest text: it keeps this room, so a zoom moves neither the tools nor the chip beside it.
const WIDTH_ROOM: &str = "59 min 59 s";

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
    /// The button's text: the window's width, "150 ms".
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
            text: view_width(view).unwrap_or_else(|| "width".to_owned()),
            span: view.window().span(),
            all,
            widths: VIEW_WIDTHS
                .iter()
                .map(|w| (w.span, w.label, (!view.shows_span(w.span)).then(|| why_not(view, w.span))))
                .collect(),
        }
    }

    /// The button for a bar `height` high, drawn pressed while its menu is `open`.
    pub(super) fn button(&self, theme: &Theme, height: f32, open: bool) -> Segments<()> {
        // the figure spaces that hold the number's place say nothing in a name
        let width = self.text.trim_start_matches('\u{2007}');
        let segment = Segment::text(&self.text, "Sets the window to a standard width, or to all the data.")
            .named(format!("{WIDTH_LABEL} {width}"))
            .holding(WIDTH_ROOM)
            .open(open);
        Segments::new("eventfull-window-width")
            .menus([((), segment)])
            .digits()
            .in_bar(height)
            .left_line()
            .look(theme.segment_look())
    }

    /// Paints the button in `r`, as high as the bar, and takes its click; the width picked in its menu.
    pub(super) fn show(&self, ui: &Ui, painter: &Painter, theme: &Theme, r: Rect) -> Option<WidthPick> {
        let popup = popup_id(ui);
        let open = egui::Popup::is_id_open(ui.ctx(), popup);
        let out = self.button(theme, r.height(), open).show_at(ui, painter, r.min);
        let resp = out.segment(&())?;
        egui::Popup::menu(resp)
            .id(popup)
            .align(RectAlign::TOP_END)
            .gap(MENU_GAP_PX)
            .width(MENU_PX)
            .show(|ui| self.entries(ui, theme))
            .and_then(|r| r.inner)
    }

    /// The same menu at the pointer after a right click on `resp`; the width picked in it.
    pub(super) fn context_menu(&self, resp: &egui::Response, theme: &Theme) -> Option<WidthPick> {
        egui::Popup::context_menu(resp)
            .width(MENU_PX)
            .show(|ui| self.entries(ui, theme))
            .and_then(|r| r.inner)
    }

    /// The menu's entries: Fit all, then the widths, the window's own marked; the one clicked.
    fn entries(&self, ui: &mut Ui, theme: &Theme) -> Option<WidthPick> {
        crate::theme::compact(ui);
        let span = self.span;
        let font = |t: &str| egui::RichText::new(t).font(theme.label_font());
        let all = ui.add_enabled(self.all.is_some(), egui::Button::selectable(false, font(FIT_ALL_LABEL)));
        let all = Tip::new(FIT_ALL_LABEL)
            .text("Fits the window to all the data.")
            .off_because(self.all.is_none().then_some(NO_DATA))
            .show(all);
        let mut picked = all.clicked().then_some(WidthPick::All);
        ui.separator();
        for (w, label, why) in &self.widths {
            let current = (*w - span).get().abs() <= span.get() * SAME_WIDTH;
            let item = egui::Button::selectable(current, font(label));
            let r = ui.add_enabled(why.is_none(), item);
            let r = match why {
                Some(why) => Tip::new(*label).off_because(Some(why.as_str())).show(r),
                None => r,
            };
            if r.clicked() {
                picked = Some(WidthPick::Span(*w));
            }
        }
        picked
    }
}

/// The id of the menu of a window shown in `ui`.
fn popup_id(ui: &Ui) -> egui::Id {
    ui.scope_id().with("eventfull-window-width-menu")
}

/// Opens the width menu of the window [super::show] draws next in `ui`: a key's or a host's way to it.
pub fn open_menu(ui: &Ui) {
    egui::Popup::open_id(ui.ctx(), popup_id(ui));
}

/// Why `view` does not show a window `span` long, and what would.
fn why_not(view: &ViewState, span: FloatSecs) -> String {
    let (min, max) = (view.settings().span_min(), view.span_max());
    let text = |s: FloatSecs| span_text(view, s).unwrap_or_else(|| format!("{} s", s.get()));
    if span.get() < min.get() {
        format!("shorter than this view's shortest width, {}", text(min))
    } else {
        format!("longer than this view's longest width, {}", text(max))
    }
}
