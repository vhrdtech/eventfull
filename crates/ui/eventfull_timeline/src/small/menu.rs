//! What a person chooses on a small lane: its button group under the pointer, and its menu with every choice.

use egui::{Button, Id, Key, Modifiers, Painter, Popup, Rect, RectAlign, Response, RichText, Ui, vec2};
use eventfull_time::Tick;
use eventfull_view::time_text::duration_of;
use exact_units::Millis;
use ve_theme::Tip;
use ve_theme::segments::{Segment, SegmentSize, Segments};

use super::{Choice, Chosen, Offer, Scale, Span};
use crate::theme::Theme;

/// The menu's width.
const MENU_PX: f32 = 170.0;
/// Between the button group and the edges of the body.
const INSET_PX: f32 = 2.0;
/// The newest stretch of the line the button group leaves free.
const NEWEST_PX: f32 = 24.0;
/// The key of a section none of whose choices is the present one.
const NONE_PICKED: usize = usize::MAX;

/// What a lane shows of its choices now.
#[derive(Debug, Clone, Copy)]
pub(super) struct Present {
    pub scale: Scale,
    pub span: Span,
}

impl Present {
    fn is(self, what: Chosen) -> bool {
        match what {
            Chosen::Scale(scale) => scale == self.scale,
            Chosen::Span(length) => self.span == Span::Last(length),
            Chosen::Show(_) => false,
        }
    }
}

/// What the menu keeps while it is open.
#[derive(Debug, Default)]
pub(super) struct MenuMemory {
    /// The moment it offers to show: the one under the pointer when it opened.
    at: Option<Tick>,
    is_by_key: bool,
}

/// The words of `what` in the menu.
fn words(what: Chosen) -> String {
    match what {
        Chosen::Scale(Scale::FromZero) => "From zero".to_owned(),
        Chosen::Scale(Scale::Fitted) => "Fitted to the values".to_owned(),
        Chosen::Scale(Scale::Fixed(_)) => "Fixed bounds".to_owned(),
        Chosen::Span(length) => format!("Last {}", length_text(length)),
        Chosen::Show(_) => "Show on the timeline".to_owned(),
    }
}

/// The words of `what` on a button of the group, and what it does.
fn short(what: Chosen) -> (String, String) {
    match what {
        Chosen::Scale(Scale::FromZero) => ("From 0".to_owned(), "The scale always starts at zero.".to_owned()),
        Chosen::Scale(_) => ("Fit".to_owned(), "The scale fits the values shown.".to_owned()),
        Chosen::Span(length) => {
            let text = length_text(length);
            let tip = format!("Shows the last {text}.");
            (text, tip)
        }
        Chosen::Show(_) => (words(what), String::new()),
    }
}

fn length_text(length: Millis<u32>) -> String {
    duration_of(i128::from(length.get()), 1_000).to_string()
}

/// Draws the button group in `body` where it fits beside the newest values, and answers where it stands and what was
/// chosen.
pub(super) fn group(
    ui: &Ui,
    (painter, theme): (&Painter, &Theme),
    (offer, present): (&Offer<'_>, Present),
    (body, lane): (Rect, Id),
) -> (Option<Rect>, Option<Chosen>) {
    let choices = offer.choices(None);
    let section = |is_in: fn(&Chosen) -> bool| {
        let items = choices.iter().enumerate().filter(move |(_, c)| is_in(&c.what));
        let picked = items.clone().find(|(_, c)| present.is(c.what)).map_or(NONE_PICKED, |(i, _)| i);
        let segments = items.map(|(i, c)| {
            let (text, tip) = short(c.what);
            (i, Segment::text(text, tip).named(words(c.what)).off_because(c.why_not.clone()))
        });
        (picked, segments.collect::<Vec<_>>())
    };
    let (scale, scales) = section(|c| matches!(c, Chosen::Scale(_)));
    let (span, spans) = section(|c| matches!(c, Chosen::Span(_)));
    let mut group = Segments::new((lane, "small-lane-group"))
        .size(SegmentSize::Small)
        .look(theme.segment_look())
        .choice(&scale, scales);
    if !spans.is_empty() {
        group = group.choice(&span, spans);
    }
    let size = group.measure(painter);
    if size.x + INSET_PX + NEWEST_PX > body.width() || size.y + 2.0 * INSET_PX > body.height() {
        return (None, None);
    }
    let shown = group.show_at(ui, painter, body.min + vec2(INSET_PX, INSET_PX));
    let chosen = shown.picked.and_then(|i| choices.get(i)).map(|c| c.what);
    (Some(shown.rect()), chosen)
}

/// Whether the menu of the lane `response` is open.
pub(super) fn is_open(response: &Response) -> bool {
    Popup::is_id_open(&response.ctx, Popup::default_response_id(response))
}

/// The menu of the lane `response`, opened by a right click or by Shift+F10, which the menu key sends on most systems;
/// what was chosen in it. `at` is the moment under the pointer, `newest` the one the keyboard shows.
pub(super) fn menu(
    response: &Response,
    theme: &Theme,
    kept: &mut MenuMemory,
    (offer, present): (&Offer<'_>, Present),
    (at, newest): (Option<Tick>, Option<Tick>),
) -> Option<Chosen> {
    if response.secondary_clicked() {
        *kept = MenuMemory { at: at.or(newest), is_by_key: false };
    }
    if response.has_focus() && response.ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F10)) {
        *kept = MenuMemory { at: newest, is_by_key: true };
        Popup::open_id(&response.ctx, Popup::default_response_id(response));
    }
    let popup = Popup::context_menu(response).width(MENU_PX);
    // without a pointer there is no place of it to open at
    let popup = if kept.is_by_key {
        popup.anchor(response.rect).align(RectAlign::BOTTOM_START)
    } else {
        popup
    };
    let moment = kept.at;
    popup.show(|ui| entries(ui, theme, &offer.choices(moment), present)).and_then(|r| r.inner)
}

/// The entries of the menu, each kind apart from the next; the one clicked.
fn entries(ui: &mut Ui, theme: &Theme, choices: &[Choice], present: Present) -> Option<Chosen> {
    crate::theme::compact(ui);
    let mut chosen = None;
    let mut before: Option<Chosen> = None;
    for choice in choices {
        let is_new_kind = before.is_some_and(|b| core::mem::discriminant(&b) != core::mem::discriminant(&choice.what));
        if is_new_kind {
            ui.separator();
        }
        before = Some(choice.what);
        let text = words(choice.what);
        let button = Button::selectable(present.is(choice.what), RichText::new(&text).font(theme.label_font()));
        let mut entry = ui.add_enabled(choice.why_not.is_none(), button);
        if let Some(why) = &choice.why_not {
            entry = Tip::new(text.as_str()).off_because(Some(why.as_str())).show(entry);
        }
        if entry.clicked() {
            chosen = Some(choice.what);
        }
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_choice_says_what_it_shows() {
        assert_eq!(words(Chosen::Span(Millis::new(8_000))), "Last 8 s");
        assert_eq!(short(Chosen::Span(Millis::new(120_000))).0, "2 min");
        assert_eq!(words(Chosen::Scale(Scale::FromZero)), "From zero");
    }

    #[test]
    fn the_present_choice_is_told_from_the_others() {
        let present = Present { scale: Scale::Fitted, span: Span::default() };
        assert!(present.is(Chosen::Scale(Scale::Fitted)) && !present.is(Chosen::Scale(Scale::FromZero)));
        assert!(present.is(Chosen::Span(Millis::new(8_000))) && !present.is(Chosen::Span(Millis::new(30_000))));
    }
}
