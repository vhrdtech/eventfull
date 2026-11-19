//! Texts drawn shorter than they are: each painter that cuts a text answers a [Cut], and [show] gives every cut text
//! its full form on hover, so no cut text is without it.

use egui::{Color32, FontId, Painter, Rect, Sense, Ui, WidgetInfo, WidgetType};

/// What a cut text ends in.
pub const ELLIPSIS: char = '\u{2026}';

/// A text drawn shorter than it is: where it is drawn, what it shows and what it stands for.
#[derive(Debug, Clone, PartialEq)]
pub struct Cut {
    /// Where the text is drawn.
    pub rect: Rect,
    /// What it shows, ending in [ELLIPSIS] where it was cut to fit.
    pub shown: String,
    /// Its full form.
    pub full: String,
}

/// `text` as it fits in `room` points in `font`: whole where it fits, else as many characters as fit and an
/// [ELLIPSIS]; the ellipsis alone where no character fits. Whether it was cut.
pub fn fit(painter: &Painter, text: &str, font: &FontId, room: f32) -> (String, bool) {
    let fits = |t: &str| painter.layout_no_wrap(t.to_owned(), font.clone(), Color32::PLACEHOLDER).size().x <= room;
    if fits(text) {
        return (text.to_owned(), false);
    }
    let chars: Vec<char> = text.chars().collect();
    let shown = (1..chars.len())
        .rev()
        .map(|n| chars.iter().take(n).chain(std::iter::once(&ELLIPSIS)).collect::<String>())
        .find(|t| fits(t))
        .unwrap_or_else(|| ELLIPSIS.to_string());
    (shown, true)
}

/// Makes every cut of `cuts` answer the pointer: its full form as a tooltip on hover, and the text it shows as its
/// label for assistive technology.
pub fn show(ui: &Ui, cuts: &[Cut]) {
    for c in cuts {
        let id = ui.id().with(("eventfull-cut", c.rect.min.x.to_bits(), c.rect.min.y.to_bits()));
        let r = ui.interact(c.rect, id, Sense::hover());
        r.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, &c.shown));
        r.on_hover_text(&c.full);
    }
}
